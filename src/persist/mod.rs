//! Persistencia a prueba de cortes de luz (SQLite en modo WAL, `synchronous=FULL`).
//!
//! Qué se guarda, por proyecto (carpeta raíz):
//! - **drafts**: borrador del archivo abierto mientras tiene cambios sin guardar.
//! - **state**: disposición (paneles visibles, zoom, foco), archivo abierto y cursor.
//! - **sessions**: pestañas de agentes y terminales abiertas.
//! - **snapshots**: texto de la pantalla + historial de cada sesión (para restaurarla).
//! - **inputs**: lo que escribiste (comandos y prompts a los agentes), para consultar/buscar.
//! - **composers**: el texto que estás escribiendo y todavía no enviaste.
//! - **chats / messages**: la conversación de cada agente (lo que escribiste y lo que respondió).
//! - **kb_files / kb_chunks**: índice vectorial del proyecto (mapa para los agentes).
//!
//! Todas las escrituras van a un hilo propio que agrupa mensajes en transacciones:
//! la interfaz nunca espera al disco. Las lecturas (solo al arrancar) usan conexiones
//! cortas independientes.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rusqlite::{params, Connection, OptionalExtension};

/// Días que se conservan las sesiones cerradas (y su historial).
const KEEP_CLOSED_DAYS: i64 = 30;

pub fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Id único para una sesión (microsegundos desde la época + contador).
pub fn new_session_id() -> i64 {
    static COUNTER: AtomicI64 = AtomicI64::new(0);
    let micros = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_micros() as i64)
        .unwrap_or(0);
    micros + COUNTER.fetch_add(1, Ordering::Relaxed)
}

/// Carpeta de datos: `$ZK_DATA_DIR`, `$XDG_DATA_HOME/zk-terminal` o `~/.local/share/zk-terminal`.
pub fn data_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("ZK_DATA_DIR") {
        return PathBuf::from(d);
    }
    if let Some(x) = std::env::var_os("XDG_DATA_HOME") {
        return PathBuf::from(x).join("zk-terminal");
    }
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    home.join(".local/share/zk-terminal")
}

/// Preferencias globales (todas las carpetas): `clave=valor` por línea.
pub fn pref(key: &str) -> Option<String> {
    let text = std::fs::read_to_string(data_dir().join("prefs")).ok()?;
    text.lines()
        .find_map(|l| l.strip_prefix(key)?.strip_prefix('=').map(str::to_owned))
}

pub fn set_pref(key: &str, value: &str) {
    if cfg!(test) {
        return;
    }
    let path = data_dir().join("prefs");
    let old = std::fs::read_to_string(&path).unwrap_or_default();
    let mut lines: Vec<String> = old
        .lines()
        .filter(|l| !l.starts_with(&format!("{key}=")))
        .map(str::to_owned)
        .collect();
    lines.push(format!("{key}={value}"));
    let _ = std::fs::create_dir_all(data_dir());
    let _ = std::fs::write(path, lines.join("\n") + "\n");
}

pub fn default_db_path() -> PathBuf {
    data_dir().join("zk.db")
}

#[derive(Debug, Clone)]
pub struct StoredSession {
    pub id: i64,
    pub kind: String,
    pub title: String,
    pub cwd: String,
    pub command: String,
    pub snapshot: Option<String>,
}

#[derive(Debug, Clone)]
pub struct HistoryRow {
    pub ts: i64,
    pub root: String,
    pub title: String,
    pub text: String,
}

enum Msg {
    State(String, String),
    SessionOpen {
        id: i64,
        kind: String,
        title: String,
        cwd: String,
        command: String,
        ord: i64,
    },
    SessionClose(i64),
    Input(i64, String),
    Snapshot(i64, String),
    Draft(String, String),
    DraftDelete(String),
    Composer(i64, String),
    ChatUpsert {
        id: i64,
        agent: String,
        title: String,
        session: Option<String>,
        draft: String,
    },
    ChatMessage {
        id: i64,
        role: String,
        body: String,
    },
    ChatMessageReplace {
        id: i64,
        role: String,
        old: String,
        new: String,
    },
    ChatDraft {
        id: i64,
        text: String,
    },
    ChatClose(i64),
    Flush(Sender<()>),
}

/// Conversación de un agente, con sus mensajes en orden.
#[derive(Debug, Clone)]
pub struct StoredChat {
    pub id: i64,
    pub agent: String,
    pub title: String,
    pub cli_session: Option<String>,
    pub draft: String,
    pub messages: Vec<StoredMsg>,
}

#[derive(Debug, Clone)]
pub struct StoredMsg {
    pub role: String,
    pub body: String,
}

/// Asa clonable hacia la base de datos (envía mensajes al hilo escritor).
#[derive(Clone)]
pub struct Store {
    tx: Sender<Msg>,
    ws: i64,
    db: PathBuf,
}

impl Store {
    pub(crate) fn db_path(&self) -> &Path {
        &self.db
    }

    pub(crate) fn ws(&self) -> i64 {
        self.ws
    }
}

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS workspaces(
    id INTEGER PRIMARY KEY,
    root TEXT NOT NULL UNIQUE,
    last_used INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS state(
    ws INTEGER NOT NULL,
    key TEXT NOT NULL,
    value TEXT NOT NULL,
    PRIMARY KEY(ws, key)
);
CREATE TABLE IF NOT EXISTS sessions(
    id INTEGER PRIMARY KEY,
    ws INTEGER NOT NULL,
    kind TEXT NOT NULL,
    title TEXT NOT NULL,
    cwd TEXT NOT NULL,
    command TEXT NOT NULL,
    ord INTEGER NOT NULL,
    created INTEGER NOT NULL,
    closed INTEGER
);
CREATE TABLE IF NOT EXISTS snapshots(
    session INTEGER PRIMARY KEY,
    text TEXT NOT NULL,
    updated INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS inputs(
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    session INTEGER NOT NULL,
    ts INTEGER NOT NULL,
    text TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS inputs_session ON inputs(session);
CREATE TABLE IF NOT EXISTS drafts(
    ws INTEGER NOT NULL,
    path TEXT NOT NULL,
    content TEXT NOT NULL,
    updated INTEGER NOT NULL,
    PRIMARY KEY(ws, path)
);
CREATE TABLE IF NOT EXISTS composers(
    session INTEGER PRIMARY KEY,
    text TEXT NOT NULL,
    updated INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS kb_files(
    ws INTEGER NOT NULL,
    path TEXT NOT NULL,
    mtime INTEGER NOT NULL,
    PRIMARY KEY(ws, path)
);
CREATE TABLE IF NOT EXISTS kb_chunks(
    id INTEGER PRIMARY KEY,
    ws INTEGER NOT NULL,
    path TEXT NOT NULL,
    start_line INTEGER NOT NULL,
    end_line INTEGER NOT NULL,
    text TEXT NOT NULL,
    vec BLOB NOT NULL
);
CREATE INDEX IF NOT EXISTS kb_chunks_ws ON kb_chunks(ws, path);
CREATE TABLE IF NOT EXISTS chats(
    id INTEGER PRIMARY KEY,
    ws INTEGER NOT NULL,
    agent TEXT NOT NULL,
    title TEXT NOT NULL,
    cli_session TEXT,
    draft TEXT NOT NULL DEFAULT '',
    updated INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS chats_ws ON chats(ws, updated);
CREATE TABLE IF NOT EXISTS messages(
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    chat INTEGER NOT NULL,
    role TEXT NOT NULL,
    body TEXT NOT NULL,
    ts INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS messages_chat ON messages(chat, id);
";

pub(crate) fn configure(conn: &Connection) -> rusqlite::Result<()> {
    conn.busy_timeout(Duration::from_secs(5))?;
    // journal_mode devuelve una fila, por eso query_row.
    conn.query_row("PRAGMA journal_mode=WAL", [], |r| r.get::<_, String>(0))?;
    // FULL: cada commit hace fsync (sobrevive a cortes de luz).
    conn.execute_batch("PRAGMA synchronous=FULL;")?;
    Ok(())
}

#[cfg(unix)]
fn restrict_permissions(path: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode));
}
#[cfg(not(unix))]
fn restrict_permissions(_path: &Path, _mode: u32) {}

impl Store {
    /// Abre la base de datos por defecto para el proyecto `root`.
    pub fn open(root: &Path) -> Result<Store, String> {
        Self::open_at(&default_db_path(), root)
    }

    pub fn open_at(db: &Path, root: &Path) -> Result<Store, String> {
        let err = |e: &dyn std::fmt::Display| e.to_string();
        if let Some(dir) = db.parent() {
            std::fs::create_dir_all(dir).map_err(|e| err(&e))?;
            restrict_permissions(dir, 0o700);
        }
        let conn = Connection::open(db).map_err(|e| err(&e))?;
        configure(&conn).map_err(|e| err(&e))?;
        conn.execute_batch(SCHEMA).map_err(|e| err(&e))?;
        restrict_permissions(db, 0o600);

        let root_s = root.to_string_lossy().to_string();
        conn.execute(
            "INSERT INTO workspaces(root, last_used) VALUES(?1, ?2)
             ON CONFLICT(root) DO UPDATE SET last_used = excluded.last_used",
            params![root_s, now_secs()],
        )
        .map_err(|e| err(&e))?;
        let ws: i64 = conn
            .query_row(
                "SELECT id FROM workspaces WHERE root = ?1",
                params![root_s],
                |r| r.get(0),
            )
            .map_err(|e| err(&e))?;

        prune(&conn);

        let wconn = Connection::open(db).map_err(|e| err(&e))?;
        configure(&wconn).map_err(|e| err(&e))?;
        let (tx, rx) = mpsc::channel();
        thread::Builder::new()
            .name("zk-store-writer".into())
            .spawn(move || writer_loop(rx, wconn, ws))
            .map_err(|e| err(&e))?;

        Ok(Store {
            tx,
            ws,
            db: db.to_path_buf(),
        })
    }

    // ------------------------------------------------------------ escritura

    pub fn set_state(&self, key: &str, value: &str) {
        let _ = self.tx.send(Msg::State(key.into(), value.into()));
    }

    pub fn session_open(
        &self,
        id: i64,
        kind: &str,
        title: &str,
        cwd: &str,
        command: &str,
        ord: usize,
    ) {
        let _ = self.tx.send(Msg::SessionOpen {
            id,
            kind: kind.into(),
            title: title.into(),
            cwd: cwd.into(),
            command: command.into(),
            ord: ord as i64,
        });
    }

    pub fn session_close(&self, id: i64) {
        let _ = self.tx.send(Msg::SessionClose(id));
    }

    pub fn input(&self, session: i64, text: &str) {
        let _ = self.tx.send(Msg::Input(session, text.into()));
    }

    pub fn snapshot(&self, session: i64, text: String) {
        let _ = self.tx.send(Msg::Snapshot(session, text));
    }

    pub fn draft(&self, path: &str, content: &str) {
        let _ = self.tx.send(Msg::Draft(path.into(), content.into()));
    }

    pub fn draft_delete(&self, path: &str) {
        let _ = self.tx.send(Msg::DraftDelete(path.into()));
    }

    /// Texto escrito en un chat y todavía no enviado. Cadena vacía lo borra.
    pub fn composer(&self, session: i64, text: &str) {
        let _ = self.tx.send(Msg::Composer(session, text.into()));
    }

    pub fn upsert_chat(
        &self,
        id: i64,
        agent: &str,
        title: &str,
        session: Option<&str>,
        draft: &str,
    ) {
        let _ = self.tx.send(Msg::ChatUpsert {
            id,
            agent: agent.into(),
            title: title.into(),
            session: session.map(str::to_string),
            draft: draft.into(),
        });
    }

    pub fn chat_message(&self, id: i64, role: &str, body: &str) {
        let _ = self.tx.send(Msg::ChatMessage {
            id,
            role: role.into(),
            body: body.into(),
        });
    }

    /// Reemplaza el cuerpo de un mensaje ya guardado (p. ej. el resumen de cambios
    /// cuando se acepta o rechaza un archivo).
    pub fn chat_message_replace(&self, id: i64, role: &str, old: &str, new: &str) {
        let _ = self.tx.send(Msg::ChatMessageReplace {
            id,
            role: role.into(),
            old: old.into(),
            new: new.into(),
        });
    }

    pub fn chat_draft(&self, id: i64, text: &str) {
        let _ = self.tx.send(Msg::ChatDraft {
            id,
            text: text.into(),
        });
    }

    pub fn chat_close(&self, id: i64) {
        let _ = self.tx.send(Msg::ChatClose(id));
    }

    /// Espera (máx. 3 s) a que todo lo enviado hasta ahora esté confirmado en disco.
    pub fn flush(&self) {
        let (ack_tx, ack_rx) = mpsc::channel();
        if self.tx.send(Msg::Flush(ack_tx)).is_ok() {
            let _ = ack_rx.recv_timeout(Duration::from_secs(3));
        }
    }

    // -------------------------------------------------------------- lectura

    fn read<R>(&self, f: impl FnOnce(&Connection) -> rusqlite::Result<R>) -> Option<R> {
        let conn = Connection::open(&self.db).ok()?;
        conn.busy_timeout(Duration::from_secs(5)).ok()?;
        f(&conn).ok()
    }

    pub fn state(&self) -> HashMap<String, String> {
        self.read(|c| {
            let mut st = c.prepare("SELECT key, value FROM state WHERE ws = ?1")?;
            let rows = st.query_map(params![self.ws], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })?;
            rows.collect()
        })
        .unwrap_or_default()
    }

    /// Borrador guardado para `path` (clave vacía = buffer sin nombre): (contenido, segundo de guardado).
    pub fn load_draft(&self, path: &str) -> Option<(String, i64)> {
        self.read(|c| {
            c.query_row(
                "SELECT content, updated FROM drafts WHERE ws = ?1 AND path = ?2",
                params![self.ws, path],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)),
            )
            .optional()
        })
        .flatten()
    }

    /// Lo que había escrito en el chat `session` y no llegó a enviar.
    pub fn load_composer(&self, session: i64) -> Option<String> {
        self.read(|c| {
            c.query_row(
                "SELECT text FROM composers WHERE session = ?1",
                params![session],
                |r| r.get::<_, String>(0),
            )
            .optional()
        })
        .flatten()
        .filter(|t| !t.is_empty())
    }

    /// Sesiones que quedaron abiertas (cerradas = NULL), con su última pantalla.
    pub fn load_sessions(&self) -> Vec<StoredSession> {
        self.read(|c| {
            let mut st = c.prepare(
                "SELECT s.id, s.kind, s.title, s.cwd, s.command, n.text
                 FROM sessions s LEFT JOIN snapshots n ON n.session = s.id
                 WHERE s.ws = ?1 AND s.closed IS NULL
                 ORDER BY s.kind, s.ord, s.id",
            )?;
            let rows = st.query_map(params![self.ws], |r| {
                Ok(StoredSession {
                    id: r.get(0)?,
                    kind: r.get(1)?,
                    title: r.get(2)?,
                    cwd: r.get(3)?,
                    command: r.get(4)?,
                    snapshot: r.get(5)?,
                })
            })?;
            rows.collect()
        })
        .unwrap_or_default()
    }

    /// Chats del proyecto, con el texto de cada turno.
    pub fn load_chats(&self) -> Vec<StoredChat> {
        self.read(|c| {
            let mut st = c.prepare(
                "SELECT id, agent, title, cli_session, draft FROM chats
                 WHERE ws = ?1 ORDER BY updated, id",
            )?;
            let headers: Vec<(i64, String, String, Option<String>, String)> = st
                .query_map(params![self.ws], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            drop(st);
            let mut chats = Vec::new();
            for (id, agent, title, cli_session, draft) in headers {
                let mut ms =
                    c.prepare("SELECT role, body FROM messages WHERE chat = ?1 ORDER BY id")?;
                let messages = ms
                    .query_map(params![id], |r| {
                        Ok(StoredMsg {
                            role: r.get(0)?,
                            body: r.get(1)?,
                        })
                    })?
                    .collect::<Result<Vec<_>, _>>()?;
                chats.push(StoredChat {
                    id,
                    agent,
                    title,
                    cli_session,
                    draft,
                    messages,
                });
            }
            Ok(chats)
        })
        .unwrap_or_default()
    }
}

fn prune(conn: &Connection) {
    let cutoff = now_secs() - KEEP_CLOSED_DAYS * 86_400;
    let _ = conn.execute_batch(&format!(
        "DELETE FROM snapshots WHERE session IN (SELECT id FROM sessions WHERE closed IS NOT NULL AND closed < {cutoff});
         DELETE FROM inputs    WHERE session IN (SELECT id FROM sessions WHERE closed IS NOT NULL AND closed < {cutoff});
         DELETE FROM sessions  WHERE closed IS NOT NULL AND closed < {cutoff};
         DELETE FROM composers WHERE session IN (SELECT id FROM sessions WHERE closed IS NOT NULL AND closed < {cutoff});"
    ));
}

fn writer_loop(rx: Receiver<Msg>, mut conn: Connection, ws: i64) {
    while let Ok(first) = rx.recv() {
        let mut batch = vec![first];
        while let Ok(m) = rx.try_recv() {
            batch.push(m);
            if batch.len() >= 512 {
                break;
            }
        }

        let mut acks: Vec<Sender<()>> = Vec::new();
        match conn.transaction() {
            Ok(tx) => {
                for m in batch {
                    let _ = apply(&tx, ws, m, &mut acks);
                }
                let _ = tx.commit();
            }
            Err(_) => {
                for m in batch {
                    if let Msg::Flush(a) = m {
                        acks.push(a);
                    }
                }
            }
        }
        for a in acks {
            let _ = a.send(());
        }
    }
}

fn apply(c: &Connection, ws: i64, m: Msg, acks: &mut Vec<Sender<()>>) -> rusqlite::Result<()> {
    match m {
        Msg::State(k, v) => {
            c.execute(
                "INSERT INTO state(ws, key, value) VALUES(?1, ?2, ?3)
                 ON CONFLICT(ws, key) DO UPDATE SET value = excluded.value",
                params![ws, k, v],
            )?;
        }
        Msg::SessionOpen {
            id,
            kind,
            title,
            cwd,
            command,
            ord,
        } => {
            c.execute(
                "INSERT INTO sessions(id, ws, kind, title, cwd, command, ord, created, closed)
                 VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, NULL)
                 ON CONFLICT(id) DO UPDATE SET title = excluded.title, ord = excluded.ord, closed = NULL",
                params![id, ws, kind, title, cwd, command, ord, now_secs()],
            )?;
        }
        Msg::SessionClose(id) => {
            c.execute(
                "UPDATE sessions SET closed = ?2 WHERE id = ?1",
                params![id, now_secs()],
            )?;
        }
        Msg::Input(id, text) => {
            c.execute(
                "INSERT INTO inputs(session, ts, text) VALUES(?1, ?2, ?3)",
                params![id, now_secs(), text],
            )?;
        }
        Msg::Snapshot(id, text) => {
            c.execute(
                "INSERT INTO snapshots(session, text, updated) VALUES(?1, ?2, ?3)
                 ON CONFLICT(session) DO UPDATE SET text = excluded.text, updated = excluded.updated",
                params![id, text, now_secs()],
            )?;
        }
        Msg::Draft(path, content) => {
            c.execute(
                "INSERT INTO drafts(ws, path, content, updated) VALUES(?1, ?2, ?3, ?4)
                 ON CONFLICT(ws, path) DO UPDATE SET content = excluded.content, updated = excluded.updated",
                params![ws, path, content, now_secs()],
            )?;
        }
        Msg::DraftDelete(path) => {
            c.execute(
                "DELETE FROM drafts WHERE ws = ?1 AND path = ?2",
                params![ws, path],
            )?;
        }
        Msg::Composer(session, text) => {
            if text.is_empty() {
                c.execute("DELETE FROM composers WHERE session = ?1", params![session])?;
            } else {
                c.execute(
                    "INSERT INTO composers(session, text, updated) VALUES(?1, ?2, ?3)
                     ON CONFLICT(session) DO UPDATE SET text = excluded.text, updated = excluded.updated",
                    params![session, text, now_secs()],
                )?;
            }
        }
        Msg::ChatUpsert {
            id,
            agent,
            title,
            session,
            draft,
        } => {
            c.execute(
                "INSERT INTO chats(id, ws, agent, title, cli_session, draft, updated)
                 VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7)
                 ON CONFLICT(id) DO UPDATE SET
                    title = excluded.title,
                    cli_session = excluded.cli_session,
                    draft = excluded.draft,
                    updated = excluded.updated",
                params![id, ws, agent, title, session, draft, now_secs()],
            )?;
        }
        Msg::ChatMessage { id, role, body } => {
            c.execute(
                "INSERT INTO messages(chat, role, body, ts) VALUES(?1, ?2, ?3, ?4)",
                params![id, role, body, now_secs()],
            )?;
        }
        Msg::ChatMessageReplace { id, role, old, new } => {
            c.execute(
                "UPDATE messages SET body = ?1 WHERE chat = ?2 AND role = ?3 AND body = ?4",
                params![new, id, role, old],
            )?;
        }
        Msg::ChatDraft { id, text } => {
            c.execute(
                "UPDATE chats SET draft = ?1, updated = ?2 WHERE id = ?3 AND ws = ?4",
                params![text, now_secs(), id, ws],
            )?;
        }
        Msg::ChatClose(id) => {
            c.execute("DELETE FROM messages WHERE chat = ?1", params![id])?;
            c.execute(
                "DELETE FROM chats WHERE id = ?1 AND ws = ?2",
                params![id, ws],
            )?;
        }
        Msg::Flush(a) => acks.push(a),
    }
    Ok(())
}

/// Historial de lo escrito (más reciente primero), opcionalmente filtrado por texto.
/// Carpetas abiertas antes, de la más reciente a la más antigua (solo las que existen).
pub fn recent_workspaces(db: &Path, limit: usize) -> Vec<String> {
    let Ok(conn) = Connection::open(db) else {
        return vec![];
    };
    let Ok(mut st) = conn.prepare("SELECT root FROM workspaces ORDER BY last_used DESC LIMIT ?1")
    else {
        return vec![];
    };
    let rows = st.query_map(params![limit as i64 * 2], |r| r.get::<_, String>(0));
    let Ok(rows) = rows else { return vec![] };
    rows.flatten()
        .filter(|r| Path::new(r).is_dir())
        .take(limit)
        .collect()
}

pub fn history(db: &Path, query: Option<&str>, limit: usize) -> Result<Vec<HistoryRow>, String> {
    let conn = Connection::open(db).map_err(|e| e.to_string())?;
    let pattern = format!("%{}%", query.unwrap_or(""));
    let mut st = conn
        .prepare(
            "SELECT i.ts, w.root, s.title, i.text
             FROM inputs i
             JOIN sessions s ON s.id = i.session
             JOIN workspaces w ON w.id = s.ws
             WHERE i.text LIKE ?1
             ORDER BY i.id DESC LIMIT ?2",
        )
        .map_err(|e| e.to_string())?;
    let rows = st
        .query_map(params![pattern, limit as i64], |r| {
            Ok(HistoryRow {
                ts: r.get(0)?,
                root: r.get(1)?,
                title: r.get(2)?,
                text: r.get(3)?,
            })
        })
        .map_err(|e| e.to_string())?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())
}

/// Fecha UTC `YYYY-MM-DD HH:MM` a partir de segundos Unix (sin dependencias externas).
pub fn format_ts(secs: i64) -> String {
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    // Algoritmo de Howard Hinnant (días desde 1970-01-01 → fecha civil).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!(
        "{y:04}-{m:02}-{d:02} {:02}:{:02}",
        rem / 3600,
        (rem % 3600) / 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp_db(name: &str) -> (PathBuf, PathBuf) {
        let dir = std::env::temp_dir().join(format!(
            "zk-store-{name}-{}-{}",
            std::process::id(),
            new_session_id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        (dir.join("zk.db"), dir)
    }

    #[test]
    fn draft_state_and_sessions_roundtrip() {
        let (db, dir) = tmp_db("rt");
        let root = Path::new("/proyecto/a");
        let s = Store::open_at(&db, root).unwrap();
        s.draft("src/main.rs", "fn main() {}");
        s.set_state("zoom", "1");
        s.session_open(10, "agent", "claude 1", "/proyecto/a", "claude", 0);
        s.snapshot(10, "linea 1\nlinea 2".into());
        s.input(10, "explícame el código");
        s.flush();

        let again = Store::open_at(&db, root).unwrap();
        let (content, updated) = again.load_draft("src/main.rs").unwrap();
        assert_eq!(content, "fn main() {}");
        assert!(updated > 0);
        s.composer(10, "pregunta a medias");
        s.flush();
        assert_eq!(
            again.load_composer(10).as_deref(),
            Some("pregunta a medias")
        );
        again.composer(10, "");
        again.flush();
        assert!(again.load_composer(10).is_none());
        assert_eq!(again.state().get("zoom").map(String::as_str), Some("1"));
        let sess = again.load_sessions();
        assert_eq!(sess.len(), 1);
        assert_eq!(sess[0].command, "claude");
        assert_eq!(sess[0].snapshot.as_deref(), Some("linea 1\nlinea 2"));

        again.draft_delete("src/main.rs");
        again.session_close(10);
        again.flush();
        assert!(again.load_draft("src/main.rs").is_none());
        assert!(again.load_sessions().is_empty());

        let hist = history(&db, Some("código"), 10).unwrap();
        assert_eq!(hist.len(), 1);
        assert_eq!(hist[0].text, "explícame el código");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn workspaces_are_isolated() {
        let (db, dir) = tmp_db("iso");
        let a = Store::open_at(&db, Path::new("/a")).unwrap();
        let b = Store::open_at(&db, Path::new("/b")).unwrap();
        a.draft("", "borrador A");
        a.flush();
        assert!(b.load_draft("").is_none());
        assert_eq!(a.load_draft("").unwrap().0, "borrador A");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn data_survives_without_clean_shutdown() {
        // Simula un corte: se envía y se confirma (flush) pero nunca se cierra la conexión.
        let (db, dir) = tmp_db("crash");
        let s = Store::open_at(&db, Path::new("/x")).unwrap();
        s.draft("a.txt", "no perder esto");
        s.flush();
        std::mem::forget(s); // sin Drop ni cierre ordenado
        let r = Store::open_at(&db, Path::new("/x")).unwrap();
        assert_eq!(r.load_draft("a.txt").unwrap().0, "no perder esto");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn formats_dates() {
        assert_eq!(format_ts(0), "1970-01-01 00:00");
        assert_eq!(format_ts(1_796_535_600), "2026-12-06 05:40");
    }

    #[test]
    #[cfg(unix)]
    fn db_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let (db, dir) = tmp_db("perm");
        let _s = Store::open_at(&db, Path::new("/p")).unwrap();
        let mode = std::fs::metadata(&db).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn chat_transcript_and_unsent_draft_roundtrip() {
        let (db, dir) = tmp_db("chat");
        let s = Store::open_at(&db, Path::new("/proy")).unwrap();
        s.upsert_chat(7, "codex", "Codex", None, "a medias");
        s.chat_message(7, "user", "arregla el índice");
        s.chat_message(7, "assistant", "listo");
        s.flush();

        let again = Store::open_at(&db, Path::new("/proy")).unwrap();
        let chats = again.load_chats();
        assert_eq!(chats.len(), 1);
        assert_eq!(chats[0].agent, "codex");
        assert_eq!(chats[0].draft, "a medias");
        assert_eq!(chats[0].messages.len(), 2);
        assert_eq!(chats[0].messages[0].body, "arregla el índice");
        assert_eq!(chats[0].messages[1].role, "assistant");

        again.upsert_chat(7, "codex", "arregla el índice", Some("sess-1"), "");
        again.flush();
        let chats = again.load_chats();
        assert_eq!(chats[0].cli_session.as_deref(), Some("sess-1"));
        assert!(chats[0].draft.is_empty());
        assert_eq!(
            chats[0].messages.len(),
            2,
            "el upsert no duplica los mensajes"
        );

        again.chat_close(7);
        again.flush();
        assert!(again.load_chats().is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }
}
