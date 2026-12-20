use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

const MAX_COMMANDS: usize = 16;
const MAX_OUTPUT_BYTES: usize = 16 * 1024;
const DEFAULT_TIMEOUT_SECONDS: u64 = 600;
const MAX_TIMEOUT_SECONDS: u64 = 86_400;

#[derive(Clone, Debug, Deserialize)]
pub struct Config {
    #[serde(default)]
    pub commands: Vec<Vec<String>>,
    #[serde(default)]
    pub require_approval: bool,
    #[serde(default = "default_timeout_seconds")]
    pub timeout_seconds: u64,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            commands: Vec::new(),
            require_approval: false,
            timeout_seconds: DEFAULT_TIMEOUT_SECONDS,
        }
    }
}

fn default_timeout_seconds() -> u64 {
    DEFAULT_TIMEOUT_SECONDS
}

impl Config {
    pub fn path(root: &Path) -> PathBuf {
        root.join(".zk/validation.json")
    }

    pub fn load(root: &Path) -> Result<Self, String> {
        let path = Self::path(root);
        let contents = match std::fs::read_to_string(&path) {
            Ok(contents) => contents,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Self::default())
            }
            Err(error) => return Err(format!("{}: {error}", path.display())),
        };
        let config: Self = serde_json::from_str(&contents)
            .map_err(|error| format!("{}: {error}", path.display()))?;
        if config.commands.len() > MAX_COMMANDS {
            return Err(format!("máximo {MAX_COMMANDS} comandos de validación"));
        }
        if !(1..=MAX_TIMEOUT_SECONDS).contains(&config.timeout_seconds) {
            return Err(format!(
                "timeout_seconds debe estar entre 1 y {MAX_TIMEOUT_SECONDS}"
            ));
        }
        for command in &config.commands {
            if command.is_empty() || command[0].trim().is_empty() {
                return Err("cada comando de validación debe incluir un ejecutable".into());
            }
        }
        Ok(config)
    }

    pub fn requires_approval(&self) -> bool {
        self.require_approval || self.commands.is_empty()
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CheckResult {
    pub command: Vec<String>,
    pub exit_code: Option<i32>,
    pub passed: bool,
    #[serde(default)]
    pub timed_out: bool,
    pub output: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Report {
    pub checks: Vec<CheckResult>,
}

impl Report {
    pub fn passed(&self) -> bool {
        self.checks.iter().all(|check| check.passed)
    }

    pub fn failure_summary(&self) -> String {
        self.checks
            .iter()
            .filter(|check| !check.passed)
            .map(|check| {
                let command = check.command.join(" ");
                let code = check
                    .exit_code
                    .map(|code| code.to_string())
                    .unwrap_or_else(|| "sin código de salida".into());
                let timeout = if check.timed_out {
                    " (tiempo límite excedido)"
                } else {
                    ""
                };
                format!("{command} (código {code}){timeout}\n{}", check.output)
            })
            .collect::<Vec<_>>()
            .join("\n\n")
    }
}

pub fn execute(root: &Path, config: &Config) -> Report {
    let checks = config
        .commands
        .iter()
        .map(|argv| execute_command(root, argv, config.timeout_seconds))
        .collect();
    Report { checks }
}

fn execute_command(root: &Path, argv: &[String], timeout_seconds: u64) -> CheckResult {
    let mut command = Command::new(&argv[0]);
    command
        .args(&argv[1..])
        .current_dir(root)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }

    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) => {
            return CheckResult {
                command: argv.to_vec(),
                exit_code: None,
                passed: false,
                timed_out: false,
                output: format!("No se pudo ejecutar el comando: {error}"),
            }
        }
    };
    let stdout = child.stdout.take().expect("stdout configurado como pipe");
    let stderr = child.stderr.take().expect("stderr configurado como pipe");
    let (stdout_tx, stdout_rx) = mpsc::channel();
    let (stderr_tx, stderr_rx) = mpsc::channel();
    thread::spawn(move || {
        let _ = stdout_tx.send(read_pipe(stdout));
    });
    thread::spawn(move || {
        let _ = stderr_tx.send(read_pipe(stderr));
    });

    let deadline = Instant::now() + Duration::from_secs(timeout_seconds);
    let mut timed_out = false;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if Instant::now() >= deadline => {
                timed_out = true;
                terminate(&mut child);
                break child.wait().ok();
            }
            Ok(None) => thread::sleep(Duration::from_millis(20)),
            Err(_) => {
                terminate(&mut child);
                break child.wait().ok();
            }
        }
    };

    let mut output =
        match stdout_rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            Ok(output) => output,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                timed_out = true;
                terminate(&mut child);
                stdout_rx.recv().unwrap_or_default()
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => String::new(),
        };
    let stderr = match stderr_rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
        Ok(output) => output,
        Err(mpsc::RecvTimeoutError::Timeout) => {
            timed_out = true;
            terminate(&mut child);
            stderr_rx.recv().unwrap_or_default()
        }
        Err(mpsc::RecvTimeoutError::Disconnected) => String::new(),
    };
    if !stderr.is_empty() {
        if !output.is_empty() && !output.ends_with('\n') {
            output.push('\n');
        }
        output.push_str(&stderr);
    }
    let output = if timed_out {
        format!(
            "Tiempo límite de {} s excedido; se detuvo el proceso.\n{}",
            timeout_seconds, output
        )
    } else {
        output
    };
    let passed = !timed_out && status.is_some_and(|status| status.success());

    CheckResult {
        command: argv.to_vec(),
        exit_code: status.and_then(|status| status.code()),
        passed,
        timed_out,
        output: limit_output(&output),
    }
}

fn read_pipe(mut pipe: impl Read) -> String {
    let mut output = Vec::new();
    let _ = pipe.read_to_end(&mut output);
    String::from_utf8_lossy(&output).into_owned()
}

fn terminate(child: &mut Child) {
    #[cfg(unix)]
    unsafe {
        libc::kill(-(child.id() as i32), libc::SIGKILL);
    }
    let _ = child.kill();
    let _ = child.wait();
}

fn limit_output(output: &str) -> String {
    if output.len() <= MAX_OUTPUT_BYTES {
        return output.to_owned();
    }
    let mut end = MAX_OUTPUT_BYTES;
    while !output.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}\n[ salida truncada ]", &output[..end])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_commands_and_requires_approval_without_checks() {
        let root =
            std::env::temp_dir().join(format!("zk-validation-config-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join(".zk")).unwrap();

        let default = Config::load(&root).unwrap();
        assert!(default.requires_approval());
        assert_eq!(default.timeout_seconds, DEFAULT_TIMEOUT_SECONDS);

        std::fs::write(
            Config::path(&root),
            r#"{"commands":[["cargo","test"]],"require_approval":false,"timeout_seconds":30}"#,
        )
        .unwrap();
        let configured = Config::load(&root).unwrap();
        assert_eq!(configured.commands, vec![vec!["cargo", "test"]]);
        assert!(!configured.requires_approval());
        assert_eq!(configured.timeout_seconds, 30);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn executes_each_argv_and_retains_output_and_exit_code() {
        let root = std::env::temp_dir().join(format!("zk-validation-run-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let config = Config {
            commands: vec![
                vec!["sh".into(), "-c".into(), "printf validado".into()],
                vec!["sh".into(), "-c".into(), "printf fallo; exit 7".into()],
            ],
            require_approval: false,
            timeout_seconds: 10,
        };

        let report = execute(&root, &config);
        assert!(!report.passed());
        assert_eq!(report.checks[0].exit_code, Some(0));
        assert!(!report.checks[0].timed_out);
        assert_eq!(report.checks[0].output, "validado");
        assert_eq!(report.checks[1].exit_code, Some(7));
        assert!(report.failure_summary().contains("fallo"));
        let _ = std::fs::remove_dir_all(root);
    }

    #[cfg(unix)]
    #[test]
    fn stops_a_command_and_its_process_group_when_timeout_expires() {
        let root =
            std::env::temp_dir().join(format!("zk-validation-timeout-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let config = Config {
            commands: vec![vec![
                "sh".into(),
                "-c".into(),
                "printf iniciado; sleep 10".into(),
            ]],
            require_approval: false,
            timeout_seconds: 1,
        };

        let started = Instant::now();
        let report = execute(&root, &config);

        assert!(started.elapsed() < Duration::from_secs(5));
        assert!(!report.passed());
        assert!(report.checks[0].timed_out);
        assert!(report.checks[0].output.contains("Tiempo límite de 1 s"));
        assert!(report.failure_summary().contains("tiempo límite excedido"));
        let _ = std::fs::remove_dir_all(root);
    }

    #[cfg(unix)]
    #[test]
    fn timeout_also_covers_background_processes_that_keep_output_open() {
        let root =
            std::env::temp_dir().join(format!("zk-validation-background-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let config = Config {
            commands: vec![vec!["sh".into(), "-c".into(), "sleep 10 &".into()]],
            require_approval: false,
            timeout_seconds: 1,
        };

        let started = Instant::now();
        let report = execute(&root, &config);

        assert!(started.elapsed() < Duration::from_secs(5));
        assert!(!report.passed());
        assert!(report.checks[0].timed_out);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn rejects_empty_or_excessive_command_lists() {
        let root =
            std::env::temp_dir().join(format!("zk-validation-invalid-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join(".zk")).unwrap();
        std::fs::write(Config::path(&root), r#"{"commands":[[]]}"#).unwrap();
        assert!(Config::load(&root).is_err());
        std::fs::write(Config::path(&root), r#"{"timeout_seconds":0}"#).unwrap();
        assert!(Config::load(&root).is_err());
        let _ = std::fs::remove_dir_all(root);
    }
}
