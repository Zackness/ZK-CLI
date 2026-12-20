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
    RunCreate {
        id: i64,
        title: String,
        prompt: String,
    },
    RunUpdate {
        id: i64,
        status: RunStatus,
        result: Option<String>,
        error: Option<String>,
    },
    TaskCreate {
        id: i64,
        run_id: i64,
        title: String,
        description: String,
        agent: Option<String>,
        dependencies: Vec<i64>,
    },
    TaskPlanComplete {
        run_id: i64,
        task_id: i64,
        result: String,
        tasks: Vec<TaskPlanEntry>,
        ack: Sender<Result<(), String>>,
    },
    TaskUpdate {
        id: i64,
        status: TaskStatus,
        result: Option<String>,
        error: Option<String>,
    },
    ScheduleReadyTasks {
        max_running: usize,
        ack: Sender<Result<Vec<Task>, String>>,
    },
    RecoverInterruptedTasks(Sender<Result<(), String>>),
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunStatus {
    Planning,
    Running,
    Blocked,
    Reviewing,
    Failed,
    Completed,
    Cancelled,
}

impl RunStatus {
    fn as_str(self) -> &'static str {
        match self {
            Self::Planning => "planning",
            Self::Running => "running",
            Self::Blocked => "blocked",
            Self::Reviewing => "reviewing",
            Self::Failed => "failed",
            Self::Completed => "completed",
            Self::Cancelled => "cancelled",
        }
    }

    fn from_str(value: &str) -> Option<Self> {
        Some(match value {
            "planning" => Self::Planning,
            "running" => Self::Running,
            "blocked" => Self::Blocked,
            "reviewing" => Self::Reviewing,
            "failed" => Self::Failed,
            "completed" => Self::Completed,
            "cancelled" => Self::Cancelled,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskStatus {
    Pending,
    Ready,
    Running,
    Blocked,
    Reviewing,
    Failed,
    Completed,
    Cancelled,
}

impl TaskStatus {
    fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Ready => "ready",
            Self::Running => "running",
            Self::Blocked => "blocked",
            Self::Reviewing => "reviewing",
            Self::Failed => "failed",
            Self::Completed => "completed",
            Self::Cancelled => "cancelled",
        }
    }

    fn from_str(value: &str) -> Option<Self> {
        Some(match value {
            "pending" => Self::Pending,
            "ready" => Self::Ready,
            "running" => Self::Running,
            "blocked" => Self::Blocked,
            "reviewing" => Self::Reviewing,
            "failed" => Self::Failed,
            "completed" => Self::Completed,
            "cancelled" => Self::Cancelled,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone)]
pub struct Run {
    pub id: i64,
    pub title: String,
    pub prompt: String,
    pub status: RunStatus,
    pub result: Option<String>,
    pub error: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
    pub tasks: Vec<Task>,
}

#[derive(Debug, Clone)]
pub struct Task {
    pub id: i64,
    pub run_id: i64,
    pub title: String,
    pub description: String,
    pub agent: Option<String>,
    pub status: TaskStatus,
    pub dependencies: Vec<i64>,
    pub result: Option<String>,
    pub error: Option<String>,
    pub attempts: i64,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone)]
pub struct TaskPlanItem {
    pub title: String,
    pub description: String,
    /// Índices de tareas anteriores en el plan.
    pub dependencies: Vec<usize>,
}

struct TaskPlanEntry {
    id: i64,
    title: String,
    description: String,
    agent: String,
    dependencies: Vec<i64>,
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
CREATE TABLE IF NOT EXISTS runs(
    id INTEGER PRIMARY KEY,
    ws INTEGER NOT NULL,
    title TEXT NOT NULL,
    prompt TEXT NOT NULL,
    status TEXT NOT NULL CHECK(status IN ('planning', 'running', 'blocked', 'reviewing', 'failed', 'completed', 'cancelled')),
    result TEXT,
    error TEXT,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    FOREIGN KEY(ws) REFERENCES workspaces(id) ON DELETE CASCADE
);
CREATE INDEX IF NOT EXISTS runs_ws ON runs(ws, created_at, id);
CREATE TABLE IF NOT EXISTS tasks(
    id INTEGER PRIMARY KEY,
    run_id INTEGER NOT NULL,
    title TEXT NOT NULL,
    description TEXT NOT NULL,
    agent TEXT,
    status TEXT NOT NULL CHECK(status IN ('pending', 'ready', 'running', 'blocked', 'reviewing', 'failed', 'completed', 'cancelled')),
    result TEXT,
    error TEXT,
    attempts INTEGER NOT NULL DEFAULT 0 CHECK(attempts >= 0),
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    UNIQUE(run_id, id),
    FOREIGN KEY(run_id) REFERENCES runs(id) ON DELETE CASCADE
);
CREATE INDEX IF NOT EXISTS tasks_run ON tasks(run_id, created_at, id);
CREATE TABLE IF NOT EXISTS task_dependencies(
    run_id INTEGER NOT NULL,
    task_id INTEGER NOT NULL,
    depends_on INTEGER NOT NULL,
    PRIMARY KEY(run_id, task_id, depends_on),
    CHECK(task_id <> depends_on),
    FOREIGN KEY(run_id, task_id) REFERENCES tasks(run_id, id) ON DELETE CASCADE,
    FOREIGN KEY(run_id, depends_on) REFERENCES tasks(run_id, id) ON DELETE CASCADE
);
CREATE TRIGGER IF NOT EXISTS runs_status_transition
BEFORE UPDATE OF status ON runs
WHEN OLD.status <> NEW.status AND NOT (
    (OLD.status = 'planning' AND NEW.status IN ('running', 'blocked', 'failed', 'cancelled')) OR
    (OLD.status = 'running' AND NEW.status IN ('blocked', 'reviewing', 'failed', 'completed', 'cancelled')) OR
    (OLD.status = 'blocked' AND NEW.status IN ('running', 'failed', 'cancelled')) OR
    (OLD.status = 'reviewing' AND NEW.status IN ('running', 'completed', 'failed', 'cancelled')) OR
    (OLD.status = 'failed' AND NEW.status IN ('running', 'cancelled'))
)
BEGIN
    SELECT RAISE(ABORT, 'invalid run status transition');
END;
CREATE TRIGGER IF NOT EXISTS tasks_status_transition
BEFORE UPDATE OF status ON tasks
WHEN OLD.status <> NEW.status AND NOT (
    (OLD.status = 'pending' AND NEW.status IN ('ready', 'running', 'blocked', 'cancelled')) OR
    (OLD.status = 'ready' AND NEW.status IN ('running', 'blocked', 'cancelled')) OR
    (OLD.status = 'running' AND NEW.status IN ('blocked', 'reviewing', 'failed', 'completed', 'cancelled')) OR
    (OLD.status = 'blocked' AND NEW.status IN ('ready', 'running', 'failed', 'cancelled')) OR
    (OLD.status = 'reviewing' AND NEW.status IN ('running', 'completed', 'failed', 'cancelled')) OR
    (OLD.status = 'failed' AND NEW.status IN ('ready', 'running', 'cancelled'))
)
BEGIN
    SELECT RAISE(ABORT, 'invalid task status transition');
END;
";

pub(crate) fn configure(conn: &Connection) -> rusqlite::Result<()> {
    conn.busy_timeout(Duration::from_secs(5))?;
    conn.execute_batch("PRAGMA foreign_keys=ON;")?;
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

    pub fn create_run(&self, title: &str, prompt: &str) -> i64 {
        let id = new_session_id();
        let _ = self.tx.send(Msg::RunCreate {
            id,
            title: title.into(),
            prompt: prompt.into(),
        });
        id
    }

    pub fn update_run(
        &self,
        id: i64,
        status: RunStatus,
        result: Option<&str>,
        error: Option<&str>,
    ) {
        let _ = self.tx.send(Msg::RunUpdate {
            id,
            status,
            result: result.map(str::to_string),
            error: error.map(str::to_string),
        });
    }

    pub fn create_task(
        &self,
        run_id: i64,
        title: &str,
        description: &str,
        agent: Option<&str>,
        dependencies: &[i64],
    ) -> i64 {
        let id = new_session_id();
        let mut dependencies = dependencies.to_vec();
        dependencies.sort_unstable();
        dependencies.dedup();
        let _ = self.tx.send(Msg::TaskCreate {
            id,
            run_id,
            title: title.into(),
            description: description.into(),
            agent: agent.map(str::to_string),
            dependencies,
        });
        id
    }

    /// Persiste las subtareas y completa la tarea planificadora en una transacción.
    pub fn complete_task_plan(
        &self,
        run_id: i64,
        task_id: i64,
        result: &str,
        agent: &str,
        tasks: Vec<TaskPlanItem>,
    ) -> Result<(), String> {
        if tasks.is_empty() {
            return Err("el plan no contiene tareas".into());
        }
        let ids: Vec<i64> = tasks.iter().map(|_| new_session_id()).collect();
        let mut entries = Vec::with_capacity(tasks.len());
        for (index, task) in tasks.into_iter().enumerate() {
            let dependencies = task
                .dependencies
                .iter()
                .map(|dependency| {
                    if *dependency >= index {
                        return Err(
                            "las dependencias deben referirse a tareas anteriores".to_string()
                        );
                    }
                    Ok(ids[*dependency])
                })
                .collect::<Result<Vec<_>, _>>()?;
            entries.push(TaskPlanEntry {
                id: ids[index],
                title: task.title,
                description: task.description,
                agent: agent.to_owned(),
                dependencies,
            });
        }

        let (ack_tx, ack_rx) = mpsc::channel();
        self.tx
            .send(Msg::TaskPlanComplete {
                run_id,
                task_id,
                result: result.to_owned(),
                tasks: entries,
                ack: ack_tx,
            })
            .map_err(|error| error.to_string())?;
        ack_rx
            .recv_timeout(Duration::from_secs(5))
            .map_err(|error| error.to_string())?
    }

    pub fn update_task(
        &self,
        id: i64,
        status: TaskStatus,
        result: Option<&str>,
        error: Option<&str>,
    ) {
        let _ = self.tx.send(Msg::TaskUpdate {
            id,
            status,
            result: result.map(str::to_string),
            error: error.map(str::to_string),
        });
    }

    /// Marca tareas interrumpidas como fallidas para que el scheduler las reintente.
    pub fn recover_interrupted_tasks(&self) -> Result<(), String> {
        let (ack_tx, ack_rx) = mpsc::channel();
        self.tx
            .send(Msg::RecoverInterruptedTasks(ack_tx))
            .map_err(|e| e.to_string())?;
        ack_rx
            .recv_timeout(Duration::from_secs(5))
            .map_err(|e| e.to_string())?
    }

    /// Habilita tareas con dependencias satisfechas y reclama un lote atómicamente.
    pub fn schedule_ready_tasks(&self, max_running: usize) -> Result<Vec<Task>, String> {
        let (ack_tx, ack_rx) = mpsc::channel();
        self.tx
            .send(Msg::ScheduleReadyTasks {
                max_running,
                ack: ack_tx,
            })
            .map_err(|e| e.to_string())?;
        ack_rx
            .recv_timeout(Duration::from_secs(5))
            .map_err(|e| e.to_string())?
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

    pub fn load_runs(&self) -> Vec<Run> {
        self.read(|c| load_runs_from(c, self.ws, None))
            .unwrap_or_default()
    }

    pub fn load_run(&self, id: i64) -> Option<Run> {
        self.read(|c| {
            let mut runs = load_runs_from(c, self.ws, Some(id))?;
            Ok(runs.pop())
        })
        .flatten()
    }
}

fn decode_status<T>(
    value: String,
    column: usize,
    parse: impl FnOnce(&str) -> Option<T>,
) -> rusqlite::Result<T> {
    parse(&value).ok_or_else(|| {
        rusqlite::Error::FromSqlConversionFailure(
            column,
            rusqlite::types::Type::Text,
            Box::new(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("estado desconocido: {value}"),
            )),
        )
    })
}

fn load_runs_from(c: &Connection, ws: i64, id: Option<i64>) -> rusqlite::Result<Vec<Run>> {
    let mut st = c.prepare(
        "SELECT id, title, prompt, status, result, error, created_at, updated_at
         FROM runs WHERE ws = ?1 AND (?2 IS NULL OR id = ?2) ORDER BY created_at, id",
    )?;
    let rows = st.query_map(params![ws, id], |r| {
        Ok(Run {
            id: r.get(0)?,
            title: r.get(1)?,
            prompt: r.get(2)?,
            status: decode_status(r.get(3)?, 3, RunStatus::from_str)?,
            result: r.get(4)?,
            error: r.get(5)?,
            created_at: r.get(6)?,
            updated_at: r.get(7)?,
            tasks: Vec::new(),
        })
    })?;
    let mut runs = rows.collect::<Result<Vec<_>, _>>()?;
    drop(st);
    for run in &mut runs {
        run.tasks = load_tasks_from(c, run.id)?;
    }
    Ok(runs)
}

fn load_tasks_from(c: &Connection, run_id: i64) -> rusqlite::Result<Vec<Task>> {
    let mut st = c.prepare(
        "SELECT id, run_id, title, description, agent, status, result, error, attempts, created_at, updated_at
         FROM tasks WHERE run_id = ?1 ORDER BY created_at, id",
    )?;
    let rows = st.query_map(params![run_id], |r| {
        Ok(Task {
            id: r.get(0)?,
            run_id: r.get(1)?,
            title: r.get(2)?,
            description: r.get(3)?,
            agent: r.get(4)?,
            status: decode_status(r.get(5)?, 5, TaskStatus::from_str)?,
            dependencies: Vec::new(),
            result: r.get(6)?,
            error: r.get(7)?,
            attempts: r.get(8)?,
            created_at: r.get(9)?,
            updated_at: r.get(10)?,
        })
    })?;
    let mut tasks = rows.collect::<Result<Vec<_>, _>>()?;
    drop(st);
    for task in &mut tasks {
        let mut deps = c.prepare(
            "SELECT depends_on FROM task_dependencies WHERE run_id = ?1 AND task_id = ?2 ORDER BY depends_on",
        )?;
        task.dependencies = deps
            .query_map(params![run_id, task.id], |r| r.get(0))?
            .collect::<Result<Vec<_>, _>>()?;
    }
    Ok(tasks)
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
        let mut plan_acks = Vec::new();
        let mut schedule_acks = Vec::new();
        let mut recovery_acks = Vec::new();
        let mut transaction_error = None;
        match conn.transaction() {
            Ok(tx) => {
                for m in batch {
                    let _ = apply(
                        &tx,
                        ws,
                        m,
                        &mut acks,
                        &mut plan_acks,
                        &mut schedule_acks,
                        &mut recovery_acks,
                    );
                }
                if let Err(error) = tx.commit() {
                    transaction_error = Some(error.to_string());
                }
            }
            Err(error) => {
                transaction_error = Some(error.to_string());
                for m in batch {
                    match m {
                        Msg::Flush(a) => acks.push(a),
                        Msg::TaskPlanComplete { ack, .. } => {
                            plan_acks.push((ack, Err(error.to_string())))
                        }
                        Msg::ScheduleReadyTasks { ack, .. } => {
                            schedule_acks.push((ack, Err(error.to_string())))
                        }
                        Msg::RecoverInterruptedTasks(ack) => {
                            recovery_acks.push((ack, Err(error.to_string())))
                        }
                        _ => {}
                    }
                }
            }
        }
        for a in acks {
            let _ = a.send(());
        }
        for (ack, result) in plan_acks {
            let result = transaction_error
                .as_ref()
                .map_or(result, |error| Err(error.clone()));
            let _ = ack.send(result);
        }
        for (ack, result) in schedule_acks {
            let result = transaction_error
                .as_ref()
                .map_or(result, |error| Err(error.clone()));
            let _ = ack.send(result);
        }
        for (ack, result) in recovery_acks {
            let result = transaction_error
                .as_ref()
                .map_or(result, |error| Err(error.clone()));
            let _ = ack.send(result);
        }
    }
}

fn apply(
    c: &Connection,
    ws: i64,
    m: Msg,
    acks: &mut Vec<Sender<()>>,
    plan_acks: &mut Vec<(Sender<Result<(), String>>, Result<(), String>)>,
    schedule_acks: &mut Vec<(Sender<Result<Vec<Task>, String>>, Result<Vec<Task>, String>)>,
    recovery_acks: &mut Vec<(Sender<Result<(), String>>, Result<(), String>)>,
) -> rusqlite::Result<()> {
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
        Msg::RunCreate { id, title, prompt } => {
            let now = now_secs();
            c.execute(
                "INSERT INTO runs(id, ws, title, prompt, status, result, error, created_at, updated_at)
                 VALUES(?1, ?2, ?3, ?4, 'planning', NULL, NULL, ?5, ?5)",
                params![id, ws, title, prompt, now],
            )?;
        }
        Msg::RunUpdate {
            id,
            status,
            result,
            error,
        } => {
            c.execute(
                "UPDATE runs SET status = ?1, result = ?2, error = ?3, updated_at = ?4
                 WHERE id = ?5 AND ws = ?6",
                params![status.as_str(), result, error, now_secs(), id, ws],
            )?;
        }
        Msg::TaskCreate {
            id,
            run_id,
            title,
            description,
            agent,
            dependencies,
        } => {
            c.execute_batch("SAVEPOINT create_task;")?;
            let result = (|| {
                let now = now_secs();
                c.execute(
                    "INSERT INTO tasks(id, run_id, title, description, agent, status, result, error, attempts, created_at, updated_at)
                     VALUES(?1, ?2, ?3, ?4, ?5, 'pending', NULL, NULL, 0, ?6, ?6)",
                    params![id, run_id, title, description, agent, now],
                )?;
                for dependency in dependencies {
                    c.execute(
                        "INSERT INTO task_dependencies(run_id, task_id, depends_on) VALUES(?1, ?2, ?3)",
                        params![run_id, id, dependency],
                    )?;
                }
                Ok(())
            })();
            match result {
                Ok(()) => c.execute_batch("RELEASE create_task;")?,
                Err(err) => {
                    let _ = c.execute_batch("ROLLBACK TO create_task; RELEASE create_task;");
                    return Err(err);
                }
            }
        }
        Msg::TaskPlanComplete {
            run_id,
            task_id,
            result,
            tasks,
            ack,
        } => {
            plan_acks.push((
                ack,
                complete_task_plan(c, ws, run_id, task_id, &result, tasks)
                    .map_err(|error| error.to_string()),
            ));
        }
        Msg::TaskUpdate {
            id,
            status,
            result,
            error,
        } => {
            c.execute(
                "UPDATE tasks SET status = ?1, result = ?2, error = ?3,
                    attempts = attempts + CASE WHEN ?1 = 'running' AND status <> 'running' THEN 1 ELSE 0 END,
                    updated_at = ?4
                 WHERE id = ?5 AND run_id IN (SELECT id FROM runs WHERE ws = ?6)",
                params![status.as_str(), result, error, now_secs(), id, ws],
            )?;
        }
        Msg::ScheduleReadyTasks { max_running, ack } => {
            schedule_acks.push((
                ack,
                schedule_ready_tasks(c, ws, max_running).map_err(|error| error.to_string()),
            ));
        }
        Msg::RecoverInterruptedTasks(ack) => {
            recovery_acks.push((
                ack,
                recover_interrupted_tasks(c, ws).map_err(|error| error.to_string()),
            ));
        }
        Msg::Flush(a) => acks.push(a),
    }
    Ok(())
}

fn complete_task_plan(
    c: &Connection,
    ws: i64,
    run_id: i64,
    task_id: i64,
    result: &str,
    tasks: Vec<TaskPlanEntry>,
) -> rusqlite::Result<()> {
    c.execute_batch("SAVEPOINT complete_task_plan;")?;
    let result = (|| {
        let planner_exists: bool = c.query_row(
            "SELECT EXISTS(
                 SELECT 1 FROM tasks t JOIN runs r ON r.id = t.run_id
                 WHERE t.id = ?1 AND t.run_id = ?2 AND t.status = 'running' AND r.ws = ?3
             )",
            params![task_id, run_id, ws],
            |row| row.get(0),
        )?;
        if !planner_exists {
            return Err(rusqlite::Error::QueryReturnedNoRows);
        }

        let now = now_secs();
        for task in tasks {
            c.execute(
                "INSERT INTO tasks(id, run_id, title, description, agent, status, result, error, attempts, created_at, updated_at)
                 VALUES(?1, ?2, ?3, ?4, ?5, 'pending', NULL, NULL, 0, ?6, ?6)",
                params![task.id, run_id, task.title, task.description, task.agent, now],
            )?;
            for dependency in task.dependencies {
                c.execute(
                    "INSERT INTO task_dependencies(run_id, task_id, depends_on) VALUES(?1, ?2, ?3)",
                    params![run_id, task.id, dependency],
                )?;
            }
        }
        c.execute(
            "UPDATE tasks SET status = 'completed', result = ?1, error = NULL, updated_at = ?2
             WHERE id = ?3 AND run_id = ?4 AND status = 'running'",
            params![result, now, task_id, run_id],
        )?;
        Ok(())
    })();

    match result {
        Ok(()) => c.execute_batch("RELEASE complete_task_plan;"),
        Err(error) => {
            let _ = c.execute_batch("ROLLBACK TO complete_task_plan; RELEASE complete_task_plan;");
            Err(error)
        }
    }
}

const MAX_TASK_ATTEMPTS: i64 = 3;

fn recover_interrupted_tasks(c: &Connection, ws: i64) -> rusqlite::Result<()> {
    c.execute(
        "UPDATE tasks SET status = 'failed', error = 'Interrumpida al cerrar zk-terminal', updated_at = ?1
         WHERE status = 'running' AND run_id IN (SELECT id FROM runs WHERE ws = ?2)",
        params![now_secs(), ws],
    )?;
    Ok(())
}

fn schedule_ready_tasks(
    c: &Connection,
    ws: i64,
    max_running: usize,
) -> rusqlite::Result<Vec<Task>> {
    c.execute_batch("SAVEPOINT schedule_ready_tasks;")?;
    let result = (|| {
        let now = now_secs();
        c.execute(
            "UPDATE tasks SET status = 'ready', error = NULL, updated_at = ?1
             WHERE status = 'failed' AND attempts < ?2
               AND run_id IN (SELECT id FROM runs WHERE ws = ?3 AND status IN ('planning', 'running', 'blocked', 'failed'))",
            params![now, MAX_TASK_ATTEMPTS, ws],
        )?;
        c.execute(
            "UPDATE tasks SET status = 'ready', error = NULL, updated_at = ?1
             WHERE id IN (
                 SELECT t.id FROM tasks t JOIN runs r ON r.id = t.run_id
                 WHERE r.ws = ?2 AND r.status IN ('planning', 'running', 'blocked', 'failed')
                   AND t.status IN ('pending', 'blocked')
                   AND (t.status = 'pending' OR EXISTS (
                       SELECT 1 FROM task_dependencies d
                       WHERE d.run_id = t.run_id AND d.task_id = t.id
                   ))
                   AND NOT EXISTS (
                       SELECT 1 FROM task_dependencies d
                       JOIN tasks dependency ON dependency.run_id = d.run_id AND dependency.id = d.depends_on
                       WHERE d.run_id = t.run_id AND d.task_id = t.id AND dependency.status <> 'completed'
                   )
             )",
            params![now, ws],
        )?;
        c.execute(
            "UPDATE tasks SET status = 'blocked',
                    error = COALESCE(error, 'Una dependencia terminó sin completarse'), updated_at = ?1
             WHERE id IN (
                 SELECT t.id FROM tasks t JOIN runs r ON r.id = t.run_id
                 WHERE r.ws = ?2 AND r.status IN ('planning', 'running', 'blocked', 'failed')
                   AND t.status IN ('pending', 'ready')
                   AND EXISTS (
                       SELECT 1 FROM task_dependencies d
                       JOIN tasks dependency ON dependency.run_id = d.run_id AND dependency.id = d.depends_on
                       WHERE d.run_id = t.run_id AND d.task_id = t.id
                         AND dependency.status IN ('failed', 'blocked', 'cancelled')
                   )
             )",
            params![now, ws],
        )?;

        c.execute(
            "UPDATE runs SET status = 'running', error = NULL, updated_at = ?1
             WHERE ws = ?2 AND status IN ('planning', 'blocked', 'failed')
               AND EXISTS (
                   SELECT 1 FROM tasks t WHERE t.run_id = runs.id
                     AND t.status IN ('pending', 'ready', 'running', 'reviewing')
               )",
            params![now, ws],
        )?;

        let running: i64 = c.query_row(
            "SELECT COUNT(*) FROM tasks t JOIN runs r ON r.id = t.run_id
             WHERE r.ws = ?1 AND t.status = 'running'",
            params![ws],
            |r| r.get(0),
        )?;
        let capacity = (max_running.min(i64::MAX as usize) as i64)
            .saturating_sub(running)
            .max(0);
        let candidates: Vec<(i64, i64)> = if capacity == 0 {
            Vec::new()
        } else {
            let mut st = c.prepare(
                "SELECT t.run_id, t.id FROM tasks t JOIN runs r ON r.id = t.run_id
                 WHERE r.ws = ?1 AND r.status IN ('planning', 'running', 'blocked', 'failed')
                   AND t.status = 'ready'
                 ORDER BY r.created_at, r.id, t.created_at, t.id LIMIT ?2",
            )?;
            let rows = st.query_map(params![ws, capacity], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?))
            })?;
            rows.collect::<Result<Vec<_>, _>>()?
        };
        for (run_id, task_id) in &candidates {
            c.execute(
                "UPDATE tasks SET status = 'running', error = NULL, attempts = attempts + 1, updated_at = ?1
                 WHERE run_id = ?2 AND id = ?3 AND status = 'ready'",
                params![now, run_id, task_id],
            )?;
        }

        let mut runs = c.prepare(
            "SELECT id, status FROM runs WHERE ws = ?1 AND status IN ('planning', 'running', 'blocked', 'failed')
             ORDER BY created_at, id",
        )?;
        let run_rows = runs
            .query_map(params![ws], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        drop(runs);

        for (run_id, current_status) in run_rows {
            let (total, completed, active, blocked, failed, cancelled): (
                i64,
                i64,
                i64,
                i64,
                i64,
                i64,
            ) = c.query_row(
                "SELECT COUNT(*),
                    COALESCE(SUM(status = 'completed'), 0),
                    COALESCE(SUM(status IN ('pending', 'ready', 'running', 'reviewing')), 0),
                    COALESCE(SUM(status = 'blocked'), 0),
                    COALESCE(SUM(status = 'failed'), 0),
                    COALESCE(SUM(status = 'cancelled'), 0)
                 FROM tasks WHERE run_id = ?1",
                params![run_id],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                    ))
                },
            )?;
            if total == 0 {
                continue;
            }
            let (status, result, error) = if completed == total {
                (
                    Some("completed"),
                    Some(format!("{total} tareas completadas")),
                    None,
                )
            } else if active > 0 {
                (Some("running"), None, None)
            } else if failed > 0 {
                (
                    Some("failed"),
                    None,
                    Some(task_failure(c, run_id, "failed")?),
                )
            } else if blocked > 0 {
                (
                    Some("blocked"),
                    None,
                    Some(task_failure(c, run_id, "blocked")?),
                )
            } else if cancelled > 0 {
                (
                    Some("cancelled"),
                    None,
                    Some(task_failure(c, run_id, "cancelled")?),
                )
            } else {
                (None, None, None)
            };
            if let Some(status) = status.filter(|status| *status != current_status) {
                c.execute(
                    "UPDATE runs SET status = ?1, result = COALESCE(?2, result), error = ?3, updated_at = ?4
                     WHERE id = ?5 AND ws = ?6",
                    params![status, result, error, now, run_id, ws],
                )?;
            }
        }

        let mut claimed = Vec::new();
        for (run_id, task_id) in candidates {
            let task = load_tasks_from(c, run_id)?
                .into_iter()
                .find(|task| task.id == task_id);
            if let Some(task) = task {
                claimed.push(task);
            }
        }
        Ok(claimed)
    })();

    match result {
        Ok(tasks) => {
            c.execute_batch("RELEASE schedule_ready_tasks;")?;
            Ok(tasks)
        }
        Err(error) => {
            let _ =
                c.execute_batch("ROLLBACK TO schedule_ready_tasks; RELEASE schedule_ready_tasks;");
            Err(error)
        }
    }
}

fn task_failure(c: &Connection, run_id: i64, status: &str) -> rusqlite::Result<String> {
    c.query_row(
        "SELECT title || ': ' || COALESCE(error, status) FROM tasks
         WHERE run_id = ?1 AND status = ?2 ORDER BY created_at, id LIMIT 1",
        params![run_id, status],
        |r| r.get(0),
    )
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

    #[test]
    fn runs_and_tasks_roundtrip_after_reopen() {
        let (db, dir) = tmp_db("runs");
        let store = Store::open_at(&db, Path::new("/proy")).unwrap();
        let run_id = store.create_run("Modernizar API", "Actualiza los endpoints");
        let first = store.create_task(
            run_id,
            "Actualizar modelos",
            "Cambiar tipos",
            Some("codex"),
            &[],
        );
        let second = store.create_task(
            run_id,
            "Actualizar handlers",
            "Adaptar endpoints a los nuevos modelos",
            Some("claude"),
            &[first, first],
        );
        store.update_run(run_id, RunStatus::Running, None, None);
        store.update_task(first, TaskStatus::Running, None, None);
        store.update_task(
            first,
            TaskStatus::Completed,
            Some("Modelos actualizados"),
            None,
        );
        store.update_task(
            second,
            TaskStatus::Blocked,
            None,
            Some("Esperando revisión"),
        );
        store.flush();

        let reopened = Store::open_at(&db, Path::new("/proy")).unwrap();
        let run = reopened.load_run(run_id).unwrap();
        assert_eq!(run.title, "Modernizar API");
        assert_eq!(run.prompt, "Actualiza los endpoints");
        assert_eq!(run.status, RunStatus::Running);
        assert_eq!(run.result, None);
        assert_eq!(run.error, None);
        assert!(run.created_at > 0);
        assert!(run.updated_at >= run.created_at);
        assert_eq!(run.tasks.len(), 2);
        assert_eq!(run.tasks[0].id, first);
        assert_eq!(run.tasks[0].run_id, run_id);
        assert_eq!(run.tasks[0].title, "Actualizar modelos");
        assert_eq!(run.tasks[0].description, "Cambiar tipos");
        assert_eq!(run.tasks[0].agent.as_deref(), Some("codex"));
        assert_eq!(run.tasks[0].status, TaskStatus::Completed);
        assert_eq!(run.tasks[0].result.as_deref(), Some("Modelos actualizados"));
        assert_eq!(run.tasks[0].attempts, 1);
        assert!(run.tasks[0].created_at > 0);
        assert!(run.tasks[0].updated_at >= run.tasks[0].created_at);
        assert_eq!(run.tasks[1].id, second);
        assert_eq!(run.tasks[1].dependencies, vec![first]);
        assert_eq!(run.tasks[1].status, TaskStatus::Blocked);
        assert_eq!(run.tasks[1].error.as_deref(), Some("Esperando revisión"));
        assert_eq!(reopened.load_runs().len(), 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn run_and_task_status_transitions_are_checked() {
        let (db, dir) = tmp_db("run-transitions");
        let store = Store::open_at(&db, Path::new("/proy")).unwrap();
        let run_id = store.create_run("Prueba", "Prompt");
        let task_id = store.create_task(run_id, "Paso", "Detalle", None, &[]);
        store.update_run(run_id, RunStatus::Completed, None, None);
        store.update_task(task_id, TaskStatus::Completed, None, None);
        store.flush();

        let run = store.load_run(run_id).unwrap();
        assert_eq!(run.status, RunStatus::Planning);
        assert_eq!(run.tasks[0].status, TaskStatus::Pending);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn runs_are_workspace_scoped() {
        let (db, dir) = tmp_db("run-workspaces");
        let a = Store::open_at(&db, Path::new("/a")).unwrap();
        let b = Store::open_at(&db, Path::new("/b")).unwrap();
        let run_id = a.create_run("Solo A", "Prompt");
        a.flush();

        assert!(b.load_runs().is_empty());
        assert!(b.load_run(run_id).is_none());
        assert_eq!(a.load_run(run_id).unwrap().title, "Solo A");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn scheduler_claims_only_ready_tasks_and_completes_dependency_graph() {
        let (db, dir) = tmp_db("scheduler-dependencies");
        let store = Store::open_at(&db, Path::new("/proy")).unwrap();
        let run_id = store.create_run("Modernizar", "Modernizar el proyecto");
        let first = store.create_task(run_id, "Modelos", "Actualizar modelos", Some("codex"), &[]);
        let second = store.create_task(
            run_id,
            "Handlers",
            "Actualizar handlers",
            Some("codex"),
            &[],
        );
        let final_task = store.create_task(
            run_id,
            "Pruebas",
            "Actualizar pruebas",
            Some("codex"),
            &[first, second],
        );
        store.flush();

        let claimed = store.schedule_ready_tasks(2).unwrap();
        assert_eq!(claimed.len(), 2);
        assert_eq!(
            claimed.iter().map(|task| task.id).collect::<Vec<_>>(),
            vec![first, second]
        );
        assert!(claimed
            .iter()
            .all(|task| task.status == TaskStatus::Running));
        assert!(store.schedule_ready_tasks(2).unwrap().is_empty());

        store.update_task(first, TaskStatus::Completed, Some("Modelos listos"), None);
        store.flush();
        assert!(store.schedule_ready_tasks(2).unwrap().is_empty());
        store.update_task(second, TaskStatus::Completed, Some("Handlers listos"), None);
        store.flush();

        let claimed = store.schedule_ready_tasks(2).unwrap();
        assert_eq!(claimed.len(), 1);
        assert_eq!(claimed[0].id, final_task);
        assert_eq!(claimed[0].dependencies, vec![first, second]);
        store.update_task(
            final_task,
            TaskStatus::Completed,
            Some("Pruebas listas"),
            None,
        );
        store.flush();
        assert!(store.schedule_ready_tasks(2).unwrap().is_empty());

        let run = store.load_run(run_id).unwrap();
        assert_eq!(run.status, RunStatus::Completed);
        assert!(run
            .result
            .as_deref()
            .is_some_and(|result| result.contains("3")));
        assert!(run
            .tasks
            .iter()
            .all(|task| task.status == TaskStatus::Completed));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn scheduler_recovers_interrupted_tasks_without_losing_attempt_count() {
        let (db, dir) = tmp_db("scheduler-recovery");
        let store = Store::open_at(&db, Path::new("/proy")).unwrap();
        let run_id = store.create_run("Reanudar", "Reanudar trabajo");
        let task_id = store.create_task(run_id, "Paso", "Detalle", None, &[]);
        store.flush();
        assert_eq!(store.schedule_ready_tasks(1).unwrap()[0].id, task_id);

        store.recover_interrupted_tasks().unwrap();
        let resumed = store.schedule_ready_tasks(1).unwrap();
        assert_eq!(resumed.len(), 1);
        assert_eq!(resumed[0].id, task_id);
        assert_eq!(resumed[0].attempts, 2);

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn scheduler_retries_failures_and_blocks_dependent_tasks_at_limit() {
        let (db, dir) = tmp_db("scheduler-retries");
        let store = Store::open_at(&db, Path::new("/proy")).unwrap();
        let run_id = store.create_run("Reintentos", "Probar fallos");
        let first = store.create_task(run_id, "Primera", "Puede fallar", None, &[]);
        let dependent = store.create_task(run_id, "Segunda", "Depende de primera", None, &[first]);
        store.flush();

        let initial = store.schedule_ready_tasks(1).unwrap();
        assert_eq!(initial.len(), 1);
        assert_eq!(initial[0].id, first);
        for attempt in 1..=MAX_TASK_ATTEMPTS {
            store.update_task(first, TaskStatus::Failed, None, Some("fallo del agente"));
            store.flush();
            let retry = store.schedule_ready_tasks(1).unwrap();
            if attempt < MAX_TASK_ATTEMPTS {
                assert_eq!(retry.len(), 1);
                assert_eq!(retry[0].id, first);
                assert_eq!(retry[0].attempts, attempt + 1);
            } else {
                assert!(retry.is_empty());
            }
        }

        let run = store.load_run(run_id).unwrap();
        assert_eq!(run.status, RunStatus::Failed);
        assert_eq!(run.tasks[0].status, TaskStatus::Failed);
        assert_eq!(run.tasks[1].id, dependent);
        assert_eq!(run.tasks[1].status, TaskStatus::Blocked);
        assert!(run
            .error
            .as_deref()
            .is_some_and(|error| error.contains("fallo del agente")));
        let _ = std::fs::remove_dir_all(dir);
    }
}
