use super::*;
use serde_json::json;
use std::time::Duration;

#[test]
fn browser_urls_require_http_or_https_and_a_host() {
    for url in [
        "http://localhost:3000",
        "http://127.0.0.1:4321/",
        "https://example.org/path?query=1",
    ] {
        assert!(browser_url(url), "{url}");
    }
    for url in [
        "",
        "file:///etc/passwd",
        "http://",
        "https:///path",
        "http://?query",
        "http://localhost:3000/a b",
    ] {
        assert!(!browser_url(url), "{url}");
    }
}

#[test]
fn opening_oauth_link_keeps_consent_pending_until_user_confirms() {
    let (wire, replies) = mpsc::channel();
    let (_events, event_rx) = mpsc::channel();
    let mut running = Running::new(1, wire, event_rx);
    running.questions.push_back(Question {
        id: json!(7),
        header: "stvn-work pide abrir un enlace".into(),
        title: "Autorizar MCP".into(),
        choices: vec![
            Choice {
                label: "Abrir el enlace en mi navegador".into(),
                response: json!({"action":"accept"}),
                open_url: Some("https://example.org/authorize".into()),
                ..Default::default()
            },
            Choice {
                label: "Ya lo abrí".into(),
                response: json!({"action":"accept"}),
                ..Default::default()
            },
        ],
        secret: false,
    });

    assert!(running.choose_with(0, |_| Ok(())));
    assert_eq!(running.questions.len(), 1);
    assert!(replies.try_recv().is_err());

    assert!(running.choose(1));
    assert!(running.questions.is_empty());
    assert!(matches!(replies.try_recv(), Ok(Wire::Reply(_))));
}

#[test]
fn keeps_session_and_mcp_commands_intact() {
    let history = vec![("user".into(), "Primera pregunta".into())];
    assert!(compose_prompt(&history, "Segunda", false).contains("Primera pregunta"));
    assert_eq!(compose_prompt(&history, "Segunda", true), "Segunda");
    let cmd = "/mcp authorize stvn-docs";
    assert_eq!(compose_prompt(&history, cmd, false), cmd);
}

#[test]
fn acp_login_offers_advertised_methods_and_retries_session() {
    let (tx, rx) = mpsc::channel();
    let mut e = Engine::new(Mode::Junie, Path::new("/tmp"), "hola", None, &tx);
    let setup = e.receive(&json!({"id":1,"result":{"authMethods":[{"id":"jetbrains-account","name":"Junie Account"}]}})).unwrap();
    let pending = e
        .receive(&json!({"id":2,"error":{"code":-32000,"message":"Authentication required"}}))
        .unwrap();
    assert!(pending.is_empty());
    let Event::Question(q) = rx.try_recv().unwrap() else {
        panic!("missing login choice")
    };
    assert_eq!(
        q.choices[0].response["params"]["methodId"],
        "jetbrains-account"
    );
    assert!(q.choices[1].response.is_null());
    assert_eq!(e.receive(&json!({"id":4,"result":{}})).unwrap(), setup);
}

#[test]
fn configured_mcp_servers_are_sent_to_new_and_resumed_acp_sessions() {
    let (tx, _rx) = mpsc::channel();
    let servers = vec![json!({
        "name": "local-tools",
        "command": "/usr/bin/node",
        "args": ["server.js"],
        "env": [{"name": "TOKEN", "value": "secret"}]
    })];

    let mut fresh = Engine::new(Mode::Gemini, Path::new("/tmp"), "hola", None, &tx);
    fresh.set_mcp_servers(servers.clone());
    let request = fresh.receive(&json!({"id":1,"result":{}})).unwrap();
    assert_eq!(request[0]["method"], "session/new");
    assert_eq!(request[0]["params"]["mcpServers"], json!(servers));

    let mut resumed = Engine::new(
        Mode::Gemini,
        Path::new("/tmp"),
        "hola",
        Some("session-1".into()),
        &tx,
    );
    resumed.set_mcp_servers(servers.clone());
    let request = resumed
        .receive(
            &json!({"id":1,"result":{"agentCapabilities":{"sessionCapabilities":{"resume":{}}}}}),
        )
        .unwrap();
    assert_eq!(request[0]["method"], "session/resume");
    assert_eq!(request[0]["params"]["mcpServers"], json!(servers));
}

#[test]
fn pending_oauth_notice_persists_without_a_private_url() {
    let (tx, rx) = mpsc::channel();
    let mut e = Engine::new(Mode::Junie, Path::new("/tmp"), "", None, &tx);
    e.auth_notice(
        "MCP server 'stvn-work' requires authorization https://example.org/?code=private",
    );
    e.auth_notice("stvn-work requires authorization");
    assert_eq!(e.auth.len(), 1);
    assert!(
        matches!(rx.try_recv(),Ok(Event::Access(s)) if s.contains("Ctrl+O") && s.contains("stvn-work") && !s.contains("private"))
    );
    assert!(rx.try_recv().is_err());
    for (url, allow) in [
        ("https://example.org/authorize", true),
        ("file:///private", false),
    ] {
        e.receive(&json!({"id":7,"method":"elicitation/create","params":{"mode":"url","url":url,"message":"Autorizar MCP"}})).unwrap();
        let Event::Question(q) = rx.try_recv().unwrap() else {
            panic!("missing consent")
        };
        assert_eq!(q.choices.iter().any(|c| c.open_url.is_some()), allow);
        assert_eq!(
            q.choices.last().unwrap().response["result"]["action"],
            "decline"
        );
    }
}

#[test]
fn codex_stream_and_final_snapshot_are_not_duplicated() {
    let (tx, rx) = mpsc::channel();
    let mut e = Engine::new(Mode::Codex, Path::new("/tmp"), "hola", None, &tx);
    e.receive(&json!({"id":2,"result":{"thread":{"id":"thread-1"}}}))
        .unwrap();
    for text in ["Te", " leo"] {
        e.receive(
            &json!({"method":"item/agentMessage/delta","params":{"itemId":"msg","delta":text}}),
        )
        .unwrap();
        assert!(matches!(rx.try_recv(),Ok(Event::Delta(s)) if s == text));
    }
    e.receive(&json!({"method":"item/completed","params":{"item":{"type":"agentMessage","id":"msg","text":"Te leo"}}})).unwrap();
    e.receive(&json!({"id":12,"method":"item/commandExecution/requestApproval","params":{"cwd":"/tmp","command":"cargo check"}})).unwrap();
    let Event::Question(q) = rx.try_recv().unwrap() else {
        panic!("missing command")
    };
    assert!(q.title.contains("cargo check"));
    assert_eq!(q.header, "Codex quiere ejecutar un comando");
    let decisions: Vec<_> = q
        .choices
        .iter()
        .map(|c| c.response["result"]["decision"].clone())
        .collect();
    assert_eq!(
        decisions,
        vec![
            json!("accept"),
            json!("acceptForSession"),
            json!("decline"),
            json!("cancel")
        ]
    );
    e.receive(&json!({"method":"turn/completed","params":{"turn":{"status":"completed"}}}))
        .unwrap();
    assert!(e.finished);
    assert_eq!(e.text, "Te leo");
}

#[test]
fn claude_partial_control_and_final_result() {
    let (tx, rx) = mpsc::channel();
    let mut e = Engine::new(Mode::Claude, Path::new("/tmp"), "", None, &tx);
    e.receive(&json!({"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"Hola"}}})).unwrap();
    assert!(matches!(rx.try_recv(), Ok(Event::Delta(s)) if s=="Hola"));
    e.receive(&json!({"type":"control_request","request_id":"r","request":{"subtype":"can_use_tool","tool_name":"Bash","input":{"command":"cargo check"}}})).unwrap();
    let Event::Question(q) = rx.try_recv().unwrap() else {
        panic!("missing permission")
    };
    assert_eq!(q.choices[1].response["response"]["request_id"], "r");
    assert_eq!(
        q.choices[1].response["response"]["response"]["behavior"],
        "deny"
    );
    e.receive(&json!({"type":"assistant","message":{"content":[{"type":"text","text":"Hola"}]}}))
        .unwrap();
    e.receive(&json!({"type":"result","result":"Hola","is_error":false}))
        .unwrap();
    assert_eq!(e.text, "Hola");
    assert!(e.finished);
}

// A real child blocks on its stdin until the chat replies. Waiting for process
// exit before rendering would deadlock this test on the very first chunk.
#[cfg(unix)]
fn blocked_agent() -> (Sender<Wire>, Receiver<Event>) {
    let script = r#"
        read -r init || exit 1
        echo '{"id":1,"result":{}}'
        read -r session || exit 1
        echo '{"id":2,"result":{"sessionId":"s"}}'
        read -r prompt || exit 1
        echo '{"method":"session/update","params":{"update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"¡Hola "}}}}'
        echo '{"method":"session/update","params":{"update":{"sessionUpdate":"tool_call_update","content":[{"type":"content","content":{"type":"text","text":"Compilando"}}]}}}'
        echo '{"id":42,"method":"session/request_permission","params":{"toolCall":{"title":"cargo check"},"options":[{"name":"Permitir una vez","optionId":"permit-1"}]}}'
        read -r reply || exit 1
        case "$reply" in *permit-1*) ;; *) exit 2 ;; esac
        echo '{"method":"session/update","params":{"update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"mundo!"}}}}'
        echo '{"id":3,"result":{"stopReason":"end_turn"}}'
    "#;
    let (tx, rx) = mpsc::channel();
    let (input, wire) = mpsc::channel();
    let reader = input.clone();
    thread::spawn(move || {
        let mut cmd = Command::new("sh");
        cmd.args(["-c", script]);
        let result = execute(
            cmd,
            Mode::Junie,
            Path::new("/tmp"),
            Path::new("/tmp"),
            "hola",
            None,
            vec![],
            &tx,
            reader,
            wire,
        );
        let _ = tx.send(Event::Done(result));
    });
    (input, rx)
}

#[cfg(unix)]
#[test]
fn subprocess_streams_then_waits_for_explicit_consent() {
    let (input, rx) = blocked_agent();
    let next = || rx.recv_timeout(Duration::from_secs(4)).unwrap();
    assert!(matches!(next(),Event::Delta(s) if s=="¡Hola "));
    assert!(matches!(next(),Event::Snapshot(s) if s=="Compilando"));
    let Event::Question(q) = next() else {
        panic!("missing permission")
    };
    assert_eq!(q.id, 42);
    assert!(rx.try_recv().is_err());
    input
        .send(Wire::Reply(q.choices[0].response.clone()))
        .unwrap();
    assert!(matches!(next(),Event::Delta(s) if s=="mundo!"));
    let Event::Done(r) = next() else {
        panic!("missing completion")
    };
    assert!(!r.failed, "{}", r.text);
    assert_eq!(r.session.as_deref(), Some("s"));
    assert_eq!(r.text, "¡Hola mundo!");
}

#[cfg(unix)]
#[test]
fn cancel_while_subprocess_waits_preserves_partial_text() {
    let (input, rx) = blocked_agent();
    while !matches!(
        rx.recv_timeout(Duration::from_secs(4)).unwrap(),
        Event::Question(_)
    ) {}
    input.send(Wire::Cancel).unwrap();
    let Event::Done(r) = rx.recv_timeout(Duration::from_secs(4)).unwrap() else {
        panic!("expected cancelled result")
    };
    assert!(r.failed && r.text.contains("¡Hola ") && r.text.contains("cancelado"));
}

#[test]
fn visible_chat_displays_live_text_and_requires_a_numbered_reply() {
    use crate::{
        app::{App, Panel},
        persist::StoredChat,
    };
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use ratatui::{backend::TestBackend, Terminal};
    let mut app = App::new(std::env::temp_dir(), None, None, false);
    app.focus(Panel::Editor);
    app.zoom = true;
    app.open_chat = Some(3);
    app.chat_tab_active = true;
    app.chats.push(StoredChat {
        id: 3,
        agent: "junie".into(),
        title: "Prueba".into(),
        cli_session: None,
        draft: String::new(),
        messages: vec![],
    });
    let (events, rx) = mpsc::channel();
    let (tx, wire) = mpsc::channel();
    app.chat_jobs.push(Running::new(3, tx, rx));
    events
        .send(Event::Delta("Revisando el proyecto".into()))
        .unwrap();
    events.send(Event::Output(b"descarg".to_vec())).unwrap();
    events.send(Event::Output(b"ando\nlisto".to_vec())).unwrap();
    events
        .send(Event::Question(Question {
            id: json!(11),
            title: "Ejecutar cargo check".into(),
            choices: vec![Choice {
                label: "Permitir una vez".into(),
                response: json!({"id":11,"result":"yes"}),
                ..Default::default()
            }],
            ..Default::default()
        }))
        .unwrap();
    assert!(app.poll_chat());
    let mut terminal = Terminal::new(TestBackend::new(72, 24)).unwrap();
    terminal.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
    let screen = terminal
        .backend()
        .buffer()
        .content
        .iter()
        .map(|cell| cell.symbol())
        .collect::<String>();
    for part in [
        "Revisando el proyecto",
        "Terminal en vivo",
        "descargando",
        "listo",
        "? El agente necesita tu respuesta",
        "Ejecutar cargo check",
        "1   Permitir una vez",
        "Escribe el número de la opción",
    ] {
        assert!(screen.contains(part), "{part} missing from {screen}");
    }
    let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
    app.on_key(key(KeyCode::Enter));
    assert!(wire.try_recv().is_err());
    for code in [KeyCode::Char('/'), KeyCode::Char('1'), KeyCode::Enter] {
        app.on_key(key(code));
    }
    assert!(matches!(wire.try_recv(), Ok(Wire::Reply(value)) if value["id"]==11));
    assert!(app.chats[0].messages.is_empty());
    events
        .send(Event::Done(TurnResult {
            text: "Revisando el proyecto".into(),
            session: Some("s".into()),
            failed: false,
            checkpoint: None,
            usage: Default::default(),
        }))
        .unwrap();
    assert!(app.poll_chat());
    assert_eq!(app.chats[0].messages.len(), 1);
}

#[test]
fn junie_without_model_gets_one_and_resends_prompt() {
    let (tx, _rx) = mpsc::channel();
    let mut e = Engine::new(Mode::Junie, Path::new("/tmp"), "hola", None, &tx);
    e.receive(&json!({"id":1,"result":{}})).unwrap();
    let prompt = e
        .receive(&json!({"id":2,"result":{"sessionId":"s1"}}))
        .unwrap();
    assert_eq!(prompt[0]["method"], "session/prompt");
    let set = e
        .receive(&json!({"id":3,"error":{"code":-32002,"message":"No models","data":{"reason":"model_not_available"}}}))
        .unwrap();
    assert_eq!(set[0]["method"], "session/set_model");
    assert_eq!(set[0]["params"]["sessionId"], "s1");
    assert!(set[0]["params"]["modelId"]
        .as_str()
        .is_some_and(|m| !m.is_empty()));
    assert_eq!(e.receive(&json!({"id":5,"result":{}})).unwrap(), prompt);
    // Si ningún modelo sirve, el turno termina con un error claro (sin bucle).
    let mut last = Ok(vec![]);
    for _ in 0..5 {
        last = e.receive(&json!({"id":5,"error":{"code":-32602,"message":"no"}}));
        if last.is_err() {
            break;
        }
    }
    assert!(last.unwrap_err().contains("Junie no tiene"));
}

#[test]
fn preset_model_follows_the_users_junie_level() {
    let settings = json!({"mixForLaunch":"{\"level\":\"lite\"}"});
    let mixes = json!({"catalog":{"presets":[
        {"id":"lite","selection":{"modelId":"junie-lite"}},
        {"id":"normal","selection":{"modelId":"gpt-x"}}]}});
    assert_eq!(
        protocol::preset_model(&settings, &mixes).as_deref(),
        Some("junie-lite")
    );
    assert_eq!(protocol::preset_model(&json!({}), &mixes), None);
}

#[test]
fn acp_tool_calls_show_as_steps_between_paragraphs() {
    let (tx, _rx) = mpsc::channel();
    let mut e = Engine::new(Mode::Junie, Path::new("/tmp"), "hola", None, &tx);
    e.receive(&json!({"id":2,"result":{"sessionId":"s1"}}))
        .unwrap();
    let up = |u: serde_json::Value| json!({"method":"session/update","params":{"update":u}});
    e.receive(&up(json!({"sessionUpdate":"tool_call","toolCallId":"a","title":"stvn-docs requires authorization"}))).unwrap();
    e.receive(&up(json!({"sessionUpdate":"agent_message_chunk","messageId":"m1","content":{"type":"text","text":"Voy a revisar."}}))).unwrap();
    e.receive(&up(
        json!({"sessionUpdate":"tool_call","toolCallId":"t1","title":"cargo check"}),
    ))
    .unwrap();
    e.receive(&up(
        json!({"sessionUpdate":"tool_call_update","toolCallId":"t1","title":"cargo check"}),
    ))
    .unwrap();
    e.receive(&up(json!({"sessionUpdate":"agent_message_chunk","messageId":"m2","content":{"type":"text","text":"Sin errores."}}))).unwrap();
    assert_eq!(e.text, "Voy a revisar.\n● cargo check\n\nSin errores.");
}

/// Turno real con un agente instalado, imprimiendo cada evento con su hora:
/// `ZK_CHAT_LIVE=1 ZK_AGENT=junie cargo test live_turn -- --ignored --nocapture`
#[test]
#[ignore]
fn live_turn() {
    let agent = std::env::var("ZK_AGENT").unwrap_or_else(|_| "junie".into());
    let prompt = std::env::var("ZK_PROMPT")
        .unwrap_or_else(|_| "Ejecuta cargo check y resume el resultado en dos frases.".into());
    let cwd = std::env::var_os("ZK_CWD")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::env::current_dir().unwrap());
    let shadow =
        crate::checkpoint::Shadow::open(&std::env::temp_dir().join("zk-live-data"), &cwd).ok();
    let mut job = start(
        1,
        &agent,
        cwd,
        prompt,
        std::env::var("ZK_SESSION").ok(),
        shadow,
        vec![],
        None,
        vec![],
        None,
        None,
    );
    let t0 = std::time::Instant::now();
    let (mut shown, mut status) = (0usize, String::new());
    loop {
        let poll = job.poll();
        if job.text.len() > shown {
            println!(
                "{:6.2}s TEXTO +{:?}",
                t0.elapsed().as_secs_f32(),
                &job.text[shown..]
            );
            shown = job.text.len();
        }
        if job.status != status {
            status = job.status.clone();
            println!(
                "{:6.2}s ESTADO {:?}",
                t0.elapsed().as_secs_f32(),
                status.chars().take(120).collect::<String>()
            );
        }
        if let Some(q) = job.questions.front() {
            println!(
                "PREGUNTA [{}] {:?} {:?} texto={}",
                q.header,
                q.title,
                q.choices.iter().map(|c| &c.label).collect::<Vec<_>>(),
                q.takes_text()
            );
            assert!(job.choose(0));
        }
        match poll {
            Poll::Done(r) => {
                println!(
                    "FIN failed={} session={:?} fotos={:?} uso={:?}\n{}",
                    r.failed, r.session, r.checkpoint, r.usage, r.text
                );
                assert!(!r.failed);
                break;
            }
            Poll::Gone => panic!("canal cerrado"),
            _ => std::thread::sleep(Duration::from_millis(30)),
        }
        assert!(t0.elapsed() < Duration::from_secs(280), "sin respuesta");
    }
}

#[test]
fn mentions_attach_file_contents_with_limits() {
    let d = std::env::temp_dir().join(format!("zk-mention-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(d.join("src")).unwrap();
    std::fs::write(d.join("src/a.rs"), "fn a() {}").unwrap();
    std::fs::write(d.join("img.bin"), [0u8, 1, 2]).unwrap();
    std::fs::write(d.join("grande.txt"), "x".repeat(50_000)).unwrap();
    let text = "Revisa @src/a.rs, @img.bin y @grande.txt; @no/existe y user@mail.com no";
    assert_eq!(
        mentions(&d, text),
        vec!["src/a.rs", "img.bin", "grande.txt"]
    );
    let out = attach_mentions(&d, text);
    assert!(out.starts_with(text));
    assert!(out.contains("--- src/a.rs ---\n```\nfn a() {}\n```"));
    assert!(out.contains("img.bin (binario"));
    assert!(out.contains("grande.txt (recortado"));
    assert_eq!(attach_mentions(&d, "sin menciones"), "sin menciones");
    assert!(mentions(&d, "@../fuera").is_empty());
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn usage_is_read_from_each_protocol_and_summed() {
    let (tx, _rx) = mpsc::channel();
    let mut e = Engine::new(Mode::Junie, Path::new("/tmp"), "x", None, &tx);
    e.receive(&json!({"id":2,"result":{"sessionId":"s"}}))
        .unwrap();
    e.receive(&json!({"method":"session/update","params":{"update":{"sessionUpdate":"usage_update","cost":{"amount":0.25}}}})).unwrap();
    e.receive(&json!({"id":3,"result":{"usage":{"inputTokens":1000,"outputTokens":200}}}))
        .unwrap();
    assert_eq!(
        e.usage,
        Usage {
            input: 1000,
            output: 200,
            cost: Some(0.25)
        }
    );

    let mut c = Engine::new(Mode::Claude, Path::new("/tmp"), "x", None, &tx);
    c.receive(&json!({"type":"result","result":"ok","total_cost_usd":0.5,"usage":{"input_tokens":10,"cache_read_input_tokens":90,"output_tokens":5}})).unwrap();
    assert_eq!(
        c.usage,
        Usage {
            input: 100,
            output: 5,
            cost: Some(0.5)
        }
    );

    let mut x = Engine::new(Mode::Codex, Path::new("/tmp"), "x", None, &tx);
    x.receive(&json!({"method":"thread/tokenUsage/updated","params":{"tokenUsage":{"last":{"inputTokens":7,"outputTokens":3}}}})).unwrap();
    assert_eq!((x.usage.input, x.usage.output), (7, 3));

    let bodies = [e.usage.to_body(), c.usage.to_body(), x.usage.to_body()];
    let total = total_usage(bodies.iter().map(String::as_str));
    assert_eq!(
        total,
        Usage {
            input: 1107,
            output: 208,
            cost: Some(0.75)
        }
    );
    assert_eq!(total.label(), "1.3 k tokens · $0.75");
    assert_eq!(
        Usage {
            input: 12,
            output: 3,
            cost: Some(0.0)
        }
        .label(),
        "15 tokens"
    );
}

#[test]
fn codex_user_input_questions_are_answered_with_options_or_text() {
    let (tx, rx) = mpsc::channel();
    let mut e = Engine::new(Mode::Codex, Path::new("/tmp"), "x", None, &tx);
    let req = json!({"id":40,"method":"item/tool/requestUserInput","params":{
    "isBlocking":true,"itemId":"i","threadId":"t","turnId":"u",
    "questions":[
        {"id":"color","header":"Estilo","question":"¿Qué fondo uso?","options":[{"label":"Claro","description":"blanco"},{"label":"Oscuro","description":"negro"}],"isOther":true},
        {"id":"clave","header":"Acceso","question":"Pega tu token","isSecret":true}
    ]}});
    assert!(e.receive(&req).unwrap().is_empty());
    let Event::Question(q1) = rx.try_recv().unwrap() else {
        panic!()
    };
    assert_eq!(q1.header, "Estilo (1 de 2)");
    assert!(q1.title.contains("¿Qué fondo uso?"));
    assert_eq!(q1.choices[0].label, "Claro — blanco");
    assert!(q1.takes_text(), "isOther permite escribir");
    // Elige «Oscuro» (opción 2).
    assert!(e.on_reply(q1.choices[1].response.clone()).is_empty());
    let Event::Question(q2) = rx.try_recv().unwrap() else {
        panic!()
    };
    assert!(q2.secret && q2.takes_text());
    // Responde con texto escrito.
    let typed = fill_text(
        &q2.choices.iter().find(|c| c.text).unwrap().response,
        "abc123",
    );
    let out = e.on_reply(typed);
    assert_eq!(out.len(), 1);
    assert_eq!(out[0]["id"], 40);
    assert_eq!(out[0]["result"]["answers"]["color"]["answers"][0], "Oscuro");
    assert_eq!(out[0]["result"]["answers"]["clave"]["answers"][0], "abc123");
}

#[test]
fn mcp_form_elicitation_asks_each_field_and_types_values() {
    let (tx, rx) = mpsc::channel();
    let mut e = Engine::new(Mode::Codex, Path::new("/tmp"), "x", None, &tx);
    let req = json!({"id":41,"method":"mcpServer/elicitation/request","params":{
    "serverName":"stvn-work","threadId":"t","mode":"form","message":"Datos de la tarea",
    "requestedSchema":{"type":"object","required":["titulo"],"properties":{
        "titulo":{"type":"string","title":"Título"},
        "horas":{"type":"number","title":"Horas"},
        "urgente":{"type":"boolean","title":"¿Urgente?"},
        "estado":{"type":"string","enum":["todo","doing"],"enumNames":["Por hacer","En curso"]}
    }}}});
    e.receive(&req).unwrap();
    let mut out = vec![];
    for i in 0..4 {
        let Event::Question(q) = rx.try_recv().unwrap() else {
            panic!()
        };
        assert!(q.header.starts_with("stvn-work pide datos"));
        if i == 0 {
            assert!(
                q.title.contains("Título"),
                "el obligatorio va primero: {}",
                q.title
            );
        }
        let text = |t: &str| fill_text(&q.choices.iter().find(|c| c.text).unwrap().response, t);
        let reply = if q.title.contains("Título") {
            text("Revisar galería")
        } else if q.title.contains("Horas") {
            text("2,5")
        } else if q.title.contains("Urgente") {
            q.choices[0].response.clone() // Sí
        } else {
            q.choices[1].response.clone() // En curso
        };
        out = e.on_reply(reply);
    }
    let content = &out[0]["result"]["content"];
    assert_eq!(out[0]["result"]["action"], "accept");
    assert_eq!(content["titulo"], "Revisar galería");
    assert_eq!(content["horas"], 2.5);
    assert_eq!(content["urgente"], true);
    assert_eq!(content["estado"], "doing");
}

#[test]
fn legacy_codex_approvals_and_cancel_are_handled() {
    let (tx, rx) = mpsc::channel();
    let mut e = Engine::new(Mode::Codex, Path::new("/tmp"), "x", None, &tx);
    e.receive(&json!({"id":50,"method":"execCommandApproval","params":{"callId":"c","conversationId":"t","cwd":"/tmp","command":["npm","run","build"],"parsedCmd":[]}})).unwrap();
    let Event::Question(q) = rx.try_recv().unwrap() else {
        panic!()
    };
    assert!(q.title.contains("npm run build"));
    assert_eq!(
        q.choices[1].response["result"]["decision"],
        "approved_for_session"
    );
    // Cancelar un formulario responde «cancel».
    e.receive(&json!({"id":51,"method":"mcpServer/elicitation/request","params":{"serverName":"s","threadId":"t","mode":"form","message":"m","requestedSchema":{"type":"object","properties":{"a":{"type":"string"}}}}})).unwrap();
    let Event::Question(q) = rx.try_recv().unwrap() else {
        panic!()
    };
    let out = e.on_reply(q.choices.last().unwrap().response.clone());
    assert_eq!(out[0]["result"]["action"], "cancel");
}

#[test]
fn plain_output_is_live_while_json_frames_stay_intact() {
    let (tx, rx) = mpsc::channel();
    let (mut writer, reader) = std::os::unix::net::UnixStream::pair().unwrap();
    thread::spawn(move || read_agent_stdout(reader, tx));
    writer.write_all(b"cargando 10%").unwrap();
    let next = || rx.recv_timeout(Duration::from_secs(2)).unwrap();
    assert!(matches!(next(), Wire::Diagnostic(s) if s == b"cargando 10%"));
    writer.write_all(b"\n{\"id\":").unwrap();
    assert!(matches!(next(), Wire::Diagnostic(s) if s == b"\n"));
    writer.write_all(b"2}\n").unwrap();
    assert!(matches!(next(), Wire::Line(s) if s.trim() == "{\"id\":2}"));
}

#[test]
fn terminal_handles_ansi_progress_and_split_unicode() {
    let (tx, _) = mpsc::channel();
    let (ui, rx) = mpsc::channel();
    let mut job = Running::new(1, tx, rx);
    for part in [
        b"\x1b[32m10%\r90%\x1b[0m\n".as_slice(),
        b"instalaci\xc3",
        b"\xb3n",
    ] {
        ui.send(Event::Output(part.to_vec())).unwrap();
    }
    assert!(matches!(job.poll(), Poll::Changed));
    assert_eq!(job.output(), "90%\ninstalación");
    ui.send(Event::Snapshot("listo".into())).unwrap();
    job.poll();
    assert_eq!(job.output(), "listo");
}
