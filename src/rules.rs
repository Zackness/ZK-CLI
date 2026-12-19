//! Reglas del proyecto en un solo archivo: `ZK.md` en la raíz.
//!
//! zk-terminal las entrega a cualquier agente al empezar cada chat, y puede
//! generar AGENTS.md, CLAUDE.md y GEMINI.md a partir de ellas.

use std::path::Path;

pub const FILE: &str = "ZK.md";
const MAX: usize = 20_000;
pub const MARK: &str =
    "<!-- Generado por zk-terminal desde ZK.md. Edita ZK.md, no este archivo. -->";
const AGENT_FILES: [&str; 3] = ["AGENTS.md", "CLAUDE.md", "GEMINI.md"];

pub const TEMPLATE: &str = "# Reglas del proyecto

Estas reglas se entregan a cualquier agente (Junie, Codex, Claude, Gemini) al empezar un chat en zk-terminal.

## Qué es este proyecto
-

## Cómo trabajar aquí
- Lee `.zk/INDEX.md` antes de recorrer el repo.
- Ejecuta los tests antes de dar algo por terminado.

## Qué no hacer
- No subas cambios (push) ni despliegues sin que lo pida.
";

/// Texto de las reglas, si hay `ZK.md` con contenido.
pub fn read(root: &Path) -> Option<String> {
    let text = std::fs::read_to_string(root.join(FILE)).ok()?;
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    Some(text.chars().take(MAX).collect())
}

/// Antepone las reglas al primer mensaje de un chat.
pub fn with_rules(root: &Path, text: &str) -> String {
    match read(root) {
        Some(r) => format!("Reglas del proyecto ({FILE}). Síguelas durante toda la conversación:\n\n{r}\n\n---\n\n{text}"),
        None => text.to_owned(),
    }
}

/// Escribe AGENTS.md, CLAUDE.md y GEMINI.md desde ZK.md. Solo pisa archivos que
/// no existen, que generó zk-terminal o que son el aviso automático del índice.
/// Devuelve (escritos, respetados por tener contenido propio).
pub fn sync(root: &Path) -> Result<(Vec<&'static str>, Vec<&'static str>), String> {
    let rules = read(root).ok_or_else(|| format!("No hay {FILE} con contenido en este repo"))?;
    let body = format!("{MARK}\n\n{rules}\n");
    let (mut wrote, mut kept) = (vec![], vec![]);
    for name in AGENT_FILES {
        let path = root.join(name);
        let ours = match std::fs::read_to_string(&path) {
            Err(_) => true,
            Ok(old) => {
                old.contains(MARK)
                    || old
                        .trim_start()
                        .starts_with("# zk-terminal\n\nAntes de explorar el repositorio")
            }
        };
        if ours {
            std::fs::write(&path, &body).map_err(|e| format!("{name}: {e}"))?;
            wrote.push(name);
        } else {
            kept.push(name);
        }
    }
    Ok((wrote, kept))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rules_go_with_first_message_and_sync_respects_own_files() {
        let d = std::env::temp_dir().join(format!("zk-rules-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        assert_eq!(with_rules(&d, "hola"), "hola");
        assert!(sync(&d).is_err());

        std::fs::write(d.join(FILE), "Usa español.\n").unwrap();
        assert!(with_rules(&d, "hola").starts_with("Reglas del proyecto (ZK.md)"));
        assert!(with_rules(&d, "hola").ends_with("Usa español.\n\n---\n\nhola"));

        // CLAUDE.md propio se respeta; AGENTS.md automático y GEMINI.md ausente se escriben.
        std::fs::write(d.join("CLAUDE.md"), "Mis reglas a mano").unwrap();
        std::fs::write(
            d.join("AGENTS.md"),
            "# zk-terminal\n\nAntes de explorar el repositorio, lee x",
        )
        .unwrap();
        let (wrote, kept) = sync(&d).unwrap();
        assert_eq!(wrote, vec!["AGENTS.md", "GEMINI.md"]);
        assert_eq!(kept, vec!["CLAUDE.md"]);
        assert!(std::fs::read_to_string(d.join("GEMINI.md"))
            .unwrap()
            .contains("Usa español."));
        // Una segunda sincronización vuelve a escribir los generados.
        std::fs::write(d.join(FILE), "Usa inglés.\n").unwrap();
        assert_eq!(sync(&d).unwrap().0, vec!["AGENTS.md", "GEMINI.md"]);
        assert!(std::fs::read_to_string(d.join("AGENTS.md"))
            .unwrap()
            .contains("Usa inglés."));
        let _ = std::fs::remove_dir_all(&d);
    }
}
