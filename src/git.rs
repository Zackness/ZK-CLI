//! Git del repo abierto: rama, estado, diff, preparar (stage), descartar y commit.
//! Usa el `git` del sistema sobre la carpeta del proyecto.

use crate::checkpoint::{split_diff, FileDiff};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn git(root: &Path, args: &[&str]) -> Result<Vec<u8>, String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["-c", "core.quotePath=false", "-c", "color.ui=false"])
        .args(args)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("git no disponible: {e}"))?;
    if out.status.success() {
        Ok(out.stdout)
    } else {
        let err = String::from_utf8_lossy(&out.stderr);
        let msg = err
            .lines()
            .find(|l| !l.trim().is_empty())
            .unwrap_or("error de git");
        Err(msg
            .trim()
            .trim_start_matches("fatal: ")
            .trim_start_matches("error: ")
            .to_owned())
    }
}

fn git_text(root: &Path, args: &[&str]) -> Result<String, String> {
    git(root, args).map(|b| String::from_utf8_lossy(&b).trim_end().to_owned())
}

/// ¿La carpeta está dentro de un repo git?
#[cfg(test)]
pub fn is_repo(root: &Path) -> bool {
    git_text(root, &["rev-parse", "--is-inside-work-tree"]).is_ok_and(|s| s == "true")
}

/// Rama actual (o el commit corto si no hay rama).
pub fn branch(root: &Path) -> Option<String> {
    let b = git_text(root, &["symbolic-ref", "--short", "-q", "HEAD"])
        .ok()
        .filter(|s| !s.is_empty());
    b.or_else(|| git_text(root, &["rev-parse", "--short", "HEAD"]).ok())
}

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    /// Ruta relativa a la raíz del repo de git.
    pub path: String,
    /// Estado en el índice (preparado): ' ' sin cambios, M, A, D…
    pub x: char,
    /// Estado en la carpeta (sin preparar): ' ', M, D, '?' sin seguimiento.
    pub y: char,
}

impl Entry {
    pub fn untracked(&self) -> bool {
        self.x == '?'
    }
    pub fn staged(&self) -> bool {
        !matches!(self.x, ' ' | '?' | '!')
    }
    pub fn unstaged(&self) -> bool {
        self.y != ' ' || self.untracked()
    }
    /// Letra para la lista: la del cambio sin preparar si lo hay.
    pub fn letter(&self) -> char {
        if self.untracked() {
            'U'
        } else if self.y != ' ' {
            self.y
        } else {
            self.x
        }
    }
}

/// Raíz del repo de git (puede ser una carpeta por encima de la abierta).
pub fn toplevel(root: &Path) -> Option<PathBuf> {
    git_text(root, &["rev-parse", "--show-toplevel"])
        .ok()
        .map(PathBuf::from)
}

pub fn status(top: &Path) -> Result<Vec<Entry>, String> {
    let out = git(
        top,
        &[
            "status",
            "--porcelain=v1",
            "-z",
            "--untracked-files=all",
            "--no-renames",
        ],
    )?;
    let mut v: Vec<Entry> = out
        .split(|b| *b == 0)
        .filter(|r| r.len() > 3)
        .map(|r| Entry {
            x: r[0] as char,
            y: r[1] as char,
            path: String::from_utf8_lossy(&r[3..]).into_owned(),
        })
        .collect();
    v.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(v)
}

/// Diff de un archivo: lo preparado (`staged`) o lo que falta preparar.
pub fn diff(top: &Path, e: &Entry, staged: bool) -> Result<FileDiff, String> {
    if e.untracked() && !staged {
        // Archivo nuevo: diff contra vacío. `--no-index` sale con 1 cuando hay diferencias.
        let out = Command::new("git")
            .arg("-C")
            .arg(top)
            .args([
                "-c",
                "core.quotePath=false",
                "diff",
                "--no-color",
                "--no-index",
                "--",
                "/dev/null",
                &e.path,
            ])
            .stdin(Stdio::null())
            .output()
            .map_err(|e| e.to_string())?;
        return Ok(split_diff(&String::from_utf8_lossy(&out.stdout)));
    }
    let mut args = vec!["diff", "--no-color", "--no-ext-diff", "-U3"];
    if staged {
        args.push("--cached");
    }
    args.extend(["--", e.path.as_str()]);
    Ok(split_diff(&String::from_utf8_lossy(&git(top, &args)?)))
}

pub fn stage(top: &Path, path: &str) -> Result<(), String> {
    git(top, &["add", "--", path]).map(|_| ())
}

pub fn stage_all(top: &Path) -> Result<(), String> {
    git(top, &["add", "--all"]).map(|_| ())
}

pub fn unstage(top: &Path, path: &str) -> Result<(), String> {
    // Sin commits todavía, `restore --staged` no sirve: se saca del índice.
    git(top, &["restore", "--staged", "--", path])
        .or_else(|_| git(top, &["rm", "--cached", "-q", "--", path]))
        .map(|_| ())
}

/// Descarta los cambios sin preparar del archivo (un archivo nuevo sin seguimiento se borra).
pub fn discard(top: &Path, e: &Entry) -> Result<(), String> {
    if e.untracked() {
        return std::fs::remove_file(top.join(&e.path)).map_err(|e| e.to_string());
    }
    git(top, &["restore", "--", &e.path]).map(|_| ())
}

/// Commit de lo preparado. Devuelve la primera línea de la respuesta de git.
pub fn commit(top: &Path, message: &str) -> Result<String, String> {
    let out = git_text(top, &["commit", "-q", "-m", message])?;
    let head = git_text(top, &["log", "-1", "--format=%h %s"]).unwrap_or_default();
    Ok(if head.is_empty() { out } else { head })
}

/// Estado del panel de git (Alt+G).
pub struct GitPanel {
    pub top: PathBuf,
    pub branch: String,
    pub entries: Vec<Entry>,
    pub sel: usize,
    /// Se ve lo preparado (true) o lo sin preparar (false) del archivo elegido.
    pub show_staged: bool,
    pub diff: Option<FileDiff>,
    pub scroll: usize,
    pub note: String,
    /// Escribiendo el mensaje del commit.
    pub message: Option<String>,
    /// d pulsada una vez: falta confirmar el descarte.
    pub confirm_discard: bool,
    /// Archivos que cambiaron en disco (para recargar el editor).
    pub touched: Vec<PathBuf>,
}

impl GitPanel {
    pub fn open(root: &Path) -> Result<Self, String> {
        let top = toplevel(root).ok_or("Esta carpeta no es un repo de git")?;
        let mut p = Self {
            branch: branch(&top).unwrap_or_default(),
            top,
            entries: vec![],
            sel: 0,
            show_staged: false,
            diff: None,
            scroll: 0,
            note: String::new(),
            message: None,
            confirm_discard: false,
            touched: vec![],
        };
        p.refresh();
        Ok(p)
    }

    pub fn refresh(&mut self) {
        let keep = self.current().map(|e| e.path.clone());
        match status(&self.top) {
            Ok(v) => self.entries = v,
            Err(e) => self.note = e,
        }
        self.branch = branch(&self.top).unwrap_or_default();
        if let Some(k) = keep {
            if let Some(i) = self.entries.iter().position(|e| e.path == k) {
                self.sel = i;
            }
        }
        self.sel = self.sel.min(self.entries.len().saturating_sub(1));
        self.load_diff();
    }

    pub fn current(&self) -> Option<&Entry> {
        self.entries.get(self.sel)
    }

    fn load_diff(&mut self) {
        self.scroll = 0;
        self.confirm_discard = false;
        let Some(e) = self.current().cloned() else {
            self.diff = None;
            return;
        };
        // Si solo hay una de las dos vistas, se muestra esa.
        if self.show_staged && !e.staged() {
            self.show_staged = false;
        } else if !self.show_staged && !e.unstaged() {
            self.show_staged = true;
        }
        self.diff = diff(&self.top, &e, self.show_staged)
            .map_err(|err| self.note = err)
            .ok();
    }

    pub fn move_sel(&mut self, d: isize) {
        let n = self.entries.len() as isize;
        if n > 0 {
            self.sel = (self.sel as isize + d).rem_euclid(n) as usize;
            self.load_diff();
        }
    }

    pub fn toggle_view(&mut self) {
        if let Some(e) = self.current() {
            if e.staged() && e.unstaged() {
                self.show_staged = !self.show_staged;
                self.load_diff();
            }
        }
    }

    /// Espacio / s: prepara el archivo; si ya está todo preparado, lo saca.
    pub fn toggle_stage(&mut self) {
        let Some(e) = self.current().cloned() else {
            return;
        };
        let r = if e.unstaged() {
            stage(&self.top, &e.path)
        } else {
            unstage(&self.top, &e.path)
        };
        match r {
            Ok(()) => {
                self.note = if e.unstaged() {
                    format!("Preparado {}", e.path)
                } else {
                    format!("Sacado {}", e.path)
                }
            }
            Err(err) => self.note = err,
        }
        self.refresh();
    }

    pub fn stage_all(&mut self) {
        match stage_all(&self.top) {
            Ok(()) => self.note = "Todo preparado para el commit".into(),
            Err(e) => self.note = e,
        }
        self.refresh();
    }

    /// Primera pulsación pide confirmar; la segunda descarta.
    pub fn discard(&mut self) {
        let Some(e) = self.current().cloned() else {
            return;
        };
        if !e.unstaged() {
            self.note = "No hay cambios sin preparar que descartar (u lo saca del commit)".into();
            return;
        }
        if !self.confirm_discard {
            self.confirm_discard = true;
            self.note = if e.untracked() {
                format!("d otra vez BORRA el archivo nuevo {}", e.path)
            } else {
                format!("d otra vez descarta los cambios sin preparar de {}", e.path)
            };
            return;
        }
        match discard(&self.top, &e) {
            Ok(()) => {
                self.note = format!("Descartado {}", e.path);
                self.touched.push(self.top.join(&e.path));
            }
            Err(err) => self.note = err,
        }
        self.refresh();
    }

    /// Enter en el mensaje: commit de lo preparado.
    pub fn commit(&mut self) {
        let msg = self.message.take().unwrap_or_default();
        if msg.trim().is_empty() {
            self.note = "El mensaje del commit está vacío".into();
            return;
        }
        if !self.entries.iter().any(Entry::staged) {
            self.message = Some(msg);
            self.note = "No hay nada preparado: s prepara el archivo, a prepara todo".into();
            return;
        }
        match commit(&self.top, msg.trim()) {
            Ok(head) => self.note = format!("Commit {head}"),
            Err(e) => {
                self.message = Some(msg);
                self.note = e;
            }
        }
        self.refresh();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repo(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("zk-git-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let run = |args: &[&str]| {
            assert!(Command::new("git")
                .arg("-C")
                .arg(&d)
                .args(args)
                .status()
                .unwrap()
                .success());
        };
        run(&["init", "-q", "-b", "main"]);
        run(&["config", "user.name", "Prueba"]);
        run(&["config", "user.email", "prueba@example.com"]);
        std::fs::write(d.join("a.txt"), "uno\n").unwrap();
        run(&["add", "."]);
        run(&["commit", "-q", "-m", "inicio"]);
        std::fs::canonicalize(&d).unwrap()
    }

    #[test]
    fn panel_stages_commits_and_discards() {
        let d = repo("flow");
        std::fs::write(d.join("a.txt"), "uno\ndos\n").unwrap();
        std::fs::write(d.join("nuevo.md"), "hola\n").unwrap();
        let mut p = GitPanel::open(&d).unwrap();
        assert_eq!(p.branch, "main");
        let letters: Vec<_> = p
            .entries
            .iter()
            .map(|e| (e.path.as_str(), e.letter()))
            .collect();
        assert_eq!(letters, vec![("a.txt", 'M'), ("nuevo.md", 'U')]);
        assert!(p.diff.as_ref().unwrap().hunks[0].contains("+dos"));

        // Preparar a.txt y hacer commit solo de eso.
        p.toggle_stage();
        assert!(p.entries[0].staged() && !p.entries[0].unstaged());
        p.message = Some("Agrega dos".into());
        p.commit();
        assert!(p.note.contains("Agrega dos"), "{}", p.note);
        assert_eq!(p.entries.len(), 1);

        // Descartar el archivo nuevo pide confirmación y lo borra.
        p.discard();
        assert!(d.join("nuevo.md").exists());
        p.discard();
        assert!(!d.join("nuevo.md").exists());
        assert!(p.entries.is_empty());

        // Sin nada preparado, el commit no se hace y el mensaje se conserva.
        std::fs::write(d.join("a.txt"), "cambio\n").unwrap();
        p.refresh();
        p.message = Some("nada".into());
        p.commit();
        assert_eq!(p.message.as_deref(), Some("nada"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn unstage_works_before_the_first_commit() {
        let d = std::env::temp_dir().join(format!("zk-git-unborn-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Command::new("git")
            .arg("-C")
            .arg(&d)
            .args(["init", "-q"])
            .status()
            .unwrap();
        std::fs::write(d.join("x.txt"), "x\n").unwrap();
        stage(&d, "x.txt").unwrap();
        assert!(status(&d).unwrap()[0].staged());
        unstage(&d, "x.txt").unwrap();
        assert!(status(&d).unwrap()[0].untracked());
        assert!(!is_repo(&std::env::temp_dir().join("zk-no-existe-xyz")));
        let _ = std::fs::remove_dir_all(&d);
    }
}
