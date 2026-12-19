//! Revisión de los cambios que hizo un agente en un turno: aceptar o rechazar
//! por archivo o por bloque, o deshacer el turno completo.
//!
//! El resumen vive en el chat como un mensaje de rol `changes` (JSON) y se
//! actualiza con cada decisión, así queda en el historial.

use crate::checkpoint::{Change, FileDiff, Shadow};
use serde_json::{json, Value};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Decision {
    Pending,
    Accepted,
    Rejected,
    Partial,
}

impl Decision {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pendiente",
            Self::Accepted => "aceptado",
            Self::Rejected => "rechazado",
            Self::Partial => "parcial",
        }
    }
    fn parse(s: &str) -> Self {
        match s {
            "aceptado" => Self::Accepted,
            "rechazado" => Self::Rejected,
            "parcial" => Self::Partial,
            _ => Self::Pending,
        }
    }
    /// Marca corta para listas: · ✓ ✗ ±
    pub fn mark(self) -> &'static str {
        match self {
            Self::Pending => "·",
            Self::Accepted => "✓",
            Self::Rejected => "✗",
            Self::Partial => "±",
        }
    }
}

pub struct ReviewFile {
    pub change: Change,
    pub decision: Decision,
    pub diff: Option<FileDiff>,
    pub rejected_hunks: Vec<bool>,
}

pub struct Review {
    pub chat_id: i64,
    pub msg_index: usize,
    pub before: String,
    pub after: String,
    pub files: Vec<ReviewFile>,
    pub sel: usize,
    pub hunk: usize,
    /// Primera línea visible del diff.
    pub scroll: usize,
    pub note: String,
    /// R pulsado una vez: falta confirmar «deshacer todo».
    pub confirm_all: bool,
    /// Archivos que cambiaron en disco por una decisión (para recargar el editor).
    pub touched: Vec<String>,
    shadow: Shadow,
}

/// Cuerpo del mensaje `changes` para un turno nuevo.
pub fn summary_body(before: &str, after: &str, changes: &[Change]) -> String {
    let files: Vec<Value> = changes
        .iter()
        .map(|c| {
            json!({"path":c.path,"status":c.status.to_string(),"added":c.added,"removed":c.removed,"state":"pendiente"})
        })
        .collect();
    json!({"before":before,"after":after,"files":files}).to_string()
}

/// Lectura tolerante del resumen (para dibujarlo en el chat).
pub fn parse_summary(body: &str) -> Option<Vec<(Change, Decision)>> {
    let v: Value = serde_json::from_str(body).ok()?;
    Some(
        v["files"]
            .as_array()?
            .iter()
            .map(|f| {
                (
                    Change {
                        path: f["path"].as_str().unwrap_or("").to_owned(),
                        status: f["status"]
                            .as_str()
                            .and_then(|s| s.chars().next())
                            .unwrap_or('M'),
                        added: f["added"].as_u64().unwrap_or(0) as usize,
                        removed: f["removed"].as_u64().unwrap_or(0) as usize,
                    },
                    Decision::parse(f["state"].as_str().unwrap_or("")),
                )
            })
            .collect(),
    )
}

impl Review {
    pub fn from_message(
        shadow: Shadow,
        chat_id: i64,
        msg_index: usize,
        body: &str,
    ) -> Result<Self, String> {
        let v: Value =
            serde_json::from_str(body).map_err(|_| "resumen de cambios dañado".to_string())?;
        let (Some(before), Some(after)) = (v["before"].as_str(), v["after"].as_str()) else {
            return Err("resumen de cambios sin fotos".into());
        };
        let files = parse_summary(body)
            .unwrap_or_default()
            .into_iter()
            .map(|(change, decision)| ReviewFile {
                change,
                decision,
                diff: None,
                rejected_hunks: vec![],
            })
            .collect::<Vec<_>>();
        if files.is_empty() {
            return Err("este turno no cambió archivos".into());
        }
        let mut r = Self {
            chat_id,
            msg_index,
            before: before.to_owned(),
            after: after.to_owned(),
            files,
            sel: 0,
            hunk: 0,
            scroll: 0,
            note: String::new(),
            confirm_all: false,
            touched: vec![],
            shadow,
        };
        r.load_diff();
        Ok(r)
    }

    pub fn body(&self) -> String {
        let files: Vec<Value> = self
            .files
            .iter()
            .map(|f| {
                let c = &f.change;
                json!({"path":c.path,"status":c.status.to_string(),"added":c.added,"removed":c.removed,"state":f.decision.as_str()})
            })
            .collect();
        json!({"before":self.before,"after":self.after,"files":files}).to_string()
    }

    pub fn current(&self) -> Option<&ReviewFile> {
        self.files.get(self.sel)
    }

    /// Carga (una vez) el diff del archivo seleccionado.
    pub fn load_diff(&mut self) {
        let (before, after) = (self.before.clone(), self.after.clone());
        let Some(f) = self.files.get_mut(self.sel) else {
            return;
        };
        if f.diff.is_none() {
            match self.shadow.file_diff(&before, &after, &f.change.path) {
                Ok(d) => {
                    // Un archivo rechazado entero cuenta con todos sus bloques rechazados.
                    let all = f.decision == Decision::Rejected;
                    f.rejected_hunks = vec![all; d.hunks.len()];
                    f.diff = Some(d);
                }
                Err(e) => self.note = e,
            }
        }
    }

    pub fn move_file(&mut self, delta: isize) {
        let n = self.files.len() as isize;
        if n == 0 {
            return;
        }
        self.sel = (self.sel as isize + delta).rem_euclid(n) as usize;
        self.hunk = 0;
        self.scroll = 0;
        self.confirm_all = false;
        self.load_diff();
    }

    pub fn move_hunk(&mut self, delta: isize) {
        let n = self
            .current()
            .and_then(|f| f.diff.as_ref())
            .map_or(0, |d| d.hunks.len()) as isize;
        if n == 0 {
            return;
        }
        self.hunk = (self.hunk as isize + delta).clamp(0, n - 1) as usize;
        self.scroll = self.hunk_line(self.hunk);
    }

    /// Línea (dentro del diff dibujado) donde empieza el bloque `i`.
    pub fn hunk_line(&self, i: usize) -> usize {
        self.current()
            .and_then(|f| f.diff.as_ref())
            .map(|d| d.hunks.iter().take(i).map(|h| h.lines().count()).sum())
            .unwrap_or(0)
    }

    fn touch(&mut self, path: String) {
        if !self.touched.contains(&path) {
            self.touched.push(path);
        }
    }

    /// Deja el archivo como lo dejó el agente.
    pub fn accept_file(&mut self) {
        self.confirm_all = false;
        let after = self.after.clone();
        let Some(f) = self.files.get_mut(self.sel) else {
            return;
        };
        if matches!(f.decision, Decision::Rejected | Decision::Partial) {
            if let Err(e) = self.shadow.restore_file(&after, &f.change.path) {
                self.note = e;
                return;
            }
            f.rejected_hunks.iter_mut().for_each(|h| *h = false);
            let path = f.change.path.clone();
            self.touch(path);
        }
        let f = &mut self.files[self.sel];
        f.decision = Decision::Accepted;
        self.note = format!("Aceptado: {}", f.change.path);
    }

    /// Vuelve el archivo a como estaba antes del turno.
    pub fn reject_file(&mut self) {
        self.confirm_all = false;
        let before = self.before.clone();
        let Some(f) = self.files.get_mut(self.sel) else {
            return;
        };
        if f.decision == Decision::Rejected {
            return;
        }
        if let Err(e) = self.shadow.restore_file(&before, &f.change.path) {
            self.note = e;
            return;
        }
        f.decision = Decision::Rejected;
        f.rejected_hunks.iter_mut().for_each(|h| *h = true);
        let path = f.change.path.clone();
        self.note = format!("Rechazado: {path}");
        self.touch(path);
    }

    /// Deshace solo el bloque seleccionado.
    pub fn reject_hunk(&mut self) {
        self.confirm_all = false;
        let hunk = self.hunk;
        let Some(f) = self.files.get_mut(self.sel) else {
            return;
        };
        let Some(d) = f.diff.as_ref() else { return };
        if d.binary || d.hunks.is_empty() {
            self.note = "Este archivo no tiene bloques: usa r para rechazarlo entero".into();
            return;
        }
        if f.rejected_hunks.get(hunk) == Some(&true) {
            self.note = "Ese bloque ya está rechazado".into();
            return;
        }
        if let Err(e) = self.shadow.revert_hunk(d, hunk) {
            self.note = e;
            return;
        }
        f.rejected_hunks[hunk] = true;
        f.decision = if f.rejected_hunks.iter().all(|h| *h) {
            Decision::Rejected
        } else {
            Decision::Partial
        };
        let path = f.change.path.clone();
        self.note = format!("Bloque {} rechazado en {path}", hunk + 1);
        self.touch(path);
        let n = self.files[self.sel].rejected_hunks.len();
        if hunk + 1 < n {
            self.move_hunk(1);
        }
    }

    pub fn accept_all(&mut self) {
        self.confirm_all = false;
        for f in &mut self.files {
            if f.decision == Decision::Pending {
                f.decision = Decision::Accepted;
            }
        }
        self.note = "Aceptados los archivos pendientes".into();
    }

    /// Primera pulsación pide confirmar; la segunda deshace el turno completo.
    pub fn reject_all(&mut self) {
        if !self.confirm_all {
            self.confirm_all = true;
            self.note = "R otra vez para deshacer TODO lo que hizo este turno".into();
            return;
        }
        self.confirm_all = false;
        let before = self.before.clone();
        let mut errors = vec![];
        let mut touched = vec![];
        for f in &mut self.files {
            if f.decision == Decision::Rejected {
                continue;
            }
            match self.shadow.restore_file(&before, &f.change.path) {
                Ok(()) => {
                    f.decision = Decision::Rejected;
                    f.rejected_hunks.iter_mut().for_each(|h| *h = true);
                    touched.push(f.change.path.clone());
                }
                Err(e) => errors.push(format!("{}: {e}", f.change.path)),
            }
        }
        for p in touched {
            self.touch(p);
        }
        self.note = if errors.is_empty() {
            "Turno deshecho: todos los archivos volvieron a como estaban".into()
        } else {
            format!("No se pudo deshacer: {}", errors.join("; "))
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn review_flow_updates_files_and_summary() {
        let base = std::env::temp_dir().join(format!("zk-review-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let root = base.join("p");
        std::fs::create_dir_all(&root).unwrap();
        let body: String = (1..=14).map(|i| format!("l{i}\n")).collect();
        std::fs::write(root.join("a.txt"), &body).unwrap();
        std::fs::write(root.join("b.txt"), "b\n").unwrap();
        let s = Shadow::open(&base.join("d"), &root).unwrap();
        let before = s.snapshot("a").unwrap();
        std::fs::write(
            root.join("a.txt"),
            body.replace("l1\n", "L1\n").replace("l14\n", "L14\n"),
        )
        .unwrap();
        std::fs::write(root.join("b.txt"), "B\n").unwrap();
        std::fs::write(root.join("c.txt"), "nuevo\n").unwrap();
        let after = s.snapshot("b").unwrap();
        let mut changes = s.changes(&before, &after).unwrap();
        changes.sort_by(|a, b| a.path.cmp(&b.path));
        let msg = summary_body(&before, &after, &changes);

        let mut r = Review::from_message(s, 1, 0, &msg).unwrap();
        assert_eq!(r.files.len(), 3);
        // a.txt: rechazar solo el 2.º bloque.
        assert_eq!(r.current().unwrap().diff.as_ref().unwrap().hunks.len(), 2);
        r.move_hunk(1);
        r.reject_hunk();
        assert_eq!(r.files[0].decision, Decision::Partial);
        let a = std::fs::read_to_string(root.join("a.txt")).unwrap();
        assert!(a.starts_with("L1\n") && a.ends_with("l14\n"));
        // Aceptar de nuevo devuelve la versión del agente.
        r.accept_file();
        assert!(std::fs::read_to_string(root.join("a.txt"))
            .unwrap()
            .ends_with("L14\n"));
        // b.txt: rechazar entero.
        r.move_file(1);
        r.reject_file();
        assert_eq!(std::fs::read_to_string(root.join("b.txt")).unwrap(), "b\n");
        // Deshacer todo pide confirmación y borra el archivo nuevo.
        r.reject_all();
        assert!(root.join("c.txt").exists());
        r.reject_all();
        assert!(!root.join("c.txt").exists());
        assert!(r.files.iter().all(|f| f.decision == Decision::Rejected));
        let states: Vec<_> = parse_summary(&r.body())
            .unwrap()
            .into_iter()
            .map(|(_, d)| d)
            .collect();
        assert_eq!(states, vec![Decision::Rejected; 3]);
        assert_eq!(r.touched.len(), 3);
        let _ = std::fs::remove_dir_all(&base);
    }
}
