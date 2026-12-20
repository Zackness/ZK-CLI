//! «Mismo encargo, varios agentes»: cada agente trabaja en su propia copia del
//! repo (`git worktree`) y luego se traen al repo los cambios del que convenza.
//!
//! La copia vive en los datos de la app (`<data>/worktrees/…`) y arranca con el
//! estado actual del repo, incluidos los cambios sin commit y los archivos nuevos.

use crate::checkpoint::{fnv, Shadow};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Datos de la copia de un chat en paralelo. Se guardan como un mensaje de rol
/// `worktree` (JSON) en el propio chat.
#[derive(Clone, Debug, PartialEq)]
pub struct Worktree {
    /// Raíz del repo de git original.
    pub top: PathBuf,
    /// Raíz de la copia (`git worktree`).
    pub wt: PathBuf,
    /// Carpeta donde trabaja el agente (la misma subcarpeta que la abierta).
    pub dir: PathBuf,
    /// Foto de la copia al crearla: «lo que el agente encontró».
    pub base: String,
    /// Encargo común del grupo.
    pub group: i64,
    /// Indica que los cambios ya se aplicaron al repositorio principal.
    pub integrated: bool,
}

impl Worktree {
    pub fn to_body(&self) -> String {
        json!({"top":self.top,"wt":self.wt,"dir":self.dir,"base":self.base,"group":self.group,"integrated":self.integrated}).to_string()
    }

    pub fn from_body(body: &str) -> Option<Self> {
        let v: Value = serde_json::from_str(body).ok()?;
        let p = |k: &str| v[k].as_str().map(PathBuf::from);
        Some(Self {
            top: p("top")?,
            wt: p("wt")?,
            dir: p("dir")?,
            base: v["base"].as_str()?.to_owned(),
            group: v["group"].as_i64().unwrap_or(0),
            integrated: v["integrated"].as_bool().unwrap_or(false),
        })
    }
}

fn git(dir: &Path, args: &[&str], input: Option<&[u8]>) -> Result<Vec<u8>, String> {
    use std::io::Write;
    let mut child = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "core.quotePath=false"])
        .args(args)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("git no disponible: {e}"))?;
    if let (Some(data), Some(mut stdin)) = (input, child.stdin.take()) {
        stdin.write_all(data).map_err(|e| e.to_string())?;
    }
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(out.stdout)
    } else {
        let err = String::from_utf8_lossy(&out.stderr);
        Err(err
            .lines()
            .find(|l| !l.trim().is_empty())
            .unwrap_or("error de git")
            .trim()
            .trim_start_matches("fatal: ")
            .to_owned())
    }
}

/// Crea la copia del repo para un agente. `root` es la carpeta abierta en la app.
pub fn create(root: &Path, data_dir: &Path, group: i64, agent: &str) -> Result<Worktree, String> {
    let top = crate::git::toplevel(root)
        .ok_or("Los agentes en paralelo necesitan que la carpeta sea un repo de git")?;
    git(&top, &["rev-parse", "--verify", "HEAD"], None)
        .map_err(|_| "El repo necesita al menos un commit para hacer copias".to_string())?;
    let rel = root
        .strip_prefix(&top)
        .unwrap_or(Path::new(""))
        .to_path_buf();
    let wt = data_dir
        .join("worktrees")
        .join(format!("{:016x}", fnv(&top.to_string_lossy())))
        .join(format!("{group}-{agent}"));
    if wt.exists() {
        let _ = git(
            &top,
            &["worktree", "remove", "--force", &wt.to_string_lossy()],
            None,
        );
        let _ = std::fs::remove_dir_all(&wt);
    }
    std::fs::create_dir_all(wt.parent().unwrap_or(data_dir)).map_err(|e| e.to_string())?;
    git(
        &top,
        &[
            "worktree",
            "add",
            "--detach",
            "--quiet",
            &wt.to_string_lossy(),
            "HEAD",
        ],
        None,
    )?;

    // Lo que no está en HEAD: cambios sin commit (preparados o no) y archivos nuevos.
    let diff = git(
        &top,
        &["diff", "HEAD", "--binary", "--no-color", "--no-ext-diff"],
        None,
    )?;
    if !diff.is_empty() {
        git(
            &wt,
            &["apply", "--binary", "--whitespace=nowarn", "-"],
            Some(&diff),
        )
        .map_err(|e| format!("no se pudieron copiar tus cambios sin commit: {e}"))?;
    }
    let untracked = git(
        &top,
        &["ls-files", "--others", "--exclude-standard", "-z"],
        None,
    )?;
    for p in untracked.split(|b| *b == 0).filter(|p| !p.is_empty()) {
        let rel_p = String::from_utf8_lossy(p).into_owned();
        let (from, to) = (top.join(&rel_p), wt.join(&rel_p));
        if let Some(d) = to.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        let _ = std::fs::copy(&from, &to);
    }

    let dir = wt.join(&rel);
    let shadow = Shadow::open(data_dir, &dir)?;
    let base = shadow.snapshot("copia creada")?;
    Ok(Worktree {
        top,
        wt,
        dir,
        base,
        group,
        integrated: false,
    })
}

/// Indica si el repositorio tiene un commit desde el que se puedan crear worktrees.
pub fn supports_parallel(root: &Path) -> bool {
    crate::git::toplevel(root)
        .is_some_and(|top| git(&top, &["rev-parse", "--verify", "HEAD"], None).is_ok())
}

/// Borra la copia (al cerrar su chat).
pub fn remove(w: &Worktree) {
    let _ = git(
        &w.top,
        &["worktree", "remove", "--force", &w.wt.to_string_lossy()],
        None,
    );
    let _ = std::fs::remove_dir_all(&w.wt);
    let _ = git(&w.top, &["worktree", "prune"], None);
}

/// Archivos que el agente cambió en su copia desde que se creó.
#[cfg(test)]
pub fn changes(
    w: &Worktree,
    data_dir: &Path,
) -> Result<(String, Vec<crate::checkpoint::Change>), String> {
    let shadow = Shadow::open(data_dir, &w.dir)?;
    let now = shadow.snapshot("ahora")?;
    let list = shadow.changes(&w.base, &now)?;
    Ok((now, list))
}

/// Trae al repo los cambios de la copia (desde que se creó). Antes toma una foto
/// del repo para poder deshacerlo. Devuelve cuántos archivos cambió.
pub fn bring(w: &Worktree, data_dir: &Path, main: &Shadow) -> Result<usize, String> {
    bring_changes(w, data_dir, main, false)
}

/// Integra los cambios de una tarea; también acepta que no haya cambios.
pub fn bring_task(w: &Worktree, data_dir: &Path, main: &Shadow) -> Result<usize, String> {
    bring_changes(w, data_dir, main, true)
}

fn bring_changes(
    w: &Worktree,
    data_dir: &Path,
    main: &Shadow,
    allow_empty: bool,
) -> Result<usize, String> {
    let shadow = Shadow::open(data_dir, &w.dir)?;
    let now = shadow.snapshot("traer")?;
    let files = shadow.changes(&w.base, &now)?.len();
    if files == 0 {
        return if allow_empty {
            Ok(0)
        } else {
            Err("Este agente no cambió archivos".into())
        };
    }
    let patch = shadow.diff_patch(&w.base, &now)?;
    main.snapshot("antes de traer cambios de un agente")?;
    main.apply_patch(&patch)?;
    Ok(files)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repo(name: &str) -> (PathBuf, PathBuf) {
        let base = std::env::temp_dir().join(format!("zk-par-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let r = base.join("repo");
        std::fs::create_dir_all(r.join("app")).unwrap();
        let run = |args: &[&str]| {
            assert!(Command::new("git")
                .arg("-C")
                .arg(&r)
                .args(args)
                .status()
                .unwrap()
                .success())
        };
        run(&["init", "-q"]);
        run(&["config", "user.name", "P"]);
        run(&["config", "user.email", "p@e.com"]);
        std::fs::write(r.join("app/main.txt"), "uno\n").unwrap();
        run(&["add", "."]);
        run(&["commit", "-q", "-m", "inicio"]);
        (std::fs::canonicalize(&r).unwrap(), base.join("datos"))
    }

    #[test]
    fn copy_has_uncommitted_state_and_changes_come_back() {
        let (r, data) = repo("flow");
        // Estado sin commit que la copia debe ver.
        std::fs::write(r.join("app/main.txt"), "uno\ndos\n").unwrap();
        std::fs::write(r.join("app/nuevo.txt"), "nuevo\n").unwrap();
        let w = create(&r.join("app"), &data, 7, "junie").unwrap();
        assert!(w.dir.ends_with("app"));
        assert_eq!(
            std::fs::read_to_string(w.dir.join("main.txt")).unwrap(),
            "uno\ndos\n"
        );
        assert!(w.dir.join("nuevo.txt").exists());
        assert_eq!(Worktree::from_body(&w.to_body()).unwrap(), w);

        // El «agente» trabaja en la copia; el repo no se toca.
        std::fs::write(w.dir.join("main.txt"), "uno\ndos\ntres\n").unwrap();
        std::fs::write(w.dir.join("hecho.txt"), "ok\n").unwrap();
        assert!(!r.join("app/hecho.txt").exists());
        let (_, ch) = changes(&w, &data).unwrap();
        assert_eq!(ch.len(), 2);

        // Traer los cambios al repo (la carpeta abierta es app/).
        let main = Shadow::open(&data, &r.join("app")).unwrap();
        assert_eq!(bring(&w, &data, &main).unwrap(), 2);
        assert_eq!(
            std::fs::read_to_string(r.join("app/main.txt")).unwrap(),
            "uno\ndos\ntres\n"
        );
        assert_eq!(
            std::fs::read_to_string(r.join("app/hecho.txt")).unwrap(),
            "ok\n"
        );

        remove(&w);
        assert!(!w.wt.exists());
        let list = String::from_utf8(git(&r, &["worktree", "list"], None).unwrap()).unwrap();
        assert_eq!(list.lines().count(), 1, "{list}");
        let _ = std::fs::remove_dir_all(r.parent().unwrap());
    }

    #[test]
    fn needs_git_with_a_commit() {
        let d = std::env::temp_dir().join(format!("zk-par-nogit-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        assert!(create(&d, &d.join("datos"), 1, "x")
            .unwrap_err()
            .contains("repo de git"));
        Command::new("git")
            .arg("-C")
            .arg(&d)
            .args(["init", "-q"])
            .status()
            .unwrap();
        assert!(create(&d, &d.join("datos"), 1, "x")
            .unwrap_err()
            .contains("commit"));
        let _ = std::fs::remove_dir_all(&d);
    }
}
