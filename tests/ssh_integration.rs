#![cfg(unix)]

use std::ffi::OsStr;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const BINARY: &str = env!("CARGO_BIN_EXE_zk-terminal");

struct TestEnvironment {
    root: PathBuf,
    data_dir: PathBuf,
    ssh_log: PathBuf,
    path: String,
}

impl TestEnvironment {
    fn new() -> Self {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = PathBuf::from("/tmp").join(format!(
            "zk-terminal-ssh-test-{}-{nonce}",
            std::process::id()
        ));
        let data_dir = root.join("data");
        let ssh_dir = root.join("bin");
        fs::create_dir_all(&data_dir).unwrap();
        fs::create_dir_all(&ssh_dir).unwrap();

        let ssh = ssh_dir.join("ssh");
        fs::write(
            &ssh,
            r##"#!/bin/sh
printf '%s\n' "$@" >> "$ZK_TEST_SSH_LOG"
if [ "$#" -ne 7 ] || [ "$1" != "-T" ] || [ "$2" != "-o" ] || \
     [ "$3" != "BatchMode=yes" ] || [ "$4" != "-o" ] || \
     [ "$5" != "ConnectTimeout=10" ] || [ "$6" != "integration-host" ]; then
    printf '%s\n' 'argumentos SSH inesperados' >&2
    exit 64
fi
if [ "$ZK_TEST_SSH_FAIL_START" = "1" ] && [ "$7" = "zk-terminal daemon start" ]; then
    printf '%s\n' 'fallo SSH simulado' >&2
    exit 255
fi
case "$7" in
    "zk-terminal daemon start") exec "$ZK_TEST_BINARY" daemon start ;;
    "zk-terminal daemon gateway") exec "$ZK_TEST_BINARY" daemon gateway ;;
    *) printf '%s\n' 'comando remoto inesperado' >&2; exit 64 ;;
esac
"##,
        )
        .unwrap();
        let mut permissions = fs::metadata(&ssh).unwrap().permissions();
        permissions.set_mode(0o700);
        fs::set_permissions(ssh, permissions).unwrap();

        let inherited_path = std::env::var_os("PATH").unwrap_or_default();
        let path = format!("{}:{}", ssh_dir.display(), inherited_path.to_string_lossy());

        Self {
            ssh_log: root.join("ssh.log"),
            root,
            data_dir,
            path,
        }
    }

    fn run<I, S>(&self, args: I, fail_start: bool) -> Output
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        let output = Command::new(BINARY)
            .args(args)
            .env("ZK_DATA_DIR", &self.data_dir)
            .env("ZK_DAEMON_TRACE", "1")
            .env("ZK_TEST_BINARY", BINARY)
            .env("ZK_TEST_SSH_LOG", &self.ssh_log)
            .env("ZK_TEST_SSH_FAIL_START", if fail_start { "1" } else { "0" })
            .env("PATH", &self.path)
            .output()
            .unwrap();
        if !output.status.success() {
            if let Ok(trace) = fs::read_to_string(self.data_dir.join("daemon-test-trace.log")) {
                eprintln!("daemon trace:\n{trace}");
            }
        }
        output
    }
}

impl Drop for TestEnvironment {
    fn drop(&mut self) {
        let _ = self.run(["daemon", "stop", "--all"], false);
        let sockets = [
            self.data_dir.join("daemon.sock"),
            self.data_dir.join("daemon-keeper.sock"),
        ];
        let deadline = Instant::now() + Duration::from_secs(2);
        while sockets.iter().any(|socket| socket.exists()) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn successful_output(output: Output) -> String {
    successful_output_for(output, "comando")
}

fn successful_output_for(output: Output, operation: &str) -> String {
    assert!(
        output.status.success(),
        "{operation} falló\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

#[test]
fn remote_cli_manages_a_session_over_the_ssh_transport() {
    let environment = TestEnvironment::new();
    let cwd = environment.root.to_string_lossy().into_owned();
    let create = successful_output_for(
        environment.run(
            [
                "remote",
                "integration-host",
                "new",
                "--cwd",
                &cwd,
                "--title",
                "ssh integration",
                "--",
                "/bin/sh",
                "-c",
                "printf ready; exec /bin/sleep 30",
            ],
            false,
        ),
        "remote new",
    );
    let session_id = create
        .split_whitespace()
        .find_map(|word| word.parse::<i64>().ok())
        .expect("el cliente no imprimió el ID de sesión");
    assert!(create.contains("sesión"));
    assert!(create.contains("/bin/sh -c printf ready; exec /bin/sleep 30"));

    let status =
        successful_output(environment.run(["remote", "integration-host", "status"], false));
    assert!(status.contains("daemon activo en integration-host"));

    let listed = successful_output_for(
        environment.run(["remote", "integration-host", "list"], false),
        "remote list",
    );
    assert!(listed.contains(&format!("{session_id} | activa | ssh integration")));
    assert!(listed.contains(&cwd));

    successful_output(environment.run(
        [
            "remote",
            "integration-host",
            "kill",
            &session_id.to_string(),
        ],
        false,
    ));
    let listed = successful_output(environment.run(["remote", "integration-host", "list"], false));
    assert!(listed.contains(&format!("{session_id} | finalizada:")));

    let invocations = fs::read_to_string(&environment.ssh_log).unwrap();
    assert_eq!(
        invocations
            .lines()
            .filter(|line| {
                *line == "zk-terminal daemon start" || *line == "zk-terminal daemon gateway"
            })
            .count(),
        9,
        "cada operación remota debe atravesar el ejecutable SSH"
    );
}

#[test]
fn remote_cli_reports_ssh_startup_errors() {
    let environment = TestEnvironment::new();
    let output = environment.run(["remote", "integration-host", "list"], true);

    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("no se pudo iniciar el daemon"), "{stderr}");
    assert!(stderr.contains("fallo SSH simulado"), "{stderr}");
}

#[test]
fn remote_cli_recovers_an_interrupted_session_over_ssh() {
    let environment = TestEnvironment::new();
    let old_id = 7001_i64;
    let cwd = environment.root.to_string_lossy().into_owned();
    let argument = "value with spaces; $HOME";
    let argv = vec![
        "/bin/sh",
        "-c",
        "printf 'recovered:<%s>' \"$1\"; exec /bin/sleep 30",
        "sh",
        argument,
    ];
    let archive_dir = environment.data_dir.join("daemon-sessions");
    fs::create_dir_all(&archive_dir).unwrap();
    fs::write(
        archive_dir.join(format!("{old_id}.json")),
        serde_json::to_vec(&serde_json::json!({
            "info": {
                "id": old_id,
                "title": "interrupted integration",
                "cwd": cwd,
                "command": "/bin/sh -c recovered",
                "exit_code": null,
                "interrupted": true
            },
            "history": b"before restart".to_vec(),
            "argv": argv
        }))
        .unwrap(),
    )
    .unwrap();

    let recovered = successful_output(environment.run(
        ["remote", "integration-host", "recover", &old_id.to_string()],
        false,
    ));
    assert!(
        recovered.contains(&format!("reiniciada desde {old_id}")),
        "{recovered}"
    );
    assert!(recovered.contains("comienza desde cero"), "{recovered}");
    let new_id = recovered
        .split_whitespace()
        .find_map(|word| word.parse::<i64>().ok())
        .expect("el cliente no imprimió el ID de la sesión recuperada");
    assert_ne!(new_id, old_id);

    let listed = successful_output(environment.run(["remote", "integration-host", "list"], false));
    assert!(listed.contains(&format!(
        "{old_id} | interrumpida | interrupted integration"
    )));
    assert!(listed.contains(&format!(
        "{new_id} | activa | interrupted integration (recuperada)"
    )));

    let mut stream = UnixStream::connect(environment.data_dir.join("daemon.sock")).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    writeln!(stream, "{{\"type\":\"attach\",\"id\":{new_id}}}").unwrap();
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    let attached: serde_json::Value = serde_json::from_str(&line).unwrap();
    assert_eq!(attached["type"], "attached", "{attached}");
    let mut output = String::new();
    if let Some(replay) = attached["replay"].as_array() {
        output.push_str(&String::from_utf8_lossy(
            &replay
                .iter()
                .map(|byte| byte.as_u64().unwrap() as u8)
                .collect::<Vec<_>>(),
        ));
    }
    let expected = format!("recovered:<{argument}>");
    let deadline = Instant::now() + Duration::from_secs(3);
    while !output.contains(&expected) && Instant::now() < deadline {
        line.clear();
        reader.read_line(&mut line).unwrap();
        if line.is_empty() {
            continue;
        }
        let response: serde_json::Value = serde_json::from_str(&line).unwrap();
        if response["type"] == "output" {
            let bytes: Vec<u8> = response["bytes"]
                .as_array()
                .unwrap()
                .iter()
                .map(|byte| byte.as_u64().unwrap() as u8)
                .collect();
            output.push_str(&String::from_utf8_lossy(&bytes));
        }
    }
    assert!(output.contains(&expected), "{output}");
    writeln!(stream, "{{\"type\":\"detach\"}}").unwrap();
    drop(stream);

    successful_output(environment.run(
        ["remote", "integration-host", "kill", &new_id.to_string()],
        false,
    ));
}

#[test]
fn daemon_restart_keeps_pty_alive_and_accepts_input() {
    let environment = TestEnvironment::new();
    let cwd = environment.root.to_string_lossy().into_owned();
    let create = successful_output_for(
        environment.run(
            [
            "remote",
            "integration-host",
            "new",
            "--cwd",
            &cwd,
            "--title",
            "restart recovery",
            "--",
            "/bin/sh",
            "-c",
            "stty raw -echo; printf 'restart-history-marker'; IFS= read -r first; printf 'restart-input-before:%s' \"$first\"; IFS= read -r second; printf 'restart-input-after:%s' \"$second\"; exec /bin/sleep 30",
            ],
            false,
        ),
        "remote new",
    );
    let session_id = create
        .split_whitespace()
        .find_map(|word| word.parse::<i64>().ok())
        .expect("el cliente no imprimió el ID de sesión");
    let archive_dir = environment.data_dir.join("daemon-sessions");
    let archive_file = archive_dir.join(format!("{session_id}.json"));
    assert_eq!(
        fs::metadata(&archive_dir).unwrap().permissions().mode() & 0o777,
        0o700
    );
    assert_eq!(
        fs::metadata(&archive_file).unwrap().permissions().mode() & 0o777,
        0o600
    );
    std::thread::sleep(Duration::from_millis(150));

    let mut before_stream =
        UnixStream::connect(environment.data_dir.join("daemon-keeper.sock")).unwrap();
    before_stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut before_reader = BufReader::new(before_stream.try_clone().unwrap());
    writeln!(before_stream, "{{\"type\":\"attach\",\"id\":{session_id}}}").unwrap();
    let mut line = String::new();
    before_reader.read_line(&mut line).unwrap();
    let attached: serde_json::Value = serde_json::from_str(&line).unwrap();
    assert_eq!(attached["type"], "attached", "{attached}");
    assert_eq!(attached["exit_code"], serde_json::Value::Null, "{attached}");
    assert_eq!(attached["interrupted"], false, "{attached}");

    writeln!(
        before_stream,
        "{{\"type\":\"input\",\"id\":{session_id},\"bytes\":[98,101,102,111,114,101,10]}}"
    )
    .unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut before_output = String::new();
    while Instant::now() < deadline && !before_output.contains("restart-input-before:before") {
        line.clear();
        before_reader.read_line(&mut line).unwrap();
        if line.is_empty() {
            continue;
        }
        let response: serde_json::Value = serde_json::from_str(&line).unwrap();
        if response["type"] == "output" {
            let bytes: Vec<u8> = response["bytes"]
                .as_array()
                .unwrap()
                .iter()
                .map(|byte| byte.as_u64().unwrap() as u8)
                .collect();
            before_output.push_str(&String::from_utf8_lossy(&bytes));
        }
    }
    assert!(
        before_output.contains("restart-input-before:before"),
        "entrada antes del reinicio: {before_output:?}; daemon trace: {}",
        fs::read_to_string(environment.data_dir.join("daemon-test-trace.log"))
            .unwrap_or_else(|error| format!("error leyendo trazas: {error}"))
    );
    writeln!(before_stream, "{{\"type\":\"detach\"}}").unwrap();
    drop(before_stream);

    successful_output_for(environment.run(["daemon", "stop"], false), "daemon stop");
    successful_output_for(environment.run(["daemon", "start"], false), "daemon start");

    let listed = successful_output_for(
        environment.run(["remote", "integration-host", "list"], false),
        "remote list",
    );
    assert!(
        listed.contains(&format!("{session_id} | activa | restart recovery")),
        "{listed}"
    );

    let mut stream = UnixStream::connect(environment.data_dir.join("daemon-keeper.sock")).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    writeln!(stream, "{{\"type\":\"attach\",\"id\":{session_id}}}").unwrap();
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    let attached: serde_json::Value = serde_json::from_str(&line).unwrap();
    assert_eq!(attached["type"], "attached", "{attached}");
    assert_eq!(attached["exit_code"], serde_json::Value::Null);
    assert_eq!(attached["interrupted"], false);
    let replay: Vec<u8> = attached["replay"]
        .as_array()
        .unwrap()
        .iter()
        .map(|byte| byte.as_u64().unwrap() as u8)
        .collect();
    assert!(
        String::from_utf8_lossy(&replay).contains("restart-history-marker"),
        "{}",
        String::from_utf8_lossy(&replay)
    );

    writeln!(
        stream,
        "{{\"type\":\"input\",\"id\":{session_id},\"bytes\":[114,101,115,117,109,101,10]}}"
    )
    .unwrap();
    let deadline = Instant::now() + Duration::from_secs(3);
    let mut output = String::new();
    while Instant::now() < deadline {
        line.clear();
        reader.read_line(&mut line).unwrap();
        if line.is_empty() {
            continue;
        }
        let response: serde_json::Value = serde_json::from_str(&line).unwrap();
        if response["type"] == "error" {
            panic!("el daemon rechazó la entrada tras reiniciar: {response}");
        }
        if response["type"] == "exited" {
            panic!("la sesión terminó antes de responder: {response}");
        }
        if response["type"] == "output" {
            let bytes: Vec<u8> = response["bytes"]
                .as_array()
                .unwrap()
                .iter()
                .map(|byte| byte.as_u64().unwrap() as u8)
                .collect();
            output.push_str(&String::from_utf8_lossy(&bytes));
            if output.contains("restart-input-after:resume") {
                break;
            }
        }
    }
    assert!(
        output.contains("restart-input-after:resume"),
        "salida recibida: {output:?}; archivo de sesión: {}; daemon trace: {}",
        fs::read_to_string(&archive_file)
            .unwrap_or_else(|error| format!("error leyendo archivo: {error}")),
        fs::read_to_string(environment.data_dir.join("daemon-test-trace.log"))
            .unwrap_or_else(|error| format!("error leyendo trazas: {error}"))
    );
    writeln!(stream, "{{\"type\":\"detach\"}}").unwrap();
    drop(stream);

    successful_output(environment.run(
        [
            "remote",
            "integration-host",
            "kill",
            &session_id.to_string(),
        ],
        false,
    ));
    let listed = successful_output(environment.run(["remote", "integration-host", "list"], false));
    assert!(
        listed.contains(&format!("{session_id} | finalizada:")),
        "{listed}"
    );
}
