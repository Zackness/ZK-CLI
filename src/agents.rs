//! Catálogo de agentes. El chat que ves es el de zk; por debajo corre el CLI
//! real (Claude Code, Codex, Gemini, Junie) con tu PATH y tu suscripción.
//! Si el comando no está instalado, el IDE no lo lanza a ciegas: explica cómo
//! instalarlo y, si confirmas, lo instala en una terminal.

use std::io::Read;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

pub struct Preset {
    pub name: &'static str,
    /// Comando que se escribe en el shell (vacío = solo shell).
    pub command: &'static str,
    pub desc: &'static str,
    /// Instalador oficial. Se ejecuta en tu terminal, a la vista, solo si confirmas.
    pub install: &'static str,
    pub install_note: &'static str,
}

pub const PRESETS: &[Preset] = &[
    Preset {
        name: "Claude Code",
        command: "claude",
        desc: "Anthropic",
        install: "curl -fsSL https://claude.ai/install.sh | bash",
        install_note: "También: npm install -g @anthropic-ai/claude-code   (sin sudo)",
    },
    Preset {
        name: "Codex",
        command: "codex",
        desc: "OpenAI",
        install: "curl -fsSL https://chatgpt.com/codex/install.sh | sh",
        install_note: "También: npm install -g @openai/codex",
    },
    Preset {
        name: "Gemini CLI",
        command: "gemini",
        desc: "Google",
        install: "npm install -g @google/gemini-cli",
        install_note: "Hace falta Node.js 20 o más. También: brew install gemini-cli",
    },
    Preset {
        name: "Junie",
        command: "junie",
        desc: "JetBrains",
        install: "curl -fsSL https://junie.jetbrains.com/install.sh | bash",
        install_note: "Después entra con tu cuenta de JetBrains o una API key",
    },
    Preset {
        name: "Shell",
        command: "",
        desc: "terminal vacía: el agente o modelo local que quieras",
        install: "",
        install_note: "",
    },
];

fn valid_cmd(cmd: &str) -> bool {
    !cmd.is_empty()
        && cmd
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.')
}

/// ¿El shell de login del usuario encuentra `cmd`? También mira los sitios
/// habituales (`~/.local/bin`, Cargo) por si el perfil no es interactivo.
pub fn is_installed(cmd: &str) -> bool {
    if !valid_cmd(cmd) {
        return false;
    }
    shell_has(cmd) || well_known_bin(cmd)
}

fn shell_has(cmd: &str) -> bool {
    let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/bash".into());
    let mut child = match Command::new(shell)
        .args(["-lc", &format!("command -v {cmd}")])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(c) => c,
        Err(_) => return false,
    };
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.success(),
            Ok(None) if start.elapsed() < Duration::from_millis(1500) => {
                thread::sleep(Duration::from_millis(20));
            }
            _ => {
                let _ = child.kill();
                return false;
            }
        }
    }
}

fn well_known_dirs() -> Vec<PathBuf> {
    let mut dirs = vec![PathBuf::from("/usr/local/bin"), PathBuf::from("/usr/bin")];
    if let Some(home) = std::env::var_os("HOME") {
        let home = PathBuf::from(home);
        dirs.push(home.join(".local/bin"));
        dirs.push(home.join(".cargo/bin"));
    }
    dirs
}

fn well_known_bin(cmd: &str) -> bool {
    well_known_dirs().into_iter().any(|d| d.join(cmd).is_file())
}

/// Ruta del ejecutable, con el PATH del shell de login (nvm, cargo, etc.).
pub fn resolve_bin(cmd: &str) -> String {
    if !valid_cmd(cmd) {
        return cmd.to_string();
    }
    if let Some(path) = command_path(cmd) {
        return path;
    }
    for dir in well_known_dirs() {
        let path = dir.join(cmd);
        if path.is_file() {
            return path.to_string_lossy().into_owned();
        }
    }
    cmd.to_string()
}

fn command_path(cmd: &str) -> Option<String> {
    let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/bash".into());
    let mut child = Command::new(shell)
        .args(["-lc", &format!("command -v {cmd}")])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => {
                let mut out = String::new();
                if let Some(mut stdout) = child.stdout.take() {
                    let _ = stdout.read_to_string(&mut out);
                }
                let line = out.lines().next().unwrap_or("").trim();
                if line.starts_with('/') {
                    return Some(line.to_string());
                }
                return None;
            }
            Ok(Some(_)) => return None,
            Ok(None) if start.elapsed() < Duration::from_millis(1500) => {
                thread::sleep(Duration::from_millis(20));
            }
            _ => {
                let _ = child.kill();
                return None;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_a_real_command_and_ignores_a_fake_one() {
        assert!(is_installed("sh"));
        assert!(!is_installed("zk-bin-que-no-existe-en-ningun-sitio"));
        assert!(!is_installed(""));
        assert!(!is_installed("rm -rf /"));
    }
}
