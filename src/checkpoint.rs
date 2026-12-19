//! Puntos de restauración del proyecto, para revisar y deshacer lo que hace un agente.
//!
//! Cada proyecto tiene un repositorio git «sombra» en los datos de la app
//! (`<data>/checkpoints/<hash>.git`) cuyo árbol de trabajo es la carpeta del proyecto.
//! No toca el `.git` ni el índice del usuario y funciona aunque el proyecto no use git.
//! Respeta los `.gitignore` del proyecto y excluye carpetas pesadas comunes.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Carpetas que nunca se fotografían aunque no estén en `.gitignore`.
const EXCLUDES: &str = "node_modules/\ntarget/\n.next/\ndist/\nbuild/\n.venv/\nvenv/\n__pycache__/\n.zk/\n.gradle/\n.dart_tool/\nPods/\n";

#[derive(Clone, Debug)]
pub struct Shadow {
    git_dir: PathBuf,
    root: PathBuf,
    /// Una foto a la vez: varios chats pueden terminar al mismo tiempo y git no
    /// admite dos `add` simultáneos sobre el mismo índice.
    lock: std::sync::Arc<std::sync::Mutex<()>>,
}

/// Archivo cambiado entre dos fotos.
#[derive(Clone, Debug, PartialEq)]
pub struct Change {
    pub path: String,
    /// A añadido · M modificado · D borrado
    pub status: char,
    pub added: usize,
    pub removed: usize,
}

/// Diff de un archivo: cabecera y bloques (`@@ … @@`).
#[derive(Clone, Debug, Default)]
pub struct FileDiff {
    pub header: String,
    pub hunks: Vec<String>,
    pub binary: bool,
}

/// FNV-1a: nombre estable de la carpeta sombra para cada proyecto.
pub(crate) fn fnv(s: &str) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in s.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

impl Shadow {
    pub fn open(data_dir: &Path, root: &Path) -> Result<Self, String> {
        let root = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
        let git_dir = data_dir
            .join("checkpoints")
            .join(format!("{:016x}.git", fnv(&root.to_string_lossy())));
        let s = Self {
            git_dir,
            root,
            lock: Default::default(),
        };
        if !s.git_dir.join("HEAD").exists() {
            std::fs::create_dir_all(&s.git_dir).map_err(|e| e.to_string())?;
            let ok = Command::new("git")
                .args(["init", "--bare", "--quiet"])
                .arg(&s.git_dir)
                .env_remove("GIT_DIR")
                .env_remove("GIT_WORK_TREE")
                .stdin(Stdio::null())
                .output()
                .map_err(|e| format!("git no disponible: {e}"))?;
            if !ok.status.success() {
                return Err(format!(
                    "git init: {}",
                    String::from_utf8_lossy(&ok.stderr).trim()
                ));
            }
        }
        let info = s.git_dir.join("info");
        let _ = std::fs::create_dir_all(&info);
        let _ = std::fs::write(info.join("exclude"), EXCLUDES);
        Ok(s)
    }

    fn command(&self) -> Command {
        let mut c = Command::new("git");
        c.arg("--git-dir")
            .arg(&self.git_dir)
            .arg("--work-tree")
            .arg(&self.root)
            .args([
                "-c",
                "core.autocrlf=false",
                "-c",
                "core.safecrlf=false",
                "-c",
                "core.quotePath=false",
                "-c",
                "gc.auto=0",
                "-c",
                "user.name=zk-terminal",
                "-c",
                "user.email=zk@localhost",
            ])
            .current_dir(&self.root)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .stdin(Stdio::null());
        c
    }

    fn git_bytes(&self, args: &[&str]) -> Result<Vec<u8>, String> {
        let out = self
            .command()
            .args(args)
            .output()
            .map_err(|e| format!("git no disponible: {e}"))?;
        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr);
            return Err(format!(
                "git {}: {}",
                args.first().unwrap_or(&""),
                err.trim()
            ));
        }
        Ok(out.stdout)
    }

    fn git(&self, args: &[&str]) -> Result<String, String> {
        self.git_bytes(args)
            .map(|b| String::from_utf8_lossy(&b).trim_end().to_owned())
    }

    /// Foto del proyecto ahora mismo. Devuelve el id del commit sombra.
    pub fn snapshot(&self, label: &str) -> Result<String, String> {
        let _turn = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        self.git(&["add", "--all"])?;
        let tree = self.git(&["write-tree"])?;
        let parent = self
            .git(&["rev-parse", "--verify", "--quiet", "refs/zk/last"])
            .ok();
        let mut args = vec!["commit-tree", tree.as_str(), "-m", label];
        if let Some(p) = parent.as_deref().filter(|p| !p.is_empty()) {
            args.extend(["-p", p]);
        }
        let commit = self.git(&args)?;
        self.git(&["update-ref", "refs/zk/last", &commit])?;
        Ok(commit)
    }

    /// ¿Las dos fotos tienen el mismo contenido?
    pub fn same(&self, a: &str, b: &str) -> bool {
        let tree = |c: &str| self.git(&["rev-parse", &format!("{c}^{{tree}}")]).ok();
        tree(a).is_some() && tree(a) == tree(b)
    }

    /// Archivos que cambiaron de `a` a `b`, con líneas añadidas y quitadas.
    pub fn changes(&self, a: &str, b: &str) -> Result<Vec<Change>, String> {
        let names = self.git_bytes(&["diff", "--no-renames", "--name-status", "-z", a, b])?;
        let mut parts = names.split(|c| *c == 0).filter(|p| !p.is_empty());
        let mut out = Vec::new();
        while let (Some(st), Some(path)) = (parts.next(), parts.next()) {
            out.push(Change {
                path: String::from_utf8_lossy(path).into_owned(),
                status: st.first().map(|c| *c as char).unwrap_or('M'),
                added: 0,
                removed: 0,
            });
        }
        let nums = self.git_bytes(&["diff", "--no-renames", "--numstat", "-z", a, b])?;
        for rec in nums.split(|c| *c == 0).filter(|p| !p.is_empty()) {
            let rec = String::from_utf8_lossy(rec);
            let mut f = rec.splitn(3, '\t');
            let (Some(add), Some(del), Some(path)) = (f.next(), f.next(), f.next()) else {
                continue;
            };
            if let Some(c) = out.iter_mut().find(|c| c.path == path) {
                c.added = add.parse().unwrap_or(0);
                c.removed = del.parse().unwrap_or(0);
            }
        }
        Ok(out)
    }

    /// Diff de un archivo, partido en bloques.
    pub fn file_diff(&self, a: &str, b: &str, path: &str) -> Result<FileDiff, String> {
        let text = String::from_utf8_lossy(&self.git_bytes(&[
            "diff",
            "--no-color",
            "--no-ext-diff",
            "--no-renames",
            "-U3",
            a,
            b,
            "--",
            path,
        ])?)
        .into_owned();
        Ok(split_diff(&text))
    }

    /// Deja el archivo como estaba en la foto `snap` (si no existía, lo borra).
    pub fn restore_file(&self, snap: &str, path: &str) -> Result<(), String> {
        let target = self.root.join(path);
        if self
            .git(&["cat-file", "-e", &format!("{snap}:{path}")])
            .is_ok()
        {
            let bytes = self.git_bytes(&["show", &format!("{snap}:{path}")])?;
            if let Some(dir) = target.parent() {
                std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
            }
            std::fs::write(&target, bytes).map_err(|e| e.to_string())
        } else {
            match std::fs::remove_file(&target) {
                Ok(()) => Ok(()),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
                Err(e) => Err(e.to_string()),
            }
        }
    }

    /// Parche binario con los cambios de `a` a `b` (para llevarlos a otra carpeta).
    pub fn diff_patch(&self, a: &str, b: &str) -> Result<Vec<u8>, String> {
        self.git_bytes(&[
            "diff",
            "--binary",
            "--no-renames",
            "--no-color",
            "--no-ext-diff",
            a,
            b,
        ])
    }

    /// Aplica un parche sobre la carpeta del proyecto.
    pub fn apply_patch(&self, patch: &[u8]) -> Result<(), String> {
        let file = self.git_dir.join("zk-apply.patch");
        std::fs::write(&file, patch).map_err(|e| e.to_string())?;
        let res = self.git(&[
            "apply",
            "--binary",
            "--whitespace=nowarn",
            &file.to_string_lossy(),
        ]);
        let _ = std::fs::remove_file(&file);
        res.map(|_| ()).map_err(|e| {
            if e.contains("does not apply")
                || e.contains("patch failed")
                || e.contains("already exists")
            {
                format!("choca con cambios que hiciste después en el repo: {e}")
            } else {
                e
            }
        })
    }

    /// Deshace un solo bloque sobre el archivo actual.
    pub fn revert_hunk(&self, diff: &FileDiff, hunk: usize) -> Result<(), String> {
        let Some(h) = diff.hunks.get(hunk) else {
            return Err("bloque inexistente".into());
        };
        let patch = format!("{}{}", diff.header, h);
        let file = self.git_dir.join("zk-hunk.patch");
        std::fs::write(&file, patch).map_err(|e| e.to_string())?;
        let res = self.git(&[
            "apply",
            "-R",
            "--whitespace=nowarn",
            &file.to_string_lossy(),
        ]);
        let _ = std::fs::remove_file(&file);
        res.map(|_| ()).map_err(|e| {
            if e.contains("does not apply") || e.contains("patch failed") {
                "el archivo cambió después del turno; rechaza el archivo completo".into()
            } else {
                e
            }
        })
    }
}

/// Parte el diff de un archivo en cabecera (`diff --git …`, `---`, `+++`) y bloques.
pub fn split_diff(text: &str) -> FileDiff {
    let mut d = FileDiff::default();
    let mut cur: Option<String> = None;
    for line in text.split_inclusive('\n') {
        if line.starts_with("@@") {
            if let Some(h) = cur.take() {
                d.hunks.push(h);
            }
            cur = Some(line.to_owned());
        } else if let Some(h) = cur.as_mut() {
            h.push_str(line);
        } else {
            if line.starts_with("Binary files") || line.starts_with("GIT binary patch") {
                d.binary = true;
            }
            d.header.push_str(line);
        }
    }
    if let Some(h) = cur {
        d.hunks.push(h);
    }
    if !d.header.is_empty() && !d.header.ends_with('\n') {
        d.header.push('\n');
    }
    d
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("zk-ckpt-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn snapshots_diff_and_undo_without_touching_the_project_git() {
        let base = tmp("flow");
        let (data, root) = (base.join("data"), base.join("proyecto"));
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::create_dir_all(root.join("node_modules/x")).unwrap();
        std::fs::write(
            root.join("src/a.rs"),
            "uno\ndos\ntres\ncuatro\ncinco\nseis\nsiete\nocho\nnueve\ndiez\nonce\ndoce\n",
        )
        .unwrap();
        std::fs::write(root.join("borrar.txt"), "chao\n").unwrap();
        std::fs::write(root.join("node_modules/x/i.js"), "pesado").unwrap();
        let s = Shadow::open(&data, &root).unwrap();
        let before = s.snapshot("antes").unwrap();

        // El «agente» cambia dos zonas lejanas de a.rs, crea uno y borra otro.
        std::fs::write(
            root.join("src/a.rs"),
            "UNO\ndos\ntres\ncuatro\ncinco\nseis\nsiete\nocho\nnueve\ndiez\nonce\nDOCE\n",
        )
        .unwrap();
        std::fs::write(root.join("nuevo.md"), "hola\n").unwrap();
        std::fs::remove_file(root.join("borrar.txt")).unwrap();
        std::fs::write(root.join("node_modules/x/i.js"), "cambiado").unwrap();
        let after = s.snapshot("después").unwrap();
        assert!(!s.same(&before, &after));
        assert!(!root.join(".git").exists(), "no crea .git en el proyecto");

        let mut ch = s.changes(&before, &after).unwrap();
        ch.sort_by(|a, b| a.path.cmp(&b.path));
        let summary: Vec<_> = ch
            .iter()
            .map(|c| (c.status, c.path.as_str(), c.added, c.removed))
            .collect();
        assert_eq!(
            summary,
            vec![
                ('D', "borrar.txt", 0, 1),
                ('A', "nuevo.md", 1, 0),
                ('M', "src/a.rs", 2, 2)
            ]
        );

        // Rechazar solo el primer bloque de a.rs.
        let d = s.file_diff(&before, &after, "src/a.rs").unwrap();
        assert_eq!(d.hunks.len(), 2);
        s.revert_hunk(&d, 0).unwrap();
        let a = std::fs::read_to_string(root.join("src/a.rs")).unwrap();
        assert!(a.starts_with("uno\n") && a.ends_with("DOCE\n"));

        // Rechazar archivos completos: el nuevo desaparece y el borrado vuelve.
        s.restore_file(&before, "nuevo.md").unwrap();
        s.restore_file(&before, "borrar.txt").unwrap();
        assert!(!root.join("nuevo.md").exists());
        assert_eq!(
            std::fs::read_to_string(root.join("borrar.txt")).unwrap(),
            "chao\n"
        );

        // Sin cambios entre fotos iguales.
        let a1 = s.snapshot("x").unwrap();
        let a2 = s.snapshot("y").unwrap();
        assert!(s.same(&a1, &a2));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn split_diff_keeps_header_and_hunks() {
        let d = split_diff(
            "diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1 +1 @@\n-a\n+b\n@@ -9 +9 @@\n-c\n+d\n",
        );
        assert!(d.header.ends_with("+++ b/x\n"));
        assert_eq!(d.hunks.len(), 2);
        assert!(d.hunks[1].starts_with("@@ -9"));
        assert!(split_diff("diff --git a/i b/i\nBinary files a/i and b/i differ\n").binary);
    }
}
