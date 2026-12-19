use super::{Choice, Event, Question};
use serde_json::{json, Value};
use std::{path::Path, sync::mpsc::Sender};

#[derive(Copy, Clone, PartialEq)]
pub(super) enum Mode {
    Junie,
    Gemini,
    Codex,
    Claude,
}
impl Mode {
    pub fn for_agent(agent: &str) -> Option<Self> {
        match agent {
            "junie" => Some(Self::Junie),
            "gemini" => Some(Self::Gemini),
            "codex" => Some(Self::Codex),
            "claude" => Some(Self::Claude),
            _ => None,
        }
    }
    pub fn args(self, session: Option<&str>) -> Vec<String> {
        let args = match self {
            Self::Junie => vec!["--acp=true"],
            Self::Gemini => vec!["--acp"],
            Self::Codex => vec!["app-server"],
            Self::Claude => {
                let mut a = vec![
                    "-p",
                    "--verbose",
                    "--input-format",
                    "stream-json",
                    "--output-format",
                    "stream-json",
                    "--include-partial-messages",
                    "--permission-prompt-tool",
                    "stdio",
                ];
                if let Some(id) = session {
                    a.extend(["--resume", id]);
                }
                a
            }
        };
        args.into_iter().map(str::to_owned).collect()
    }
}
fn field<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or("")
}
fn rpc(id: i32, m: &str, p: Value) -> Value {
    json!({"jsonrpc":"2.0","id":id,"method":m,"params":p})
}
fn answer(id: &Value, result: Value) -> Value {
    json!({"jsonrpc":"2.0","id":id,"result":result})
}
/// Modelo que el usuario eligió en Junie (`mixForLaunch` → preset del catálogo).
pub(super) fn preset_model(settings: &Value, mixes: &Value) -> Option<String> {
    let mix: Value = serde_json::from_str(settings["mixForLaunch"].as_str()?).ok()?;
    let level = mix["level"].as_str()?;
    mixes
        .pointer("/catalog/presets")?
        .as_array()?
        .iter()
        .find(|p| p["id"] == level)?
        .pointer("/selection/modelId")?
        .as_str()
        .map(str::to_owned)
}

/// Modelos a probar cuando Junie, por ACP, no trae ninguno: el de su
/// configuración y, si falla, el gratuito.
fn junie_models() -> Vec<String> {
    let read = |p: std::path::PathBuf| {
        std::fs::read_to_string(p)
            .ok()
            .and_then(|s| serde_json::from_str::<Value>(&s).ok())
    };
    let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
    let preferred = home.as_ref().and_then(|h| {
        let settings = read(h.join(".junie/settings.json"))?;
        std::fs::read_dir(h.join(".junie/misc"))
            .ok()?
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with("junie_mixes_"))
            .find_map(|e| preset_model(&settings, &read(e.path())?))
    });
    let mut models: Vec<String> = preferred.into_iter().collect();
    if !models.iter().any(|m| m == "junie-lite") {
        models.push("junie-lite".into());
    }
    models
}

fn choice(label: &str, response: Value) -> Choice {
    Choice {
        label: label.to_owned(),
        response,
        ..Default::default()
    }
}

/// Opción que toma el texto escrito por el usuario.
fn text_choice(label: &str, response: Value) -> Choice {
    Choice {
        label: label.to_owned(),
        response,
        text: true,
        ..Default::default()
    }
}

/// Un campo de una pregunta en varios pasos (requestUserInput o formulario MCP).
#[derive(Clone, Debug)]
struct Field {
    key: String,
    header: String,
    prompt: String,
    /// (etiqueta, valor) de las opciones.
    options: Vec<(String, Value)>,
    text: bool,
    secret: bool,
    /// string | number | integer | boolean | array
    kind: String,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum MultiKind {
    UserInput,
    Form,
}

/// Pregunta en varios pasos: se hace campo por campo y se responde todo junto.
struct Multi {
    id: Value,
    kind: MultiKind,
    intro: String,
    fields: Vec<Field>,
    answers: serde_json::Map<String, Value>,
    at: usize,
}

pub(super) struct Engine<'a> {
    mode: Mode,
    cwd: &'a Path,
    prompt: &'a str,
    ui: &'a Sender<Event>,
    pub session: Option<String>,
    pub text: String,
    pub auth: Vec<String>,
    pub finished: bool,
    prompting: bool,
    last_item: String,
    claude_partial: bool,
    auth_methods: Vec<(String, String)>,
    session_request: Option<Value>,
    file_changes: std::collections::HashMap<String, String>,
    steps: std::collections::HashSet<String>,
    models: Option<Vec<String>>,
    pub usage: super::Usage,
    multi: Option<Multi>,
    mcp_servers: Vec<Value>,
}
impl<'a> Engine<'a> {
    pub fn new(
        mode: Mode,
        cwd: &'a Path,
        prompt: &'a str,
        session: Option<String>,
        ui: &'a Sender<Event>,
    ) -> Self {
        Self {
            mode,
            cwd,
            prompt,
            session,
            ui,
            text: String::new(),
            auth: vec![],
            finished: false,
            prompting: false,
            last_item: String::new(),
            claude_partial: false,
            auth_methods: vec![],
            session_request: None,
            file_changes: Default::default(),
            steps: Default::default(),
            models: None,
            usage: Default::default(),
            multi: None,
            mcp_servers: Vec::new(),
        }
    }
    pub fn set_mcp_servers(&mut self, servers: Vec<Value>) {
        self.mcp_servers = servers;
    }
    pub fn first(&self) -> Value {
        match self.mode {
            Mode::Claude => json!({"type":"user","message":{"role":"user","content":self.prompt}}),
            Mode::Codex => rpc(
                1,
                "initialize",
                json!({"clientInfo":{"name":"zk_terminal","title":"ZK Terminal","version":env!("CARGO_PKG_VERSION")}}),
            ),
            _ => rpc(
                1,
                "initialize",
                json!({"protocolVersion":1,"clientCapabilities":{"elicitation":{"url":{}}},"clientInfo":{"name":"zk-terminal","version":env!("CARGO_PKG_VERSION")}}),
            ),
        }
    }
    fn delta(&mut self, s: &str) {
        if !s.is_empty() {
            self.text.push_str(s);
            let _ = self.ui.send(Event::Delta(s.into()));
        }
    }
    fn item(&mut self, id: &str) {
        if !id.is_empty() && id != self.last_item {
            if self.text.ends_with('\n') {
                self.delta("\n")
            } else if !self.text.is_empty() {
                self.delta("\n\n")
            }
            self.last_item = id.to_owned();
        }
    }
    /// Paso visible dentro de la respuesta («● cargo check»), una vez por herramienta.
    fn step(&mut self, id: &str, title: &str) {
        let title = title.trim();
        if title.is_empty() || title.contains("requires authorization") {
            return;
        }
        if !id.is_empty() && !self.steps.insert(id.to_owned()) {
            return;
        }
        let mut line = String::new();
        if !self.text.is_empty() && !self.text.ends_with('\n') {
            line.push('\n');
        }
        line.push_str(&format!("● {}\n", title.lines().next().unwrap_or(title)));
        self.delta(&line);
        self.last_item = format!("step:{id}");
    }
    fn prompt_request(&self) -> Value {
        rpc(
            3,
            "session/prompt",
            json!({"sessionId":self.session,"prompt":[{"type":"text","text":self.prompt}]}),
        )
    }
    /// Junie por ACP a veces arranca sin modelo: se le asigna uno y se reenvía el mensaje.
    fn next_model(&mut self) -> Option<Value> {
        if self.mode != Mode::Junie {
            return None;
        }
        let models = self.models.get_or_insert_with(junie_models);
        if models.is_empty() {
            return None;
        }
        let model = models.remove(0);
        self.status(&format!(
            "Junie no tenía modelo para este chat; usando {model}"
        ));
        Some(rpc(
            5,
            "session/set_model",
            json!({"sessionId":self.session,"modelId":model}),
        ))
    }
    fn status(&self, s: &str) {
        if !s.is_empty() {
            let _ = self.ui.send(Event::Status(s.to_owned()));
        }
    }
    pub fn auth_notice(&mut self, s: &str) {
        let low = s.to_lowercase();
        if [
            "requires authorization",
            "pending_action",
            "authorization required",
            "authentication required",
            "needs authentication",
            "unauthorized",
            "not authenticated",
        ]
        .iter()
        .any(|p| low.contains(p))
        {
            // El historial guarda el nombre del servidor, nunca el enlace temporal de OAuth.
            let server = low.split_whitespace().find_map(|word| {
                let word = word.trim_matches(|ch: char| !ch.is_ascii_alphanumeric() && ch != '-');
                (word.starts_with("stvn-")
                    && word.len() < 64
                    && word
                        .chars()
                        .all(|ch| ch.is_ascii_alphanumeric() || ch == '-'))
                .then_some(word)
            });
            let message = match (self.mode, server) {
                (Mode::Junie, Some(name)) => format!(
                    "Acceso pendiente a {name}. Ctrl+O abre Junie: escribe /mcp, elige {name} y luego Authorize."
                ),
                (_, Some(name)) => {
                    format!("Acceso pendiente a {name}. Ctrl+O abre el agente en la terminal.")
                }
                _ => "El agente informó que necesita autorización. Ctrl+O abre su terminal.".into(),
            };
            if !self.auth.contains(&message) {
                self.auth.push(message.clone());
                let _ = self.ui.send(Event::Access(message));
            }
        }
    }
    fn agent(&self) -> &'static str {
        match self.mode {
            Mode::Junie => "Junie",
            Mode::Gemini => "Gemini",
            Mode::Codex => "Codex",
            Mode::Claude => "Claude",
        }
    }

    fn ask(&self, id: &Value, title: String, choices: Vec<Choice>) {
        let header = format!("{} pide permiso", self.agent());
        self.ask_full(id, header, title, choices, false);
    }

    fn ask_full(
        &self,
        id: &Value,
        header: String,
        title: String,
        choices: Vec<Choice>,
        secret: bool,
    ) {
        let _ = self.ui.send(Event::Question(Question {
            id: id.clone(),
            header,
            title,
            choices,
            secret,
        }));
    }

    /// Respuesta del usuario: si es de una pregunta en varios pasos, se guarda y se
    /// hace la siguiente; si no, va tal cual al agente.
    pub fn on_reply(&mut self, v: Value) -> Vec<Value> {
        let is_field = v.get("zk_field").is_some() || v.get("zk_cancel").is_some();
        if !is_field {
            return vec![v];
        }
        let Some(mut m) = self.multi.take() else {
            return vec![];
        };
        if v.get("zk_cancel").is_some() {
            return vec![match m.kind {
                MultiKind::Form => answer(&m.id, json!({"action":"cancel"})),
                MultiKind::UserInput => {
                    json!({"jsonrpc":"2.0","id":m.id,"error":{"code":-32000,"message":"El usuario canceló la pregunta"}})
                }
            }];
        }
        let f = m.fields[m.at].clone();
        let raw = v["zk_field"].clone();
        let value = match (&raw, f.kind.as_str()) {
            (Value::String(t), "number") => t
                .trim()
                .replace(',', ".")
                .parse::<f64>()
                .map(|n| json!(n))
                .unwrap_or(raw.clone()),
            (Value::String(t), "integer") => t
                .trim()
                .parse::<i64>()
                .map(|n| json!(n))
                .unwrap_or(raw.clone()),
            (Value::String(t), "array") => json!(t
                .split(',')
                .map(|x| x.trim())
                .filter(|x| !x.is_empty())
                .collect::<Vec<_>>()),
            _ => raw.clone(),
        };
        m.answers.insert(f.key.clone(), value);
        m.at += 1;
        if m.at < m.fields.len() {
            self.ask_field(&m);
            self.multi = Some(m);
            return vec![];
        }
        vec![match m.kind {
            MultiKind::Form => answer(
                &m.id,
                json!({"action":"accept","content":Value::Object(m.answers)}),
            ),
            MultiKind::UserInput => {
                let answers: serde_json::Map<String, Value> = m
                    .answers
                    .into_iter()
                    .map(|(k, v)| {
                        let text = match v {
                            Value::String(s) => s,
                            other => other.to_string(),
                        };
                        (k, json!({"answers":[text]}))
                    })
                    .collect();
                answer(&m.id, json!({"answers":answers}))
            }
        }]
    }

    fn ask_field(&self, m: &Multi) {
        let f = &m.fields[m.at];
        let step = if m.fields.len() > 1 {
            format!(" ({} de {})", m.at + 1, m.fields.len())
        } else {
            String::new()
        };
        let mut body = String::new();
        if m.at == 0 && !m.intro.is_empty() {
            body.push_str(&m.intro);
            body.push_str("\n\n");
        }
        body.push_str(&f.prompt);
        let mut choices: Vec<Choice> = f
            .options
            .iter()
            .map(|(l, v)| choice(l, json!({"zk_field": v})))
            .collect();
        if f.text {
            let label = if f.options.is_empty() {
                "Escribe tu respuesta"
            } else {
                "Otra: escríbela"
            };
            choices.push(text_choice(label, json!({"zk_field": super::TEXT_SLOT})));
        }
        choices.push(choice("Cancelar", json!({"zk_cancel": true})));
        let header = if f.header.is_empty() {
            format!("{} te pregunta{step}", self.agent())
        } else {
            format!("{}{step}", f.header)
        };
        self.ask_full(
            &json!(format!("zk-field-{}", m.at)),
            header,
            body,
            choices,
            f.secret,
        );
    }

    fn start_multi(
        &mut self,
        id: &Value,
        kind: MultiKind,
        intro: String,
        fields: Vec<Field>,
    ) -> Vec<Value> {
        if fields.is_empty() {
            // Nada que preguntar: se acepta (formulario vacío) o se responde vacío.
            return vec![match kind {
                MultiKind::Form => answer(id, json!({"action":"accept","content":{}})),
                MultiKind::UserInput => answer(id, json!({"answers":{}})),
            }];
        }
        let m = Multi {
            id: id.clone(),
            kind,
            intro,
            fields,
            answers: Default::default(),
            at: 0,
        };
        self.ask_field(&m);
        self.multi = Some(m);
        vec![]
    }
    pub fn receive(&mut self, v: &Value) -> Result<Vec<Value>, String> {
        if self.mode == Mode::Claude {
            return self.claude(v);
        }
        let id = &v["id"];
        let m = field(v, "method");
        let p = &v["params"];
        if !m.is_empty() && !id.is_null() {
            return self.request(id, m, p);
        }
        if !m.is_empty() {
            return self.notify(m, p);
        }
        if let Some(e) = v.get("error") {
            let no_model =
                e.pointer("/data/reason").and_then(Value::as_str) == Some("model_not_available");
            if (id.as_i64() == Some(3) && no_model) || id.as_i64() == Some(5) {
                if let Some(next) = self.next_model() {
                    return Ok(vec![next]);
                }
                return Err(
                    "Junie no tiene ningún modelo disponible. Ctrl+O abre Junie para elegir uno con /model."
                        .into(),
                );
            }
            if id.as_i64() == Some(2)
                && e["code"].as_i64() == Some(-32000)
                && !self.auth_methods.is_empty()
            {
                let mut options: Vec<_> = self
                    .auth_methods
                    .drain(..)
                    .map(|(key, name)| {
                        choice(&name, rpc(4, "authenticate", json!({"methodId":key})))
                    })
                    .collect();
                options.push(choice("Cancelar", Value::Null));
                self.ask(
                    &json!("zk-login"),
                    "El agente pide iniciar sesión. Elige cómo conectar tu cuenta.".into(),
                    options,
                );
                return Ok(vec![]);
            }
            return Err(format!(
                "{} · Ctrl+O abre el agente en la terminal.",
                field(e, "message")
            ));
        }
        let r = &v["result"];
        let codex = self.mode == Mode::Codex;
        match id.as_i64() {
            Some(1) => {
                let mut args = json!({"cwd":self.cwd});
                let mut next = vec![];
                let method = if codex {
                    next.push(json!({"method":"initialized"}));
                    args["sandbox"] = json!("workspace-write");
                    args["approvalPolicy"] = json!("on-request");
                    args["approvalsReviewer"] = json!("user");
                    if let Some(s) = &self.session {
                        args["threadId"] = json!(s);
                        "thread/resume"
                    } else {
                        "thread/start"
                    }
                } else {
                    self.auth_methods = r["authMethods"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|method| {
                            Some((
                                method["id"].as_str()?.to_owned(),
                                method["name"].as_str()?.to_owned(),
                            ))
                        })
                        .collect();
                    args["mcpServers"] = json!(self.mcp_servers);
                    if let Some(s) = &self.session {
                        args["sessionId"] = json!(s);
                        if r.pointer("/agentCapabilities/sessionCapabilities/resume")
                            .is_some_and(Value::is_object)
                        {
                            "session/resume"
                        } else if r.pointer("/agentCapabilities/loadSession")
                            == Some(&Value::Bool(true))
                        {
                            "session/load"
                        } else {
                            return Err(
                                "Este agente no permite reanudar la sesión. Abre un chat nuevo."
                                    .into(),
                            );
                        }
                    } else {
                        "session/new"
                    }
                };
                let request = rpc(2, method, args);
                self.session_request = Some(request.clone());
                next.push(request);
                Ok(next)
            }
            Some(4) => Ok(self.session_request.clone().into_iter().collect()),
            Some(5) => Ok(vec![self.prompt_request()]),
            Some(2) => {
                let sid = if codex {
                    r.pointer("/thread/id")
                } else {
                    r.get("sessionId")
                }
                .and_then(Value::as_str)
                .or(self.session.as_deref())
                .ok_or("El agente no devolvió una sesión.")?
                .to_owned();
                self.session = Some(sid.clone());
                self.prompting = true;
                Ok(vec![if codex {
                    rpc(
                        3,
                        "turn/start",
                        json!({"threadId":sid,"input":[{"type":"text","text":self.prompt}]}),
                    )
                } else {
                    self.prompt_request()
                }])
            }
            Some(3) if !codex => {
                let u = &r["usage"];
                self.usage.input = u["inputTokens"].as_u64().unwrap_or(0);
                self.usage.output = u["outputTokens"].as_u64().unwrap_or(0);
                self.finished = true;
                Ok(vec![])
            }
            _ => Ok(vec![]),
        }
    }
    fn notify(&mut self, m: &str, p: &Value) -> Result<Vec<Value>, String> {
        match m {
            "session/update" => {
                let u = &p["update"];
                match field(u, "sessionUpdate") {
                    "usage_update" => {
                        if let Some(c) = u.pointer("/cost/amount").and_then(Value::as_f64) {
                            self.usage.cost = Some(c);
                        }
                    }
                    "agent_message_chunk" if self.prompting => {
                        self.item(field(u, "messageId"));
                        self.delta(field(&u["content"], "text"))
                    }
                    "tool_call" | "tool_call_update" if self.prompting => {
                        let title = field(u, "title");
                        if field(u, "sessionUpdate") == "tool_call" {
                            self.step(field(u, "toolCallId"), title);
                        }
                        self.status(title);
                        self.auth_notice(title);
                        if let Some(items) = u["content"].as_array() {
                            let mut output = Vec::new();
                            for c in items {
                                let text = field(&c["content"], "text");
                                if !text.is_empty() {
                                    self.auth_notice(text);
                                    output.push(text);
                                }
                            }
                            if !output.is_empty() {
                                let _ = self.ui.send(Event::Snapshot(output.join("\n")));
                            }
                        }
                    }
                    _ => {}
                }
            }
            "item/agentMessage/delta" if self.prompting => {
                self.item(field(p, "itemId"));
                self.delta(field(p, "delta"));
            }
            "item/started" | "item/completed" if self.prompting => {
                let item = &p["item"];
                match field(item, "type") {
                    "agentMessage"
                        if m == "item/completed" && self.last_item != field(item, "id") =>
                    {
                        self.item(field(item, "id"));
                        self.delta(field(item, "text"));
                    }
                    "commandExecution" if m == "item/started" => {
                        self.step(field(item, "id"), &format!("{}", field(item, "command")));
                    }
                    "mcpToolCall" if m == "item/started" => {
                        let label = format!("{} · {}", field(item, "server"), field(item, "tool"));
                        self.step(field(item, "id"), &label);
                    }
                    "commandExecution" => {
                        let output = field(item, "aggregatedOutput");
                        if !output.is_empty() {
                            let _ = self.ui.send(Event::Snapshot(output.into()));
                        }
                        self.status(&format!("Terminal · {}", field(item, "status")));
                    }
                    "mcpToolCall" => self.status(&format!(
                        "{} · {}",
                        field(item, "server"),
                        field(item, "tool")
                    )),
                    "fileChange" => {
                        let id = field(item, "id");
                        if m == "item/started" {
                            let paths = item["changes"]
                                .as_array()
                                .into_iter()
                                .flatten()
                                .filter_map(|c| c["path"].as_str())
                                .collect::<Vec<_>>()
                                .join("\n");
                            self.file_changes.insert(id.to_owned(), paths);
                        } else {
                            self.file_changes.remove(id);
                        }
                        self.status("Editando archivos");
                    }
                    _ => {}
                }
            }
            "item/commandExecution/outputDelta" => {
                let _ = self
                    .ui
                    .send(Event::Output(field(p, "delta").as_bytes().to_vec()));
            }
            "thread/tokenUsage/updated" => {
                let tu = &p["tokenUsage"];
                let last = if tu["last"].is_object() {
                    &tu["last"]
                } else {
                    &tu["total"]
                };
                let n = |k: &str| last[k].as_u64().unwrap_or(0);
                self.usage.input += n("inputTokens");
                self.usage.output += n("outputTokens") + n("reasoningOutputTokens");
            }
            "turn/completed" => {
                let t = &p["turn"];
                if field(t, "status") == "failed" {
                    return Err(field(&t["error"], "message").into());
                }
                self.finished = true;
            }
            "serverRequest/resolved" => {
                let _ = self.ui.send(Event::Resolved(p["requestId"].clone()));
            }
            "mcpServer/startupStatus/updated" => self.auth_notice(&format!(
                "{} {} {}",
                field(p, "name"),
                field(p, "status"),
                p["error"]
            )),
            _ => {}
        }
        Ok(vec![])
    }
    fn request(&mut self, id: &Value, m: &str, p: &Value) -> Result<Vec<Value>, String> {
        let agent = self.agent();
        match m {
            "session/request_permission" => {
                let mut options = Vec::new();
                for o in p["options"].as_array().into_iter().flatten() {
                    if let (Some(name), Some(key)) = (o["name"].as_str(), o["optionId"].as_str()) {
                        options.push(choice(
                            name,
                            answer(id, json!({"outcome":{"outcome":"selected","optionId":key}})),
                        ));
                    }
                }
                options.push(choice(
                    "Cancelar",
                    answer(id, json!({"outcome":{"outcome":"cancelled"}})),
                ));
                let tool = &p["toolCall"];
                let mut title = field(tool, "title").to_owned();
                if let Some(cmd) = tool.pointer("/rawInput/command") {
                    let cmd = cmd
                        .as_str()
                        .map(str::to_owned)
                        .unwrap_or_else(|| cmd.to_string());
                    title.push_str(&format!("\n{cmd}"));
                } else if !tool["rawInput"].is_null() {
                    title.push_str(&format!("\n{}", tool["rawInput"]));
                }
                self.ask_full(id, format!("{agent} pide permiso"), title, options, false);
            }
            "item/commandExecution/requestApproval" => {
                let cmd = p["command"].as_str().unwrap_or("un comando");
                let mut body = cmd.to_owned();
                if !field(p, "cwd").is_empty() {
                    body.push_str(&format!("\nen {}", field(p, "cwd")));
                }
                if !field(p, "reason").is_empty() {
                    body.push_str(&format!("\nMotivo: {}", field(p, "reason")));
                }
                if let Some(host) = p
                    .pointer("/networkApprovalContext/host")
                    .and_then(Value::as_str)
                {
                    body.push_str(&format!("\nNecesita internet: {host}"));
                }
                let d = |x: Value| answer(id, json!({"decision": x}));
                self.ask_full(
                    id,
                    format!("{agent} quiere ejecutar un comando"),
                    body,
                    vec![
                        choice("Permitir una vez", d(json!("accept"))),
                        choice(
                            "Permitir siempre en esta sesión",
                            d(json!("acceptForSession")),
                        ),
                        choice("No permitir (el agente sigue)", d(json!("decline"))),
                        choice("No permitir y detener el turno", d(json!("cancel"))),
                    ],
                    false,
                );
            }
            "item/fileChange/requestApproval" => {
                let files = self
                    .file_changes
                    .get(field(p, "itemId"))
                    .map(String::as_str)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("(archivos del proyecto)")
                    .to_owned();
                let mut body = files;
                if !field(p, "reason").is_empty() {
                    body.push_str(&format!("\nMotivo: {}", field(p, "reason")));
                }
                if let Some(root) = p["grantRoot"].as_str() {
                    body.push_str(&format!("\nPide poder escribir en: {root}"));
                }
                let d = |x: &str| answer(id, json!({"decision": x}));
                self.ask_full(
                    id,
                    format!("{agent} quiere modificar archivos"),
                    body,
                    vec![
                        choice("Permitir", d("accept")),
                        choice("Permitir siempre en esta sesión", d("acceptForSession")),
                        choice("No permitir (el agente sigue)", d("decline")),
                        choice("No permitir y detener el turno", d("cancel")),
                    ],
                    false,
                );
            }
            // Formato antiguo de Codex.
            "execCommandApproval" | "applyPatchApproval" => {
                let patch = m == "applyPatchApproval";
                let mut body = if patch {
                    p["fileChanges"]
                        .as_object()
                        .map(|o| o.keys().cloned().collect::<Vec<_>>().join("\n"))
                        .unwrap_or_default()
                } else {
                    p["command"]
                        .as_array()
                        .map(|a| {
                            a.iter()
                                .filter_map(Value::as_str)
                                .collect::<Vec<_>>()
                                .join(" ")
                        })
                        .unwrap_or_default()
                };
                if !field(p, "reason").is_empty() {
                    body.push_str(&format!("\nMotivo: {}", field(p, "reason")));
                }
                let d = |x: &str| answer(id, json!({"decision": x}));
                let header = if patch {
                    format!("{agent} quiere modificar archivos")
                } else {
                    format!("{agent} quiere ejecutar un comando")
                };
                self.ask_full(
                    id,
                    header,
                    body,
                    vec![
                        choice("Permitir una vez", d("approved")),
                        choice("Permitir siempre en esta sesión", d("approved_for_session")),
                        choice("No permitir (el agente sigue)", d("denied")),
                        choice("No permitir y detener el turno", d("abort")),
                    ],
                    false,
                );
            }
            "item/permissions/requestApproval" => {
                let mut body = format!("Permisos: {}", p["permissions"]);
                if !field(p, "reason").is_empty() {
                    body.push_str(&format!("\nMotivo: {}", field(p, "reason")));
                }
                self.ask_full(
                    id,
                    format!("{agent} pide más permisos"),
                    body,
                    vec![
                        choice(
                            "Permitir en este turno",
                            answer(id, json!({"permissions":p["permissions"],"scope":"turn"})),
                        ),
                        choice(
                            "No permitir",
                            answer(id, json!({"permissions":{},"scope":"turn"})),
                        ),
                    ],
                    false,
                );
            }
            // Codex hace una o varias preguntas, con opciones y/o texto libre.
            "item/tool/requestUserInput" => {
                let fields: Vec<Field> = p["questions"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|q| {
                        let options: Vec<(String, Value)> = q["options"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .map(|o| {
                                let label = field(o, "label").to_owned();
                                let desc = field(o, "description");
                                let shown = if desc.is_empty() {
                                    label.clone()
                                } else {
                                    format!("{label} — {desc}")
                                };
                                (shown, json!(label))
                            })
                            .collect();
                        Field {
                            key: field(q, "id").to_owned(),
                            header: field(q, "header").to_owned(),
                            prompt: field(q, "question").to_owned(),
                            text: options.is_empty() || q["isOther"] == true,
                            secret: q["isSecret"] == true,
                            options,
                            kind: "string".into(),
                        }
                    })
                    .collect();
                return Ok(self.start_multi(id, MultiKind::UserInput, String::new(), fields));
            }
            "mcpServer/elicitation/request" | "elicitation/create" => {
                let server = field(p, "serverName");
                let msg = field(p, "message");
                let url = field(p, "url");
                if field(p, "mode") == "url" || !url.is_empty() {
                    let mut choices = vec![];
                    if super::browser_url(url) {
                        let mut open = choice(
                            "Abrir el enlace en mi navegador",
                            answer(id, json!({"action":"accept"})),
                        );
                        open.open_url = Some(url.to_owned());
                        choices.push(open);
                        choices.push(choice("Ya lo abrí", answer(id, json!({"action":"accept"}))));
                    }
                    choices.push(choice("No", answer(id, json!({"action":"decline"}))));
                    let header = if server.is_empty() {
                        format!("{agent} pide abrir un enlace")
                    } else {
                        format!("{server} pide abrir un enlace")
                    };
                    self.ask_full(id, header, format!("{msg}\n{url}"), choices, false);
                    return Ok(vec![]);
                }
                // Formulario: un campo por paso.
                let schema = &p["requestedSchema"];
                let required: Vec<&str> = schema["required"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .collect();
                let fields: Vec<Field> = schema["properties"]
                    .as_object()
                    .into_iter()
                    .flatten()
                    .map(|(key, prop)| {
                        let kind = field(prop, "type").to_owned();
                        let mut options: Vec<(String, Value)> = vec![];
                        if let Some(e) = prop["enum"].as_array() {
                            let names = prop["enumNames"].as_array();
                            for (i, v) in e.iter().enumerate() {
                                let label = names
                                    .and_then(|n| n.get(i))
                                    .and_then(Value::as_str)
                                    .or(v.as_str())
                                    .unwrap_or("")
                                    .to_owned();
                                options.push((label, v.clone()));
                            }
                        }
                        for o in prop["oneOf"].as_array().into_iter().flatten() {
                            options.push((field(o, "title").to_owned(), o["const"].clone()));
                        }
                        if kind == "boolean" {
                            options = vec![("Sí".into(), json!(true)), ("No".into(), json!(false))];
                        }
                        let title = prop["title"].as_str().unwrap_or(key);
                        let mut prompt = title.to_owned();
                        if let Some(d) = prop["description"].as_str() {
                            prompt.push_str(&format!("\n{d}"));
                        }
                        if !required.contains(&key.as_str()) {
                            prompt.push_str("\n(opcional)");
                        }
                        Field {
                            key: key.clone(),
                            header: if server.is_empty() {
                                String::new()
                            } else {
                                format!("{server} pide datos")
                            },
                            prompt,
                            text: options.is_empty(),
                            secret: prop["format"] == "password" || prop["writeOnly"] == true,
                            options,
                            kind,
                        }
                    })
                    .collect();
                // Primero los obligatorios.
                let mut fields = fields;
                fields.sort_by_key(|f| !required.contains(&f.key.as_str()));
                return Ok(self.start_multi(id, MultiKind::Form, msg.to_owned(), fields));
            }
            _ => {
                self.status(&format!(
                    "{agent} pidió algo que zk aún no maneja ({m}). Ctrl+O abre su terminal."
                ));
                return Ok(vec![
                    json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"Unsupported client method"}}),
                ]);
            }
        }
        Ok(vec![])
    }
    fn claude(&mut self, v: &Value) -> Result<Vec<Value>, String> {
        if let Some(s) = v["session_id"].as_str() {
            self.session = Some(s.into());
        }
        match field(v, "type") {
            "stream_event" => {
                let e = &v["event"];
                match field(e, "type") {
                    "message_start" => {
                        self.claude_partial = false;
                        self.item(field(&e["message"], "id"));
                    }
                    "content_block_delta" if field(&e["delta"], "type") == "text_delta" => {
                        self.claude_partial = true;
                        self.delta(field(&e["delta"], "text"));
                    }
                    "content_block_start" => {
                        let block = &e["content_block"];
                        if field(block, "type") == "tool_use" {
                            self.step(field(block, "id"), field(block, "name"));
                        }
                    }
                    _ => {}
                }
            }
            "user" => {
                for block in v["message"]["content"].as_array().into_iter().flatten() {
                    if field(block, "type") == "tool_result" {
                        if let Some(text) = block["content"].as_str() {
                            let _ = self.ui.send(Event::Snapshot(text.to_owned()));
                        }
                    }
                }
            }
            "assistant" if !self.claude_partial => {
                for c in v["message"]["content"].as_array().into_iter().flatten() {
                    if field(c, "type") == "text" {
                        self.delta(field(c, "text"));
                    }
                }
            }
            "control_request" => {
                let req = &v["request"];
                let id = &v["request_id"];
                let reply = |behavior: Value| json!({"type":"control_response","response":{"subtype":"success","request_id":id,"response":behavior}});
                if field(req, "subtype") == "can_use_tool" {
                    let input = &req["input"];
                    let body = input["command"]
                        .as_str()
                        .or(input["file_path"].as_str())
                        .map(str::to_owned)
                        .unwrap_or_else(|| input.to_string());
                    self.ask_full(
                        id,
                        format!("Claude quiere usar {}", field(req, "tool_name")),
                        body,
                        vec![
                            choice(
                                "Permitir una vez",
                                reply(json!({"behavior":"allow","updatedInput":req["input"]})),
                            ),
                            choice(
                                "Rechazar",
                                reply(
                                    json!({"behavior":"deny","message":"Rechazado por el usuario"}),
                                ),
                            ),
                        ],
                        false,
                    );
                } else {
                    return Ok(vec![
                        json!({"type":"control_response","response":{"subtype":"error","request_id":id,"error":"Unsupported request"}}),
                    ]);
                }
            }
            "control_cancel_request" => {
                let _ = self.ui.send(Event::Resolved(v["request_id"].clone()));
            }
            "result" => {
                let u = &v["usage"];
                let n = |k: &str| u[k].as_u64().unwrap_or(0);
                self.usage.input = n("input_tokens")
                    + n("cache_read_input_tokens")
                    + n("cache_creation_input_tokens");
                self.usage.output = n("output_tokens");
                self.usage.cost = v["total_cost_usd"].as_f64();
                let s = field(v, "result");
                if v["is_error"] == true {
                    return Err(if s.is_empty() {
                        v["errors"].to_string()
                    } else {
                        s.into()
                    });
                }
                if self.text.is_empty() {
                    self.delta(s)
                }
                self.finished = true;
            }
            _ => {}
        }
        Ok(vec![])
    }
}
