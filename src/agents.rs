//! Catálogo de agentes. El chat que ves es el de zk; por debajo corre el CLI
//! real (Claude Code, Codex, Gemini, Junie) con tu PATH y tu suscripción.
//! Si el comando no está instalado, el IDE no lo lanza a ciegas: explica cómo
//! instalarlo y, si confirmas, lo instala en una terminal.

use std::ffi::OsString;
use std::io::Read;
use std::path::{Path, PathBuf};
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
        install: "npm install -g @google/gemini-cli --loglevel=info --no-fund",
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

impl Preset {
    // Solo se usan los comandos fijos del catálogo. No ejecutamos texto del chat.
    pub fn install_script(&self) -> String {
        let mut script = format!(
            "set -e\necho 'Instalando {}…'\necho '$ {}'\n",
            self.name, self.install
        );
        if self.command == "gemini" {
            script.push_str(
                r#"if ! command -v npm >/dev/null || ! command -v node >/dev/null; then
    echo "Faltan npm o Node.js en esta terminal. Instala Node.js y vuelve a intentarlo." >&2
    exit 127
fi
echo "Node $(node --version) · npm $(npm --version)"
if ! node -e 'process.exit(Number(process.versions.node.split(".")[0]) >= 20 ? 0 : 1)'; then
    echo "Gemini requiere Node.js 20 o superior. Activa una versión compatible." >&2
    exit 1
fi
"#,
            );
        }
        script.push_str(self.install);
        script.push_str(&format!(
            "\necho 'Comprobando {}…'\n{} --version\n",
            self.name, self.command
        ));
        script
    }
}

fn valid_cmd(cmd: &str) -> bool {
    !cmd.is_empty()
        && cmd
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.')
}

fn executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    path.metadata()
        .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

// Los shells no interactivos en WSL suelen salir de .bashrc antes de cargar nvm.
fn nvm_dirs(nvm: &Path) -> Vec<PathBuf> {
    let default = std::fs::read_to_string(nvm.join("alias/default")).unwrap_or_default();
    let preferred = default.trim().trim_start_matches('v');
    let mut versions: Vec<_> = std::fs::read_dir(nvm.join("versions/node"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name();
            let version = name.to_str()?.strip_prefix('v')?;
            let numbers = version
                .split('.')
                .map(str::parse::<u32>)
                .collect::<Result<Vec<_>, _>>()
                .ok()?;
            let selected = version == preferred
                || version
                    .strip_prefix(preferred)
                    .is_some_and(|s| s.starts_with('.'));
            Some((selected, numbers, entry.path().join("bin")))
        })
        .collect();
    versions.sort_unstable_by(|a, b| b.cmp(a));
    versions.into_iter().map(|(_, _, dir)| dir).collect()
}

fn search_dirs() -> Vec<PathBuf> {
    let mut dirs: Vec<_> = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .filter(|p| p.is_absolute())
        .collect();
    // npm puede instalar los ejecutables globales fuera del directorio de Node.
    if let Some(prefix) = std::env::var_os("npm_config_prefix")
        .or_else(|| std::env::var_os("NPM_CONFIG_PREFIX"))
        .map(PathBuf::from)
        .filter(|dir| dir.is_absolute())
    {
        dirs.push(prefix.join("bin"));
    }
    if let Some(home) = std::env::var_os("HOME") {
        let home = PathBuf::from(home);
        dirs.extend([
            home.join(".local/bin"),
            home.join(".cargo/bin"),
            home.join(".npm-global/bin"),
        ]);
        let nvm = std::env::var_os("NVM_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".nvm"));
        dirs.extend(nvm_dirs(&nvm));
        let fnm = std::env::var_os("FNM_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".local/share/fnm"));
        dirs.push(fnm.join("aliases/default/bin"));
    }
    dirs.extend([PathBuf::from("/usr/local/bin"), PathBuf::from("/usr/bin")]);
    dirs
}

fn find_bin(cmd: &str, dirs: &[PathBuf]) -> Option<PathBuf> {
    if !valid_cmd(cmd) {
        return None;
    }
    dirs.iter()
        .map(|d| d.join(cmd))
        .find(|p| executable(p))
        .or_else(|| {
            command_path(cmd)
                .map(PathBuf::from)
                .filter(|p| executable(p))
        })
}

pub fn is_installed(cmd: &str) -> bool {
    find_bin(cmd, &search_dirs()).is_some()
}

pub fn tool_path() -> Option<OsString> {
    std::env::join_paths(search_dirs()).ok()
}

/// Conserva el enlace de npm y pone a su lado el node de la misma versión.
pub fn command(cmd: &str) -> Command {
    let mut dirs = search_dirs();
    let bin = find_bin(cmd, &dirs).unwrap_or_else(|| PathBuf::from(cmd));
    if let Some(dir) = bin.parent().filter(|d| d.is_absolute()) {
        dirs.insert(0, dir.to_owned());
    }
    let mut command = Command::new(bin);
    if let Ok(path) = std::env::join_paths(dirs) {
        command.env("PATH", path);
    }
    command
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
                let line = out.lines().last().unwrap_or("").trim();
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
                let _ = child.wait();
                return None;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_gemini_with_its_node_even_outside_the_active_version() {
        let root =
            std::env::temp_dir().join(format!("zk-nvm-{}", crate::persist::new_session_id()));
        std::fs::create_dir_all(root.join("alias")).unwrap();
        std::fs::write(root.join("alias/default"), "20\n").unwrap();
        for version in ["22.1.0", "20.9.0", "20.10.0"] {
            std::fs::create_dir_all(root.join("versions/node").join(format!("v{version}/bin")))
                .unwrap();
        }
        let dirs = nvm_dirs(&root);
        assert!(dirs[0].ends_with("v20.10.0/bin"));
        assert!(dirs[1].ends_with("v20.9.0/bin"));
        let bin = dirs[2].join("gemini");
        std::os::unix::fs::symlink("/bin/sh", &bin).unwrap();
        assert_eq!(find_bin("gemini", &dirs), Some(bin));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn detects_a_real_command_and_ignores_a_fake_one() {
        assert!(is_installed("sh"));
        assert!(!is_installed("zk-bin-que-no-existe-en-ningun-sitio"));
        assert!(!is_installed(""));
        assert!(!is_installed("rm -rf /"));
    }
}
