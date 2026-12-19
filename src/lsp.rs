//! Cliente LSP: errores en línea, ir a la definición y autocompletado.
//!
//! Un proceso por lenguaje (rust-analyzer, typescript-language-server, pyright,
//! gopls, clangd), hablado por JSON-RPC sobre stdio. Todo es asíncrono: hilos
//! leen y escriben, y la app recoge eventos en cada vuelta del bucle.

use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::thread;

// ------------------------------------------------------------ servidores

#[derive(Clone, Copy, Debug)]
pub struct Spec {
    /// Clave del servidor (un proceso por clave y repo).
    pub key: &'static str,
    pub cmd: &'static str,
    pub args: &'static [&'static str],
    /// Cómo instalarlo, para el aviso si falta.
    pub install: &'static str,
}

/// Servidor y `languageId` para un archivo, según su extensión.
pub fn spec_for(path: &Path) -> Option<(Spec, &'static str)> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    const TS: Spec = Spec {
        key: "ts",
        cmd: "typescript-language-server",
        args: &["--stdio"],
        install: "npm i -g typescript typescript-language-server",
    };
    Some(match ext.as_str() {
        "rs" => (
            Spec {
                key: "rust",
                cmd: "rust-analyzer",
                args: &[],
                install: "rustup component add rust-analyzer",
            },
            "rust",
        ),
        "ts" | "mts" | "cts" => (TS, "typescript"),
        "tsx" => (TS, "typescriptreact"),
        "js" | "mjs" | "cjs" => (TS, "javascript"),
        "jsx" => (TS, "javascriptreact"),
        "py" => (
            Spec {
                key: "py",
                cmd: "pyright-langserver",
                args: &["--stdio"],
                install: "npm i -g pyright",
            },
            "python",
        ),
        "go" => (
            Spec {
                key: "go",
                cmd: "gopls",
                args: &[],
                install: "go install golang.org/x/tools/gopls@latest",
            },
            "go",
        ),
        "c" | "h" | "cc" | "cpp" | "hpp" | "cxx" => (
            Spec {
                key: "c",
                cmd: "clangd",
                args: &[],
                install: "sudo apt install clangd",
            },
            if ext == "c" || ext == "h" { "c" } else { "cpp" },
        ),
        _ => return None,
    })
}

// ------------------------------------------------- posiciones (UTF-16)

/// Columna en caracteres → columna UTF-16 (lo que usa LSP por defecto).
pub fn to_utf16(line: &str, col: usize) -> usize {
    line.chars().take(col).map(char::len_utf16).sum()
}

/// Columna UTF-16 → columna en caracteres.
pub fn from_utf16(line: &str, col16: usize) -> usize {
    let mut acc = 0;
    for (i, c) in line.chars().enumerate() {
        if acc >= col16 {
            return i;
        }
        acc += c.len_utf16();
    }
    line.chars().count()
}

pub fn uri(path: &Path) -> String {
    let mut out = String::from("file://");
    for b in path.to_string_lossy().bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'/' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

pub fn path_of(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    let bytes = rest.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(b) = u8::from_str_radix(&rest[i + 1..i + 3], 16) {
                out.push(b);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    Some(PathBuf::from(String::from_utf8_lossy(&out).into_owned()))
}

/// Quita la sintaxis de snippet (`$1`, `${2:x}`, `$0`) dejando el texto visible.
pub fn strip_snippet(s: &str) -> String {
    let c: Vec<char> = s.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    let mut open = 0usize;
    while i < c.len() {
        if c[i] == '\\' && i + 1 < c.len() {
            out.push(c[i + 1]);
            i += 2;
        } else if c[i] == '$' && i + 1 < c.len() && c[i + 1].is_ascii_digit() {
            i += 1;
            while i < c.len() && c[i].is_ascii_digit() {
                i += 1;
            }
        } else if c[i] == '$' && i + 1 < c.len() && c[i + 1] == '{' {
            i += 2;
            while i < c.len() && c[i].is_ascii_digit() {
                i += 1;
            }
            if i < c.len() && c[i] == ':' {
                i += 1;
            }
            open += 1;
        } else if c[i] == '}' && open > 0 {
            open -= 1;
            i += 1;
        } else {
            out.push(c[i]);
            i += 1;
        }
    }
    out
}

// -------------------------------------------------------------- tipos

#[derive(Clone, Debug, PartialEq)]
pub struct Diag {
    /// Línea base 0.
    pub line: usize,
    /// Columnas UTF-16 (inicio, fin) en `line`; el fin puede estar en otra línea.
    pub start16: usize,
    pub end_line: usize,
    pub end16: usize,
    /// 1 error · 2 advertencia · 3 info · 4 pista
    pub severity: u8,
    pub message: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Completion {
    pub label: String,
    pub detail: String,
    /// Texto a insertar (sin sintaxis de snippet).
    pub insert: String,
}

/// Lo que la app tiene que hacer con una respuesta.
#[derive(Debug, PartialEq)]
pub enum Event {
    /// Ir a (archivo, línea base 0, columna UTF-16).
    Goto(PathBuf, usize, usize),
    NotFound(String),
    Completions {
        path: PathBuf,
        line: usize,
        items: Vec<Completion>,
    },
}

enum Pending {
    Initialize,
    Definition,
    Completion { path: PathBuf, line: usize },
}

// ------------------------------------------------------------- cliente

pub struct Client {
    child: Child,
    out: Sender<Value>,
    rx: Receiver<Value>,
    next_id: i64,
    pending: HashMap<i64, Pending>,
    ready: bool,
    /// Notificaciones guardadas hasta que el servidor responde a `initialize`.
    queue: Vec<Value>,
    pub name: &'static str,
}

fn frame(v: &Value) -> Vec<u8> {
    let body = v.to_string();
    let mut out = format!("Content-Length: {}\r\n\r\n", body.len()).into_bytes();
    out.extend(body.into_bytes());
    out
}

/// Lee un mensaje `Content-Length` del flujo. None al cerrarse.
pub fn read_message(r: &mut impl BufRead) -> Option<Value> {
    let mut len = None;
    loop {
        let mut line = String::new();
        if r.read_line(&mut line).ok()? == 0 {
            return None;
        }
        let line = line.trim_end();
        if line.is_empty() {
            break;
        }
        if let Some(v) = line.strip_prefix("Content-Length:") {
            len = v.trim().parse::<usize>().ok();
        }
    }
    let mut buf = vec![0; len?];
    r.read_exact(&mut buf).ok()?;
    serde_json::from_slice(&buf).ok()
}

impl Client {
    pub fn start(spec: &Spec, root: &Path) -> Result<Self, String> {
        let mut child = crate::agents::command(spec.cmd)
            .args(spec.args)
            .current_dir(root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| {
                format!(
                    "{} no está instalado · instálalo con: {}",
                    spec.cmd, spec.install
                )
            })?;
        let mut stdin = child.stdin.take().ok_or("sin stdin")?;
        let stdout = child.stdout.take().ok_or("sin stdout")?;
        let (out, wire) = mpsc::channel::<Value>();
        thread::spawn(move || {
            for v in wire {
                if stdin
                    .write_all(&frame(&v))
                    .and_then(|_| stdin.flush())
                    .is_err()
                {
                    return;
                }
            }
        });
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let mut r = BufReader::new(stdout);
            while let Some(v) = read_message(&mut r) {
                if tx.send(v).is_err() {
                    return;
                }
            }
        });
        let mut c = Self {
            child,
            out,
            rx,
            next_id: 1,
            pending: HashMap::new(),
            ready: false,
            queue: vec![],
            name: spec.cmd,
        };
        let root_uri = uri(root);
        c.request(
            "initialize",
            json!({
                "processId": std::process::id(),
                "rootUri": root_uri,
                "workspaceFolders": [{"uri": root_uri, "name": root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()}],
                "capabilities": {
                    "general": {"positionEncodings": ["utf-16"]},
                    "textDocument": {
                        "synchronization": {"didSave": true},
                        "publishDiagnostics": {"relatedInformation": false},
                        "definition": {"linkSupport": true},
                        "completion": {"completionItem": {"snippetSupport": false}}
                    },
                    "window": {"workDoneProgress": true},
                    "workspace": {"configuration": true, "workspaceFolders": true}
                },
                "clientInfo": {"name": "zk-terminal", "version": env!("CARGO_PKG_VERSION")}
            }),
            Pending::Initialize,
        );
        Ok(c)
    }

    fn request(&mut self, method: &str, params: Value, kind: Pending) {
        let id = self.next_id;
        self.next_id += 1;
        self.pending.insert(id, kind);
        let _ = self
            .out
            .send(json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}));
    }

    fn notify(&mut self, method: &str, params: Value) {
        let msg = json!({"jsonrpc":"2.0","method":method,"params":params});
        if self.ready {
            let _ = self.out.send(msg);
        } else {
            self.queue.push(msg);
        }
    }

    pub fn alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        let _ = self
            .out
            .send(json!({"jsonrpc":"2.0","id":0,"method":"shutdown"}));
        let _ = self.out.send(json!({"jsonrpc":"2.0","method":"exit"}));
        thread::sleep(std::time::Duration::from_millis(20));
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

// ---------------------------------------------------------- manager

struct Doc {
    key: &'static str,
    version: i32,
    /// Revisión del editor ya enviada.
    rev: u64,
}

/// Servidores de un repo y lo que sabemos de cada archivo.
pub struct Manager {
    root: PathBuf,
    clients: HashMap<&'static str, Client>,
    /// Servidores que no se pudieron iniciar (para no reintentar en cada tecla).
    failed: HashMap<&'static str, String>,
    docs: HashMap<PathBuf, Doc>,
    pub diags: HashMap<PathBuf, Vec<Diag>>,
    pub events: Vec<Event>,
    /// Texto de progreso del servidor (p. ej. «rust-analyzer: indexando»).
    pub status: String,
}

impl Manager {
    pub fn new(root: PathBuf) -> Self {
        Self {
            root,
            clients: HashMap::new(),
            failed: HashMap::new(),
            docs: HashMap::new(),
            diags: HashMap::new(),
            events: vec![],
            status: String::new(),
        }
    }

    /// Servidor para el archivo, arrancándolo si hace falta. Err = aviso para el usuario.
    fn client_for(&mut self, path: &Path) -> Result<(&'static str, &'static str), Option<String>> {
        let (spec, lang) = spec_for(path).ok_or(None)?;
        if self.failed.contains_key(spec.key) {
            return Err(None); // ya se avisó una vez
        }
        if !self.clients.contains_key(spec.key) {
            match Client::start(&spec, &self.root) {
                Ok(c) => {
                    self.clients.insert(spec.key, c);
                }
                Err(e) => {
                    self.failed.insert(spec.key, e.clone());
                    return Err(Some(e));
                }
            }
        }
        Ok((spec.key, lang))
    }

    /// El archivo está abierto en el editor con este texto y revisión.
    /// Abre el documento o envía los cambios. Devuelve un aviso si el servidor falta.
    pub fn sync(&mut self, path: &Path, text: &str, rev: u64) -> Option<String> {
        if let Some(doc) = self.docs.get_mut(path) {
            if doc.rev == rev {
                return None;
            }
            doc.rev = rev;
            doc.version += 1;
            let (key, version) = (doc.key, doc.version);
            if let Some(c) = self.clients.get_mut(key) {
                c.notify(
                    "textDocument/didChange",
                    json!({"textDocument":{"uri":uri(path),"version":version},"contentChanges":[{"text":text}]}),
                );
            }
            return None;
        }
        let (key, lang) = match self.client_for(path) {
            Ok(k) => k,
            Err(msg) => return msg,
        };
        self.docs.insert(
            path.to_path_buf(),
            Doc {
                key,
                version: 1,
                rev,
            },
        );
        if let Some(c) = self.clients.get_mut(key) {
            c.notify(
                "textDocument/didOpen",
                json!({"textDocument":{"uri":uri(path),"languageId":lang,"version":1,"text":text}}),
            );
        }
        None
    }

    pub fn saved(&mut self, path: &Path) {
        if let Some(c) = self
            .docs
            .get(path)
            .and_then(|d| self.clients.get_mut(d.key))
        {
            c.notify(
                "textDocument/didSave",
                json!({"textDocument":{"uri":uri(path)}}),
            );
        }
    }

    pub fn has_server(&self, path: &Path) -> bool {
        self.docs.contains_key(path)
    }

    fn position_request(
        &mut self,
        path: &Path,
        method: &str,
        line: usize,
        col16: usize,
        kind: Pending,
    ) -> bool {
        let Some(key) = self.docs.get(path).map(|d| d.key) else {
            return false;
        };
        let Some(c) = self.clients.get_mut(key) else {
            return false;
        };
        c.request(
            method,
            json!({"textDocument":{"uri":uri(path)},"position":{"line":line,"character":col16}}),
            kind,
        );
        true
    }

    pub fn definition(&mut self, path: &Path, line: usize, col16: usize) -> bool {
        self.position_request(
            path,
            "textDocument/definition",
            line,
            col16,
            Pending::Definition,
        )
    }

    pub fn completion(&mut self, path: &Path, line: usize, col16: usize) -> bool {
        let kind = Pending::Completion {
            path: path.to_path_buf(),
            line,
        };
        self.position_request(path, "textDocument/completion", line, col16, kind)
    }

    /// Procesa lo que llegó de los servidores. Devuelve true si algo cambió.
    pub fn poll(&mut self) -> bool {
        let mut changed = false;
        let mut dead = vec![];
        for (key, c) in self.clients.iter_mut() {
            loop {
                match c.rx.try_recv() {
                    Ok(v) => {
                        changed = true;
                        handle(c, v, &mut self.diags, &mut self.events, &mut self.status);
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        dead.push(*key);
                        break;
                    }
                }
            }
        }
        for key in dead {
            if let Some(mut c) = self.clients.remove(key) {
                if !c.alive() {
                    self.failed.insert(key, format!("{} se cerró", c.name));
                }
            }
            self.docs.retain(|_, d| d.key != key);
            changed = true;
        }
        changed
    }
}

fn severity_of(v: &Value) -> u8 {
    v["severity"].as_u64().unwrap_or(1).clamp(1, 4) as u8
}

fn handle(
    c: &mut Client,
    v: Value,
    diags: &mut HashMap<PathBuf, Vec<Diag>>,
    events: &mut Vec<Event>,
    status: &mut String,
) {
    let method = v["method"].as_str().unwrap_or("");
    // Petición del servidor: se responde lo mínimo para que siga.
    if !method.is_empty() && !v["id"].is_null() {
        let result = match method {
            "workspace/configuration" => {
                let n = v["params"]["items"].as_array().map_or(0, Vec::len);
                Value::Array(vec![Value::Null; n])
            }
            _ => Value::Null,
        };
        let _ = c
            .out
            .send(json!({"jsonrpc":"2.0","id":v["id"],"result":result}));
        return;
    }
    match method {
        "textDocument/publishDiagnostics" => {
            let Some(path) = v["params"]["uri"].as_str().and_then(path_of) else {
                return;
            };
            let list = v["params"]["diagnostics"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .map(|d| Diag {
                            line: d["range"]["start"]["line"].as_u64().unwrap_or(0) as usize,
                            start16: d["range"]["start"]["character"].as_u64().unwrap_or(0)
                                as usize,
                            end_line: d["range"]["end"]["line"].as_u64().unwrap_or(0) as usize,
                            end16: d["range"]["end"]["character"].as_u64().unwrap_or(0) as usize,
                            severity: severity_of(d),
                            message: d["message"]
                                .as_str()
                                .unwrap_or("")
                                .lines()
                                .next()
                                .unwrap_or("")
                                .to_owned(),
                        })
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            if list.is_empty() {
                diags.remove(&path);
            } else {
                diags.insert(path, list);
            }
            return;
        }
        "$/progress" => {
            let val = &v["params"]["value"];
            *status = match val["kind"].as_str() {
                Some("end") => String::new(),
                _ => {
                    let title = val["title"]
                        .as_str()
                        .or(val["message"].as_str())
                        .unwrap_or("");
                    let pct = val["percentage"]
                        .as_u64()
                        .map(|p| format!(" {p}%"))
                        .unwrap_or_default();
                    if title.is_empty() {
                        status.clone()
                    } else {
                        format!("{}: {title}{pct}", c.name)
                    }
                }
            };
            return;
        }
        _ if !method.is_empty() => return,
        _ => {}
    }
    // Respuesta a una petición nuestra.
    let Some(id) = v["id"].as_i64() else { return };
    let Some(kind) = c.pending.remove(&id) else {
        return;
    };
    if let Some(err) = v.get("error") {
        if !matches!(kind, Pending::Initialize) {
            events.push(Event::NotFound(
                err["message"]
                    .as_str()
                    .unwrap_or("error del servidor")
                    .to_owned(),
            ));
        }
        return;
    }
    let r = &v["result"];
    match kind {
        Pending::Initialize => {
            let _ = c
                .out
                .send(json!({"jsonrpc":"2.0","method":"initialized","params":{}}));
            c.ready = true;
            for m in std::mem::take(&mut c.queue) {
                let _ = c.out.send(m);
            }
        }
        Pending::Definition => {
            let first = if r.is_array() {
                r.get(0).cloned()
            } else {
                Some(r.clone())
            }
            .filter(|x| !x.is_null());
            let Some(loc) = first else {
                events.push(Event::NotFound("No se encontró la definición".into()));
                return;
            };
            // Location {uri, range} o LocationLink {targetUri, targetSelectionRange}.
            let u = loc["uri"].as_str().or(loc["targetUri"].as_str());
            let range = if loc["targetSelectionRange"].is_object() {
                &loc["targetSelectionRange"]
            } else {
                &loc["range"]
            };
            match u.and_then(path_of) {
                Some(p) => events.push(Event::Goto(
                    p,
                    range["start"]["line"].as_u64().unwrap_or(0) as usize,
                    range["start"]["character"].as_u64().unwrap_or(0) as usize,
                )),
                None => events.push(Event::NotFound("Definición fuera de un archivo".into())),
            }
        }
        Pending::Completion { path, line } => {
            let items = r["items"]
                .as_array()
                .or(r.as_array())
                .cloned()
                .unwrap_or_default();
            let mut list: Vec<(String, Completion)> = items
                .iter()
                .filter_map(|it| {
                    let label = it["label"].as_str()?.trim().to_owned();
                    let raw = it["textEdit"]["newText"]
                        .as_str()
                        .or(it["insertText"].as_str())
                        .unwrap_or(&label)
                        .to_owned();
                    let sort = it["sortText"].as_str().unwrap_or(&label).to_owned();
                    Some((
                        sort,
                        Completion {
                            detail: it["detail"]
                                .as_str()
                                .unwrap_or("")
                                .lines()
                                .next()
                                .unwrap_or("")
                                .to_owned(),
                            insert: strip_snippet(&raw),
                            label,
                        },
                    ))
                })
                .collect();
            list.sort_by(|a, b| a.0.cmp(&b.0));
            list.truncate(300);
            events.push(Event::Completions {
                path,
                line,
                items: list.into_iter().map(|(_, c)| c).collect(),
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf16_columns_and_uris_round_trip() {
        let l = "let año = \"😀x\";";
        let c = l.chars().position(|c| c == 'x').unwrap();
        let c16 = to_utf16(l, c);
        assert_eq!(c16, c + 1, "el emoji ocupa dos unidades UTF-16");
        assert_eq!(from_utf16(l, c16), c);
        let p = Path::new("/home/u/mi proyecto/año.rs");
        assert_eq!(uri(p), "file:///home/u/mi%20proyecto/a%C3%B1o.rs");
        assert_eq!(path_of(&uri(p)).unwrap(), p);
    }

    #[test]
    fn snippets_become_plain_text() {
        assert_eq!(strip_snippet("println!(${1:x})$0"), "println!(x)");
        assert_eq!(
            strip_snippet("fn ${1:name}($2) {\n    $0\n}"),
            "fn name() {\n    \n}"
        );
        assert_eq!(strip_snippet("push"), "push");
    }

    #[test]
    fn reads_framed_messages() {
        let body = r#"{"jsonrpc":"2.0","id":1,"result":null}"#;
        let raw = format!(
            "Content-Length: {}\r\nContent-Type: x\r\n\r\n{body}",
            body.len()
        );
        let v = read_message(&mut std::io::Cursor::new(raw.into_bytes())).unwrap();
        assert_eq!(v["id"], 1);
        assert_eq!(
            frame(&v).len(),
            format!("Content-Length: {}\r\n\r\n", v.to_string().len()).len() + v.to_string().len()
        );
    }

    #[test]
    fn missing_server_is_reported_once_with_install_hint() {
        let mut m = Manager::new(std::env::temp_dir());
        let spec = Spec {
            key: "nada",
            cmd: "zk-servidor-que-no-existe",
            args: &[],
            install: "instalar-x",
        };
        let err = Client::start(&spec, &std::env::temp_dir()).err().unwrap();
        assert!(err.contains("instalar-x"));
        assert!(
            m.sync(Path::new("/tmp/x.txt"), "", 1).is_none(),
            "sin servidor para .txt no avisa"
        );
    }
}
