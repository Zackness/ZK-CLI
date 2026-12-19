use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use serde::Deserialize;

const MANIFEST: &str = "herdr-plugin.toml";

#[derive(Clone, Debug, Deserialize)]
pub struct Manifest {
    pub id: String,
    pub name: String,
    pub version: String,
    pub min_herdr_version: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub platforms: Vec<String>,
    #[serde(default)]
    pub build: Vec<CommandSpec>,
    #[serde(default)]
    pub startup: Vec<CommandSpec>,
    #[serde(default)]
    pub actions: Vec<CommandSpec>,
    #[serde(default)]
    pub events: Vec<CommandSpec>,
    #[serde(default)]
    pub panes: Vec<CommandSpec>,
    #[serde(default)]
    pub link_handlers: Vec<LinkHandler>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct CommandSpec {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub on: String,
    #[serde(default)]
    pub command: Vec<String>,
    #[serde(default)]
    pub contexts: Vec<String>,
    #[serde(default)]
    pub placement: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct LinkHandler {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub action: String,
    #[serde(default)]
    pub pattern: String,
}

#[derive(Clone, Debug)]
pub struct Plugin {
    pub root: PathBuf,
    pub manifest: Manifest,
}

#[derive(Clone, Debug)]
pub struct PluginCommand {
    pub plugin_id: String,
    pub plugin_name: String,
    pub plugin_root: PathBuf,
    pub category: String,
    pub title: String,
    pub description: String,
    pub id: String,
    pub contexts: Vec<String>,
    pub command: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PluginPage {
    Plugins,
    Entries,
    Input(PluginInput),
    Confirm,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PluginInput {
    Github,
    Link,
}

pub struct PluginUi {
    pub page: PluginPage,
    pub plugins: Vec<Plugin>,
    pub plugin_sel: usize,
    pub entry_sel: usize,
    pub input: String,
    pub message: String,
    pub loading: bool,
    pub pending: Option<PluginCommand>,
}

impl PluginUi {
    pub fn new() -> Self {
        Self {
            page: PluginPage::Plugins,
            plugins: discover(),
            plugin_sel: 0,
            entry_sel: 0,
            input: String::new(),
            message: String::new(),
            loading: false,
            pending: None,
        }
    }

    pub fn entries(&self) -> Vec<PluginCommand> {
        self.plugins
            .get(self.plugin_sel)
            .map(plugin_commands)
            .unwrap_or_default()
    }
}

pub fn plugin_dir() -> PathBuf {
    crate::persist::data_dir().join("plugins")
}

pub fn load_manifest(path: &Path) -> Result<Plugin, String> {
    let path = if path.is_dir() {
        path.join(MANIFEST)
    } else {
        path.to_path_buf()
    };
    let text = std::fs::read_to_string(&path)
        .map_err(|e| format!("no se pudo leer {}: {e}", path.display()))?;
    let manifest: Manifest =
        toml::from_str(&text).map_err(|e| format!("manifiesto inválido: {e}"))?;
    validate_manifest(&manifest)?;
    let root = path
        .parent()
        .ok_or_else(|| "el manifiesto no tiene carpeta raíz".to_string())?;
    Ok(Plugin {
        root: std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf()),
        manifest,
    })
}

fn validate_manifest(manifest: &Manifest) -> Result<(), String> {
    if manifest.id.is_empty()
        || !manifest
            .id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".:_-".contains(&b))
    {
        return Err("id de plugin inválido".into());
    }
    if manifest.name.trim().is_empty()
        || manifest.version.trim().is_empty()
        || manifest.min_herdr_version.trim().is_empty()
    {
        return Err("el manifiesto requiere name, version y min_herdr_version".into());
    }
    let platform = if cfg!(target_os = "windows") {
        "windows"
    } else if cfg!(target_os = "macos") {
        "macos"
    } else if cfg!(target_os = "linux") {
        "linux"
    } else {
        ""
    };
    if !platform.is_empty()
        && !manifest.platforms.is_empty()
        && !manifest.platforms.iter().any(|p| p == platform)
    {
        return Err(format!("el plugin no declara soporte para {platform}"));
    }
    for entry in manifest
        .build
        .iter()
        .chain(&manifest.startup)
        .chain(&manifest.actions)
        .chain(&manifest.events)
        .chain(&manifest.panes)
    {
        if entry.command.is_empty() || entry.command[0].is_empty() {
            return Err("cada comando de plugin debe incluir un argv no vacío".into());
        }
    }
    Ok(())
}

pub fn discover() -> Vec<Plugin> {
    let mut roots = vec![plugin_dir()];
    roots.extend(load_links());
    let mut plugins = Vec::new();
    for root in roots {
        if let Ok(plugin) = load_manifest(&root) {
            plugins.push(plugin);
            continue;
        }
        let Ok(entries) = std::fs::read_dir(root) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            if let Ok(plugin) = load_manifest(&path) {
                plugins.push(plugin);
            }
        }
    }
    plugins.sort_by(|a, b| {
        a.manifest
            .name
            .to_lowercase()
            .cmp(&b.manifest.name.to_lowercase())
    });
    let mut ids = std::collections::HashSet::new();
    plugins.retain(|p| ids.insert(p.manifest.id.clone()));
    plugins
}

fn links_path() -> PathBuf {
    crate::persist::data_dir().join("plugin-links.json")
}

fn load_links() -> Vec<PathBuf> {
    std::fs::read(links_path())
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

fn save_links(links: &[PathBuf]) -> Result<(), String> {
    let path = links_path();
    std::fs::create_dir_all(path.parent().unwrap_or_else(|| Path::new(".")))
        .map_err(|e| format!("no se pudo crear el directorio de plugins: {e}"))?;
    let data = serde_json::to_vec_pretty(links).map_err(|e| e.to_string())?;
    std::fs::write(path, data).map_err(|e| format!("no se pudo guardar el registro: {e}"))
}

pub fn link_local(path: &Path) -> Result<Plugin, String> {
    let plugin = load_manifest(path)?;
    let mut links = load_links();
    if links.iter().any(|p| p == &plugin.root) {
        return Err("esa carpeta ya está vinculada".into());
    }
    if discover()
        .iter()
        .any(|p| p.manifest.id == plugin.manifest.id)
    {
        return Err(format!("ya existe un plugin con id {}", plugin.manifest.id));
    }
    links.push(plugin.root.clone());
    save_links(&links)?;
    Ok(plugin)
}

pub fn install_github(source: &str) -> Result<Plugin, String> {
    let parts: Vec<&str> = source.trim().split('/').collect();
    if parts.len() < 2 || parts.iter().any(|p| !safe_segment(p)) {
        return Err("usa owner/repo o owner/repo/subdirectorio (solo GitHub)".into());
    }
    let (owner, repo) = (parts[0], parts[1]);
    let subdir = &parts[2..];
    let base = plugin_dir();
    std::fs::create_dir_all(&base)
        .map_err(|e| format!("no se pudo crear la carpeta de plugins: {e}"))?;

    static NEXT: AtomicU64 = AtomicU64::new(0);
    let temp = base.join(format!(
        ".install-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let url = format!("https://github.com/{owner}/{repo}.git");
    let output = Command::new("git")
        .args(["clone", "--depth", "1", "--"])
        .arg(&url)
        .arg(&temp)
        .output()
        .map_err(|e| format!("no se pudo ejecutar git: {e}"))?;
    if !output.status.success() {
        let _ = std::fs::remove_dir_all(&temp);
        let message = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        return Err(if message.is_empty() {
            "git clone falló".into()
        } else {
            message
        });
    }

    let mut plugin_root = temp.clone();
    for part in subdir {
        plugin_root.push(part);
    }
    let plugin = match load_manifest(&plugin_root) {
        Ok(plugin) => plugin,
        Err(e) => {
            let _ = std::fs::remove_dir_all(&temp);
            return Err(e);
        }
    };
    if discover()
        .iter()
        .any(|p| p.manifest.id == plugin.manifest.id)
    {
        let _ = std::fs::remove_dir_all(&temp);
        return Err(format!("ya existe un plugin con id {}", plugin.manifest.id));
    }

    let dest = base.join(storage_key(&plugin.manifest.id));
    if dest.exists() {
        let _ = std::fs::remove_dir_all(&temp);
        return Err(format!("ya existe {}", dest.display()));
    }
    let result = if subdir.is_empty() {
        std::fs::rename(&temp, &dest)
    } else {
        std::fs::rename(&plugin_root, &dest).map(|()| {
            let _ = std::fs::remove_dir_all(&temp);
        })
    };
    if let Err(e) = result {
        let _ = std::fs::remove_dir_all(&temp);
        return Err(format!("no se pudo guardar el plugin instalado: {e}"));
    }
    load_manifest(&dest)
}

fn safe_segment(segment: &str) -> bool {
    !segment.is_empty()
        && segment != "."
        && segment != ".."
        && segment
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

fn storage_key(id: &str) -> String {
    id.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

pub fn plugin_commands(plugin: &Plugin) -> Vec<PluginCommand> {
    let m = &plugin.manifest;
    let mut entries = Vec::new();
    let mut append = |category: &str, specs: &[CommandSpec]| {
        for (index, spec) in specs.iter().enumerate() {
            let fallback = match category {
                "evento" => format!("Evento: {}", spec.on),
                _ => format!("{} {}", category, index + 1),
            };
            entries.push(PluginCommand {
                plugin_id: m.id.clone(),
                plugin_name: m.name.clone(),
                plugin_root: plugin.root.clone(),
                category: category.to_owned(),
                title: if spec.title.is_empty() {
                    if spec.id.is_empty() {
                        fallback
                    } else {
                        spec.id.clone()
                    }
                } else {
                    spec.title.clone()
                },
                description: spec.description.clone(),
                id: if spec.id.is_empty() {
                    spec.on.clone()
                } else {
                    spec.id.clone()
                },
                contexts: spec.contexts.clone(),
                command: spec.command.clone(),
            });
        }
    };
    append("acción", &m.actions);
    append("pane", &m.panes);
    append("build", &m.build);
    append("startup", &m.startup);
    append("evento", &m.events);
    entries
}

#[cfg(test)]
mod tests {
    use super::*;

    const BROWSER_MANIFEST: &str = r#"
id = "herdr-web-browser"
name = "Herdr Web Browser"
version = "1.10.1"
min_herdr_version = "0.9.0"
platforms = ["linux", "macos", "windows"]

[[build]]
command = ["cargo", "build", "--release"]

[[panes]]
id = "browser"
title = "Browser"
placement = "split"
command = ["./target/release/herdr-web-browser", "pane"]

[[actions]]
id = "open"
title = "Browser: open"
command = ["./target/release/herdr-web-browser", "start", "--pane"]
"#;

    #[test]
    fn reads_herdr_manifest_actions_build_and_panes() {
        let manifest: Manifest = toml::from_str(BROWSER_MANIFEST).unwrap();
        validate_manifest(&manifest).unwrap();
        assert_eq!(manifest.id, "herdr-web-browser");
        assert_eq!(
            manifest.actions[0].command,
            ["./target/release/herdr-web-browser", "start", "--pane"]
        );
        assert_eq!(manifest.panes[0].placement, "split");
        assert_eq!(manifest.build[0].command, ["cargo", "build", "--release"]);
    }

    #[test]
    fn reads_startup_events_and_link_handlers_from_herdr_manifests() {
        let text = format!(
            "{BROWSER_MANIFEST}\n\
             [[startup]]\n\
             command = [\"./target/release/herdr-web-browser\", \"startup\"]\n\
             [[events]]\n\
             on = \"pane.closed\"\n\
             command = [\"./target/release/herdr-web-browser\", \"on-pane-closed\"]\n\
             [[link_handlers]]\n\
             id = \"local-dev-server\"\n\
             title = \"Open local link\"\n\
             pattern = \"^https?://localhost\"\n\
             action = \"open-link\"\n"
        );
        let manifest: Manifest = toml::from_str(&text).unwrap();
        validate_manifest(&manifest).unwrap();
        assert_eq!(manifest.startup[0].command[1], "startup");
        assert_eq!(manifest.events[0].on, "pane.closed");
        assert_eq!(manifest.link_handlers[0].action, "open-link");
        assert_eq!(manifest.link_handlers[0].pattern, "^https?://localhost");
    }

    #[test]
    fn rejects_invalid_ids_empty_commands_and_github_traversal() {
        let mut manifest: Manifest = toml::from_str(BROWSER_MANIFEST).unwrap();
        manifest.id = "../outside".into();
        assert!(validate_manifest(&manifest).is_err());
        manifest.id = "valid.plugin".into();
        manifest.actions[0].command.clear();
        assert!(validate_manifest(&manifest).is_err());
        assert!(!safe_segment(".."));
        assert!(!safe_segment("name with spaces"));
        assert!(safe_segment("subdir-name_1"));
    }

    #[test]
    fn converts_manifest_commands_to_entries_without_shell_joining() {
        let manifest: Manifest = toml::from_str(BROWSER_MANIFEST).unwrap();
        let plugin = Plugin {
            root: PathBuf::from("/plugins/browser"),
            manifest,
        };
        let entries = plugin_commands(&plugin);
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[0].category, "acción");
        assert_eq!(entries[0].command[1], "start");
    }
}
