#![cfg(unix)]

use serde_json::Value;
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const BINARY: &str = env!("CARGO_BIN_EXE_zk-terminal");
const SSH_HOST_ENV: &str = "ZK_REAL_SSH_HOST";

struct RemoteFixture {
    host: String,
    cwd: String,
    session_id: Option<i64>,
}

impl Drop for RemoteFixture {
    fn drop(&mut self) {
        if let Some(id) = self.session_id {
            let _ = Command::new(BINARY)
                .args(["remote", &self.host, "kill", &id.to_string()])
                .status();
        }
        let _ = ssh(&self.host, &format!("rm -rf -- '{}'", self.cwd)).status();
    }
}

struct Gateway {
    child: Child,
    input: Option<ChildStdin>,
    responses: Receiver<Result<Value, String>>,
}

impl Gateway {
    fn connect(host: &str) -> Self {
        let mut child = Command::new("ssh")
            .args([
                "-T",
                "-o",
                "BatchMode=yes",
                "-o",
                "ConnectTimeout=10",
                host,
                "zk-terminal daemon gateway",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("no se pudo iniciar SSH al gateway remoto");
        let input = child.stdin.take().expect("SSH no abrió stdin");
        let output = child.stdout.take().expect("SSH no abrió stdout");
        let (sender, responses) = mpsc::channel();
        thread::spawn(move || {
            for line in BufReader::new(output).lines() {
                let response = line.map_err(|error| error.to_string()).and_then(|line| {
                    serde_json::from_str(&line).map_err(|error| error.to_string())
                });
                let failed = response.is_err();
                if sender.send(response).is_err() || failed {
                    break;
                }
            }
        });
        Self {
            child,
            input: Some(input),
            responses,
        }
    }

    fn request(&mut self, request: &str) -> Value {
        self.send(request);
        self.receive()
    }

    fn send(&mut self, request: &str) {
        writeln!(
            self.input.as_mut().expect("gateway ya desconectado"),
            "{request}"
        )
        .expect("no se pudo enviar solicitud al gateway");
    }

    fn receive(&self) -> Value {
        self.responses
            .recv_timeout(Duration::from_secs(10))
            .expect("timeout esperando respuesta del gateway")
            .expect("respuesta JSON inválida del gateway")
    }

    fn detach(&mut self) {
        if let Some(mut input) = self.input.take() {
            let _ = writeln!(input, "{{\"type\":\"detach\"}}");
            let _ = input.flush();
        }
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline {
            match self.child.try_wait() {
                Ok(Some(_)) => return,
                Ok(None) => thread::sleep(Duration::from_millis(20)),
                Err(_) => break,
            }
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for Gateway {
    fn drop(&mut self) {
        self.detach();
    }
}

fn ssh(host: &str, remote_command: &str) -> std::process::Command {
    let mut command = Command::new("ssh");
    command
        .args(["-T", "-o", "BatchMode=yes", "-o", "ConnectTimeout=10"])
        .arg(host)
        .arg(remote_command);
    command
}

fn successful_output(output: std::process::Output) -> String {
    assert!(
        output.status.success(),
        "comando fallido\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

#[test]
#[ignore = "requiere un segundo equipo con zk-terminal instalado y acceso SSH por clave"]
fn real_ssh_session_can_be_created_used_detached_and_reattached() {
    let host = std::env::var(SSH_HOST_ENV)
        .unwrap_or_else(|_| panic!("define {SSH_HOST_ENV}=usuario@host para esta prueba"));
    assert!(
        !host.is_empty()
            && host.len() <= 255
            && !host.starts_with('-')
            && host
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.' | '@' | ':')),
        "destino SSH inválido en {SSH_HOST_ENV}"
    );
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let cwd = format!("/tmp/zk-terminal-accept-{}-{nonce}", std::process::id());
    let created = ssh(&host, &format!("mkdir -m 700 -- '{cwd}'"))
        .output()
        .expect("no se pudo ejecutar SSH para crear el directorio aislado");
    successful_output(created);
    let mut fixture = RemoteFixture {
        host: host.clone(),
        cwd: cwd.clone(),
        session_id: None,
    };

    let created = successful_output(
        Command::new(BINARY)
            .args([
                "remote",
                &host,
                "new",
                "--cwd",
                &cwd,
                "--title",
                "zk-terminal SSH acceptance",
                "--",
                "/bin/sh",
                "-c",
                "printf 'accept-ready'; IFS= read -r line; printf 'accept-input:%s' \"$line\"; exec /bin/sleep 60",
            ])
            .output()
            .expect("no se pudo iniciar el cliente zk-terminal"),
    );
    let session_id = created
        .split_whitespace()
        .find_map(|word| word.parse::<i64>().ok())
        .expect("el cliente no imprimió el ID de sesión");
    fixture.session_id = Some(session_id);

    let mut gateway = Gateway::connect(&host);
    let attached = gateway.request(&format!("{{\"type\":\"attach\",\"id\":{session_id}}}"));
    assert_eq!(attached["type"], "attached", "{attached}");
    let replay = attached["replay"]
        .as_array()
        .expect("el gateway no devolvió replay")
        .iter()
        .filter_map(Value::as_u64)
        .map(|byte| byte as u8)
        .collect::<Vec<_>>();
    let mut output = String::from_utf8_lossy(&replay).into_owned();
    while !output.contains("accept-ready") {
        let response = gateway.receive();
        if response["type"] == "output" {
            let bytes = response["bytes"]
                .as_array()
                .expect("el gateway no devolvió bytes de salida")
                .iter()
                .filter_map(Value::as_u64)
                .map(|byte| byte as u8)
                .collect::<Vec<_>>();
            output.push_str(&String::from_utf8_lossy(&bytes));
        }
        assert!(
            output.len() < 64 * 1024,
            "salida remota inesperada: {output}"
        );
    }

    gateway.send(&format!(
        "{{\"type\":\"input\",\"id\":{session_id},\"bytes\":[97,99,99,101,112,116,10]}}"
    ));
    output.clear();
    while !output.contains("accept-input:accept") {
        let response = gateway.receive();
        if response["type"] == "output" {
            let bytes = response["bytes"]
                .as_array()
                .expect("el gateway no devolvió bytes de salida")
                .iter()
                .filter_map(Value::as_u64)
                .map(|byte| byte as u8)
                .collect::<Vec<_>>();
            output.push_str(&String::from_utf8_lossy(&bytes));
        }
        assert!(
            output.len() < 64 * 1024,
            "salida remota inesperada: {output}"
        );
    }
    drop(gateway);

    let mut reattached = Gateway::connect(&host);
    let attached = reattached.request(&format!("{{\"type\":\"attach\",\"id\":{session_id}}}"));
    assert_eq!(attached["type"], "attached", "{attached}");
    let replay = attached["replay"]
        .as_array()
        .expect("el gateway no devolvió replay tras reconectar")
        .iter()
        .filter_map(Value::as_u64)
        .map(|byte| byte as u8)
        .collect::<Vec<_>>();
    assert!(
        String::from_utf8_lossy(&replay).contains("accept-input:accept"),
        "{}",
        String::from_utf8_lossy(&replay)
    );
}
