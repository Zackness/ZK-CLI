//! Árbol de archivos real (lee el disco; carpetas expandibles).

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

const HIDDEN_DIRS: &[&str] = &[".git", "node_modules", "target", ".DS_Store"];

#[derive(Debug, Clone)]
pub struct TreeEntry {
    pub path: PathBuf,
    pub name: String,
    pub depth: usize,
    pub is_dir: bool,
}

#[derive(Debug)]
pub struct FileTree {
    pub root: PathBuf,
    pub entries: Vec<TreeEntry>,
    pub selected: usize,
    pub scroll: usize,
    view_h: usize,
    expanded: HashSet<PathBuf>,
}

impl FileTree {
    pub fn new(root: PathBuf) -> Self {
        let mut t = Self {
            root,
            entries: Vec::new(),
            selected: 0,
            scroll: 0,
            view_h: 20,
            expanded: HashSet::new(),
        };
        t.refresh();
        t
    }

    pub fn refresh(&mut self) {
        let keep = self.entries.get(self.selected).map(|e| e.path.clone());
        let mut out = Vec::new();
        walk(&self.root, 0, &self.expanded, &mut out);
        self.entries = out;
        self.selected = keep
            .and_then(|p| self.entries.iter().position(|e| e.path == p))
            .unwrap_or(0)
            .min(self.entries.len().saturating_sub(1));
    }

    pub fn is_expanded(&self, p: &Path) -> bool {
        self.expanded.contains(p)
    }

    pub fn move_sel(&mut self, d: isize) {
        if self.entries.is_empty() {
            return;
        }
        let last = self.entries.len() as isize - 1;
        self.selected = (self.selected as isize + d).clamp(0, last) as usize;
    }

    /// Selecciona `p`, desplegando sus carpetas padre si hace falta (como VS Code).
    pub fn select_path(&mut self, p: &Path) {
        if !self.entries.iter().any(|e| e.path == p) && p.starts_with(&self.root) {
            let mut changed = false;
            let mut dir = p.parent();
            while let Some(d) = dir {
                if d == self.root || !d.starts_with(&self.root) {
                    break;
                }
                changed |= self.expanded.insert(d.to_path_buf());
                dir = d.parent();
            }
            if changed || !self.entries.iter().any(|e| e.path == p) {
                self.refresh();
            }
        }
        if let Some(i) = self.entries.iter().position(|e| e.path == p) {
            self.selected = i;
        }
    }

    /// Enter / l: abre carpeta (toggle) o devuelve el archivo a abrir.
    pub fn activate(&mut self) -> Option<PathBuf> {
        let e = self.entries.get(self.selected)?.clone();
        if e.is_dir {
            if !self.expanded.remove(&e.path) {
                self.expanded.insert(e.path.clone());
            }
            self.refresh();
            self.select_path(&e.path);
            None
        } else {
            Some(e.path)
        }
    }

    /// h: colapsa la carpeta o salta a la carpeta padre.
    pub fn collapse_or_parent(&mut self) {
        let Some(e) = self.entries.get(self.selected).cloned() else {
            return;
        };
        if e.is_dir && self.expanded.contains(&e.path) {
            self.expanded.remove(&e.path);
            self.refresh();
            self.select_path(&e.path);
        } else if e.depth > 0 {
            if let Some(parent) = e.path.parent() {
                self.select_path(parent);
            }
        }
    }

    /// Rueda del ratón: desplaza la lista; la selección acompaña si sale de la vista.
    pub fn scroll_view(&mut self, lines: isize) {
        let h = self.view_h.max(1);
        let max = self.entries.len().saturating_sub(h) as isize;
        self.scroll = (self.scroll as isize + lines).clamp(0, max.max(0)) as usize;
        if self.selected < self.scroll {
            self.selected = self.scroll;
        } else if self.selected >= self.scroll + h {
            self.selected = (self.scroll + h - 1).min(self.entries.len().saturating_sub(1));
        }
    }

    pub fn ensure_visible(&mut self, h: usize) {
        let h = h.max(1);
        self.view_h = h;
        if self.selected < self.scroll {
            self.scroll = self.selected;
        } else if self.selected >= self.scroll + h {
            self.scroll = self.selected + 1 - h;
        }
    }
}

fn walk(dir: &Path, depth: usize, expanded: &HashSet<PathBuf>, out: &mut Vec<TreeEntry>) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    let mut items: Vec<(String, PathBuf, bool)> = rd
        .filter_map(|e| e.ok())
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().to_string();
            if HIDDEN_DIRS.contains(&name.as_str()) {
                return None;
            }
            let path = e.path();
            let is_dir = path.is_dir();
            Some((name, path, is_dir))
        })
        .collect();
    items.sort_by(|a, b| {
        b.2.cmp(&a.2)
            .then_with(|| a.0.to_lowercase().cmp(&b.0.to_lowercase()))
    });
    for (name, path, is_dir) in items {
        out.push(TreeEntry {
            path: path.clone(),
            name,
            depth,
            is_dir,
        });
        if is_dir && expanded.contains(&path) {
            walk(&path, depth + 1, expanded, out);
        }
    }
}
