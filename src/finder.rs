//! Búsqueda rápida por nombre (Ctrl+P para archivos, Alt+O para repos).
//!
//! La lista de archivos sale de `git ls-files` (respeta `.gitignore`) o, si la
//! carpeta no usa git, de recorrerla saltando carpetas pesadas.

use std::path::Path;
use std::process::{Command, Stdio};

const SKIP_DIRS: &[&str] = &[
    ".git",
    "node_modules",
    "target",
    ".next",
    "dist",
    "build",
    ".venv",
    "venv",
    "__pycache__",
    ".zk",
    ".gradle",
    ".dart_tool",
    "Pods",
    ".idea",
    ".cache",
];
const MAX_FILES: usize = 60_000;

/// Archivos del proyecto, relativos a `root`, con `/` como separador.
pub fn list_files(root: &Path) -> Vec<String> {
    let git = Command::new("git")
        .arg("-C")
        .arg(root)
        .args([
            "-c",
            "core.quotePath=false",
            "ls-files",
            "--cached",
            "--others",
            "--exclude-standard",
            "-z",
        ])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output();
    if let Ok(out) = git {
        if out.status.success() && !out.stdout.is_empty() {
            let mut files: Vec<String> = out
                .stdout
                .split(|b| *b == 0)
                .filter(|p| !p.is_empty())
                .map(|p| String::from_utf8_lossy(p).into_owned())
                .filter(|p| root.join(p).is_file())
                .take(MAX_FILES)
                .collect();
            files.sort();
            files.dedup();
            return files;
        }
    }
    let mut files = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_dir() {
                if !SKIP_DIRS.contains(&name.as_str()) {
                    stack.push(e.path());
                }
            } else if ft.is_file() {
                if let Ok(rel) = e.path().strip_prefix(root) {
                    files.push(rel.to_string_lossy().replace('\\', "/"));
                }
            }
            if files.len() >= MAX_FILES {
                files.sort();
                return files;
            }
        }
    }
    files.sort();
    files
}

/// Puntaje de `query` contra `text` (mayor es mejor), o None si no coincide.
/// Las letras deben aparecer en orden; suma por letras seguidas, por inicio de
/// palabra o de carpeta y por coincidir dentro del nombre del archivo.
pub fn score(query: &str, text: &str) -> Option<i64> {
    let q: Vec<char> = query
        .to_lowercase()
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    if q.is_empty() {
        return Some(0);
    }
    let t: Vec<char> = text.chars().collect();
    let lower: Vec<char> = text.to_lowercase().chars().collect();
    if lower.len() != t.len() {
        // Mayúsculas que cambian de largo al pasar a minúsculas: comparación simple.
        return text
            .to_lowercase()
            .contains(&query.to_lowercase())
            .then_some(1);
    }
    let base_start = text
        .rfind('/')
        .map(|i| text[..=i].chars().count())
        .unwrap_or(0);
    let mut score = 0i64;
    let mut qi = 0;
    let mut prev: Option<usize> = None;
    for (i, c) in lower.iter().enumerate() {
        if qi == q.len() {
            break;
        }
        if *c != q[qi] {
            continue;
        }
        let mut s = 10;
        if prev == Some(i.wrapping_sub(1)) {
            s += 15;
        }
        let boundary = i == 0
            || matches!(t[i - 1], '/' | '_' | '-' | '.' | ' ')
            || (t[i].is_uppercase() && t[i - 1].is_lowercase());
        if boundary {
            s += 12;
        }
        if i >= base_start {
            s += 8;
        }
        score += s;
        prev = Some(i);
        qi += 1;
    }
    if qi < q.len() {
        return None;
    }
    // Más cortos primero, a igualdad.
    Some(score * 4 - t.len() as i64)
}

/// Índices de `items` que coinciden, del mejor al peor (como mucho `limit`).
pub fn rank(query: &str, items: &[String], limit: usize) -> Vec<usize> {
    let mut hits: Vec<(i64, usize)> = items
        .iter()
        .enumerate()
        .filter_map(|(i, s)| score(query, s).map(|sc| (sc, i)))
        .collect();
    hits.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    hits.into_iter().take(limit).map(|(_, i)| i).collect()
}

/// `ruta:línea` → (ruta, línea base 1).
pub fn split_line(query: &str) -> (&str, Option<usize>) {
    match query.rsplit_once(':') {
        Some((p, n)) if !p.is_empty() => match n.trim().parse::<usize>() {
            Ok(n) if n > 0 => (p, Some(n)),
            _ => (query, None),
        },
        _ => (query, None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefers_file_name_and_word_starts() {
        let items: Vec<String> = [
            "src/app.rs",
            "src/ui/mod.rs",
            "docs/apple/pie.md",
            "src/chat/protocol.rs",
            "README.md",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        assert_eq!(items[rank("app", &items, 5)[0]], "src/app.rs");
        assert_eq!(items[rank("proto", &items, 5)[0]], "src/chat/protocol.rs");
        assert_eq!(items[rank("uimod", &items, 5)[0]], "src/ui/mod.rs");
        assert!(rank("xyz", &items, 5).is_empty());
        assert_eq!(rank("", &items, 2).len(), 2);
    }

    #[test]
    fn path_with_line_number() {
        assert_eq!(split_line("src/app.rs:42"), ("src/app.rs", Some(42)));
        assert_eq!(split_line("app"), ("app", None));
        assert_eq!(split_line("a:b"), ("a:b", None));
    }

    #[test]
    fn lists_files_without_heavy_dirs_when_not_git() {
        let d = std::env::temp_dir().join(format!("zk-finder-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("src")).unwrap();
        std::fs::create_dir_all(d.join("node_modules/x")).unwrap();
        std::fs::write(d.join("src/a.rs"), "").unwrap();
        std::fs::write(d.join("node_modules/x/i.js"), "").unwrap();
        assert_eq!(list_files(&d), vec!["src/a.rs".to_string()]);
        let _ = std::fs::remove_dir_all(&d);
    }
}

/// Qué elige el selector.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PickKind {
    /// Archivos del repo (Ctrl+P).
    Files,
    /// Repos recientes o abiertos (Alt+O).
    Repos,
    /// Archivo para mencionar en el chat (`@`).
    Mention,
    /// Acciones de la app (paleta de comandos).
    Commands,
}

/// Selector con búsqueda (ventana flotante).
pub struct Picker {
    pub kind: PickKind,
    pub query: String,
    pub items: Vec<String>,
    /// Los primeros en la lista cuando no hay texto (recientes / abiertos).
    pub pinned: Vec<String>,
    pub hits: Vec<usize>,
    pub sel: usize,
}

impl Picker {
    pub fn new(kind: PickKind, items: Vec<String>, pinned: Vec<String>) -> Self {
        let mut p = Self {
            kind,
            query: String::new(),
            items,
            pinned,
            hits: vec![],
            sel: 0,
        };
        p.refresh();
        p
    }

    pub fn refresh(&mut self) {
        let (q, _) = split_line(&self.query);
        self.hits = if q.trim().is_empty() {
            // Sin texto: recientes arriba y luego el resto en orden.
            let mut order: Vec<usize> = self
                .pinned
                .iter()
                .filter_map(|p| self.items.iter().position(|i| i == p))
                .collect();
            let seen: std::collections::HashSet<usize> = order.iter().copied().collect();
            order.extend((0..self.items.len()).filter(|i| !seen.contains(i)));
            order.truncate(200);
            order
        } else {
            rank(q, &self.items, 200)
        };
        self.sel = self.sel.min(self.hits.len().saturating_sub(1));
    }

    pub fn selected(&self) -> Option<&str> {
        self.hits.get(self.sel).map(|i| self.items[*i].as_str())
    }

    pub fn type_char(&mut self, c: char) {
        self.query.push(c);
        self.sel = 0;
        self.refresh();
    }

    pub fn backspace(&mut self) {
        self.query.pop();
        self.sel = 0;
        self.refresh();
    }

    pub fn move_sel(&mut self, d: isize) {
        let n = self.hits.len() as isize;
        if n > 0 {
            self.sel = (self.sel as isize + d).rem_euclid(n) as usize;
        }
    }
}
