//! Pseudo-terminales reales (portable-pty) + emulador de terminal (vt100).
//!
//! Cada sesión lanza un shell en un PTY, un hilo lee su salida y la vuelca en un
//! `vt100::Parser` compartido; la UI solo dibuja la pantalla del parser.

use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use portable_pty::{native_pty_system, Child, CommandBuilder, MasterPty, PtySize};

use crate::persist::{new_session_id, Store, StoredSession};

const SCROLLBACK: usize = 5000;
/// Líneas de pantalla + historial que se guardan por sesión.
const SNAPSHOT_LINES: usize = 2000;
/// Cada cuánto como mínimo se guarda la pantalla de una sesión que está cambiando.
const SNAPSHOT_EVERY: Duration = Duration::from_secs(2);

pub struct PtySession {
    pub title: String,
    pub installer: Option<usize>,
    pub exit_code: Option<u32>,
    /// Id persistente de la sesión (0 = sin persistencia).
    pub id: i64,
    store: Option<Store>,
    parser: Arc<Mutex<vt100::Parser>>,
    master: Box<dyn MasterPty + Send>,
    writer: Box<dyn Write + Send>,
    child: Box<dyn Child + Send + Sync>,
    dirty: Arc<AtomicBool>,
    exited: Arc<AtomicBool>,
    snap_dirty: Arc<AtomicBool>,
    last_snap: Instant,
    /// Línea que se está escribiendo (para el historial de entradas).
    input_buf: String,
    /// La línea se editó de formas que no podemos seguir (Tab, flechas…).
    input_tainted: bool,
    /// Último borrador sin enviar que ya está en SQLite.
    composer_saved: String,
    composer_dirty: bool,
    composer_changed: Instant,
    pub rows: u16,
    pub cols: u16,
    scroll: usize,
}

fn other<E: std::fmt::Display>(e: E) -> io::Error {
    io::Error::other(e.to_string())
}

impl PtySession {
    /// Sesión sin persistencia (pruebas).
    #[cfg(test)]
    pub fn spawn(
        title: String,
        cwd: &Path,
        rows: u16,
        cols: u16,
        program: Option<&str>,
    ) -> io::Result<Self> {
        Self::spawn_with(title, cwd, rows, cols, program, 0, None)
    }

    /// Lanza `program` (o el shell del usuario) dentro de un PTY.
    pub fn spawn_with(
        title: String,
        cwd: &Path,
        rows: u16,
        cols: u16,
        program: Option<&str>,
        id: i64,
        store: Option<Store>,
    ) -> io::Result<Self> {
        let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/bash".into());
        let mut cmd = CommandBuilder::new(program.unwrap_or(&shell));
        if let Some(path) = crate::agents::tool_path() {
            cmd.env("PATH", path);
        }
        Self::spawn_command(title, cwd, (rows, cols), cmd, id, store)
    }

    fn spawn_command(
        title: String,
        cwd: &Path,
        (rows, cols): (u16, u16),
        mut cmd: CommandBuilder,
        id: i64,
        store: Option<Store>,
    ) -> io::Result<Self> {
        let rows = rows.max(2);
        let cols = cols.max(10);

        let pair = native_pty_system()
            .openpty(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(other)?;

        cmd.cwd(cwd);
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");

        let child = pair.slave.spawn_command(cmd).map_err(other)?;
        drop(pair.slave);

        let mut reader = pair.master.try_clone_reader().map_err(other)?;
        let writer = pair.master.take_writer().map_err(other)?;

        let parser = Arc::new(Mutex::new(vt100::Parser::new(rows, cols, SCROLLBACK)));
        let dirty = Arc::new(AtomicBool::new(true));
        let exited = Arc::new(AtomicBool::new(false));
        let snap_dirty = Arc::new(AtomicBool::new(false));

        {
            let parser = Arc::clone(&parser);
            let dirty = Arc::clone(&dirty);
            let exited = Arc::clone(&exited);
            let snap_dirty = Arc::clone(&snap_dirty);
            thread::spawn(move || {
                let mut buf = [0u8; 16 * 1024];
                loop {
                    match reader.read(&mut buf) {
                        Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            if let Ok(mut p) = parser.lock() {
                                p.process(&buf[..n]);
                            }
                            dirty.store(true, Ordering::Release);
                            snap_dirty.store(true, Ordering::Release);
                        }
                    }
                }
                exited.store(true, Ordering::Release);
                dirty.store(true, Ordering::Release);
            });
        }

        Ok(Self {
            title,
            installer: None,
            exit_code: None,
            id,
            store,
            parser,
            master: pair.master,
            writer,
            child,
            dirty,
            exited,
            snap_dirty,
            last_snap: Instant::now(),
            input_buf: String::new(),
            input_tainted: false,
            composer_saved: String::new(),
            composer_dirty: false,
            composer_changed: Instant::now(),
            rows,
            cols,
            scroll: 0,
        })
    }

    /// Muestra texto de una sesión anterior (atenuado) encima del shell nuevo.
    pub fn preload_text(&mut self, text: &str) {
        let mut data = String::with_capacity(text.len() + 128);
        data.push_str("\x1b[2m");
        for line in text.lines() {
            data.push_str(line);
            data.push_str("\r\n");
        }
        data.push_str("── sesión anterior restaurada ──\x1b[0m\r\n");
        if let Ok(mut p) = self.parser.lock() {
            p.process(data.as_bytes());
        }
        self.dirty.store(true, Ordering::Release);
    }

    /// ¿El programa está pidiendo una contraseña? Eco apagado **con** modo canónico (sudo, ssh,
    /// `read -s`). Readline y las TUIs (agentes) también apagan el eco, pero en modo raw
    /// (ICANON apagado), y lo que escribes ahí sí se registra.
    fn echo_disabled(&self) -> bool {
        match self.master.get_termios() {
            Some(t) => {
                let f = t.local_flags.bits() as u64;
                f & (libc::ECHO as u64) == 0 && f & (libc::ICANON as u64) != 0
            }
            None => false,
        }
    }

    fn track_input(&mut self, key: &KeyEvent) {
        if self.store.is_none() || self.echo_disabled() {
            return;
        }
        self.composer_dirty = true;
        self.composer_changed = Instant::now();
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        match key.code {
            KeyCode::Char(c) if !ctrl && !alt => self.input_buf.push(c),
            KeyCode::Char('c' | 'u' | 'd') if ctrl => {
                self.input_buf.clear();
                self.input_tainted = false;
            }
            KeyCode::Backspace if !ctrl && !alt => {
                self.input_buf.pop();
            }
            KeyCode::Enter => self.commit_input(),
            // Tab (autocompletar), flechas, historial, Ctrl+W…: ya no sabemos qué hay en la línea.
            _ => self.input_tainted = true,
        }
    }

    /// Texto de la fila del cursor (para cuando no podemos seguir la edición de la línea).
    fn cursor_row_text(&self) -> String {
        match self.parser.lock() {
            Ok(p) => {
                let screen = p.screen();
                let (row, _) = screen.cursor_position();
                screen
                    .rows(0, self.cols)
                    .nth(row as usize)
                    .unwrap_or_default()
                    .trim()
                    .to_string()
            }
            Err(_) => String::new(),
        }
    }

    fn commit_input(&mut self) {
        let tainted = self.input_tainted;
        let typed = std::mem::take(&mut self.input_buf);
        self.input_tainted = false;
        if self.echo_disabled() {
            return; // contraseña u otro dato secreto
        }
        let text = if tainted {
            self.cursor_row_text()
        } else {
            typed
        };
        let text = text.trim();
        if text.is_empty() {
            return;
        }
        if let Some(store) = &self.store {
            store.input(self.id, text);
            store.composer(self.id, "");
        }
        self.composer_saved.clear();
        self.composer_dirty = false;
    }

    /// Lo que hay escrito y todavía no se envió.
    fn current_composer(&self) -> String {
        let typed = self.input_buf.trim();
        if !typed.is_empty() && !self.input_tainted {
            return typed.to_string();
        }
        if self.input_tainted {
            let cleaned = strip_prompt(&self.cursor_row_text());
            if !cleaned.is_empty() {
                return cleaned;
            }
        }
        typed.to_string()
    }

    fn persist_composer(&mut self, force: bool) {
        if self.store.is_none() || self.id == 0 || !self.composer_dirty {
            return;
        }
        if !force && self.composer_changed.elapsed() < Duration::from_millis(400) {
            return;
        }
        let text = self.current_composer();
        self.composer_dirty = false;
        if text == self.composer_saved {
            return;
        }
        if let Some(store) = &self.store {
            store.composer(self.id, &text);
        }
        self.composer_saved = text;
    }

    /// Deja el borrador en la línea del shell, sin pulsar Enter.
    pub fn preload_composer(&mut self, text: &str) {
        let safe: String = text
            .chars()
            .filter(|c| *c != '\n' && *c != '\r')
            .take(4000)
            .collect();
        let safe = safe.trim().to_string();
        if safe.is_empty() {
            return;
        }
        self.write_bytes(safe.as_bytes());
        self.input_buf = safe.clone();
        self.input_tainted = false;
        self.composer_saved = safe;
        self.composer_dirty = false;
    }

    /// Texto plano de las últimas líneas (historial + pantalla), sin alterar la vista actual.
    pub fn snapshot_text(&mut self) -> String {
        let mut guard = self.parser.lock().unwrap_or_else(|e| e.into_inner());
        let rows = guard.screen().size().0.max(1) as usize;
        let cols = guard.screen().size().1;
        guard.set_scrollback(usize::MAX);
        let hist = guard.screen().scrollback();

        let first = hist.saturating_sub(SNAPSHOT_LINES.saturating_sub(rows));
        let mut lines: Vec<String> = Vec::new();
        let mut start = first;
        while start < hist {
            guard.set_scrollback(hist - start);
            let take = rows.min(hist - start);
            lines.extend(
                guard
                    .screen()
                    .rows(0, cols)
                    .take(take)
                    .map(|l| l.trim_end().to_string()),
            );
            start += rows;
        }
        guard.set_scrollback(0);
        lines.extend(
            guard
                .screen()
                .rows(0, cols)
                .map(|l| l.trim_end().to_string()),
        );
        guard.set_scrollback(self.scroll);

        while lines.last().is_some_and(|l| l.is_empty()) {
            lines.pop();
        }
        lines.join("\n")
    }

    /// Guarda la pantalla de la sesión si cambió (como mucho cada 2 s, o ya si `force`).
    pub fn persist(&mut self, force: bool) {
        self.persist_composer(force);
        if self.store.is_none() || !self.snap_dirty.load(Ordering::Acquire) {
            return;
        }
        if !force && self.last_snap.elapsed() < SNAPSHOT_EVERY {
            return;
        }
        self.snap_dirty.store(false, Ordering::Release);
        self.last_snap = Instant::now();
        let text = self.snapshot_text();
        if let Some(store) = &self.store {
            store.snapshot(self.id, text);
        }
    }

    pub fn exited(&self) -> bool {
        self.exited.load(Ordering::Acquire)
    }

    pub fn take_dirty(&self) -> bool {
        self.dirty.swap(false, Ordering::AcqRel)
    }

    pub fn resize(&mut self, rows: u16, cols: u16) {
        let rows = rows.max(2);
        let cols = cols.max(10);
        if rows == self.rows && cols == self.cols {
            return;
        }
        self.rows = rows;
        self.cols = cols;
        let _ = self.master.resize(PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        });
        if let Ok(mut p) = self.parser.lock() {
            p.set_size(rows, cols);
        }
    }

    pub fn write_bytes(&mut self, bytes: &[u8]) {
        if self.exited() {
            return;
        }
        let _ = self.writer.write_all(bytes);
        let _ = self.writer.flush();
    }

    pub fn send_key(&mut self, key: KeyEvent) {
        self.track_input(&key);
        let app_cursor = self
            .parser
            .lock()
            .map(|p| p.screen().application_cursor())
            .unwrap_or(false);
        if let Some(bytes) = encode_key(key, app_cursor) {
            self.scroll = 0;
            self.write_bytes(&bytes);
        }
    }

    pub fn paste(&mut self, text: &str) {
        let bracketed = self
            .parser
            .lock()
            .map(|p| p.screen().bracketed_paste())
            .unwrap_or(false);
        self.scroll = 0;
        if self.store.is_some() && !self.echo_disabled() {
            self.input_buf
                .push_str(&text.replace("\r\n", "\n").replace('\n', " ⏎ "));
        }
        if bracketed {
            let mut data = Vec::with_capacity(text.len() + 16);
            data.extend_from_slice(b"\x1b[200~");
            data.extend_from_slice(text.as_bytes());
            data.extend_from_slice(b"\x1b[201~");
            self.write_bytes(&data);
        } else {
            self.write_bytes(text.replace("\r\n", "\r").replace('\n', "\r").as_bytes());
        }
    }

    pub fn scroll_by(&mut self, delta: isize) {
        self.scroll = (self.scroll as isize + delta).max(0) as usize;
    }

    /// Da acceso de solo lectura a la pantalla (con el scroll aplicado).
    pub fn with_screen<R>(&mut self, f: impl FnOnce(&vt100::Screen) -> R) -> R {
        let mut guard = self.parser.lock().unwrap_or_else(|e| e.into_inner());
        guard.set_scrollback(self.scroll);
        let r = f(guard.screen());
        self.scroll = guard.screen().scrollback();
        r
    }
}

impl Drop for PtySession {
    fn drop(&mut self) {
        if self.exit_code.is_none() {
            let _ = self.child.kill();
            let _ = self.child.try_wait();
        }
    }
}

/// Gestor de pestañas de terminal (shells o agentes).
pub struct Terminals {
    pub sessions: Vec<PtySession>,
    pub active: usize,
    counter: usize,
    /// "shell" o "agent": tipo de sesiones que guarda (para persistirlas/restaurarlas).
    kind: &'static str,
    store: Option<Store>,
    /// Último tamaño útil (filas, columnas) del panel, para nuevas sesiones.
    pub size: (u16, u16),
}

fn default_shell_name() -> String {
    let shell = std::env::var("SHELL").unwrap_or_else(|_| "bash".into());
    shell.rsplit('/').next().unwrap_or("sh").to_string()
}

impl Terminals {
    pub fn new(kind: &'static str, store: Option<Store>) -> Self {
        Self {
            sessions: Vec::new(),
            active: 0,
            counter: 0,
            kind,
            store,
            size: (24, 80),
        }
    }

    /// El PTY pertenece al instalador. Así su código de salida corresponde al
    /// comando real y ninguna entrada se pierde mientras arranca el shell.
    pub fn install(
        &mut self,
        cwd: &Path,
        index: usize,
        preset: &crate::agents::Preset,
    ) -> io::Result<()> {
        let mut cmd = CommandBuilder::new("/bin/bash");
        if let Some(path) = crate::agents::tool_path() {
            cmd.env("PATH", path);
        }
        cmd.args(["-o", "pipefail", "-c", &preset.install_script()]);
        let title = format!("Instalar {}", preset.name);
        let mut session = PtySession::spawn_command(title, cwd, self.size, cmd, 0, None)?;
        session.installer = Some(index);
        self.sessions.push(session);
        self.active = self.sessions.len() - 1;
        Ok(())
    }

    /// Abre una pestaña con tu shell. Si hay `initial`, lo escribe como primer comando
    /// (así heredas el PATH de tu shell, p. ej. nvm, y al salir del programa vuelves al shell).
    pub fn spawn(
        &mut self,
        cwd: &Path,
        name: Option<&str>,
        initial: Option<&str>,
    ) -> io::Result<()> {
        self.counter += 1;
        let name = name
            .map(|p| p.to_string())
            .unwrap_or_else(default_shell_name);
        let title = format!("{name} {}", self.counter);
        let id = if self.store.is_some() {
            new_session_id()
        } else {
            0
        };
        let (rows, cols) = self.size;
        let mut s =
            PtySession::spawn_with(title.clone(), cwd, rows, cols, None, id, self.store.clone())?;
        if let Some(cmd) = initial {
            s.write_bytes(format!("{cmd}\r").as_bytes());
        }
        if let Some(store) = &self.store {
            store.session_open(
                id,
                self.kind,
                &title,
                &cwd.to_string_lossy(),
                initial.unwrap_or(""),
                self.sessions.len(),
            );
            if let Some(cmd) = initial {
                store.input(id, cmd);
            }
        }
        self.sessions.push(s);
        self.active = self.sessions.len() - 1;
        Ok(())
    }

    /// Lanza un comando argv literal en una pestaña de terminal no restaurable.
    pub fn spawn_argv(
        &mut self,
        title: &str,
        cwd: &Path,
        argv: &[String],
        env: &[(String, String)],
    ) -> io::Result<()> {
        let Some(program) = argv.first().filter(|s| !s.is_empty()) else {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "comando vacío"));
        };
        self.counter += 1;
        let title = format!("{title} {}", self.counter);
        let mut cmd = CommandBuilder::new(program);
        cmd.args(argv.iter().skip(1));
        if let Some(path) = crate::agents::tool_path() {
            cmd.env("PATH", path);
        }
        for (key, value) in env {
            cmd.env(key, value);
        }
        let (rows, cols) = self.size;
        let session = PtySession::spawn_command(title, cwd, (rows, cols), cmd, 0, None)?;
        self.sessions.push(session);
        self.active = self.sessions.len() - 1;
        Ok(())
    }

    /// Reabre una sesión guardada: muestra su última pantalla, abre un shell nuevo en la
    /// misma carpeta y deja el comando del agente escrito (sin Enter) para relanzarlo.
    pub fn spawn_restored(&mut self, stored: &StoredSession) -> io::Result<bool> {
        self.counter += 1;
        let cwd = if Path::new(&stored.cwd).is_dir() {
            PathBuf::from(&stored.cwd)
        } else {
            std::env::current_dir()?
        };
        let (rows, cols) = self.size;
        let mut s = PtySession::spawn_with(
            stored.title.clone(),
            &cwd,
            rows,
            cols,
            None,
            stored.id,
            self.store.clone(),
        )?;
        if let Some(text) = &stored.snapshot {
            s.preload_text(text);
        }
        let draft = self
            .store
            .as_ref()
            .and_then(|st| st.load_composer(stored.id));
        let had_draft = if let Some(text) = draft {
            s.preload_composer(&text);
            true
        } else if !stored.command.is_empty() {
            // Sin Enter: tú decides si relanzas el agente.
            s.write_bytes(stored.command.as_bytes());
            false
        } else {
            false
        };
        if let Some(store) = &self.store {
            store.session_open(
                stored.id,
                self.kind,
                &stored.title,
                &cwd.to_string_lossy(),
                &stored.command,
                self.sessions.len(),
            );
        }
        self.sessions.push(s);
        self.active = self.sessions.len() - 1;
        Ok(had_draft)
    }

    /// Guarda la pantalla de las sesiones que cambiaron (ver `PtySession::persist`).
    pub fn persist(&mut self, force: bool) {
        for s in &mut self.sessions {
            s.persist(force);
        }
    }

    pub fn active_mut(&mut self) -> Option<&mut PtySession> {
        self.sessions.get_mut(self.active)
    }

    pub fn close_active(&mut self) {
        if self.active < self.sessions.len() {
            let mut closed = self.sessions.remove(self.active);
            closed.persist(true); // última pantalla, por si se consulta después
            if let Some(store) = &closed.store {
                store.session_close(closed.id);
            }
            self.active = self.active.min(self.sessions.len().saturating_sub(1));
        }
    }

    pub fn cycle(&mut self, delta: isize) {
        let n = self.sessions.len() as isize;
        if n > 0 {
            self.active = (self.active as isize + delta).rem_euclid(n) as usize;
        }
    }

    pub fn alive(&self) -> usize {
        self.sessions.iter().filter(|s| !s.exited()).count()
    }

    /// true si alguna sesión produjo salida nueva desde la última consulta.
    pub fn take_dirty(&mut self) -> bool {
        let mut any = false;
        for s in &mut self.sessions {
            any |= s.take_dirty();
            if s.exited() && s.exit_code.is_none() {
                match s.child.try_wait() {
                    Ok(None) => continue,
                    Ok(Some(status)) => s.exit_code = Some(status.exit_code()),
                    Err(_) => s.exit_code = Some(1),
                }
                any = true;
            }
        }
        any
    }
}

/// Quita el prompt del shell (`user@host:~/p$ `, `❯ `) y deja solo lo escrito.
fn strip_prompt(line: &str) -> String {
    let line = line.trim();
    for mark in ["❯ ", "$ ", "# ", "% ", "› "] {
        if let Some(i) = line.rfind(mark) {
            return line[i + mark.len()..].trim().to_string();
        }
    }
    if line.contains('@') && (line.ends_with('$') || line.ends_with('%') || line.ends_with('#')) {
        return String::new();
    }
    line.to_string()
}

/// Traduce una tecla de crossterm a los bytes que espera un terminal xterm.
pub fn encode_key(key: KeyEvent, app_cursor: bool) -> Option<Vec<u8>> {
    let m = key.modifiers;
    let ctrl = m.contains(KeyModifiers::CONTROL);
    let alt = m.contains(KeyModifiers::ALT);
    let shift = m.contains(KeyModifiers::SHIFT);
    let param = 1 + shift as u8 + 2 * alt as u8 + 4 * ctrl as u8;

    let mut out: Vec<u8> = Vec::new();
    let with_alt = |mut v: Vec<u8>| {
        if alt {
            v.insert(0, 0x1b);
        }
        v
    };

    match key.code {
        KeyCode::Char(c) => {
            if ctrl {
                let b = match c.to_ascii_lowercase() {
                    l @ 'a'..='z' => l as u8 - b'a' + 1,
                    ' ' | '@' | '2' => 0,
                    '[' | '3' => 27,
                    '\\' | '4' => 28,
                    ']' | '5' => 29,
                    '^' | '6' => 30,
                    '_' | '/' | '7' => 31,
                    '8' | '?' => 127,
                    _ => return None,
                };
                out.push(b);
                Some(with_alt(out))
            } else {
                let mut buf = [0u8; 4];
                out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
                Some(with_alt(out))
            }
        }
        KeyCode::Enter => Some(with_alt(vec![b'\r'])),
        KeyCode::Backspace => Some(with_alt(vec![if ctrl { 0x08 } else { 0x7f }])),
        KeyCode::Tab => Some(with_alt(vec![b'\t'])),
        KeyCode::BackTab => Some(b"\x1b[Z".to_vec()),
        KeyCode::Esc => Some(vec![0x1b]),
        KeyCode::Up
        | KeyCode::Down
        | KeyCode::Right
        | KeyCode::Left
        | KeyCode::Home
        | KeyCode::End => {
            let l = match key.code {
                KeyCode::Up => 'A',
                KeyCode::Down => 'B',
                KeyCode::Right => 'C',
                KeyCode::Left => 'D',
                KeyCode::Home => 'H',
                _ => 'F',
            };
            Some(if param == 1 {
                if app_cursor {
                    format!("\x1bO{l}").into_bytes()
                } else {
                    format!("\x1b[{l}").into_bytes()
                }
            } else {
                format!("\x1b[1;{param}{l}").into_bytes()
            })
        }
        KeyCode::PageUp | KeyCode::PageDown | KeyCode::Delete | KeyCode::Insert => {
            let n = match key.code {
                KeyCode::PageUp => 5,
                KeyCode::PageDown => 6,
                KeyCode::Delete => 3,
                _ => 2,
            };
            Some(if param == 1 {
                format!("\x1b[{n}~").into_bytes()
            } else {
                format!("\x1b[{n};{param}~").into_bytes()
            })
        }
        KeyCode::F(n) => {
            let s = match n {
                1..=4 => {
                    let l = ['P', 'Q', 'R', 'S'][(n - 1) as usize];
                    if param == 1 {
                        format!("\x1bO{l}")
                    } else {
                        format!("\x1b[1;{param}{l}")
                    }
                }
                5..=12 => {
                    let code = [15, 17, 18, 19, 20, 21, 23, 24][(n - 5) as usize];
                    if param == 1 {
                        format!("\x1b[{code}~")
                    } else {
                        format!("\x1b[{code};{param}~")
                    }
                }
                _ => return None,
            };
            Some(s.into_bytes())
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::{KeyEventKind, KeyEventState};
    use std::time::{Duration, Instant};

    fn ev(code: KeyCode, modifiers: KeyModifiers) -> KeyEvent {
        KeyEvent {
            code,
            modifiers,
            kind: KeyEventKind::Press,
            state: KeyEventState::NONE,
        }
    }

    #[test]
    fn strips_the_shell_prompt_from_an_unsent_line() {
        assert_eq!(strip_prompt("zack@host:~/ZK-CLI$ hola"), "hola");
        assert_eq!(strip_prompt("❯ sigue sin enviar"), "sigue sin enviar");
        assert_eq!(strip_prompt("zack@host:~/ZK-CLI$"), "");
        assert_eq!(strip_prompt("texto suelto"), "texto suelto");
    }

    #[test]
    fn encodes_common_keys() {
        assert_eq!(
            encode_key(ev(KeyCode::Char('c'), KeyModifiers::CONTROL), false),
            Some(vec![3])
        );
        assert_eq!(
            encode_key(ev(KeyCode::Enter, KeyModifiers::NONE), false),
            Some(vec![b'\r'])
        );
        assert_eq!(
            encode_key(ev(KeyCode::Up, KeyModifiers::NONE), false),
            Some(b"\x1b[A".to_vec())
        );
        assert_eq!(
            encode_key(ev(KeyCode::Up, KeyModifiers::NONE), true),
            Some(b"\x1bOA".to_vec())
        );
        assert_eq!(
            encode_key(ev(KeyCode::Left, KeyModifiers::CONTROL), false),
            Some(b"\x1b[1;5D".to_vec())
        );
        assert_eq!(
            encode_key(ev(KeyCode::Char('ñ'), KeyModifiers::NONE), false),
            Some("ñ".as_bytes().to_vec())
        );
        assert_eq!(
            encode_key(ev(KeyCode::Char('b'), KeyModifiers::ALT), false),
            Some(vec![0x1b, b'b'])
        );
    }

    #[test]
    fn installer_streams_before_exit_and_checks_the_result() {
        for (command, install, expected) in [
            ("bash", "printf progreso >&2; read -r line", 0),
            ("bash", "printf progreso >&2; read -r line; exit 17", 17),
            (
                "zk-missing-test-agent",
                "printf progreso >&2; read -r line",
                127,
            ),
        ] {
            let preset = crate::agents::Preset {
                name: "Test",
                command,
                install,
                desc: "",
                install_note: "",
            };
            let mut terms = Terminals::new("agent", None);
            terms.install(Path::new("/tmp"), 2, &preset).unwrap();
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                assert!(Instant::now() < deadline, "no llegó el progreso");
                if terms.take_dirty() {
                    let session = terms.active_mut().unwrap();
                    let output = session.with_screen(|s| s.contents());
                    if output.lines().any(|line| line == "progreso") {
                        assert!(!session.exited());
                        session.write_bytes(b"\r");
                        break;
                    }
                }
                thread::sleep(Duration::from_millis(10));
            }
            while terms.sessions[0].exit_code.is_none() {
                assert!(Instant::now() < deadline, "no terminó el instalador");
                terms.take_dirty();
                thread::sleep(Duration::from_millis(10));
            }
            assert_eq!(terms.sessions[0].exit_code, Some(expected));
        }
    }

    #[test]
    fn runs_a_real_command_in_a_pty() {
        let mut s =
            PtySession::spawn("t".into(), Path::new("/tmp"), 10, 60, Some("/bin/sh")).unwrap();
        s.write_bytes(b"echo ZK_$((20+22))_OK\r");
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let text = s.with_screen(|scr| scr.contents());
            // El eco muestra la expresión sin evaluar; el resultado aparece en su propia línea.
            if text.lines().any(|l| l.trim().ends_with("ZK_42_OK")) {
                break;
            }
            assert!(Instant::now() < deadline, "sin salida del PTY: {text:?}");
            thread::sleep(Duration::from_millis(20));
        }
        s.write_bytes(b"exit\r");
        let deadline = Instant::now() + Duration::from_secs(5);
        while !s.exited() {
            assert!(Instant::now() < deadline, "el proceso no terminó");
            thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn resize_updates_child_winsize() {
        let mut s =
            PtySession::spawn("t".into(), Path::new("/tmp"), 10, 60, Some("/bin/sh")).unwrap();
        s.resize(20, 100);
        s.write_bytes(b"stty size\r");
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let text = s.with_screen(|scr| scr.contents());
            if text.contains("20 100") {
                break;
            }
            assert!(Instant::now() < deadline, "tamaño no propagado: {text:?}");
            thread::sleep(Duration::from_millis(20));
        }
    }
}
