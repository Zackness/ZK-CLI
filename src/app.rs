use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::agents::PRESETS;
use crate::editor::{Editor, Mode};
use crate::persist::Store;
use crate::pty::Terminals;
use crate::tree::FileTree;

/// Disposición:  Agentes IA | Editor (arriba) + Terminal (abajo) | Archivos
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Panel {
    Agents = 0,
    Editor = 1,
    Files = 2,
    Terminal = 3,
}

impl Panel {
    /// Orden de ciclado (izquierda → derecha, arriba → abajo).
    pub const ALL: [Panel; 4] = [Panel::Agents, Panel::Editor, Panel::Terminal, Panel::Files];

    pub fn label(self) -> &'static str {
        match self {
            Panel::Agents => "AGENTES",
            Panel::Editor => "EDITOR",
            Panel::Files => "ARCHIVOS",
            Panel::Terminal => "TERMINAL",
        }
    }

    pub fn from_index(i: usize) -> Option<Panel> {
        match i {
            0 => Some(Panel::Agents),
            1 => Some(Panel::Editor),
            2 => Some(Panel::Files),
            3 => Some(Panel::Terminal),
            _ => None,
        }
    }

    /// Paneles cuyo contenido es un PTY (reciben todo el teclado).
    pub fn is_pty(self) -> bool {
        matches!(self, Panel::Agents | Panel::Terminal)
    }
}

/// Dirección para moverse entre paneles según su posición en pantalla.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dir {
    Left,
    Right,
    Up,
    Down,
}

pub struct App {
    pub active_panel: Panel,
    pub should_quit: bool,
    pub show_help: bool,
    pub quit_armed: bool,
    /// Modo navegación (Ctrl+B): las teclas son comandos de la app, no van al PTY.
    /// Las teclas de movimiento lo mantienen activo; Esc/Enter u otra tecla lo cierran.
    pub leader: bool,
    /// Último panel del centro (editor o terminal) con foco, para volver a él al moverse.
    last_center: Panel,
    /// Paneles no ocultos (indexado por `Panel as usize`).
    shown: [bool; 4],
    /// El panel activo ocupa toda la pantalla.
    pub zoom: bool,
    /// Selector de agente abierto (índice seleccionado).
    pub launcher: Option<usize>,
    pub tree: FileTree,
    pub editor: Editor,
    /// Sesiones de agentes IA (panel izquierdo).
    pub agents: Terminals,
    /// Terminales de shell (panel inferior).
    pub terms: Terminals,
    pub notice: String,
    /// Persistencia (None = desactivada o con error).
    store: Option<Store>,
    /// Se salió descartando cambios sin guardar: no conservar el borrador.
    quit_discard: bool,
    pt: PersistTick,
}

/// Control del autoguardado (borrador del editor y estado de la interfaz).
struct PersistTick {
    seen_sig: (u64, bool),
    saved_sig: (u64, bool),
    last_change: Instant,
    last_state: Instant,
    sent_state: Vec<(&'static str, String)>,
}

/// Tiempo sin teclear antes de guardar el borrador.
const DRAFT_IDLE: Duration = Duration::from_millis(700);
/// Cada cuánto se comprueba si cambió la disposición/cursor.
const STATE_EVERY: Duration = Duration::from_secs(1);

impl App {
    pub fn new(root: PathBuf, open: Option<PathBuf>, store: Option<Store>, restore: bool) -> Self {
        let saved: HashMap<String, String> = match (&store, restore) {
            (Some(st), true) => st.state(),
            _ => HashMap::new(),
        };

        let mut tree = FileTree::new(root);
        let mut editor = Editor::scratch();
        let mut active_panel = Panel::Editor;
        let cli_file = open.is_some();

        // Archivo: el de la línea de comandos o, si no hay, el de la sesión anterior.
        let file = open.or_else(|| {
            saved
                .get("file")
                .filter(|f| !f.is_empty())
                .map(PathBuf::from)
                .filter(|p| p.is_file())
        });
        if let Some(p) = &file {
            match Editor::open(p) {
                Ok(e) => {
                    editor = e;
                    tree.select_path(p);
                    if saved.get("file").map(String::as_str) == Some(&*p.to_string_lossy()) {
                        let num = |k: &str| saved.get(k).and_then(|v| v.parse::<usize>().ok()).unwrap_or(0);
                        editor.set_cursor(num("cy"), num("cx"));
                    }
                }
                Err(e) => editor.message = format!("no se pudo abrir: {e}"),
            }
        } else {
            active_panel = Panel::Files;
        }

        let mut shown = [true; 4];
        let mut zoom = false;
        if !saved.is_empty() {
            if let Some(v) = saved.get("shown") {
                let flags: Vec<bool> = v.chars().map(|c| c == '1').collect();
                if flags.len() == 4 && flags.iter().any(|f| *f) {
                    shown.copy_from_slice(&flags);
                }
            }
            zoom = saved.get("zoom").map(String::as_str) == Some("1");
            if !cli_file {
                if let Some(p) = saved
                    .get("active")
                    .and_then(|v| v.parse::<usize>().ok())
                    .and_then(Panel::from_index)
                {
                    active_panel = p;
                }
            }
        }
        if !shown[active_panel as usize] {
            shown[active_panel as usize] = true;
        }

        let mut app = Self {
            active_panel,
            should_quit: false,
            show_help: false,
            quit_armed: false,
            leader: false,
            last_center: if active_panel == Panel::Terminal {
                Panel::Terminal
            } else {
                Panel::Editor
            },
            shown,
            zoom,
            launcher: None,
            tree,
            editor,
            agents: Terminals::new("agent", store.clone()),
            terms: Terminals::new("shell", store.clone()),
            notice: String::new(),
            store,
            quit_discard: false,
            pt: PersistTick {
                seen_sig: (0, false),
                saved_sig: (0, false),
                last_change: Instant::now(),
                last_state: Instant::now(),
                sent_state: Vec::new(),
            },
        };

        app.restore_draft();

        if restore {
            if let Some(st) = app.store.clone() {
                let mut restored = 0;
                for s in st.load_sessions() {
                    let res = match s.kind.as_str() {
                        "agent" => app.agents.spawn_restored(&s),
                        _ => app.terms.spawn_restored(&s),
                    };
                    if res.is_ok() {
                        restored += 1;
                    }
                }
                let idx = |k: &str| saved.get(k).and_then(|v| v.parse::<usize>().ok());
                if let Some(i) = idx("agents_active") {
                    app.agents.active = i.min(app.agents.sessions.len().saturating_sub(1));
                }
                if let Some(i) = idx("terms_active") {
                    app.terms.active = i.min(app.terms.sessions.len().saturating_sub(1));
                }
                if restored > 0 && app.editor.message.is_empty() {
                    app.notice = format!("sesión restaurada: {restored} pestaña(s)");
                }
            }
        }

        app.pt.seen_sig = (app.editor.revision, app.editor.dirty);
        app
    }

    // ----------------------------------------------------------- persistencia

    /// Si hay un borrador guardado del archivo abierto (p. ej. tras un corte de luz), lo recupera.
    fn restore_draft(&mut self) {
        let Some(store) = self.store.clone() else { return };
        let key = self.editor.draft_key();
        let Some((content, updated)) = store.load_draft(&key) else {
            return;
        };
        let disk_newer = self
            .editor
            .path
            .as_ref()
            .and_then(|p| std::fs::metadata(p).ok())
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs() as i64 > updated)
            .unwrap_or(false);
        if content == self.editor.text() || disk_newer {
            // Obsoleto: igual al disco, o el archivo cambió después de guardar el borrador.
            store.draft_delete(&key);
            return;
        }
        self.editor.restore_draft(&content);
        self.editor.message = "borrador recuperado — Ctrl+S guarda, u vuelve a la versión del disco".into();
    }

    fn ui_state(&self) -> Vec<(&'static str, String)> {
        let shown: String = self.shown.iter().map(|b| if *b { '1' } else { '0' }).collect();
        vec![
            ("shown", shown),
            ("zoom", if self.zoom { "1" } else { "0" }.into()),
            ("active", (self.active_panel as usize).to_string()),
            (
                "file",
                self.editor
                    .path
                    .as_ref()
                    .map(|p| p.to_string_lossy().to_string())
                    .unwrap_or_default(),
            ),
            ("cy", self.editor.cy.to_string()),
            ("cx", self.editor.cx.to_string()),
            ("agents_active", self.agents.active.to_string()),
            ("terms_active", self.terms.active.to_string()),
        ]
    }

    /// Autoguardado. Se llama en cada vuelta del bucle; con `force` ignora los retardos.
    pub fn persist_tick(&mut self, force: bool) {
        let Some(store) = self.store.clone() else { return };
        let now = Instant::now();

        // Borrador del editor: tras 700 ms sin teclear.
        let sig = (self.editor.revision, self.editor.dirty);
        if sig != self.pt.seen_sig {
            self.pt.seen_sig = sig;
            self.pt.last_change = now;
        }
        if sig != self.pt.saved_sig && (force || now.duration_since(self.pt.last_change) >= DRAFT_IDLE) {
            let key = self.editor.draft_key();
            if self.editor.dirty {
                store.draft(&key, &self.editor.text());
            } else {
                store.draft_delete(&key);
            }
            self.pt.saved_sig = sig;
        }

        // Disposición, archivo y cursor.
        if force || now.duration_since(self.pt.last_state) >= STATE_EVERY {
            self.pt.last_state = now;
            let state = self.ui_state();
            if state != self.pt.sent_state {
                for (k, v) in &state {
                    if !self.pt.sent_state.iter().any(|(sk, sv)| sk == k && sv == v) {
                        store.set_state(k, v);
                    }
                }
                self.pt.sent_state = state;
            }
        }

        // Pantalla de agentes y terminales.
        self.agents.persist(force);
        self.terms.persist(force);
    }

    /// Cierre ordenado: guarda todo y espera a que esté en disco.
    pub fn finish(&mut self) {
        let Some(store) = self.store.clone() else { return };
        if self.quit_discard {
            // Se eligió salir sin guardar: no se conserva el borrador.
            store.draft_delete(&self.editor.draft_key());
            self.pt.saved_sig = (self.editor.revision, self.editor.dirty);
        }
        self.persist_tick(true);
        store.flush();
    }

    // ------------------------------------------------------------- paneles

    pub fn is_shown(&self, p: Panel) -> bool {
        self.shown[p as usize]
    }

    /// Paneles que se dibujan ahora (respeta ocultos y zoom).
    pub fn laid_out(&self) -> Vec<Panel> {
        if self.zoom {
            return vec![self.active_panel];
        }
        self.shown_list()
    }

    fn shown_list(&self) -> Vec<Panel> {
        Panel::ALL.into_iter().filter(|p| self.is_shown(*p)).collect()
    }

    pub fn is_inserting(&self) -> bool {
        self.active_panel == Panel::Editor && self.editor.mode == Mode::Insert
    }

    pub fn pty(&self, p: Panel) -> &Terminals {
        match p {
            Panel::Agents => &self.agents,
            _ => &self.terms,
        }
    }

    pub fn pty_mut(&mut self, p: Panel) -> &mut Terminals {
        match p {
            Panel::Agents => &mut self.agents,
            _ => &mut self.terms,
        }
    }

    /// Da el foco a un panel (lo muestra si estaba oculto).
    pub fn focus(&mut self, p: Panel) {
        self.shown[p as usize] = true;
        self.active_panel = p;
        if matches!(p, Panel::Editor | Panel::Terminal) {
            self.last_center = p;
        }
        if p == Panel::Terminal && self.terms.sessions.is_empty() {
            self.spawn_shell();
        }
    }

    /// Panel visible de una columna (0 = agentes, 1 = centro, 2 = archivos).
    fn panel_in_column(&self, col: usize) -> Option<Panel> {
        match col {
            0 => self.is_shown(Panel::Agents).then_some(Panel::Agents),
            2 => self.is_shown(Panel::Files).then_some(Panel::Files),
            _ => {
                let other = if self.last_center == Panel::Editor {
                    Panel::Terminal
                } else {
                    Panel::Editor
                };
                if self.is_shown(self.last_center) {
                    Some(self.last_center)
                } else if self.is_shown(other) {
                    Some(other)
                } else {
                    None
                }
            }
        }
    }

    fn column_of(p: Panel) -> isize {
        match p {
            Panel::Agents => 0,
            Panel::Files => 2,
            Panel::Editor | Panel::Terminal => 1,
        }
    }

    /// Mueve el foco al panel vecino según su posición en pantalla
    /// (agentes ← centro → archivos; editor ↕ terminal), saltando los ocultos.
    pub fn nav(&mut self, dir: Dir) {
        let cur = Self::column_of(self.active_panel);
        match dir {
            Dir::Left | Dir::Right => {
                let step = if dir == Dir::Left { -1 } else { 1 };
                let mut c = cur + step;
                while (0..3).contains(&c) {
                    if let Some(p) = self.panel_in_column(c as usize) {
                        self.focus(p);
                        return;
                    }
                    c += step;
                }
            }
            Dir::Up | Dir::Down => {
                if cur == 1 {
                    let want = if dir == Dir::Up {
                        Panel::Editor
                    } else {
                        Panel::Terminal
                    };
                    if self.active_panel != want && self.is_shown(want) {
                        self.focus(want);
                    }
                }
            }
        }
    }

    /// Cambia de pestaña en el panel PTY activo (o en la terminal si no hay uno).
    fn cycle_tab(&mut self, delta: isize) {
        let target = self.target_pty();
        self.pty_mut(target).cycle(delta);
        self.focus(target);
    }

    fn cycle_focus(&mut self, delta: isize) {
        let list = self.shown_list();
        if list.is_empty() {
            return;
        }
        let pos = list.iter().position(|p| *p == self.active_panel).unwrap_or(0) as isize;
        let next = list[(pos + delta).rem_euclid(list.len() as isize) as usize];
        self.focus(next);
    }

    /// Oculta o muestra un panel (F2 / F3 / F4 / F5).
    pub fn toggle_panel(&mut self, p: Panel) {
        self.zoom = false;
        if self.is_shown(p) {
            if self.shown_list().len() == 1 {
                self.notice = "no se puede ocultar el último panel".into();
                return;
            }
            self.shown[p as usize] = false;
            if self.active_panel == p {
                let next = self.shown_list()[0];
                self.focus(next);
            }
        } else {
            self.focus(p);
        }
    }

    fn toggle_zoom(&mut self) {
        self.zoom = !self.zoom;
    }

    /// Panel PTY sobre el que actúan los comandos de pestañas.
    fn target_pty(&self) -> Panel {
        if self.active_panel.is_pty() {
            self.active_panel
        } else {
            Panel::Terminal
        }
    }

    // ----------------------------------------------------- terminales/agentes

    pub fn spawn_shell(&mut self) {
        let cwd = self.tree.root.clone();
        match self.terms.spawn(&cwd, None, None) {
            Ok(()) => {
                self.shown[Panel::Terminal as usize] = true;
                self.active_panel = Panel::Terminal;
            }
            Err(e) => self.notice = format!("no se pudo crear la terminal: {e}"),
        }
    }

    fn spawn_agent(&mut self, preset: usize) {
        let Some(p) = PRESETS.get(preset) else { return };
        let cwd = self.tree.root.clone();
        let name = if p.command.is_empty() { "shell" } else { p.command };
        let initial = if p.command.is_empty() { None } else { Some(p.command) };
        match self.agents.spawn(&cwd, Some(name), initial) {
            Ok(()) => {
                self.shown[Panel::Agents as usize] = true;
                self.active_panel = Panel::Agents;
            }
            Err(e) => self.notice = format!("no se pudo lanzar el agente: {e}"),
        }
    }

    fn open_launcher(&mut self) {
        self.shown[Panel::Agents as usize] = true;
        self.active_panel = Panel::Agents;
        self.launcher = Some(0);
    }

    fn close_tab(&mut self, p: Panel) {
        self.pty_mut(p).close_active();
        if self.pty(p).sessions.is_empty() && self.active_panel == p {
            // Sin sesiones: vuelve a un panel con contenido útil.
            let target = if self.is_shown(Panel::Editor) {
                Panel::Editor
            } else {
                Panel::Files
            };
            self.focus(target);
        }
    }

    pub fn on_paste(&mut self, text: &str) {
        match self.active_panel {
            Panel::Editor => self.editor.paste(text),
            Panel::Agents | Panel::Terminal => {
                let p = self.active_panel;
                if let Some(s) = self.pty_mut(p).active_mut() {
                    s.paste(text);
                }
            }
            Panel::Files => {}
        }
    }

    // ------------------------------------------------------------- teclado

    fn request_quit(&mut self) {
        let alive = self.terms.alive() + self.agents.alive();
        let dirty = self.editor.dirty;
        if (dirty || alive > 0) && !self.quit_armed {
            self.quit_armed = true;
            let mut what = Vec::new();
            if dirty {
                what.push("cambios sin guardar".to_string());
            }
            if alive > 0 {
                what.push(format!("{alive} sesión(es) activa(s)"));
            }
            self.notice = format!("{} — Ctrl+Q otra vez para salir", what.join(" y "));
        } else {
            self.quit_discard = dirty;
            self.should_quit = true;
        }
    }

    pub fn on_key(&mut self, key: KeyEvent) {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let in_pty = self.active_panel.is_pty() && !self.show_help && self.launcher.is_none();
        let is_quit = ctrl
            && match key.code {
                KeyCode::Char('q') => true,
                // Ctrl+C debe llegar al proceso (para parar `npm run dev`).
                KeyCode::Char('c') => !in_pty,
                _ => false,
            };
        if !is_quit {
            self.quit_armed = false;
        }
        self.editor.message.clear();
        self.notice.clear();

        // Ayuda modal
        if self.show_help {
            if matches!(
                key.code,
                KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('?') | KeyCode::F(1)
            ) {
                self.show_help = false;
            }
            return;
        }

        if is_quit {
            self.request_quit();
            return;
        }

        // Selector de agente
        if let Some(sel) = self.launcher {
            self.launcher_key(key, sel);
            return;
        }

        // Atajos Alt+…: funcionan SIEMPRE, incluso escribiendo en una terminal o agente.
        //   Alt+h/j/k/l  moverse entre paneles   Alt+1..4  ir a un panel
        //   Alt+n / Alt+p  pestaña siguiente / anterior   Alt+z  zoom
        // (AltGr en Windows llega como Ctrl+Alt, por eso se excluye Ctrl.)
        if key.modifiers.contains(KeyModifiers::ALT) && !ctrl {
            if self.alt_command(key.code) {
                return;
            }
        }

        // Modo navegación (Ctrl+B): las teclas son comandos de la app.
        if self.leader {
            self.leader = false;
            self.leader_command(key);
            return;
        }
        if ctrl && key.code == KeyCode::Char('b') {
            self.leader = true;
            return;
        }

        // Teclas de función globales.
        match key.code {
            KeyCode::F(1) => {
                self.show_help = true;
                return;
            }
            KeyCode::F(2) => return self.toggle_panel(Panel::Agents),
            KeyCode::F(3) => return self.toggle_panel(Panel::Editor),
            KeyCode::F(4) => return self.toggle_panel(Panel::Files),
            KeyCode::F(5) => return self.toggle_panel(Panel::Terminal),
            _ => {}
        }

        // Agentes y terminal reciben todo el teclado (salvo lo anterior).
        if self.active_panel.is_pty() {
            self.pty_key(self.active_panel, key);
            return;
        }

        if ctrl && key.code == KeyCode::Char('s') {
            self.editor.save();
            return;
        }

        // Atajos globales (no se aplican mientras escribes en INSERT)
        if !self.is_inserting() && !ctrl {
            match key.code {
                KeyCode::Tab => return self.cycle_focus(1),
                KeyCode::BackTab => return self.cycle_focus(-1),
                KeyCode::Char('1') => return self.focus(Panel::Agents),
                KeyCode::Char('2') => return self.focus(Panel::Editor),
                KeyCode::Char('3') => return self.focus(Panel::Files),
                KeyCode::Char('4') => return self.focus(Panel::Terminal),
                KeyCode::Char('?') => {
                    self.show_help = true;
                    return;
                }
                KeyCode::Char('q') if self.active_panel != Panel::Editor => {
                    return self.request_quit();
                }
                _ => {}
            }
        }

        match self.active_panel {
            Panel::Editor => self.editor.on_key(key),
            Panel::Files => self.files_key(key),
            Panel::Agents | Panel::Terminal => {}
        }
    }

    fn launcher_key(&mut self, key: KeyEvent, sel: usize) {
        let n = PRESETS.len();
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => self.launcher = None,
            KeyCode::Up | KeyCode::Char('k') => self.launcher = Some((sel + n - 1) % n),
            KeyCode::Down | KeyCode::Char('j') => self.launcher = Some((sel + 1) % n),
            KeyCode::Enter => {
                self.launcher = None;
                self.spawn_agent(sel);
            }
            KeyCode::Char(c @ '1'..='9') => {
                let i = c as usize - '1' as usize;
                if i < n {
                    self.launcher = None;
                    self.spawn_agent(i);
                }
            }
            _ => {}
        }
    }

    /// Atajos Alt+tecla. Devuelve true si la tecla se consumió.
    fn alt_command(&mut self, code: KeyCode) -> bool {
        match code {
            KeyCode::Char('h') | KeyCode::Left => self.nav(Dir::Left),
            KeyCode::Char('l') | KeyCode::Right => self.nav(Dir::Right),
            KeyCode::Char('k') | KeyCode::Up => self.nav(Dir::Up),
            KeyCode::Char('j') | KeyCode::Down => self.nav(Dir::Down),
            KeyCode::Char('1') => self.focus(Panel::Agents),
            KeyCode::Char('2') => self.focus(Panel::Editor),
            KeyCode::Char('3') => self.focus(Panel::Files),
            KeyCode::Char('4') => self.focus(Panel::Terminal),
            KeyCode::Char('n') => self.cycle_tab(1),
            KeyCode::Char('p') => self.cycle_tab(-1),
            KeyCode::Char('z') => self.toggle_zoom(),
            _ => return false,
        }
        true
    }

    fn leader_command(&mut self, key: KeyEvent) {
        let target = self.target_pty();
        // Las teclas de movimiento mantienen el modo navegación activo.
        let sticky = matches!(
            key.code,
            KeyCode::Char('h' | 'j' | 'k' | 'l' | 'n' | 'p' | ']' | '[')
                | KeyCode::Left
                | KeyCode::Right
                | KeyCode::Up
                | KeyCode::Down
                | KeyCode::Tab
                | KeyCode::BackTab
        );
        self.leader = sticky;
        match key.code {
            KeyCode::Char('1') => self.focus(Panel::Agents),
            KeyCode::Char('2') => self.focus(Panel::Editor),
            KeyCode::Char('3') => self.focus(Panel::Files),
            KeyCode::Char('4') => self.focus(Panel::Terminal),
            KeyCode::Char('h') | KeyCode::Left => self.nav(Dir::Left),
            KeyCode::Char('l') | KeyCode::Right => self.nav(Dir::Right),
            KeyCode::Char('k') | KeyCode::Up => self.nav(Dir::Up),
            KeyCode::Char('j') | KeyCode::Down => self.nav(Dir::Down),
            KeyCode::Tab => self.cycle_focus(1),
            KeyCode::BackTab => self.cycle_focus(-1),
            KeyCode::Char('a') => self.open_launcher(),
            KeyCode::Char('t') | KeyCode::Char('c') => self.spawn_shell(),
            KeyCode::Char('n') | KeyCode::Char(']') => self.cycle_tab(1),
            KeyCode::Char('p') | KeyCode::Char('[') => self.cycle_tab(-1),
            KeyCode::Char('x') => self.close_tab(target),
            KeyCode::Char('z') => self.toggle_zoom(),
            KeyCode::PageUp | KeyCode::PageDown => {
                let step = (self.pty(target).size.0 / 2).max(1) as isize;
                let delta = if key.code == KeyCode::PageUp { step } else { -step };
                if let Some(s) = self.pty_mut(target).active_mut() {
                    s.scroll_by(delta);
                }
            }
            // Ctrl+B Ctrl+B / Ctrl+B b → envía un Ctrl+B literal al PTY.
            KeyCode::Char('b') => {
                if self.active_panel.is_pty() {
                    let p = self.active_panel;
                    if let Some(s) = self.pty_mut(p).active_mut() {
                        s.write_bytes(&[0x02]);
                    }
                }
            }
            _ => {}
        }
    }

    fn pty_key(&mut self, panel: Panel, key: KeyEvent) {
        let Some(s) = self.pty_mut(panel).active_mut() else {
            // Panel vacío: el menú se muestra dentro del panel.
            match (panel, key.code) {
                (Panel::Agents, KeyCode::Enter) => self.launcher = Some(0),
                (Panel::Agents, KeyCode::Char(c @ '1'..='9')) => {
                    self.spawn_agent(c as usize - '1' as usize)
                }
                (Panel::Terminal, KeyCode::Enter) => self.spawn_shell(),
                _ => {}
            }
            return;
        };
        if s.exited() {
            if key.code == KeyCode::Enter {
                self.close_tab(panel);
            }
            return;
        }
        if key.modifiers.contains(KeyModifiers::SHIFT) {
            let step = (s.rows / 2).max(1) as isize;
            match key.code {
                KeyCode::PageUp => return s.scroll_by(step),
                KeyCode::PageDown => return s.scroll_by(-step),
                _ => {}
            }
        }
        s.send_key(key);
    }

    fn files_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Char('j') | KeyCode::Down => self.tree.move_sel(1),
            KeyCode::Char('k') | KeyCode::Up => self.tree.move_sel(-1),
            KeyCode::Char('g') | KeyCode::Home => self.tree.selected = 0,
            KeyCode::Char('G') | KeyCode::End => {
                self.tree.selected = self.tree.entries.len().saturating_sub(1)
            }
            KeyCode::Char('h') | KeyCode::Left => self.tree.collapse_or_parent(),
            KeyCode::Char('r') => self.tree.refresh(),
            KeyCode::Enter | KeyCode::Char('l') | KeyCode::Right => {
                if let Some(path) = self.tree.activate() {
                    self.open_file(path);
                }
            }
            _ => {}
        }
    }

    fn open_file(&mut self, path: PathBuf) {
        if self.editor.dirty {
            self.editor.message =
                "hay cambios sin guardar: guarda (Ctrl+S) antes de abrir otro archivo".into();
            return;
        }
        self.persist_tick(true); // confirma el borrador/estado del archivo actual
        match Editor::open(&path) {
            Ok(e) => {
                self.editor = e;
                self.restore_draft();
                self.pt.seen_sig = (self.editor.revision, self.editor.dirty);
                self.pt.saved_sig = self.pt.seen_sig;
                self.focus(Panel::Editor);
            }
            Err(e) => self.editor.message = format!("no se pudo abrir: {e}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyEvent;

    fn key(c: KeyCode) -> KeyEvent {
        KeyEvent::new(c, KeyModifiers::NONE)
    }

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("zk-app-{name}-{}", crate::persist::new_session_id()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn unsaved_text_layout_and_sessions_survive_a_restart() {
        let dir = tmp("restore");
        let file = dir.join("a.txt");
        std::fs::write(&file, "hola\n").unwrap();
        let db = dir.join("zk.db");

        {
            let store = Store::open_at(&db, &dir).unwrap();
            let mut app = App::new(dir.clone(), Some(file.clone()), Some(store), false);
            app.on_key(key(KeyCode::Char('i')));
            for c in "XYZ".chars() {
                app.on_key(key(KeyCode::Char(c)));
            }
            app.on_key(key(KeyCode::F(2))); // oculta agentes
            app.terms.spawn(&dir, None, None).unwrap();
            // "corte de luz": sin Ctrl+S, sin salir limpiamente; solo lo que ya se persistió
            app.persist_tick(true);
            app.persist_tick(true);
            app.store.clone().unwrap().flush();
            assert!(app.editor.dirty);
        }

        let store = Store::open_at(&db, &dir).unwrap();
        let app = App::new(dir.clone(), None, Some(store), true);
        assert!(app.editor.text().contains("XYZ"), "borrador no recuperado: {:?}", app.editor.text());
        assert!(app.editor.dirty);
        assert!(!app.is_shown(Panel::Agents));
        assert_eq!(app.terms.sessions.len(), 1);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "hola\n", "no debe tocar el archivo");

        // Con --no-restore empieza limpio.
        let store = Store::open_at(&db, &dir).unwrap();
        let clean = App::new(dir.clone(), Some(file.clone()), Some(store), false);
        assert!(clean.terms.sessions.is_empty());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn quitting_with_discard_drops_the_draft() {
        let dir = tmp("discard");
        let file = dir.join("b.txt");
        std::fs::write(&file, "uno\n").unwrap();
        let db = dir.join("zk.db");
        {
            let store = Store::open_at(&db, &dir).unwrap();
            let mut app = App::new(dir.clone(), Some(file.clone()), Some(store), false);
            app.on_key(key(KeyCode::Char('i')));
            app.on_key(key(KeyCode::Char('Q')));
            app.persist_tick(true);
            app.request_quit();
            app.request_quit(); // confirma: descartar
            assert!(app.should_quit);
            app.finish();
        }
        let store = Store::open_at(&db, &dir).unwrap();
        let app = App::new(dir.clone(), Some(file), Some(store), true);
        assert!(!app.editor.dirty);
        assert!(!app.editor.text().contains('Q'));
        std::fs::remove_dir_all(&dir).ok();
    }
}
