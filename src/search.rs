//! Buscar texto en todo el proyecto (Alt+F / Ctrl+Shift+F).
//!
//! Usa `git grep` (respeta `.gitignore`, incluye archivos sin seguimiento) y, si
//! la carpeta no usa git, recorre los archivos de `finder::list_files`.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Receiver};

pub const MAX_HITS: usize = 2000;

#[derive(Clone, Debug, PartialEq)]
pub struct Hit {
    pub path: String,
    /// Línea, base 1.
    pub line: usize,
    /// Columna en caracteres, base 0.
    pub col: usize,
    pub text: String,
}

pub struct ProjectSearch {
    pub query: String,
    /// Texto de la última búsqueda lanzada (para saber si Enter busca o abre).
    pub searched: String,
    pub hits: Vec<Hit>,
    pub sel: usize,
    pub running: Option<Receiver<Vec<Hit>>>,
    pub note: String,
}

impl ProjectSearch {
    pub fn new(seed: String) -> Self {
        Self {
            query: seed,
            searched: String::new(),
            hits: vec![],
            sel: 0,
            running: None,
            note: String::new(),
        }
    }

    pub fn start(&mut self, root: &Path) {
        let q = self.query.clone();
        if q.trim().is_empty() {
            self.note = "Escribe qué buscar y pulsa Enter".into();
            return;
        }
        self.searched = q.clone();
        self.hits.clear();
        self.sel = 0;
        self.note = "Buscando…".into();
        let (tx, rx) = mpsc::channel();
        let root = root.to_path_buf();
        std::thread::spawn(move || {
            let _ = tx.send(search(&root, &q));
        });
        self.running = Some(rx);
    }

    /// Recoge el resultado si ya terminó. Devuelve true si cambió algo.
    pub fn poll(&mut self) -> bool {
        let Some(rx) = &self.running else {
            return false;
        };
        match rx.try_recv() {
            Ok(hits) => {
                let files = {
                    let mut f: Vec<&str> = hits.iter().map(|h| h.path.as_str()).collect();
                    f.dedup();
                    f.len()
                };
                self.note = match hits.len() {
                    0 => format!("Sin resultados para «{}»", self.searched),
                    n if n >= MAX_HITS => {
                        format!("{n}+ resultados en {files} archivos (se muestran los primeros)")
                    }
                    n => format!("{n} resultados en {files} archivos"),
                };
                self.hits = hits;
                self.sel = 0;
                self.running = None;
                true
            }
            Err(mpsc::TryRecvError::Empty) => false,
            Err(mpsc::TryRecvError::Disconnected) => {
                self.running = None;
                self.note = "La búsqueda falló".into();
                true
            }
        }
    }

    pub fn move_sel(&mut self, d: isize) {
        let n = self.hits.len() as isize;
        if n > 0 {
            self.sel = (self.sel as isize + d).clamp(0, n - 1) as usize;
        }
    }
}

/// Búsqueda literal sin distinguir mayúsculas.
pub fn search(root: &Path, query: &str) -> Vec<Hit> {
    git_grep(root, query).unwrap_or_else(|| walk_grep(root, query))
}

fn byte_to_char(line: &str, byte: usize) -> usize {
    let b = byte.min(line.len());
    let b = (0..=b)
        .rev()
        .find(|i| line.is_char_boundary(*i))
        .unwrap_or(0);
    line[..b].chars().count()
}

fn git_grep(root: &Path, query: &str) -> Option<Vec<Hit>> {
    let out = Command::new("git")
        .arg("-C")
        .arg(root)
        .args([
            "-c",
            "core.quotePath=false",
            "grep",
            "--untracked",
            "-n",
            "-I",
            "-i",
            "-F",
            "--column",
            "--no-color",
            "-z",
            "-e",
            query,
        ])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    // 0 = hay resultados, 1 = sin resultados, otro = no es un repo / error.
    match out.status.code() {
        Some(0) => {}
        Some(1) => return Some(vec![]),
        _ => return None,
    }
    let mut hits = Vec::new();
    // Formato con -z: ruta\0línea\0columna\0texto\n
    for rec in out.stdout.split(|b| *b == b'\n') {
        let mut parts = rec.splitn(4, |b| *b == 0);
        let (Some(p), Some(l), Some(c), Some(t)) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        let text = String::from_utf8_lossy(t).into_owned();
        let byte_col = String::from_utf8_lossy(c)
            .parse::<usize>()
            .unwrap_or(1)
            .saturating_sub(1);
        hits.push(Hit {
            path: String::from_utf8_lossy(p).into_owned(),
            line: String::from_utf8_lossy(l).parse().unwrap_or(1),
            col: byte_to_char(&text, byte_col),
            text,
        });
        if hits.len() >= MAX_HITS {
            break;
        }
    }
    Some(hits)
}

fn walk_grep(root: &Path, query: &str) -> Vec<Hit> {
    let q = query.to_lowercase();
    let mut hits = Vec::new();
    for rel in crate::finder::list_files(root) {
        let path: PathBuf = root.join(&rel);
        if std::fs::metadata(&path)
            .map(|m| m.len() > 2_000_000)
            .unwrap_or(true)
        {
            continue;
        }
        let Ok(bytes) = std::fs::read(&path) else {
            continue;
        };
        if bytes.iter().take(8000).any(|b| *b == 0) {
            continue; // binario
        }
        let text = String::from_utf8_lossy(&bytes);
        for (i, line) in text.lines().enumerate() {
            let low = line.to_lowercase();
            if let Some(b) = low.find(&q) {
                hits.push(Hit {
                    path: rel.clone(),
                    line: i + 1,
                    col: byte_to_char(&low, b),
                    text: line.to_owned(),
                });
                if hits.len() >= MAX_HITS {
                    return hits;
                }
            }
        }
    }
    hits
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("zk-search-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("src")).unwrap();
        std::fs::create_dir_all(d.join("node_modules")).unwrap();
        std::fs::write(
            d.join("src/a.rs"),
            "fn main() {\n    let año = Buscar();\n}\n",
        )
        .unwrap();
        std::fs::write(d.join("src/b.md"), "nada\nbuscar aquí\n").unwrap();
        std::fs::write(d.join("node_modules/x.js"), "buscar").unwrap();
        d
    }

    #[test]
    fn finds_case_insensitive_with_char_columns_outside_git() {
        let d = tree("walk");
        let mut hits = search(&d, "buscar");
        hits.sort_by(|a, b| a.path.cmp(&b.path));
        let short: Vec<_> = hits
            .iter()
            .map(|h| (h.path.as_str(), h.line, h.col))
            .collect();
        assert_eq!(short, vec![("src/a.rs", 2, 14), ("src/b.md", 2, 0)]);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn git_grep_respects_gitignore_and_reports_char_columns() {
        let d = tree("git");
        let git = |args: &[&str]| {
            Command::new("git")
                .arg("-C")
                .arg(&d)
                .args(args)
                .output()
                .unwrap();
        };
        git(&["init", "-q"]);
        std::fs::write(d.join(".gitignore"), "node_modules/\n").unwrap();
        let mut hits = search(&d, "BUSCAR");
        hits.sort_by(|a, b| a.path.cmp(&b.path));
        let short: Vec<_> = hits
            .iter()
            .map(|h| (h.path.as_str(), h.line, h.col))
            .collect();
        assert_eq!(short, vec![("src/a.rs", 2, 14), ("src/b.md", 2, 0)]);
        assert!(search(&d, "zzz-no-existe").is_empty());
        let _ = std::fs::remove_dir_all(&d);
    }
}
