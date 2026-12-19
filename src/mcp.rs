use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::{json, Value};

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
pub struct Config {
    #[serde(default, rename = "mcpServers")]
    servers: BTreeMap<String, Server>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct Server {
    command: String,
    #[serde(default)]
    args: Vec<String>,
    #[serde(default)]
    env: BTreeMap<String, String>,
}

impl Config {
    pub fn path(root: &Path) -> PathBuf {
        root.join(".zk").join("mcp.json")
    }

    pub fn load(root: &Path) -> Result<Self, String> {
        let path = Self::path(root);
        let contents = match std::fs::read_to_string(&path) {
            Ok(contents) => contents,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Self::default())
            }
            Err(error) => return Err(format!("No se pudo leer {}: {error}", path.display())),
        };
        let config: Self = serde_json::from_str(&contents)
            .map_err(|error| format!("{}: {error}", path.display()))?;
        for (name, server) in &config.servers {
            if name.trim().is_empty() {
                return Err("Cada servidor MCP debe tener un nombre".into());
            }
            if server.command.trim().is_empty() {
                return Err(format!("El servidor MCP «{name}» no tiene command"));
            }
        }
        Ok(config)
    }

    pub fn is_empty(&self) -> bool {
        self.servers.is_empty()
    }

    pub fn approval_summary(&self) -> Vec<String> {
        self.servers
            .iter()
            .map(|(name, server)| {
                let mut argv = vec![format!("{:?}", server.command)];
                argv.extend(server.args.iter().map(|arg| format!("{arg:?}")));
                let env = if server.env.is_empty() {
                    String::new()
                } else {
                    format!(
                        " · variables de entorno: {}",
                        server.env.keys().cloned().collect::<Vec<_>>().join(", ")
                    )
                };
                format!("{name}: {}{env}", argv.join(" "))
            })
            .collect()
    }

    pub fn acp_servers(&self, root: &Path) -> Result<Vec<Value>, String> {
        self.servers
            .iter()
            .map(|(name, server)| {
                let command = resolve_command(&server.command, root)
                    .ok_or_else(|| format!("No se encontró el comando MCP «{}»", server.command))?;
                let env: Vec<Value> = server
                    .env
                    .iter()
                    .map(|(name, value)| json!({"name": name, "value": value}))
                    .collect();
                Ok(json!({
                    "name": name,
                    "command": command,
                    "args": server.args,
                    "env": env,
                }))
            })
            .collect()
    }

    pub fn codex_overrides(&self, root: &Path) -> Result<Vec<String>, String> {
        let mut args = Vec::new();
        for (name, server) in &self.servers {
            let command = resolve_command(&server.command, root)
                .ok_or_else(|| format!("No se encontró el comando MCP «{}»", server.command))?;
            let key = toml::Value::String(name.clone()).to_string();
            let mut fields = vec![
                ("command", toml::Value::String(command)),
                (
                    "args",
                    toml::Value::Array(
                        server
                            .args
                            .iter()
                            .cloned()
                            .map(toml::Value::String)
                            .collect(),
                    ),
                ),
            ];
            if !server.env.is_empty() {
                fields.push((
                    "env",
                    toml::Value::Table(
                        server
                            .env
                            .iter()
                            .map(|(name, value)| (name.clone(), toml::Value::String(value.clone())))
                            .collect(),
                    ),
                ));
            }
            for (field, value) in fields {
                args.push("--config".into());
                args.push(format!("mcp_servers.{key}.{field}={value}"));
            }
        }
        Ok(args)
    }
}

fn resolve_command(command: &str, root: &Path) -> Option<String> {
    let path = PathBuf::from(command);
    if path.is_absolute() {
        return path.is_file().then(|| path.to_string_lossy().into_owned());
    }
    if command.contains(std::path::MAIN_SEPARATOR) {
        let full = root.join(path);
        return full
            .canonicalize()
            .ok()
            .map(|p| p.to_string_lossy().into_owned());
    }
    let search = crate::agents::tool_path().or_else(|| std::env::var_os("PATH"))?;
    std::env::split_paths(&search)
        .map(|dir| dir.join(command))
        .find(|candidate| candidate.is_file())
        .and_then(|candidate| candidate.canonicalize().ok())
        .map(|candidate| candidate.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_stdio_servers_and_converts_to_acp_and_codex() {
        let root = std::env::temp_dir().join(format!("zk-mcp-{}", std::process::id()));
        std::fs::create_dir_all(root.join(".zk")).unwrap();
        std::fs::write(
            Config::path(&root),
            r#"{"mcpServers":{"local":{"command":"/bin/echo","args":["hello"],"env":{"TOKEN":"secret"}}}}"#,
        )
        .unwrap();

        let config = Config::load(&root).unwrap();
        let acp = config.acp_servers(&root).unwrap();
        assert_eq!(acp[0]["name"], "local");
        assert_eq!(acp[0]["command"], "/bin/echo");
        assert_eq!(acp[0]["env"][0]["name"], "TOKEN");
        let summary = config.approval_summary().join("\n");
        assert!(summary.contains("TOKEN"));
        assert!(!summary.contains("secret"));
        assert!(config
            .codex_overrides(&root)
            .unwrap()
            .iter()
            .any(|arg| { arg.contains("mcp_servers.\"local\".command") }));

        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn rejects_invalid_mcp_json_and_unresolvable_commands() {
        let root = std::env::temp_dir().join(format!("zk-mcp-invalid-{}", std::process::id()));
        std::fs::create_dir_all(root.join(".zk")).unwrap();
        std::fs::write(Config::path(&root), "not json").unwrap();
        assert!(Config::load(&root).is_err());

        std::fs::write(
            Config::path(&root),
            r#"{"mcpServers":{"missing":{"command":"zk-missing-mcp-command"}}}"#,
        )
        .unwrap();
        let config = Config::load(&root).unwrap();
        assert!(config.acp_servers(&root).is_err());
        std::fs::remove_dir_all(root).unwrap();
    }
}
