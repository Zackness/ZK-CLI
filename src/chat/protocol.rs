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
        open_url: None,
    }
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
        }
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
        self.status(&format!("Junie no tenía modelo para este chat; usando {model}"));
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
    fn ask(&self, id: &Value, title: String, choices: Vec<Choice>) {
        let _ = self.ui.send(Event::Question(Question {
            id: id.clone(),
            title,
            choices,
        }));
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
            let no_model = e.pointer("/data/reason").and_then(Value::as_str)
                == Some("model_not_available");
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
                    args["mcpServers"] = json!([]);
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
                            for c in items {
                                let s = field(&c["content"], "text");
                                self.auth_notice(s);
                                let tail: Vec<_> = s.lines().rev().take(4).collect();
                                self.status(&tail.into_iter().rev().collect::<Vec<_>>().join("\n"));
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
                    "commandExecution" => self.status(&format!(
                        "Terminal · {} · {}",
                        field(item, "command"),
                        field(item, "status")
                    )),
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
            "item/commandExecution/outputDelta" => self.status(field(p, "delta").trim_end()),
            "thread/tokenUsage/updated" => {
                let tu = &p["tokenUsage"];
                let last = if tu["last"].is_object() { &tu["last"] } else { &tu["total"] };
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
                if !tool["rawInput"].is_null() {
                    title.push_str(&format!("\n{}", tool["rawInput"]))
                }
                self.ask(id, title, options);
            }
            "item/commandExecution/requestApproval" | "item/fileChange/requestApproval" => {
                let files = m == "item/fileChange/requestApproval";
                let detail = if files {
                    self.file_changes
                        .get(field(p, "itemId"))
                        .map(String::as_str)
                        .filter(|s| !s.is_empty())
                        .unwrap_or("Cambios en archivos")
                } else {
                    p["command"].as_str().unwrap_or("Ejecución de comando")
                };
                let mut title = format!("{detail}\n{} {}", field(p, "cwd"), field(p, "reason"));
                if let Some(root) = p["grantRoot"].as_str() {
                    title.push_str(&format!(
                        "\nAcceso de escritura solicitado para la sesión: {root}"
                    ));
                }
                if !p["networkApprovalContext"].is_null() {
                    title.push_str(&format!("\nRed: {}", p["networkApprovalContext"]));
                }
                self.ask(
                    id,
                    title,
                    vec![
                        choice("Permitir una vez", answer(id, json!({"decision":"accept"}))),
                        choice("Rechazar", answer(id, json!({"decision":"decline"}))),
                    ],
                );
            }
            "item/permissions/requestApproval" => {
                self.ask(
                    id,
                    format!(
                        "Permisos para este turno: {}\n{}",
                        p["permissions"],
                        field(p, "reason")
                    ),
                    vec![
                        choice(
                            "Permitir este turno",
                            answer(id, json!({"permissions":p["permissions"],"scope":"turn"})),
                        ),
                        choice(
                            "Rechazar",
                            answer(id, json!({"permissions":{},"scope":"turn"})),
                        ),
                    ],
                );
            }
            "mcpServer/elicitation/request" | "elicitation/create" => {
                let title = format!(
                    "{} · {}\n{}",
                    field(p, "serverName"),
                    field(p, "message"),
                    field(p, "url")
                );
                let mut choices = vec![];
                let url = field(p, "url");
                if field(p, "mode") == "url" && super::browser_url(url) {
                    let mut open = choice(
                        "Abrir enlace en mi navegador",
                        answer(id, json!({"action":"accept"})),
                    );
                    open.open_url = Some(url.to_owned());
                    choices.push(open);
                    choices.push(choice(
                        "Ya abrí el enlace",
                        answer(id, json!({"action":"accept"})),
                    ));
                }
                choices.push(choice("Rechazar", answer(id, json!({"action":"decline"}))));
                self.ask(id, title, choices);
            }
            _ => {
                self.status(&format!("El agente solicitó {m}. Ctrl+O abre su terminal."));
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
                    self.ask(
                        id,
                        format!("{}\n{}", field(req, "tool_name"), req["input"]),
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
                self.usage.input = n("input_tokens") + n("cache_read_input_tokens") + n("cache_creation_input_tokens");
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
