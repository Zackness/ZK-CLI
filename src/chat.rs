//! Turnos de chat con eventos y respuestas de permisos por el canal del agente.
mod protocol;
use std::collections::VecDeque;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::thread;

use protocol::{Engine, Mode};
use serde_json::Value;

/// Tokens y costo de un turno, cuando el agente los informa.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Usage {
    pub input: u64,
    pub output: u64,
    /// Dólares, si el agente informa el costo.
    pub cost: Option<f64>,
}

impl Usage {
    pub fn is_empty(&self) -> bool {
        self.input == 0 && self.output == 0 && self.cost.is_none()
    }
    pub fn to_body(&self) -> String {
        serde_json::json!({"input":self.input,"output":self.output,"cost":self.cost}).to_string()
    }
    pub fn from_body(body: &str) -> Option<Self> {
        let v: Value = serde_json::from_str(body).ok()?;
        Some(Self {
            input: v["input"].as_u64()?,
            output: v["output"].as_u64().unwrap_or(0),
            cost: v["cost"].as_f64(),
        })
    }
    /// «12,3 k tokens · $0.04» (el costo solo si se informó).
    pub fn label(&self) -> String {
        let t = self.input + self.output;
        let tokens = if t >= 1_000_000 {
            format!("{:.1} M tokens", t as f64 / 1e6)
        } else if t >= 1000 {
            format!("{:.1} k tokens", t as f64 / 1e3)
        } else {
            format!("{t} tokens")
        };
        match self.cost {
            Some(c) if c > 0.0 => format!("{tokens} · ${c:.2}"),
            _ => tokens,
        }
    }
}

/// Suma del uso de todos los turnos de un chat (mensajes de rol `usage`).
pub fn total_usage<'a>(bodies: impl Iterator<Item = &'a str>) -> Usage {
    bodies
        .filter_map(Usage::from_body)
        .fold(Usage::default(), |a, u| Usage {
            input: a.input + u.input,
            output: a.output + u.output,
            cost: match (a.cost, u.cost) {
                (None, None) => None,
                (x, y) => Some(x.unwrap_or(0.0) + y.unwrap_or(0.0)),
            },
        })
}

pub struct TurnResult {
    pub text: String,
    pub session: Option<String>,
    pub failed: bool,
    /// Fotos del proyecto antes y después del turno, si el agente cambió archivos.
    pub checkpoint: Option<(String, String)>,
    pub usage: Usage,
}
/// Marca dentro de una respuesta que se reemplaza por lo que escribe el usuario.
pub const TEXT_SLOT: &str = "\u{1}zk-texto\u{1}";

/// Copia de `v` con cada TEXT_SLOT reemplazado por `text`.
pub fn fill_text(v: &Value, text: &str) -> Value {
    match v {
        Value::String(s) if s == TEXT_SLOT => Value::String(text.to_owned()),
        Value::Array(a) => Value::Array(a.iter().map(|x| fill_text(x, text)).collect()),
        Value::Object(o) => Value::Object(
            o.iter()
                .map(|(k, x)| (k.clone(), fill_text(x, text)))
                .collect(),
        ),
        other => other.clone(),
    }
}

#[derive(Default)]
pub struct Choice {
    pub label: String,
    pub response: Value,
    pub open_url: Option<String>,
    /// Esta opción toma lo que el usuario escribe (respuesta libre).
    pub text: bool,
}
#[derive(Default)]
pub struct Question {
    pub id: Value,
    /// Qué pide, en una línea: «Codex quiere ejecutar un comando».
    pub header: String,
    /// Detalle (comando, archivos, motivo, la pregunta…).
    pub title: String,
    pub choices: Vec<Choice>,
    /// La respuesta escrita no se muestra (contraseñas, claves).
    pub secret: bool,
}

impl Question {
    /// ¿Acepta una respuesta escrita además de las opciones?
    pub fn takes_text(&self) -> bool {
        self.choices.iter().any(|c| c.text)
    }
}

pub enum Event {
    Delta(String),
    Status(String),
    Output(Vec<u8>),
    Snapshot(String),
    Access(String),
    Question(Question),
    Resolved(Value),
    Done(TurnResult),
}
pub enum Wire {
    Line(String),
    Diagnostic(Vec<u8>),
    StderrEnd,
    End,
    Reply(Value),
    Cancel,
}

pub(crate) fn browser_url(url: &str) -> bool {
    let Some(rest) = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
    else {
        return false;
    };
    let authority = rest
        .split(|c| matches!(c, '/' | '?' | '#'))
        .next()
        .unwrap_or("");
    !authority.is_empty()
        && !authority.starts_with(':')
        && !url
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || c == '"' || c == '\\')
}

pub(crate) fn open_browser(url: &str) -> std::io::Result<()> {
    let (app, args): (&str, &[&str]) =
        if cfg!(windows) || std::env::var_os("WSL_DISTRO_NAME").is_some() {
            ("rundll32.exe", &["url.dll,FileProtocolHandler"])
        } else if cfg!(target_os = "macos") {
            ("open", &[])
        } else {
            ("xdg-open", &[])
        };
    let mut child = Command::new(app)
        .args(args)
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

pub struct Running {
    pub chat_id: i64,
    pub text: String,
    pub status: String,
    terminal: vt100::Parser,
    pub access: Vec<String>,
    pub questions: VecDeque<Question>,
    tx: Sender<Wire>,
    rx: Receiver<Event>,
}
pub enum Poll {
    Pending,
    Changed,
    Done(TurnResult),
    Gone,
}

impl Running {
    /// La salida del proceso es transitoria y se limita a las últimas filas.
    pub fn output(&self) -> String {
        self.terminal.screen().contents()
    }

    fn append_output(&mut self, bytes: &[u8]) {
        // Las tuberías usan LF. El emulador, como un PTY, requiere CRLF.
        for part in bytes.split_inclusive(|b| *b == b'\n') {
            if let Some(line) = part.strip_suffix(b"\n") {
                self.terminal.process(line);
                self.terminal.process(b"\r\n");
            } else {
                self.terminal.process(part);
            }
        }
    }

    pub fn poll(&mut self) -> Poll {
        let mut changed = false;
        for _ in 0..256 {
            match self.rx.try_recv() {
                Ok(Event::Delta(s)) => {
                    self.status.clear();
                    self.text.push_str(&s);
                }
                Ok(Event::Status(s)) => self.status = s,
                Ok(Event::Output(bytes)) => self.append_output(&bytes),
                Ok(Event::Snapshot(text)) => {
                    self.terminal = vt100::Parser::new(8, 160, 0);
                    self.append_output(text.as_bytes());
                }
                Ok(Event::Access(s)) => self.access.push(s),
                Ok(Event::Question(q)) => self.questions.push_back(q),
                Ok(Event::Resolved(id)) => self.questions.retain(|q| q.id != id),
                Ok(Event::Done(r)) => return Poll::Done(r),
                Err(TryRecvError::Disconnected) => return Poll::Gone,
                Err(TryRecvError::Empty) => break,
            }
            changed = true;
        }
        if changed {
            Poll::Changed
        } else {
            Poll::Pending
        }
    }
    pub fn choose(&mut self, index: usize) -> bool {
        self.choose_with(index, open_browser)
    }
    fn choose_with(
        &mut self,
        index: usize,
        open: impl FnOnce(&str) -> std::io::Result<()>,
    ) -> bool {
        let Some(choice) = self.questions.front().and_then(|q| q.choices.get(index)) else {
            return false;
        };
        if let Some(url) = &choice.open_url {
            match open(url) {
                Ok(()) => {
                    self.status =
                        "Navegador abierto. Completa la autorización y luego elige «Ya lo abrí»."
                            .into();
                    return true;
                }
                Err(e) => {
                    self.status = format!("No se pudo abrir el navegador: {e}. Abre el enlace mostrado y elige «Ya lo abrí».");
                    return false;
                }
            }
        }
        let event = if choice.response.is_null() {
            Wire::Cancel
        } else {
            Wire::Reply(choice.response.clone())
        };
        if self.tx.send(event).is_err() {
            return false;
        }
        self.questions.pop_front();
        true
    }

    pub(crate) fn new(chat_id: i64, tx: Sender<Wire>, rx: Receiver<Event>) -> Self {
        Self {
            chat_id,
            text: String::new(),
            status: String::new(),
            terminal: vt100::Parser::new(8, 160, 0),
            access: Vec::new(),
            questions: VecDeque::new(),
            tx,
            rx,
        }
    }

    /// Responde la pregunta con texto libre (si la pregunta lo admite).
    pub fn answer_text(&mut self, text: &str) -> bool {
        let Some(choice) = self
            .questions
            .front()
            .and_then(|q| q.choices.iter().find(|c| c.text))
        else {
            return false;
        };
        let reply = fill_text(&choice.response, text);
        if self.tx.send(Wire::Reply(reply)).is_err() {
            return false;
        }
        self.questions.pop_front();
        true
    }
    pub fn cancel(&self) {
        let _ = self.tx.send(Wire::Cancel);
    }
}
impl Drop for Running {
    fn drop(&mut self) {
        self.cancel();
    }
}

pub fn start(
    chat_id: i64,
    agent: &str,
    cwd: PathBuf,
    prompt: String,
    session: Option<String>,
    shadow: Option<crate::checkpoint::Shadow>,
    mcp_servers: Vec<Value>,
    mcp_config: Option<PathBuf>,
    codex_mcp_args: Vec<String>,
    local_config: Option<crate::local_model::Config>,
    remote_job: Option<crate::remote::Job>,
) -> Running {
    let (tx, rx) = mpsc::channel();
    let (input, wire) = mpsc::channel();
    let reader = input.clone();
    let agent = agent.to_owned();
    if shadow.is_some() {
        let _ = tx.send(Event::Status("Preparando punto de restauración…".into()));
    }
    thread::spawn(move || {
        // Foto antes del turno: permite revisar y deshacer lo que haga el agente.
        let before = shadow
            .as_ref()
            .and_then(|s| match s.snapshot("antes del turno") {
                Ok(c) => Some(c),
                Err(e) => {
                    let _ = tx.send(Event::Status(format!("Sin punto de restauración: {e}")));
                    None
                }
            });
        let mut r = if cfg!(test) && std::env::var_os("ZK_CHAT_LIVE").is_none() {
            TurnResult {
                text: format!("eco:{prompt}"),
                session: session.or_else(|| Some("test-session".into())),
                failed: false,
                checkpoint: None,
                usage: Usage::default(),
            }
        } else if let Some(model) = agent.strip_prefix("local:") {
            let _ = tx.send(Event::Status(format!("Consultando modelo local {model}…")));
            match local_config {
                Some(config) => match config.complete(model, &prompt) {
                    Ok(text) => {
                        let _ = tx.send(Event::Delta(text.clone()));
                        TurnResult {
                            text,
                            session,
                            failed: false,
                            checkpoint: None,
                            usage: Usage::default(),
                        }
                    }
                    Err(error) => TurnResult {
                        text: error,
                        session,
                        failed: true,
                        checkpoint: None,
                        usage: Usage::default(),
                    },
                },
                None => TurnResult {
                    text: "No se pudo cargar la configuración del modelo local".into(),
                    session,
                    failed: true,
                    checkpoint: None,
                    usage: Usage::default(),
                },
            }
        } else if let Some(mode) = Mode::for_agent(&agent) {
            if let Some(job) = remote_job.as_ref() {
                let _ = tx.send(Event::Status(format!(
                    "Preparando worker SSH {}…",
                    job.worker.name
                )));
                if !mcp_servers.is_empty() {
                    TurnResult {
                        text: "Los workers SSH todavía no admiten servidores MCP; configura la tarea para ejecutarse localmente".into(),
                        failed: true,
                        session: None,
                        checkpoint: None,
                        usage: Usage::default(),
                    }
                } else {
                    match crate::remote::prepare(job) {
                        Ok(prepared) => {
                            let remote_cwd = crate::remote::protocol_cwd(&prepared);
                            let cmd =
                                crate::remote::agent_command(&prepared, &agent, &mode.args(None));
                            let _ = tx.send(Event::Status(format!(
                                "Ejecutando {agent} en {}…",
                                job.worker.name
                            )));
                            let mut result = execute(
                                cmd,
                                mode,
                                &cwd,
                                &remote_cwd,
                                &prompt,
                                None,
                                Vec::new(),
                                &tx,
                                reader,
                                wire,
                            );
                            if let Err(error) = crate::remote::sync_back(&prepared) {
                                result.failed = true;
                                if !result.text.is_empty() {
                                    result.text.push_str("\n\n");
                                }
                                result.text.push_str(&format!(
                                    "No se pudieron recuperar los cambios de {}: {error}",
                                    job.worker.name
                                ));
                            }
                            result.session = None;
                            result
                        }
                        Err(error) => TurnResult {
                            text: format!(
                                "No se pudo preparar el worker {}: {error}",
                                job.worker.name
                            ),
                            failed: true,
                            session: None,
                            checkpoint: None,
                            usage: Usage::default(),
                        },
                    }
                }
            } else {
                let _ = tx.send(Event::Status(format!("Iniciando {agent}…")));
                let mut cmd = crate::agents::command(&agent);
                if mode == Mode::Claude {
                    if let Some(path) = mcp_config.as_ref().filter(|_| !mcp_servers.is_empty()) {
                        cmd.arg("--mcp-config").arg(path);
                    }
                }
                if mode == Mode::Codex && !mcp_servers.is_empty() {
                    cmd.args(codex_mcp_args);
                }
                cmd.args(mode.args(session.as_deref()));
                execute(
                    cmd,
                    mode,
                    &cwd,
                    &cwd,
                    &prompt,
                    session,
                    mcp_servers,
                    &tx,
                    reader,
                    wire,
                )
            }
        } else {
            TurnResult {
                text: format!("Agente de chat desconocido: {agent}"),
                failed: true,
                session,
                checkpoint: None,
                usage: Usage::default(),
            }
        };
        if let (Some(s), Some(b)) = (&shadow, before) {
            let _ = tx.send(Event::Status("Revisando cambios en el proyecto…".into()));
            if let Ok(a) = s.snapshot("después del turno") {
                if !s.same(&b, &a) {
                    r.checkpoint = Some((b, a));
                }
            }
        }
        let _ = tx.send(Event::Done(r));
    });
    Running::new(chat_id, input, rx)
}

fn stop(child: &mut Child) {
    #[cfg(unix)]
    unsafe {
        libc::kill(-(child.id() as i32), libc::SIGKILL);
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// Los protocolos envían un objeto JSON por línea. El texto de terminal
/// fuera del protocolo se muestra en cuanto llega, incluso sin salto de línea.
fn read_agent_stdout(mut stdout: impl Read, out: Sender<Wire>) {
    let mut buf = [0u8; 8192];
    let mut json = Vec::new();
    let mut plain = false;
    loop {
        let n = match stdout.read(&mut buf) {
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Ok(0) | Err(_) => break,
            Ok(n) => n,
        };
        for part in buf[..n].split_inclusive(|b| *b == b'\n') {
            if json.is_empty() && !plain {
                plain = part
                    .iter()
                    .find(|b| !b.is_ascii_whitespace())
                    .is_some_and(|b| *b != b'{');
            }
            if plain {
                if out.send(Wire::Diagnostic(part.to_vec())).is_err() {
                    return;
                }
                plain = !part.ends_with(b"\n");
            } else {
                json.extend_from_slice(part);
                if part.ends_with(b"\n") {
                    if out
                        .send(Wire::Line(String::from_utf8_lossy(&json).into_owned()))
                        .is_err()
                    {
                        return;
                    }
                    json.clear();
                }
            }
        }
    }
    if !json.is_empty() {
        let _ = out.send(Wire::Line(String::from_utf8_lossy(&json).into_owned()));
    }
    let _ = out.send(Wire::End);
}

fn retain_diagnostic(tail: &mut String, bytes: &[u8]) {
    tail.push_str(&String::from_utf8_lossy(bytes));
    let offset = tail.ceil_char_boundary(tail.len().saturating_sub(2048));
    tail.drain(..offset);
}

fn execute(
    mut cmd: Command,
    mode: Mode,
    cwd: &Path,
    protocol_cwd: &Path,
    prompt: &str,
    session: Option<String>,
    mcp_servers: Vec<Value>,
    ui: &Sender<Event>,
    reader: Sender<Wire>,
    wire: Receiver<Wire>,
) -> TurnResult {
    cmd.current_dir(cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    let mut state = Engine::new(mode, protocol_cwd, prompt, session, ui);
    state.set_mcp_servers(mcp_servers);
    let mut diagnostic = String::new();
    let result = (|| -> Result<(), String> {
        let mut child = cmd
            .spawn()
            .map_err(|e| format!("No se pudo iniciar el agente: {e}"))?;
        let mut stdin = child.stdin.take().unwrap();
        let stdout = child.stdout.take().unwrap();
        let mut stderr = child.stderr.take().unwrap();
        let out = reader.clone();
        thread::spawn(move || read_agent_stdout(stdout, out));
        thread::spawn(move || {
            let mut buf = [0u8; 4096];
            loop {
                match stderr.read(&mut buf) {
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        if reader.send(Wire::Diagnostic(buf[..n].to_vec())).is_err() {
                            return;
                        }
                    }
                }
            }
            let _ = reader.send(Wire::StderrEnd);
        });
        let mut send = |v: Value| {
            writeln!(stdin, "{v}")
                .and_then(|_| stdin.flush())
                .map_err(|e| e.to_string())
        };
        let outcome = (|| {
            send(state.first())?;
            let mut stderr_closed = false;
            loop {
                match wire.recv().map_err(|e| e.to_string())? {
                    Wire::Cancel => return Err("Turno cancelado.".into()),
                    Wire::StderrEnd => stderr_closed = true,
                    Wire::End => {
                        // stdout puede cerrar un instante antes del último error de stderr.
                        if !stderr_closed {
                            let deadline =
                                std::time::Instant::now() + std::time::Duration::from_millis(100);
                            while let Some(left) =
                                deadline.checked_duration_since(std::time::Instant::now())
                            {
                                let Ok(Wire::Diagnostic(bytes)) = wire.recv_timeout(left) else {
                                    break;
                                };
                                retain_diagnostic(&mut diagnostic, &bytes);
                            }
                        }
                        return Err(if diagnostic.trim().is_empty() {
                            "El agente cerró el canal antes de completar el turno.".to_owned()
                        } else {
                            diagnostic.trim().to_owned()
                        });
                    }
                    Wire::Diagnostic(bytes) => {
                        retain_diagnostic(&mut diagnostic, &bytes);
                        let _ = ui.send(Event::Output(bytes));
                        for line in diagnostic.lines() {
                            state.auth_notice(line);
                        }
                    }
                    Wire::Reply(v) => {
                        for out in state.on_reply(v) {
                            send(out)?
                        }
                    }
                    Wire::Line(s) => {
                        if let Ok(v) = serde_json::from_str(&s) {
                            for reply in state.receive(&v)? {
                                send(reply)?
                            }
                            if state.finished {
                                return Ok(());
                            }
                        } else {
                            state.auth_notice(&s);
                            let _ = ui.send(Event::Output(s.into_bytes()));
                        }
                    }
                }
            }
        })();
        drop(stdin);
        // Dar al agente tiempo de vaciar la sesión una vez cerrado stdin.
        if outcome.is_ok() {
            for _ in 0..20 {
                if matches!(child.try_wait(), Ok(Some(_))) {
                    return outcome;
                }
                thread::sleep(std::time::Duration::from_millis(25));
            }
        }
        stop(&mut child);
        outcome
    })();
    let mut text = state.text.trim_end_matches(['\n', '\r']).to_owned();
    if let Some(e) = result.as_ref().err() {
        if !text.is_empty() {
            text.push_str("\n\n");
        }
        text.push_str(e);
    }
    if !state.auth.is_empty() {
        text.push_str("\n\n");
        text.push_str(&state.auth.join("\n"));
    }
    if text.trim().is_empty() {
        text = "El agente terminó sin texto.".into();
    }
    TurnResult {
        text,
        session: state.session,
        failed: result.is_err(),
        checkpoint: None,
        usage: state.usage,
    }
}

/// Rutas mencionadas con `@ruta` que existen como archivo dentro de `root`.
pub fn mentions(root: &Path, text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for word in text.split_whitespace() {
        let Some(p) = word.strip_prefix('@') else {
            continue;
        };
        let p = p.trim_end_matches([',', '.', ';', ':', ')', '?', '!']);
        if p.is_empty() || p.contains("..") || out.iter().any(|x| x == p) {
            continue;
        }
        if root.join(p).is_file() {
            out.push(p.to_owned());
        }
    }
    out
}

/// Agrega al mensaje el contenido de los archivos mencionados (`@ruta`), con límites
/// para no llenar el contexto: 40 KB por archivo y 120 KB en total; los binarios no.
pub fn attach_mentions(root: &Path, text: &str) -> String {
    const PER_FILE: usize = 40_000;
    const TOTAL: usize = 120_000;
    let files = mentions(root, text);
    if files.is_empty() {
        return text.to_owned();
    }
    let mut out = format!("{text}\n\nArchivos mencionados (contenido actual):");
    let mut used = 0;
    for f in files {
        let Ok(bytes) = std::fs::read(root.join(&f)) else {
            continue;
        };
        if bytes.iter().take(8000).any(|b| *b == 0) {
            out.push_str(&format!("\n\n--- {f} (binario, no se adjunta) ---"));
            continue;
        }
        let body = String::from_utf8_lossy(&bytes);
        let room = PER_FILE.min(TOTAL.saturating_sub(used));
        if room == 0 {
            out.push_str(&format!(
                "\n\n--- {f} (no se adjunta: límite de contexto; léelo tú) ---"
            ));
            continue;
        }
        let cut: String = body.chars().take(room).collect();
        used += cut.len();
        let note = if cut.len() < body.len() {
            " (recortado; léelo completo si hace falta)"
        } else {
            ""
        };
        out.push_str(&format!("\n\n--- {f}{note} ---\n```\n{cut}\n```"));
    }
    out
}

/// Si ya hay sesión del CLI, se envía solo el mensaje nuevo. Si no, se
/// adjunta el tramo reciente para que el modelo no empiece de cero.
pub fn compose_prompt(prior: &[(String, String)], fresh: &str, has_session: bool) -> String {
    if has_session || fresh.starts_with("/mcp ") || fresh == "/mcp" {
        return fresh.to_string();
    }
    let mut turns = Vec::new();
    for (role, body) in prior {
        let who = match role.as_str() {
            "user" => "Usuario",
            "assistant" => "Asistente",
            _ => continue,
        };
        turns.push(format!("{who}:\n{body}"));
    }
    if turns.is_empty() {
        return fresh.to_string();
    }
    let mut hist = turns.join("\n\n");
    let n = hist.chars().count();
    if n > 6000 {
        hist = hist.chars().skip(n - 6000).collect();
    }
    format!(
        "Esta es la conversación que ya tuvimos. Continúa a partir de ella, sin repetirla.\n\n{hist}\n\nUsuario:\n{fresh}"
    )
}

#[cfg(test)]
mod tests;
