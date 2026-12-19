use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::agents::PRESETS;
use crate::editor::{Editor, Mode};
use crate::persist::{Store, StoredChat};
use crate::pty::Terminals;
use crate::theme::{Theme, THEMES};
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

/// Qué hace un clic en esa zona de la pantalla.
/// Acciones de la paleta de comandos (Alt+X).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Cmd {
    OpenFile,
    Preview,
    SearchProject,
    SwitchRepo,
    Git,
    Parallel,
    NewChat,
    Review,
    Definition,
    NextError,
    Save,
    CloseTab,
    Theme,
    NewTerminal,
    Rules,
    SyncRules,
    Index,
    Plugins,
    Mcp,
    LocalModel,
    Help,
    Quit,
}

/// (nombre, atajo, acción) de cada comando de la paleta.
pub const COMMANDS: &[(&str, &str, Cmd)] = &[
    ("Abrir archivo", "Ctrl+P", Cmd::OpenFile),
    ("Abrir navegador web", "Alt+V", Cmd::Preview),
    ("Buscar en todo el proyecto", "Alt+F", Cmd::SearchProject),
    ("Cambiar de repo", "Alt+O", Cmd::SwitchRepo),
    ("Git: ver cambios, preparar y commit", "Alt+G", Cmd::Git),
    ("Mismo encargo a varios agentes", "Alt+A", Cmd::Parallel),
    ("Nuevo agente (elegir agente)", "F7", Cmd::NewChat),
    (
        "Revisar cambios del agente (chat abierto)",
        "Ctrl+D",
        Cmd::Review,
    ),
    ("Ir a la definición", "F12", Cmd::Definition),
    ("Siguiente error del archivo", "Alt+E", Cmd::NextError),
    ("Guardar archivo", "Ctrl+S", Cmd::Save),
    (
        "Cerrar pestaña / eliminar conversación",
        "Ctrl+W",
        Cmd::CloseTab,
    ),
    ("Cambiar tema", "F6", Cmd::Theme),
    ("Nueva terminal", "Ctrl+B t", Cmd::NewTerminal),
    (
        "Reglas del proyecto para los agentes (ZK.md)",
        "",
        Cmd::Rules,
    ),
    (
        "Generar AGENTS.md, CLAUDE.md y GEMINI.md desde ZK.md",
        "",
        Cmd::SyncRules,
    ),
    (
        "Actualizar el mapa del proyecto (.zk/INDEX.md)",
        "",
        Cmd::Index,
    ),
    ("Plugins de Herdr", "", Cmd::Plugins),
    ("Configurar servidores MCP de este repo", "", Cmd::Mcp),
    ("Configurar modelo de IA local", "", Cmd::LocalModel),
    ("Ayuda: todos los atajos", "F1", Cmd::Help),
    ("Salir", "Ctrl+Q", Cmd::Quit),
];

fn command_item(label: &str, keys: &str) -> String {
    if keys.is_empty() {
        label.to_owned()
    } else {
        format!("{label}  ·  {keys}")
    }
}

/// Agentes que pueden trabajar en paralelo (los que zk maneja como chat propio).
pub const PARALLEL_AGENTS: &[&str] = &["junie", "codex", "claude", "gemini"];

/// Ventana para mandar un mismo encargo a varios agentes.
pub struct ParallelUi {
    /// (comando del agente, instalado, elegido)
    pub agents: Vec<(&'static str, bool, bool)>,
    pub sel: usize,
    pub text: String,
    pub note: String,
}

#[derive(Clone, Debug)]
pub struct AgentChoice {
    pub id: usize,
    pub name: String,
    pub description: String,
}

/// Lista de autocompletado sobre el editor.
pub struct CompletionUi {
    pub items: Vec<crate::lsp::Completion>,
    /// Índices de `items` que coinciden con lo escrito.
    pub shown: Vec<usize>,
    pub sel: usize,
    /// Línea y columna donde empieza la palabra que se completa.
    pub line: usize,
    pub start: usize,
}

/// Acción del panel Archivos que espera texto o confirmación.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PromptKind {
    NewFile,
    NewDir,
    Rename,
    Delete,
    Preview,
}

#[derive(Clone, Debug)]
pub struct FilePrompt {
    pub kind: PromptKind,
    /// Ruta relativa al repo que se escribe (o la que se borra).
    pub text: String,
    /// Archivo o carpeta sobre el que actúa (renombrar / borrar).
    pub target: PathBuf,
}

pub struct McpConfirm {
    root: PathBuf,
    config: crate::mcp::Config,
    pub message: String,
    pub scroll: usize,
    chat_id: i64,
    text: String,
    record: bool,
}

impl FilePrompt {
    pub fn label(&self) -> &'static str {
        match self.kind {
            PromptKind::NewFile => " NUEVO ARCHIVO ",
            PromptKind::NewDir => " NUEVA CARPETA ",
            PromptKind::Rename => " RENOMBRAR ",
            PromptKind::Delete => " BORRAR ",
            PromptKind::Preview => " NAVEGADOR ",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ZoneKind {
    Panel(Panel),
    Tab {
        panel: Panel,
        index: usize,
    },
    NewAgent,
    NewTerm,
    OpenChat(i64),
    ChatTab,
    SwitchRepo(usize),
    /// «Mismo encargo a varios agentes» en la lista de chats.
    Parallel,
}

#[derive(Debug, Clone, Copy)]
pub struct Zone {
    pub x: u16,
    pub y: u16,
    pub w: u16,
    pub h: u16,
    pub kind: ZoneKind,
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
    /// Texto de búsqueda del selector de agentes.
    pub agent_query: String,
    /// Fila marcada en el listado de chats.
    pub agent_pick: usize,
    /// Conversaciones propias. La interfaz es de zk; el CLI corre por debajo.
    pub chats: Vec<StoredChat>,
    /// Chat abierto. None = listado.
    pub open_chat: Option<i64>,
    /// La conversación se muestra en el espacio central, como una pestaña virtual del editor.
    pub chat_tab_active: bool,
    /// MCP de un repo no confiable se aprueban explícitamente antes de entregarlos al agente.
    pub mcp_confirm: Option<McpConfirm>,
    /// Conversación cuya eliminación espera confirmación explícita.
    pub chat_delete_confirm: Option<i64>,
    mcp_approved: HashMap<PathBuf, crate::mcp::Config>,
    /// Texto que se está escribiendo y todavía no se envió.
    pub composer: String,
    /// Líneas del historial ocultas por debajo (0 = seguir el final).
    pub chat_scroll: u16,
    /// Líneas que tenía el chat en el último dibujo: si llega texto mientras lees
    /// más arriba, la vista se queda quieta.
    pub chat_lines: usize,
    /// El panel de agentes muestra un PTY (instalador), no el chat.
    pub show_agent_pty: bool,
    /// Carpeta de datos de la app (puntos de restauración, copias para agentes).
    pub data: PathBuf,
    /// Ventana «mismo encargo a varios agentes» (Alt+A).
    pub parallel: Option<ParallelUi>,
    /// Turnos de chat en marcha (varios chats pueden responder a la vez).
    pub(crate) chat_jobs: Vec<crate::chat::Running>,
    /// Repo sombra para los puntos de restauración (se crea al primer turno).
    shadow: Option<crate::checkpoint::Shadow>,
    /// Revisión de cambios abierta (Ctrl+D en el chat).
    pub review: Option<crate::review::Review>,
    /// Búsqueda en el archivo abierta (Ctrl+F): el texto buscado.
    pub find: Option<String>,
    /// Zona del texto del editor en pantalla (x, y, ancho, alto), para el ratón.
    pub editor_text: (u16, u16, u16, u16),
    /// Pestañas del editor en orden. `None` marca la activa (está en `editor`).
    pub tabs: Vec<Option<Editor>>,
    pub tab: usize,
    /// Ctrl+W pulsado una vez sobre una pestaña con cambios: falta confirmar.
    close_armed: bool,
    /// Último aviso mostrado y desde cuándo (los avisos se ocultan solos).
    pub notice_seen: (String, Instant),
    /// Selector abierto: archivos (Ctrl+P) o repos (Alt+O).
    pub picker: Option<crate::finder::Picker>,
    /// Servidores de lenguaje del repo (errores, definición, autocompletado).
    pub lsp: crate::lsp::Manager,
    lsp_enabled: bool,
    /// Revisión del editor vista y cuándo cambió (para enviar cambios tras una pausa).
    lsp_seen: (Option<PathBuf>, u64, Instant),
    /// Autocompletado abierto en el editor.
    pub completion: Option<CompletionUi>,
    /// Posición en pantalla del cursor del editor (para el autocompletado).
    pub editor_cursor: Option<(u16, u16)>,
    /// Tarjeta de bienvenida de la primera vez que se abre la app.
    pub intro: bool,
    /// Texto con que se filtra la ayuda (F1) y su desplazamiento.
    pub help_filter: String,
    pub help_scroll: usize,
    /// Panel de git abierto (Alt+G).
    pub git: Option<crate::git::GitPanel>,
    /// Rama actual del repo (None si no es un repo de git).
    pub branch: Option<String>,
    /// Pregunta abierta en la barra de estado (nuevo archivo, renombrar, borrar).
    pub prompt: Option<FilePrompt>,
    /// Búsqueda en el proyecto (Alt+F). Se conserva al cerrarla.
    pub psearch: Option<crate::search::ProjectSearch>,
    pub psearch_open: bool,
    /// Archivos abiertos hace poco (relativos), los primeros en Ctrl+P.
    recent_files: Vec<String>,
    /// Repos abiertos en esta ventana (los pone el bucle principal).
    pub open_roots: Vec<PathBuf>,
    /// Sesiones vivas en los otros repos abiertos (para avisar al salir).
    pub others_alive: usize,
    /// Repo elegido en Alt+O: el bucle principal cambia a él.
    pub switch_to: Option<PathBuf>,
    composer_dirty_at: Option<Instant>,
    draft_saved: String,
    /// Zonas clicables del último dibujo (pestañas, botón nuevo, paneles).
    pub zones: Vec<Zone>,
    /// Configuración de tema abierta (índice en `THEMES`). No se guarda hasta confirmar.
    pub settings: Option<usize>,
    /// Administrador de plugins de Herdr.
    pub plugin_ui: Option<crate::plugins::PluginUi>,
    plugin_rx: Option<Receiver<Result<String, String>>>,
    /// Agente elegido que no está instalado (índice en `PRESETS`).
    pub installer: Option<usize>,
    /// Aviso del índice del proyecto, cuando el hilo de fondo termina.
    kb_rx: Option<Receiver<String>>,
    /// Tema confirmado.
    pub theme: &'static Theme,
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
        let saved_tabs = saved.get("tabs").cloned();

        let tree_root_for_lsp = root.clone();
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
                        let num = |k: &str| {
                            saved
                                .get(k)
                                .and_then(|v| v.parse::<usize>().ok())
                                .unwrap_or(0)
                        };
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

        let theme = Theme::by_id(saved.get("theme").map(String::as_str).unwrap_or("negro"));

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
            agent_query: String::new(),
            agent_pick: 0,
            chats: Vec::new(),
            open_chat: None,
            chat_tab_active: false,
            mcp_confirm: None,
            chat_delete_confirm: None,
            mcp_approved: HashMap::new(),
            composer: String::new(),
            chat_scroll: 0,
            chat_lines: 0,
            show_agent_pty: false,
            chat_jobs: Vec::new(),
            data: crate::persist::data_dir(),
            parallel: None,
            shadow: None,
            review: None,
            find: None,
            editor_text: (0, 0, 0, 0),
            lsp: crate::lsp::Manager::new(tree_root_for_lsp.clone()),
            lsp_enabled: !cfg!(test) || std::env::var_os("ZK_LSP_LIVE").is_some(),
            lsp_seen: (None, 0, Instant::now()),
            completion: None,
            editor_cursor: None,
            intro: !cfg!(test) && crate::persist::pref("intro").as_deref() != Some("1"),
            help_filter: String::new(),
            help_scroll: 0,
            git: None,
            branch: None,
            prompt: None,
            psearch: None,
            psearch_open: false,
            tabs: vec![None],
            tab: 0,
            close_armed: false,
            notice_seen: (String::new(), Instant::now()),
            picker: None,
            recent_files: Vec::new(),
            open_roots: Vec::new(),
            others_alive: 0,
            switch_to: None,
            composer_dirty_at: None,
            draft_saved: String::new(),
            zones: Vec::new(),
            settings: None,
            plugin_ui: None,
            plugin_rx: None,
            installer: None,
            kb_rx: None,
            theme,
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
                app.chats = st.load_chats();
                if let Some(id) = saved.get("chat").and_then(|v| v.parse::<i64>().ok()) {
                    if let Some(c) = app.chats.iter().find(|c| c.id == id) {
                        app.composer = c.draft.clone();
                        app.draft_saved = c.draft.clone();
                        app.open_chat = Some(id);
                        app.chat_tab_active = true;
                    }
                }
                let mut restored = 0;
                let mut drafts = 0;
                for s in st.load_sessions() {
                    if s.kind == "agent" {
                        // El chat propio sustituye al TUI del CLI. No lo relanzamos.
                        st.session_close(s.id);
                        continue;
                    }
                    let res = app.terms.spawn_restored(&s);
                    if let Ok(had_draft) = res {
                        restored += 1;
                        if had_draft {
                            drafts += 1;
                        }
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
                    app.notice = if drafts > 0 {
                        format!("sesión restaurada: {restored} pestaña(s), {drafts} borrador(es) sin enviar")
                    } else {
                        format!("sesión restaurada: {restored} pestaña(s)")
                    };
                }
            }
        }

        if let Some(list) = saved_tabs {
            app.restore_tabs(&list);
        }
        app.branch = crate::git::branch(&app.tree.root);
        app.pt.seen_sig = (app.editor.revision, app.editor.dirty);
        app
    }

    // -------------------------------------------------------------- pestañas

    /// Reabre las pestañas de la sesión anterior (con sus borradores).
    fn restore_tabs(&mut self, list: &str) {
        let active = self.editor.path.clone();
        let mut tabs: Vec<Option<Editor>> = Vec::new();
        let mut placed = false;
        for p in list.lines().filter(|l| !l.is_empty()).map(PathBuf::from) {
            if Some(&p) == active.as_ref() {
                if !placed {
                    tabs.push(None);
                    placed = true;
                }
                continue;
            }
            if !p.is_file() || tabs.iter().flatten().any(|e| e.path.as_ref() == Some(&p)) {
                continue;
            }
            if let Ok(e) = Editor::open(&p) {
                let prev = std::mem::replace(&mut self.editor, e);
                self.restore_draft();
                tabs.push(Some(std::mem::replace(&mut self.editor, prev)));
            }
        }
        if !placed {
            tabs.push(None);
        }
        self.tab = tabs.iter().position(Option::is_none).unwrap_or(0);
        self.tabs = tabs;
    }

    /// (título corto, con cambios, activa) de cada pestaña, en orden.
    pub fn tab_titles(&self) -> Vec<(String, bool, bool)> {
        self.tabs
            .iter()
            .enumerate()
            .map(|(i, t)| {
                let e = if i == self.tab {
                    &self.editor
                } else {
                    t.as_ref().unwrap_or(&self.editor)
                };
                let name = e
                    .path
                    .as_ref()
                    .and_then(|p| p.file_name())
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "[sin nombre]".into());
                (name, e.dirty, i == self.tab)
            })
            .collect()
    }

    fn after_editor_swap(&mut self) {
        self.pt.seen_sig = (self.editor.revision, self.editor.dirty);
        self.pt.saved_sig = self.pt.seen_sig;
        self.close_armed = false;
        if let Some(p) = self.editor.path.clone() {
            self.tree.select_path(&p);
        }
    }

    pub fn switch_tab(&mut self, i: usize) {
        if i >= self.tabs.len() {
            return;
        }
        if i == self.tab {
            self.chat_tab_active = false;
            return;
        }
        self.persist_tick(true);
        let Some(next) = self.tabs[i].take() else {
            return;
        };
        let cur = std::mem::replace(&mut self.editor, next);
        self.tabs[self.tab] = Some(cur);
        self.tab = i;
        self.chat_tab_active = false;
        self.after_editor_swap();
    }

    fn cycle_editor_tab(&mut self, delta: isize) {
        let has_chat = self.open_chat.is_some();
        let count = self.tabs.len() + usize::from(has_chat);
        if count <= 1 {
            return;
        }
        let current = if has_chat && self.chat_tab_active {
            0
        } else {
            self.tab + usize::from(has_chat)
        };
        let next = (current as isize + delta).rem_euclid(count as isize) as usize;
        if has_chat && next == 0 {
            self.chat_tab_active = true;
        } else {
            self.switch_tab(next - usize::from(has_chat));
        }
    }

    /// Ctrl+W cierra la pestaña, o pide confirmación antes de eliminar el chat activo.
    fn close_editor_tab(&mut self) {
        if self.chat_tab_active {
            if let Some(id) = self.open_chat {
                self.request_delete_chat(id);
            }
            return;
        }
        if self.editor.dirty && !self.close_armed {
            self.close_armed = true;
            self.notice = format!("{} tiene cambios sin guardar.\n\nCtrl+W otra vez para cerrarlo y descartarlos.\nCtrl+S para guardarlos primero.", self.editor.title());
            return;
        }
        self.close_armed = false;
        if self.editor.dirty {
            if let Some(st) = &self.store {
                st.draft_delete(&self.editor.draft_key());
            }
        }
        self.tabs.remove(self.tab);
        if self.tabs.is_empty() {
            let e = Editor::scratch();
            self.editor = e;
            self.tabs.push(None);
            self.tab = 0;
        } else {
            self.tab = self.tab.min(self.tabs.len() - 1);
            if let Some(e) = self.tabs[self.tab].take() {
                self.editor = e;
            }
        }
        self.after_editor_swap();
    }

    /// Hay cambios sin guardar en alguna pestaña.
    pub fn any_dirty(&self) -> bool {
        self.editor.dirty || self.tabs.iter().flatten().any(|e| e.dirty)
    }

    // ----------------------------------------------------------- persistencia

    /// Si hay un borrador guardado del archivo abierto (p. ej. tras un corte de luz), lo recupera.
    fn restore_draft(&mut self) {
        let Some(store) = self.store.clone() else {
            return;
        };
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
        self.editor.message =
            "borrador recuperado — Ctrl+S guarda, u vuelve a la versión del disco".into();
    }

    fn ui_state(&self) -> Vec<(&'static str, String)> {
        let shown: String = self
            .shown
            .iter()
            .map(|b| if *b { '1' } else { '0' })
            .collect();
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
            (
                "tabs",
                self.tabs
                    .iter()
                    .enumerate()
                    .filter_map(|(i, t)| {
                        let e = if i == self.tab {
                            Some(&self.editor)
                        } else {
                            t.as_ref()
                        };
                        e.and_then(|e| e.path.as_ref())
                            .map(|p| p.to_string_lossy().into_owned())
                    })
                    .collect::<Vec<_>>()
                    .join("\n"),
            ),
            ("cx", self.editor.cx.to_string()),
            ("agents_active", self.agents.active.to_string()),
            ("terms_active", self.terms.active.to_string()),
            ("theme", self.theme.id.to_string()),
            (
                "chat",
                self.open_chat.map(|id| id.to_string()).unwrap_or_default(),
            ),
        ]
    }

    /// Autoguardado. Se llama en cada vuelta del bucle; con `force` ignora los retardos.
    pub fn persist_tick(&mut self, force: bool) {
        let Some(store) = self.store.clone() else {
            return;
        };
        let now = Instant::now();

        // Borrador del editor: tras 700 ms sin teclear.
        let sig = (self.editor.revision, self.editor.dirty);
        if sig != self.pt.seen_sig {
            self.pt.seen_sig = sig;
            self.pt.last_change = now;
        }
        if sig != self.pt.saved_sig
            && (force || now.duration_since(self.pt.last_change) >= DRAFT_IDLE)
        {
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
            if self.branch.is_some() {
                // La rama puede cambiar desde la terminal o un agente.
                self.branch = crate::git::branch(&self.tree.root);
            }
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

        if let Some(id) = self.open_chat {
            let dirty = self.composer_dirty_at;
            let due =
                dirty.is_some_and(|t| force || now.duration_since(t) >= Duration::from_millis(400));
            if due && self.composer != self.draft_saved {
                store.chat_draft(id, &self.composer);
                self.draft_saved = self.composer.clone();
                self.composer_dirty_at = None;
                if let Some(c) = self.chats.iter_mut().find(|c| c.id == id) {
                    c.draft = self.composer.clone();
                }
            }
        }

        // Pantalla de agentes y terminales.
        self.agents.persist(force);
        self.terms.persist(force);
    }

    /// Cierre ordenado: guarda todo y espera a que esté en disco.
    pub fn finish(&mut self) {
        for job in &self.chat_jobs {
            job.cancel();
        }
        // Lo que alcanzó a escribir el agente queda guardado, con la nota.
        if let Some(store) = &self.store {
            for job in &self.chat_jobs {
                let mut body = job.text.trim_end().to_owned();
                if !body.is_empty() {
                    body.push_str("\n\n");
                }
                body.push_str("(Respuesta interrumpida: se cerró la app. Ctrl+R la reintenta.)");
                store.chat_message(job.chat_id, "error", &body);
            }
        }
        let Some(store) = self.store.clone() else {
            return;
        };
        if self.quit_discard {
            // Se eligió salir sin guardar: no se conserva el borrador.
            store.draft_delete(&self.editor.draft_key());
            for e in self.tabs.iter().flatten().filter(|e| e.dirty) {
                store.draft_delete(&e.draft_key());
            }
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
        Panel::ALL
            .into_iter()
            .filter(|p| self.is_shown(*p))
            .collect()
    }

    pub fn is_inserting(&self) -> bool {
        (self.active_panel == Panel::Editor && self.editor.mode.writes())
            || (self.active_panel == Panel::Editor
                && self.open_chat.is_some()
                && self.chat_tab_active)
    }

    /// Qué ventanas están abiertas: si cambia, se redibuja toda la pantalla para no
    /// dejar restos de lo que había debajo.
    pub fn overlay_sig(&self) -> u16 {
        [
            self.show_help,
            self.intro,
            self.launcher.is_some(),
            self.settings.is_some(),
            self.installer.is_some(),
            self.review.is_some(),
            self.picker.is_some(),
            self.psearch_open,
            self.git.is_some(),
            self.parallel.is_some(),
            self.plugin_ui.is_some(),
            self.confirming(),
            self.prompt.is_some(),
        ]
        .iter()
        .enumerate()
        .fold(0, |acc, (i, on)| if *on { acc | 1 << i } else { acc })
    }

    /// Hay una confirmación pendiente (se muestra como tarjeta en el centro).
    pub fn confirming(&self) -> bool {
        self.quit_armed
            || self.close_armed
            || self.mcp_confirm.is_some()
            || self.chat_delete_confirm.is_some()
    }

    /// Hay algún chat respondiendo.
    #[cfg(test)]
    pub fn chat_busy(&self) -> bool {
        !self.chat_jobs.is_empty()
    }

    /// Turno en marcha de ese chat, si lo hay.
    pub fn job(&self, chat_id: i64) -> Option<&crate::chat::Running> {
        self.chat_jobs.iter().find(|j| j.chat_id == chat_id)
    }

    fn job_mut(&mut self, chat_id: i64) -> Option<&mut crate::chat::Running> {
        self.chat_jobs.iter_mut().find(|j| j.chat_id == chat_id)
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
        if self.active_panel == Panel::Editor {
            return self.cycle_editor_tab(delta);
        }
        let target = self.target_pty();
        self.pty_mut(target).cycle(delta);
        self.focus(target);
    }

    fn cycle_focus(&mut self, delta: isize) {
        let list = self.shown_list();
        if list.is_empty() {
            return;
        }
        let pos = list
            .iter()
            .position(|p| *p == self.active_panel)
            .unwrap_or(0) as isize;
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
        self.launcher = None;
        if p.command.is_empty() {
            self.spawn_shell();
            return;
        }
        if !crate::agents::is_installed(p.command) {
            self.installer = Some(preset);
            self.shown[Panel::Agents as usize] = true;
            self.active_panel = Panel::Agents;
            return;
        }
        self.create_chat(p.command, p.name);
    }

    fn create_chat(&mut self, agent: &str, name: &str) {
        let id = crate::persist::new_session_id();
        if let Some(st) = &self.store {
            st.upsert_chat(id, agent, name, None, "");
            st.flush();
        }
        self.chats.push(StoredChat {
            id,
            agent: agent.into(),
            title: name.into(),
            cli_session: None,
            draft: String::new(),
            messages: Vec::new(),
        });
        self.show_agent_pty = false;
        self.enter_chat(id);
    }

    fn enter_chat(&mut self, id: i64) {
        if let Some(c) = self.chats.iter().find(|c| c.id == id) {
            self.composer = c.draft.clone();
            self.draft_saved = c.draft.clone();
        }
        self.open_chat = Some(id);
        self.chat_scroll = 0;
        self.composer_dirty_at = None;
        self.show_agent_pty = false;
        self.chat_tab_active = true;
        self.focus(Panel::Editor);
    }

    fn stash_draft(&mut self) {
        let Some(id) = self.open_chat else { return };
        if let Some(c) = self.chats.iter_mut().find(|c| c.id == id) {
            c.draft = self.composer.clone();
        }
        if self.composer != self.draft_saved {
            if let Some(st) = &self.store {
                st.chat_draft(id, &self.composer);
            }
            self.draft_saved = self.composer.clone();
        }
        self.composer_dirty_at = None;
    }

    fn touch_composer(&mut self) {
        self.composer_dirty_at = Some(Instant::now());
        if let Some(id) = self.open_chat {
            if let Some(c) = self.chats.iter_mut().find(|c| c.id == id) {
                c.draft = self.composer.clone();
            }
        }
    }

    fn send_chat(&mut self) {
        let Some(id) = self.open_chat else { return };
        if let Some(asking) = self.job(id).map(|j| !j.questions.is_empty()) {
            if asking {
                // Un número (con o sin /) elige esa opción; otro texto es la respuesta escrita.
                let typed = self.composer.trim().to_owned();
                let n = typed
                    .strip_prefix('/')
                    .unwrap_or(&typed)
                    .parse::<usize>()
                    .ok();
                let (count, takes_text) = self
                    .job(id)
                    .and_then(|j| j.questions.front())
                    .map(|q| (q.choices.len(), q.takes_text()))
                    .unwrap_or((0, false));
                let opens_url = n
                    .and_then(|choice| choice.checked_sub(1))
                    .and_then(|choice| {
                        self.job(id)
                            .and_then(|job| job.questions.front())
                            .and_then(|question| question.choices.get(choice))
                    })
                    .is_some_and(|choice| choice.open_url.is_some());
                let sent = match (n, self.job_mut(id)) {
                    (Some(n), Some(job)) if n >= 1 && n <= count => job.choose(n - 1),
                    (_, Some(job)) if takes_text && !typed.is_empty() => job.answer_text(&typed),
                    _ => false,
                };
                if sent {
                    self.composer.clear();
                    self.touch_composer();
                    self.notice = if opens_url {
                        "Enlace abierto. Termina la autenticación y después elige «Ya lo abrí»."
                            .into()
                    } else {
                        "Respuesta enviada al agente".into()
                    };
                } else if takes_text {
                    self.notice =
                        "Escribe tu respuesta (o el número de una opción) y pulsa Enter".into();
                } else {
                    self.notice =
                        format!("Escribe el número de una opción (1 a {count}) y pulsa Enter");
                }
            } else {
                self.notice = "espera a que termine la respuesta".into();
            }
            return;
        }
        let text = self.composer.trim().to_string();
        if text.is_empty() {
            return;
        }
        self.start_turn(id, text, true);
    }

    /// El último mensaje del chat es tuyo y no tiene respuesta (se cerró la app o la PC).
    pub fn unanswered(&self, id: i64) -> bool {
        self.job(id).is_none()
            && self
                .chats
                .iter()
                .find(|c| c.id == id)
                .and_then(|c| c.messages.iter().rev().find(|m| m.role != "usage"))
                .is_some_and(|m| m.role == "user")
    }

    /// Ctrl+R: vuelve a enviar el último mensaje sin respuesta (o el último mensaje).
    fn retry_last(&mut self) {
        let Some(id) = self.open_chat else { return };
        if self.job(id).is_some() {
            self.notice = "Este chat todavía está respondiendo".into();
            return;
        }
        let last = self
            .chats
            .iter()
            .find(|c| c.id == id)
            .and_then(|c| c.messages.iter().rev().find(|m| m.role == "user"))
            .map(|m| m.body.clone());
        match last {
            Some(text) => {
                let record = !self.unanswered(id);
                self.start_turn(id, text, record);
            }
            None => self.notice = "No hay un mensaje para reintentar".into(),
        }
    }

    /// Envía `text` al agente del chat. `record` = guardarlo como mensaje nuevo (false
    /// al reintentar uno que ya está en el historial sin respuesta).
    fn start_turn(&mut self, id: i64, text: String, record: bool) {
        let Some(idx) = self.chats.iter().position(|c| c.id == id) else {
            return;
        };
        let root = self.tree.root.clone();
        let agent = self.chats[idx].agent.clone();
        let local_config = if agent.starts_with("local:") {
            match crate::local_model::Config::load(&root) {
                Ok(config) => Some(config),
                Err(error) => {
                    self.notice = format!("Configuración de IA local inválida: {error}");
                    return;
                }
            }
        } else {
            None
        };
        let mcp_config = if local_config.is_some() {
            crate::mcp::Config::default()
        } else {
            match crate::mcp::Config::load(&root) {
                Ok(config) => config,
                Err(error) => {
                    self.notice = format!("Configuración MCP inválida: {error}");
                    return;
                }
            }
        };
        let mcp_servers = match mcp_config.acp_servers(&root) {
            Ok(servers) => servers,
            Err(error) => {
                self.notice = format!("Configuración MCP inválida: {error}");
                return;
            }
        };
        let codex_mcp_args = match mcp_config.codex_overrides(&root) {
            Ok(args) => args,
            Err(error) => {
                self.notice = format!("Configuración MCP inválida: {error}");
                return;
            }
        };
        if !mcp_config.is_empty() && self.mcp_approved.get(&root) != Some(&mcp_config) {
            let summary = mcp_config.approval_summary();
            let message = format!(
                "El repo solicita conectar estos servidores MCP:\n{}\n\nSe ejecutarán con tus permisos. Se muestran los nombres de variables, no sus valores.\n\n↑↓/PgUp/PgDn revisar · y permitir · n/Esc cancelar",
                summary
                    .iter()
                    .map(|line| format!("  {line}"))
                    .collect::<Vec<_>>()
                    .join("\n")
            );
            self.notice = message.clone();
            self.mcp_confirm = Some(McpConfirm {
                root,
                config: mcp_config,
                message,
                scroll: 0,
                chat_id: id,
                text,
                record,
            });
            return;
        }
        let mcp_path = (!mcp_config.is_empty()).then(|| crate::mcp::Config::path(&root));
        let session = self.chats[idx].cli_session.clone();
        let mut prior: Vec<(String, String)> = self.chats[idx]
            .messages
            .iter()
            .map(|m| (m.role.clone(), m.body.clone()))
            .collect();
        if !record {
            if let Some(pos) = prior.iter().rposition(|(r, _)| r == "user") {
                prior.remove(pos);
            }
        }
        let mut with_files = crate::chat::attach_mentions(&self.tree.root, &text);
        // Primer mensaje del chat: van las reglas del proyecto (ZK.md), si las hay.
        if session.is_none() && !prior.iter().any(|(role, _)| role == "user") {
            with_files = crate::rules::with_rules(&self.tree.root, &with_files);
        }
        let prompt = crate::chat::compose_prompt(&prior, &with_files, session.is_some());
        let preset = PRESETS.iter().find(|p| p.command == agent).map(|p| p.name);
        if record {
            self.chats[idx].messages.push(crate::persist::StoredMsg {
                role: "user".into(),
                body: text.clone(),
            });
            if self.chats[idx].messages.len() == 1 || preset == Some(self.chats[idx].title.as_str())
            {
                self.chats[idx].title =
                    text.chars().take(42).collect::<String>().replace('\n', " ");
            }
            self.composer.clear();
            self.chats[idx].draft.clear();
            self.draft_saved.clear();
            self.composer_dirty_at = None;
        }
        let title = self.chats[idx].title.clone();
        self.chat_scroll = 0;
        if let Some(st) = &self.store {
            st.upsert_chat(
                id,
                &agent,
                &title,
                session.as_deref(),
                &self.chats[idx].draft,
            );
            if record {
                st.chat_message(id, "user", &text);
            }
            st.flush();
        }
        let (cwd, shadow) = match self.worktree_of(id) {
            Some(w) => {
                let shadow = if cfg!(test) && std::env::var_os("ZK_CHAT_LIVE").is_none() {
                    None
                } else {
                    crate::checkpoint::Shadow::open(&self.data, &w.dir).ok()
                };
                (w.dir, shadow)
            }
            None => (self.tree.root.clone(), self.checkpoints()),
        };
        self.chat_jobs.push(crate::chat::start(
            id,
            &agent,
            cwd,
            prompt,
            session,
            shadow,
            mcp_servers,
            mcp_path,
            codex_mcp_args,
            local_config,
        ));
        let label = agent
            .strip_prefix("local:")
            .map(|model| format!("el modelo local «{model}»"))
            .unwrap_or_else(|| preset.unwrap_or("el agente").to_string());
        self.notice = format!("{label} está respondiendo — la conversación ya quedó guardada");
    }

    fn mcp_confirm_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Up | KeyCode::PageUp => {
                if let Some(confirm) = &mut self.mcp_confirm {
                    confirm.scroll = confirm
                        .scroll
                        .saturating_sub(if key.code == KeyCode::PageUp { 8 } else { 1 });
                }
            }
            KeyCode::Down | KeyCode::PageDown => {
                if let Some(confirm) = &mut self.mcp_confirm {
                    confirm.scroll = confirm
                        .scroll
                        .saturating_add(if key.code == KeyCode::PageDown { 8 } else { 1 });
                }
            }
            KeyCode::Char('y' | 'Y') => {
                let Some(confirm) = self.mcp_confirm.take() else {
                    return;
                };
                self.mcp_approved
                    .insert(confirm.root.clone(), confirm.config);
                self.start_turn(confirm.chat_id, confirm.text, confirm.record);
            }
            KeyCode::Char('n' | 'N') | KeyCode::Esc => {
                self.mcp_confirm = None;
                self.notice = "Conexión MCP cancelada; el mensaje sigue en el borrador".into();
            }
            _ => {
                if let Some(confirm) = &self.mcp_confirm {
                    self.notice = confirm.message.clone();
                }
            }
        }
    }

    pub fn poll_chat(&mut self) -> bool {
        let mut changed = false;
        let mut done = vec![];
        let mut i = 0;
        while i < self.chat_jobs.len() {
            match self.chat_jobs[i].poll() {
                crate::chat::Poll::Pending => i += 1,
                crate::chat::Poll::Changed => {
                    changed = true;
                    i += 1;
                }
                crate::chat::Poll::Done(r) => {
                    let id = self.chat_jobs.remove(i).chat_id;
                    done.push((id, r));
                    changed = true;
                }
                crate::chat::Poll::Gone => {
                    self.chat_jobs.remove(i);
                    changed = true;
                }
            }
        }
        for (id, r) in done {
            self.finish_turn(id, r);
        }
        changed
    }

    /// Guarda la respuesta de un turno terminado y el resumen de cambios, si los hubo.
    fn finish_turn(&mut self, id: i64, result: crate::chat::TurnResult) {
        let Some(c) = self.chats.iter_mut().find(|c| c.id == id) else {
            return;
        };
        if let Some(sid) = &result.session {
            c.cli_session = Some(sid.clone());
        }
        let role = if result.failed { "error" } else { "assistant" };
        c.messages.push(crate::persist::StoredMsg {
            role: role.into(),
            body: result.text.clone(),
        });
        let title = c.title.clone();
        let agent = c.agent.clone();
        let session = c.cli_session.clone();
        let draft = c.draft.clone();
        let chat_shadow = self.shadow_for(id);
        let summary = result.checkpoint.as_ref().and_then(|(before, after)| {
            let shadow = chat_shadow.as_ref()?;
            let mut changes = shadow.changes(before, after).ok()?;
            changes.sort_by(|a, b| a.path.cmp(&b.path));
            (!changes.is_empty()).then(|| crate::review::summary_body(before, after, &changes))
        });
        if let Some(body) = &summary {
            if let Some(c) = self.chats.iter_mut().find(|c| c.id == id) {
                c.messages.push(crate::persist::StoredMsg {
                    role: "changes".into(),
                    body: body.clone(),
                });
            }
            if self.open_chat == Some(id) {
                self.notice = "El agente cambió archivos · Ctrl+D para revisar".into();
            }
        }
        if self.open_chat != Some(id) {
            self.notice = format!("«{title}» terminó de responder");
        }
        let usage = (!result.usage.is_empty()).then(|| result.usage.to_body());
        if let Some(body) = &usage {
            if let Some(c) = self.chats.iter_mut().find(|c| c.id == id) {
                c.messages.push(crate::persist::StoredMsg {
                    role: "usage".into(),
                    body: body.clone(),
                });
            }
            if let Some(st) = &self.store {
                st.chat_message(id, "usage", body);
            }
        }
        if let Some(st) = &self.store {
            st.chat_message(id, role, &result.text);
            if let Some(body) = &summary {
                st.chat_message(id, "changes", body);
            }
            st.upsert_chat(id, &agent, &title, session.as_deref(), &draft);
            st.flush();
        }
    }

    #[cfg(test)]
    pub(crate) fn set_checkpoints(&mut self, shadow: crate::checkpoint::Shadow) {
        self.shadow = Some(shadow);
    }

    /// Puntos de restauración del proyecto (no en los tests sin agente real).
    fn checkpoints(&mut self) -> Option<crate::checkpoint::Shadow> {
        if cfg!(test) && std::env::var_os("ZK_CHAT_LIVE").is_none() {
            return None;
        }
        if self.shadow.is_none() {
            match crate::checkpoint::Shadow::open(&self.data, &self.tree.root) {
                Ok(s) => self.shadow = Some(s),
                Err(e) => self.notice = format!("Sin puntos de restauración: {e}"),
            }
        }
        self.shadow.clone()
    }

    /// Copia aislada del repo en la que trabaja el chat (agentes en paralelo).
    pub fn worktree_of(&self, id: i64) -> Option<crate::parallel::Worktree> {
        self.chats
            .iter()
            .find(|c| c.id == id)?
            .messages
            .iter()
            .find(|m| m.role == "worktree")
            .and_then(|m| crate::parallel::Worktree::from_body(&m.body))
    }

    /// Puntos de restauración del chat: los de su copia o los del repo.
    fn shadow_for(&mut self, id: i64) -> Option<crate::checkpoint::Shadow> {
        if let Some(w) = self.worktree_of(id) {
            return crate::checkpoint::Shadow::open(&self.data, &w.dir).ok();
        }
        if self.shadow.is_none() {
            self.shadow = crate::checkpoint::Shadow::open(&self.data, &self.tree.root).ok();
        }
        self.shadow.clone()
    }

    fn open_parallel(&mut self) {
        let mut agents: Vec<(&'static str, bool, bool)> = PARALLEL_AGENTS
            .iter()
            .map(|a| (*a, crate::agents::is_installed(a), false))
            .collect();
        // Por defecto, los dos o tres primeros instalados.
        for a in agents.iter_mut().filter(|a| a.1).take(3) {
            a.2 = true;
        }
        let note = if agents.iter().filter(|a| a.1).count() < 2 {
            "Necesitas al menos dos agentes instalados (F7 ofrece instalarlos)".into()
        } else {
            String::new()
        };
        self.parallel = Some(ParallelUi {
            agents,
            sel: 0,
            text: String::new(),
            note,
        });
    }

    fn parallel_key(&mut self, key: KeyEvent) {
        let Some(p) = self.parallel.as_mut() else {
            return;
        };
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Esc => self.parallel = None,
            KeyCode::Up => p.sel = (p.sel + p.agents.len() - 1) % p.agents.len(),
            KeyCode::Down => p.sel = (p.sel + 1) % p.agents.len(),
            KeyCode::Tab => {
                let a = &mut p.agents[p.sel];
                if a.1 {
                    a.2 = !a.2;
                } else {
                    p.note = format!("{} no está instalado", a.0);
                }
            }
            KeyCode::Backspace => {
                p.text.pop();
            }
            KeyCode::Char(c) if !ctrl => p.text.push(c),
            KeyCode::Enter => self.launch_parallel(),
            _ => {}
        }
    }

    /// Crea una copia del repo y un chat por agente elegido, y les manda el encargo.
    fn launch_parallel(&mut self) {
        let Some(p) = self.parallel.as_mut() else {
            return;
        };
        let text = p.text.trim().to_owned();
        let chosen: Vec<&'static str> = p.agents.iter().filter(|a| a.2).map(|a| a.0).collect();
        if text.is_empty() {
            p.note = "Escribe el encargo".into();
            return;
        }
        if chosen.len() < 2 {
            p.note = "Elige al menos dos agentes (Tab marca o desmarca)".into();
            return;
        }
        let group = crate::persist::new_session_id();
        let short: String = text.chars().take(32).collect::<String>().replace('\n', " ");
        let mut ids = vec![];
        for agent in &chosen {
            let w = match crate::parallel::create(&self.tree.root, &self.data, group, agent) {
                Ok(w) => w,
                Err(e) => {
                    if let Some(p) = self.parallel.as_mut() {
                        p.note = e;
                    }
                    return;
                }
            };
            let name = PRESETS
                .iter()
                .find(|p| p.command == *agent)
                .map_or(*agent, |p| p.name);
            let id = crate::persist::new_session_id();
            let title = format!("⇉ {short} · {name}");
            let meta = w.to_body();
            if let Some(st) = &self.store {
                st.upsert_chat(id, agent, &title, None, "");
                st.chat_message(id, "worktree", &meta);
            }
            self.chats.push(StoredChat {
                id,
                agent: (*agent).into(),
                title,
                cli_session: None,
                draft: String::new(),
                messages: vec![crate::persist::StoredMsg {
                    role: "worktree".into(),
                    body: meta,
                }],
            });
            ids.push(id);
        }
        self.parallel = None;
        for id in ids {
            self.open_chat = Some(id);
            self.composer = text.clone();
            self.send_chat();
        }
        // Vuelve a la lista: ahí se ve a todos respondiendo.
        self.stash_draft();
        self.open_chat = None;
        self.show_agent_pty = false;
        self.focus(Panel::Agents);
        self.notice = format!("{} agentes trabajando, cada uno en su copia · Ctrl+D en cada chat para revisar y T para traer al repo", chosen.len());
    }

    /// T en la revisión de un chat en paralelo: trae al repo todo lo que hizo ese agente.
    fn bring_worktree(&mut self, id: i64) {
        let Some(w) = self.worktree_of(id) else {
            return;
        };
        let main = match self.shadow_for_root() {
            Some(s) => s,
            None => {
                self.notice = "No se pudo abrir los puntos de restauración del repo".into();
                return;
            }
        };
        match crate::parallel::bring(&w, &self.data, &main) {
            Ok(n) => {
                let open: Vec<PathBuf> = self
                    .tabs
                    .iter()
                    .flatten()
                    .chain(std::iter::once(&self.editor))
                    .filter_map(|e| e.path.clone())
                    .collect();
                self.reload_files(&open);
                self.tree.refresh();
                self.notice =
                    format!("Traídos {n} archivos al repo · Alt+G para verlos o descartarlos");
            }
            Err(e) => self.notice = e,
        }
    }

    fn shadow_for_root(&mut self) -> Option<crate::checkpoint::Shadow> {
        if self.shadow.is_none() {
            self.shadow = crate::checkpoint::Shadow::open(&self.data, &self.tree.root).ok();
        }
        self.shadow.clone()
    }

    /// Abre la revisión del último turno con cambios del chat abierto.
    fn open_review(&mut self) {
        let Some(id) = self.open_chat else { return };
        let Some(chat) = self.chats.iter().find(|c| c.id == id) else {
            return;
        };
        let Some((index, body)) = chat
            .messages
            .iter()
            .enumerate()
            .rev()
            .find(|(_, m)| m.role == "changes")
            .map(|(i, m)| (i, m.body.clone()))
        else {
            self.notice = "Este chat todavía no tiene cambios del agente para revisar".into();
            return;
        };
        let Some(shadow) = self.shadow_for(id) else {
            self.notice =
                "No se pudo abrir los puntos de restauración (¿está git instalado?)".into();
            return;
        };
        match crate::review::Review::from_message(shadow, id, index, &body) {
            Ok(r) => self.review = Some(r),
            Err(e) => self.notice = format!("No se pudo abrir la revisión: {e}"),
        }
    }

    fn review_key(&mut self, key: KeyEvent) {
        let Some(r) = self.review.as_mut() else {
            return;
        };
        let shift = key.modifiers.contains(KeyModifiers::SHIFT);
        r.note.clear();
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => {
                self.review = None;
                return;
            }
            KeyCode::Up | KeyCode::Char('k') => r.move_file(-1),
            KeyCode::Down | KeyCode::Char('j') => r.move_file(1),
            KeyCode::Tab | KeyCode::Char('n') => r.move_hunk(1),
            KeyCode::BackTab | KeyCode::Char('p') => r.move_hunk(-1),
            KeyCode::PageDown => r.scroll += 10,
            KeyCode::PageUp => r.scroll = r.scroll.saturating_sub(10),
            KeyCode::Char('a') if !shift => r.accept_file(),
            KeyCode::Char('r') if !shift => r.reject_file(),
            KeyCode::Char('x') => r.reject_hunk(),
            KeyCode::Char('A') => r.accept_all(),
            KeyCode::Char('T') => {
                let id = r.chat_id;
                self.review = None;
                return self.bring_worktree(id);
            }
            KeyCode::Char('R') => r.reject_all(),
            KeyCode::Enter | KeyCode::Char('e') => {
                let path = r.current().map(|f| self.tree.root.join(&f.change.path));
                self.review = None;
                if let Some(p) = path.filter(|p| p.is_file()) {
                    self.open_file(p);
                }
                return;
            }
            _ => {}
        }
        self.sync_review();
    }

    /// Guarda las decisiones en el resumen del chat y recarga el editor si su archivo cambió.
    fn sync_review(&mut self) {
        let Some(r) = self.review.as_mut() else {
            return;
        };
        let touched = std::mem::take(&mut r.touched);
        let (chat_id, index, body) = (r.chat_id, r.msg_index, r.body());
        if let Some(m) = self
            .chats
            .iter_mut()
            .find(|c| c.id == chat_id)
            .and_then(|c| c.messages.get_mut(index))
        {
            if m.body != body {
                if let Some(st) = &self.store {
                    st.chat_message_replace(chat_id, "changes", &m.body, &body);
                }
                m.body = body;
            }
        }
        let paths: Vec<PathBuf> = touched.iter().map(|t| self.tree.root.join(t)).collect();
        if self.reload_files(&paths) {
            if let Some(r) = self.review.as_mut() {
                r.note
                    .push_str(" · el editor tiene cambios sin guardar de ese archivo");
            }
        }
    }

    /// Recarga desde disco las pestañas de esos archivos (si no tienen cambios propios;
    /// un archivo borrado se cierra). Devuelve true si el activo tenía cambios y no se tocó.
    fn reload_files(&mut self, paths: &[PathBuf]) -> bool {
        let fresh_of = |e: &Editor| -> Option<Editor> {
            let mut f = Editor::open(e.path.as_ref()?).ok()?;
            f.set_cursor(e.cy, e.cx);
            Some(f)
        };
        for e in self.tabs.iter_mut().flatten() {
            if e.path.as_ref().is_some_and(|p| paths.contains(p)) && !e.dirty {
                if let Some(f) = fresh_of(e) {
                    *e = f;
                }
            }
        }
        let Some(open) = self.editor.path.clone() else {
            return false;
        };
        if !paths.contains(&open) {
            return false;
        }
        if self.editor.dirty {
            return true;
        }
        if !open.exists() {
            self.close_editor_tab();
        } else if let Some(f) = fresh_of(&self.editor) {
            self.editor = f;
            self.after_editor_swap();
        }
        false
    }

    // ------------------------------------------------------------------ LSP

    /// Envía cambios a los servidores y procesa sus respuestas. Devuelve si hay que redibujar.
    pub fn lsp_tick(&mut self) -> bool {
        if !self.lsp_enabled {
            return false;
        }
        if let Some(path) = self.editor.path.clone() {
            let rev = self.editor.revision;
            if self.lsp_seen.0.as_ref() != Some(&path) || self.lsp_seen.1 != rev {
                self.lsp_seen = (Some(path.clone()), rev, Instant::now());
            }
            let idle = self.lsp_seen.2.elapsed() >= Duration::from_millis(250);
            if idle || !self.lsp.has_server(&path) {
                let text = self.editor.text();
                if let Some(msg) = self.lsp.sync(&path, &text, rev) {
                    self.notice = msg;
                }
            }
        }
        let mut changed = self.lsp.poll();
        for ev in std::mem::take(&mut self.lsp.events) {
            changed = true;
            match ev {
                crate::lsp::Event::Goto(path, line, c16) => {
                    self.open_file(path.clone());
                    if self.editor.path.as_ref() == Some(&path) {
                        let line = line.min(self.editor.lines.len().saturating_sub(1));
                        let col = crate::lsp::from_utf16(&self.editor.lines[line], c16);
                        self.editor.select((line, col), (line, col));
                        self.editor.anchor = None;
                    }
                }
                crate::lsp::Event::NotFound(msg) => self.notice = msg,
                crate::lsp::Event::Completions { path, line, items } => {
                    if self.editor.path.as_ref() == Some(&path)
                        && self.editor.cy == line
                        && !items.is_empty()
                    {
                        let start = self.editor.word_start();
                        self.completion = Some(CompletionUi {
                            items,
                            shown: vec![],
                            sel: 0,
                            line,
                            start,
                        });
                        self.refilter_completion();
                    }
                }
            }
        }
        changed
    }

    /// Diagnósticos del archivo abierto.
    pub fn diags(&self) -> &[crate::lsp::Diag] {
        self.editor
            .path
            .as_ref()
            .and_then(|p| self.lsp.diags.get(p))
            .map_or(&[], Vec::as_slice)
    }

    fn goto_definition(&mut self) {
        let Some(path) = self.editor.path.clone() else {
            return;
        };
        let line = &self.editor.lines[self.editor.cy];
        let c16 = crate::lsp::to_utf16(line, self.editor.cx);
        if !self.lsp.definition(&path, self.editor.cy, c16) {
            self.notice = "Sin servidor de lenguaje para este archivo".into();
        }
    }

    fn request_completion(&mut self) {
        let Some(path) = self.editor.path.clone() else {
            return;
        };
        let line = &self.editor.lines[self.editor.cy];
        let c16 = crate::lsp::to_utf16(line, self.editor.cx);
        // Primero los cambios pendientes, para que el servidor vea lo último escrito.
        let text = self.editor.text();
        self.lsp.sync(&path, &text, self.editor.revision);
        if !self.lsp.completion(&path, self.editor.cy, c16) {
            self.notice = "Sin servidor de lenguaje para este archivo".into();
        }
    }

    /// Alt+E / Alt+Shift+E: siguiente o anterior error del archivo.
    fn next_diag(&mut self, dir: isize) {
        let (cy, cx) = (self.editor.cy, self.editor.cx);
        let mut spots: Vec<(usize, usize)> = self
            .diags()
            .iter()
            .filter(|d| d.line < self.editor.lines.len())
            .map(|d| {
                (
                    d.line,
                    crate::lsp::from_utf16(&self.editor.lines[d.line], d.start16),
                )
            })
            .collect();
        if spots.is_empty() {
            self.notice = "Sin errores ni advertencias en este archivo".into();
            return;
        }
        spots.sort();
        spots.dedup();
        let target = if dir > 0 {
            spots.iter().find(|p| **p > (cy, cx)).or(spots.first())
        } else {
            spots.iter().rev().find(|p| **p < (cy, cx)).or(spots.last())
        };
        if let Some(&(y, x)) = target {
            self.focus(Panel::Editor);
            self.editor.select((y, x), (y, x));
            self.editor.anchor = None;
        }
    }

    /// Tras una tecla en el editor: refiltra el autocompletado o lo abre tras `.` / `::`.
    fn after_editor_key(&mut self, key: KeyEvent) {
        if self.completion.is_some() {
            let ident = matches!(key.code, KeyCode::Char(c) if c.is_alphanumeric() || c == '_')
                || key.code == KeyCode::Backspace;
            if ident {
                self.refilter_completion();
            } else {
                self.completion = None;
            }
        }
        if let KeyCode::Char(c) = key.code {
            let line = &self.editor.lines[self.editor.cy];
            let before: Vec<char> = line.chars().take(self.editor.cx).collect();
            let trigger =
                c == '.' || (c == ':' && before.len() >= 2 && before[before.len() - 2] == ':');
            if trigger
                && self.editor.mode.writes()
                && self
                    .editor
                    .path
                    .as_ref()
                    .is_some_and(|p| self.lsp.has_server(p))
            {
                self.request_completion();
            }
        }
    }

    fn refilter_completion(&mut self) {
        let Some(c) = self.completion.as_mut() else {
            return;
        };
        if self.editor.cy != c.line || self.editor.cx < c.start {
            self.completion = None;
            return;
        }
        let prefix: String = self.editor.lines[c.line]
            .chars()
            .skip(c.start)
            .take(self.editor.cx - c.start)
            .collect();
        let p = prefix.to_lowercase();
        let mut starts: Vec<usize> = vec![];
        let mut contains: Vec<usize> = vec![];
        for (i, it) in c.items.iter().enumerate() {
            let l = it.label.to_lowercase();
            if l.starts_with(&p) {
                starts.push(i);
            } else if !p.is_empty() && l.contains(&p) {
                contains.push(i);
            }
        }
        starts.extend(contains);
        c.shown = starts;
        c.sel = c.sel.min(c.shown.len().saturating_sub(1));
        if c.shown.is_empty() {
            self.completion = None;
        }
    }

    /// Teclas con el autocompletado abierto. Devuelve true si las consumió.
    fn completion_key(&mut self, key: KeyEvent) -> bool {
        let Some(c) = self.completion.as_mut() else {
            return false;
        };
        match key.code {
            KeyCode::Esc => self.completion = None,
            KeyCode::Up => c.sel = (c.sel + c.shown.len() - 1) % c.shown.len().max(1),
            KeyCode::Down => c.sel = (c.sel + 1) % c.shown.len().max(1),
            KeyCode::Enter | KeyCode::Tab => {
                let Some(it) = c.shown.get(c.sel).and_then(|i| c.items.get(*i)).cloned() else {
                    return false;
                };
                let start = c.start;
                self.completion = None;
                self.editor.replace_before_cursor(start, &it.insert);
            }
            _ => return false,
        }
        true
    }

    fn open_git(&mut self) {
        match crate::git::GitPanel::open(&self.tree.root) {
            Ok(p) => {
                self.branch = Some(p.branch.clone()).filter(|b| !b.is_empty());
                self.git = Some(p);
            }
            Err(e) => self.notice = e,
        }
    }

    fn git_key(&mut self, key: KeyEvent) {
        let Some(g) = self.git.as_mut() else { return };
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        if let Some(msg) = g.message.as_mut() {
            match key.code {
                KeyCode::Esc => g.message = None,
                KeyCode::Enter => g.commit(),
                KeyCode::Backspace => {
                    msg.pop();
                }
                KeyCode::Char(c) if !ctrl => msg.push(c),
                _ => {}
            }
        } else {
            g.note.clear();
            match key.code {
                KeyCode::Esc | KeyCode::Char('q') => {
                    self.git = None;
                    return;
                }
                KeyCode::Up | KeyCode::Char('k') => g.move_sel(-1),
                KeyCode::Down | KeyCode::Char('j') => g.move_sel(1),
                KeyCode::Char(' ') | KeyCode::Char('s') => g.toggle_stage(),
                KeyCode::Char('u') => {
                    if g.current().is_some_and(|e| e.staged()) {
                        let path = g.current().map(|e| e.path.clone()).unwrap_or_default();
                        match crate::git::unstage(&g.top, &path) {
                            Ok(()) => g.note = format!("Sacado del commit {path}"),
                            Err(e) => g.note = e,
                        }
                        g.refresh();
                    }
                }
                KeyCode::Char('a') => g.stage_all(),
                KeyCode::Tab => g.toggle_view(),
                KeyCode::Char('d') => g.discard(),
                KeyCode::Char('c') => g.message = Some(String::new()),
                KeyCode::Char('r') => g.refresh(),
                KeyCode::PageDown => g.scroll += 10,
                KeyCode::PageUp => g.scroll = g.scroll.saturating_sub(10),
                KeyCode::Enter | KeyCode::Char('e') => {
                    let path = g.current().map(|e| g.top.join(&e.path));
                    self.git = None;
                    if let Some(p) = path.filter(|p| p.is_file()) {
                        self.open_file(p);
                    }
                    return;
                }
                _ => {}
            }
        }
        let Some(g) = self.git.as_mut() else { return };
        let touched = std::mem::take(&mut g.touched);
        self.branch = Some(g.branch.clone()).filter(|b| !b.is_empty());
        if !touched.is_empty() {
            self.reload_files(&touched);
            self.tree.refresh();
        }
    }

    fn install_agent(&mut self, index: usize) {
        let Some(p) = PRESETS.get(index).filter(|p| !p.install.is_empty()) else {
            return;
        };
        match self.agents.install(&self.tree.root, index, p) {
            Ok(()) => {
                self.show_agent_pty = true;
                self.focus(Panel::Agents);
                self.notice.clear();
            }
            Err(e) => self.notice = format!("No se pudo iniciar el instalador: {e}"),
        }
    }

    /// Indexa el proyecto en segundo plano (vectores en SQLite + `.zk/INDEX.md`).
    pub fn start_index(&mut self) {
        let Some(store) = self.store.clone() else {
            return;
        };
        let root = self.tree.root.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        self.kb_rx = Some(rx);
        std::thread::spawn(move || {
            let msg = match crate::knowledge::refresh(&store, &root) {
                Ok(n) => format!("mapa del proyecto listo: {n} fragmentos (.zk/INDEX.md)"),
                Err(e) => format!("no se pudo crear el mapa del proyecto: {e}"),
            };
            let _ = tx.send(msg);
        });
    }

    pub fn take_kb_note(&mut self) -> Option<String> {
        self.kb_rx.as_ref().and_then(|rx| rx.try_recv().ok())
    }

    fn open_launcher(&mut self) {
        self.shown[Panel::Agents as usize] = true;
        self.active_panel = Panel::Agents;
        self.leader = false;
        self.installer = None;
        self.agent_query.clear();
        self.launcher = Some(0);
    }

    pub fn agent_choices(&self) -> Vec<AgentChoice> {
        let query = self.agent_query.to_lowercase();
        let mut choices: Vec<AgentChoice> = PRESETS
            .iter()
            .enumerate()
            .map(|(id, preset)| AgentChoice {
                id,
                name: preset.name.to_string(),
                description: preset.desc.to_string(),
            })
            .collect();
        let model = crate::local_model::Config::load(&self.tree.root)
            .unwrap_or_default()
            .model;
        choices.push(AgentChoice {
            id: PRESETS.len(),
            name: format!("IA local · {model}"),
            description: "OpenAI-compatible · modelo en tu equipo".into(),
        });
        choices
            .into_iter()
            .filter(|choice| {
                query.is_empty()
                    || choice.name.to_lowercase().contains(&query)
                    || choice.description.to_lowercase().contains(&query)
            })
            .collect()
    }

    fn spawn_local_agent(&mut self) {
        self.launcher = None;
        let root = self.tree.root.clone();
        let existed = crate::local_model::Config::path(&root).exists();
        if let Err(error) = crate::local_model::Config::write_default(&root) {
            self.notice = error;
            return;
        }
        let config = match crate::local_model::Config::load(&root) {
            Ok(config) => config,
            Err(error) => {
                self.notice = format!("Configuración de IA local inválida: {error}");
                return;
            }
        };
        let agent = format!("local:{}", config.model);
        let title = format!("Local · {}", config.model);
        self.create_chat(&agent, &title);
        if !existed {
            self.notice = "Se creó .zk/local-model.json con los valores de Ollama por defecto; ajusta baseUrl y model si tu servidor local usa otros valores.".into();
        }
    }

    fn open_local_model_config(&mut self) {
        match crate::local_model::Config::write_default(&self.tree.root) {
            Ok(path) => {
                self.open_file(path);
                self.notice = "Configura baseUrl y model en .zk/local-model.json; el endpoint debe ser local (loopback) y compatible con OpenAI Chat Completions.".into();
            }
            Err(error) => self.notice = error,
        }
    }

    fn open_mcp_config(&mut self) {
        let path = crate::mcp::Config::path(&self.tree.root);
        if !path.exists() {
            let contents = "{\n  \"mcpServers\": {}\n}\n";
            if let Err(error) = std::fs::create_dir_all(path.parent().unwrap_or(&self.tree.root))
                .and_then(|_| std::fs::write(&path, contents))
            {
                self.notice = format!("No se pudo crear {}: {error}", path.display());
                return;
            }
        }
        self.open_file(path);
        self.notice = "MCP por repo: edita mcpServers; los comandos configurados se ejecutan con permisos de tu usuario. No guardes secretos en un archivo versionado.".into();
    }

    /// F8 / F9: el chat siguiente o anterior. En la terminal, cambia de pestaña.
    fn cycle_chats(&mut self, delta: isize) {
        let on_agents = self.active_panel == Panel::Agents
            || (!self.active_panel.is_pty() && self.is_shown(Panel::Agents));
        if on_agents && !self.show_agent_pty {
            if self.chats.is_empty() {
                self.open_launcher();
                return;
            }
            let cur = self
                .open_chat
                .and_then(|id| self.chats.iter().position(|c| c.id == id));
            let n = self.chats.len() as isize;
            let idx = match cur {
                Some(i) => (i as isize + delta).rem_euclid(n) as usize,
                None => {
                    if delta < 0 {
                        self.chats.len() - 1
                    } else {
                        0
                    }
                }
            };
            let id = self.chats[idx].id;
            self.enter_chat(id);
            return;
        }
        let p = if self.active_panel.is_pty() {
            self.active_panel
        } else if self.is_shown(Panel::Agents) {
            Panel::Agents
        } else {
            Panel::Terminal
        };
        if self.pty(p).sessions.is_empty() {
            if p == Panel::Agents {
                self.open_launcher();
            } else {
                self.spawn_shell();
            }
            return;
        }
        self.pty_mut(p).cycle(delta);
        self.focus(p);
    }

    pub fn clear_zones(&mut self) {
        self.zones.clear();
    }

    pub fn add_zone(&mut self, x: u16, y: u16, w: u16, h: u16, kind: ZoneKind) {
        if w == 0 || h == 0 {
            return;
        }
        self.zones.push(Zone { x, y, w, h, kind });
    }

    /// Rueda del ratón: desplaza el chat o la terminal que está bajo el puntero.
    pub fn on_wheel(&mut self, x: u16, y: u16, delta: i16) {
        if self.mcp_confirm.is_some() {
            return;
        }
        if let Some(r) = self.review.as_mut() {
            r.scroll = (r.scroll as isize - delta as isize).max(0) as usize;
            return;
        }
        if let Some(g) = self.git.as_mut() {
            g.scroll = (g.scroll as isize - delta as isize).max(0) as usize;
            return;
        }
        if self.show_help {
            self.help_scroll = (self.help_scroll as isize - delta as isize).max(0) as usize;
            return;
        }
        if self.intro
            || self.show_help
            || self.launcher.is_some()
            || self.settings.is_some()
            || self.installer.is_some()
            || self.review.is_some()
            || self.picker.is_some()
            || self.psearch_open
            || self.git.is_some()
            || self.parallel.is_some()
            || self.chat_delete_confirm.is_some()
        {
            return;
        }
        let panel = self
            .zones
            .iter()
            .rev()
            .filter(|z| matches!(z.kind, ZoneKind::Panel(_)))
            .find(|z| {
                x >= z.x && y >= z.y && x < z.x.saturating_add(z.w) && y < z.y.saturating_add(z.h)
            })
            .map(|z| match z.kind {
                ZoneKind::Panel(p) => p,
                _ => unreachable!(),
            });
        let Some(panel) = panel else { return };
        // Sobre la fila de pestañas del editor, la rueda cambia de pestaña.
        let on_tabs = self.zones.iter().any(|z| {
            matches!(
                z.kind,
                ZoneKind::Tab {
                    panel: Panel::Editor,
                    ..
                }
            ) && z.y == y
        });
        if panel == Panel::Editor && on_tabs {
            self.cycle_editor_tab(if delta > 0 { -1 } else { 1 });
        } else if panel == Panel::Editor && self.chat_tab_active && self.open_chat.is_some() {
            self.scroll_chat(delta);
        } else if panel == Panel::Editor {
            self.editor.scroll_view(-(delta as isize));
        } else if panel == Panel::Files {
            self.tree.scroll_view(-(delta as isize));
        } else if panel.is_pty() {
            if let Some(s) = self.pty_mut(panel).active_mut() {
                s.scroll_by(delta as isize);
            }
        }
    }

    /// Positivo sube (mensajes anteriores), negativo baja.
    fn scroll_chat(&mut self, delta: i16) {
        self.chat_scroll = if delta >= 0 {
            self.chat_scroll.saturating_add(delta as u16)
        } else {
            self.chat_scroll.saturating_sub(delta.unsigned_abs())
        };
    }

    /// Clic izquierdo: enfoca el panel, cambia de chat o abre el menú de nuevo chat.
    pub fn on_click(&mut self, x: u16, y: u16) {
        if self.mcp_confirm.is_some() {
            return;
        }
        if self.plugin_ui.is_some() {
            return;
        }
        if self.intro
            || self.show_help
            || self.launcher.is_some()
            || self.settings.is_some()
            || self.installer.is_some()
            || self.review.is_some()
            || self.picker.is_some()
            || self.psearch_open
            || self.git.is_some()
            || self.parallel.is_some()
        {
            return;
        }
        if self.editor_click(x, y, false) {
            return;
        }
        let kind = self
            .zones
            .iter()
            .rev()
            .find(|z| {
                x >= z.x && y >= z.y && x < z.x.saturating_add(z.w) && y < z.y.saturating_add(z.h)
            })
            .map(|z| z.kind);
        let Some(kind) = kind else { return };
        match kind {
            ZoneKind::Panel(p) => self.focus(p),
            ZoneKind::Tab {
                panel: Panel::Editor,
                index,
            } => {
                self.focus(Panel::Editor);
                self.switch_tab(index);
            }
            ZoneKind::Tab { panel, index } => {
                if panel == Panel::Agents && !self.show_agent_pty {
                    if let Some(c) = self.chats.get(index) {
                        let id = c.id;
                        self.enter_chat(id);
                    }
                } else {
                    self.focus(panel);
                    if index < self.pty(panel).sessions.len() {
                        self.pty_mut(panel).active = index;
                    }
                }
            }
            ZoneKind::NewAgent => self.open_launcher(),
            ZoneKind::NewTerm => self.spawn_shell(),
            ZoneKind::OpenChat(id) => self.enter_chat(id),
            ZoneKind::ChatTab => {
                self.focus(Panel::Editor);
                self.chat_tab_active = true;
            }
            ZoneKind::SwitchRepo(index) => {
                if let Some(root) = self.open_roots.get(index) {
                    self.switch_to = Some(root.clone());
                }
            }
            ZoneKind::Parallel => self.open_parallel(),
        }
    }

    fn close_tab(&mut self, p: Panel) {
        if p == Panel::Agents && !self.show_agent_pty {
            let id = self
                .open_chat
                .or_else(|| self.chats.get(self.agent_pick).map(|c| c.id));
            if let Some(id) = id {
                self.request_delete_chat(id);
            }
            return;
        }
        self.pty_mut(p).close_active();
        if p == Panel::Agents && self.agents.sessions.is_empty() {
            self.show_agent_pty = false;
        }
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

    fn close_chat(&mut self, id: i64) {
        let worktree = self.worktree_of(id);
        self.stash_draft();
        self.chats.retain(|c| c.id != id);
        if self.open_chat == Some(id) {
            self.open_chat = None;
            self.chat_tab_active = false;
            self.composer.clear();
            self.draft_saved.clear();
        }
        if let Some(pos) = self.chat_jobs.iter().position(|j| j.chat_id == id) {
            self.chat_jobs.remove(pos).cancel();
        }
        if let Some(w) = worktree {
            crate::parallel::remove(&w);
        }
        if let Some(st) = &self.store {
            st.chat_close(id);
            st.flush();
        }
    }

    fn request_delete_chat(&mut self, id: i64) {
        let Some(chat) = self.chats.iter().find(|chat| chat.id == id) else {
            return;
        };
        self.chat_delete_confirm = Some(id);
        self.notice = format!(
            "¿Eliminar la conversación «{}» y todo su historial?\n\nEsta acción no se puede deshacer.",
            chat.title
        );
    }

    fn chat_delete_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Char('y' | 'Y') | KeyCode::Enter => {
                let Some(id) = self.chat_delete_confirm.take() else {
                    return;
                };
                self.close_chat(id);
                self.agent_pick = self.agent_pick.min(self.chats.len());
                self.notice = "Conversación eliminada".into();
            }
            KeyCode::Char('n' | 'N') | KeyCode::Esc => {
                self.chat_delete_confirm = None;
                self.notice = "Se conservó la conversación".into();
            }
            _ => {}
        }
    }

    pub fn on_paste(&mut self, text: &str) {
        if self.mcp_confirm.is_some() {
            return;
        }
        if self.chat_delete_confirm.is_some() {
            return;
        }
        if self.plugin_ui.is_some() {
            return;
        }
        match self.active_panel {
            Panel::Editor if self.chat_tab_active && self.open_chat.is_some() => {
                self.composer.push_str(text);
                self.touch_composer();
            }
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

    /// Terminales, agentes y turnos de chat en marcha en este repo.
    pub fn sessions_alive(&self) -> usize {
        self.terms.alive() + self.agents.alive() + self.chat_jobs.len()
    }

    fn request_quit(&mut self) {
        let alive = self.sessions_alive() + self.others_alive;
        let dirty = self.any_dirty();
        if (dirty || alive > 0) && !self.quit_armed {
            self.quit_armed = true;
            let mut what = Vec::new();
            if dirty {
                what.push("cambios sin guardar".to_string());
            }
            if alive > 0 {
                what.push(format!("{alive} sesión(es) activa(s)"));
            }
            self.notice = format!(
                "Hay {}.\n\nCtrl+Q otra vez para salir igual.",
                what.join(" y ")
            );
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
                // Ctrl+C debe llegar al proceso (para parar `npm run dev`) y,
                // en el editor, copia (como en VS Code).
                KeyCode::Char('c') => {
                    !in_pty
                        && !(self.active_panel == Panel::Editor && self.editor.mode == Mode::Edit)
                }
                _ => false,
            };
        if !is_quit {
            self.quit_armed = false;
        }
        self.editor.message.clear();
        self.notice.clear();

        // Primera vez: cualquier tecla cierra la bienvenida (F1 abre la ayuda).
        if self.intro {
            self.intro = false;
            crate::persist::set_pref("intro", "1");
            if key.code == KeyCode::F(1) {
                self.show_help = true;
            }
            return;
        }

        // Ayuda: escribir filtra, flechas desplazan, Esc o F1 cierran.
        if self.show_help {
            match key.code {
                KeyCode::Esc | KeyCode::F(1) => {
                    self.show_help = false;
                    self.help_filter.clear();
                    self.help_scroll = 0;
                }
                KeyCode::Up => self.help_scroll = self.help_scroll.saturating_sub(1),
                KeyCode::Down => self.help_scroll += 1,
                KeyCode::PageUp => self.help_scroll = self.help_scroll.saturating_sub(10),
                KeyCode::PageDown => self.help_scroll += 10,
                KeyCode::Backspace => {
                    self.help_filter.pop();
                    self.help_scroll = 0;
                }
                KeyCode::Char(c) if !ctrl => {
                    self.help_filter.push(c);
                    self.help_scroll = 0;
                }
                _ => {}
            }
            return;
        }

        if self.mcp_confirm.is_some() {
            self.mcp_confirm_key(key);
            return;
        }

        if self.chat_delete_confirm.is_some() {
            self.chat_delete_key(key);
            return;
        }

        if is_quit {
            self.request_quit();
            return;
        }

        if self.review.is_some() {
            self.review_key(key);
            return;
        }

        if self.picker.is_some() {
            self.picker_key(key);
            return;
        }

        if self.git.is_some() {
            self.git_key(key);
            return;
        }

        if self.parallel.is_some() {
            self.parallel_key(key);
            return;
        }

        if self.plugin_ui.is_some() {
            self.plugin_key(key);
            return;
        }

        if self.prompt.is_some() {
            self.prompt_key(key);
            return;
        }

        if self.psearch_open
            && !(key.modifiers.contains(KeyModifiers::ALT) && key.code != KeyCode::Char('f'))
        {
            if key.modifiers.contains(KeyModifiers::ALT) {
                return; // Alt+F con la búsqueda ya abierta: nada.
            }
            self.psearch_key(key);
            return;
        }

        // Ctrl+Shift+P (si la terminal lo distingue de Ctrl+P) = paleta de comandos.
        if ctrl
            && (key.code == KeyCode::Char('P')
                || (key.code == KeyCode::Char('p') && key.modifiers.contains(KeyModifiers::SHIFT)))
        {
            self.open_palette();
            return;
        }

        // Ctrl+Shift+F (si la terminal lo distingue de Ctrl+F) = buscar en el proyecto.
        if ctrl
            && (key.code == KeyCode::Char('F')
                || (key.code == KeyCode::Char('f') && key.modifiers.contains(KeyModifiers::SHIFT)))
        {
            self.open_project_search();
            return;
        }

        if self.find.is_some() && !key.modifiers.contains(KeyModifiers::ALT) {
            self.find_key(key);
            return;
        }

        if self.settings.is_some() {
            self.settings_key(key);
            return;
        }

        if self.installer.is_some() {
            self.installer_key(key);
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
            KeyCode::F(6) => return self.open_settings(),
            KeyCode::F(7) => return self.open_launcher(),
            KeyCode::F(12) => return self.goto_definition(),
            KeyCode::F(8) => return self.cycle_chats(1),
            KeyCode::F(9) => return self.cycle_chats(-1),
            _ => {}
        }

        // Ctrl+P abre archivos desde cualquier lugar salvo una terminal (allí es del shell).
        let in_shell = self.active_panel == Panel::Terminal
            || (self.active_panel == Panel::Agents && self.show_agent_pty);
        if ctrl && key.code == KeyCode::Char('p') && !in_shell {
            self.open_file_picker();
            return;
        }

        // El chat se escribe en su pestaña del editor; la columna de agentes solo navega.
        if self.active_panel == Panel::Editor && self.chat_tab_active && self.open_chat.is_some() {
            self.chat_key(key);
            return;
        }

        if self.active_panel == Panel::Agents && !self.show_agent_pty {
            self.chat_list_key(key);
            return;
        }

        // La terminal recibe todo el teclado (salvo lo anterior).
        if self.active_panel.is_pty() {
            self.pty_key(self.active_panel, key);
            return;
        }

        if ctrl && key.code == KeyCode::Char('s') {
            self.editor.save();
            if let Some(p) = self.editor.path.clone() {
                if !self.editor.dirty {
                    self.lsp.saved(&p);
                }
            }
            return;
        }
        if ctrl && key.code == KeyCode::Char('p') {
            self.open_file_picker();
            return;
        }
        if self.active_panel == Panel::Editor && ctrl {
            match key.code {
                KeyCode::Char('w') => return self.close_editor_tab(),
                KeyCode::PageUp => return self.cycle_editor_tab(-1),
                KeyCode::PageDown => return self.cycle_editor_tab(1),
                _ => {}
            }
        }
        if !(ctrl && key.code == KeyCode::Char('w')) {
            self.close_armed = false;
        }
        if ctrl && key.code == KeyCode::Char('f') && self.active_panel == Panel::Editor {
            self.open_find();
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
                KeyCode::Char(',') => return self.open_settings(),
                KeyCode::Char('q') if self.active_panel != Panel::Editor => {
                    return self.request_quit();
                }
                _ => {}
            }
        }

        match self.active_panel {
            Panel::Editor => {
                if self.completion_key(key) {
                    return;
                }
                if ctrl && matches!(key.code, KeyCode::Char(' ') | KeyCode::Char('@')) {
                    return self.request_completion();
                }
                self.editor.on_key(key);
                if let Some(text) = self.editor.clipboard_out.take() {
                    crate::clipboard::copy(&text);
                }
                self.after_editor_key(key);
            }
            Panel::Files => self.files_key(key),
            Panel::Agents | Panel::Terminal => {}
        }
    }

    fn launcher_key(&mut self, key: KeyEvent, sel: usize) {
        let choices = self.agent_choices();
        let n = choices.len();
        match key.code {
            KeyCode::Esc | KeyCode::F(7) => self.launcher = None,
            KeyCode::Up => {
                if n > 0 {
                    self.launcher = Some((sel + n - 1) % n);
                }
            }
            KeyCode::Down => {
                if n > 0 {
                    self.launcher = Some((sel + 1) % n);
                }
            }
            KeyCode::Enter => {
                if let Some(choice) = choices.get(sel) {
                    if choice.id < PRESETS.len() {
                        self.spawn_agent(choice.id);
                    } else {
                        self.spawn_local_agent();
                    }
                }
            }
            KeyCode::Backspace => {
                self.agent_query.pop();
                self.launcher = Some(0);
            }
            KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.agent_query.push(c);
                self.launcher = Some(0);
            }
            _ => {}
        }
    }

    fn installer_key(&mut self, key: KeyEvent) {
        let Some(sel) = self.installer else { return };
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => self.installer = None,
            KeyCode::Char('s') => {
                self.installer = None;
                let cwd = self.tree.root.clone();
                match self.agents.spawn(&cwd, Some("shell"), None) {
                    Ok(()) => {
                        self.show_agent_pty = true;
                        self.focus(Panel::Agents);
                    }
                    Err(e) => self.notice = format!("no se pudo abrir el shell: {e}"),
                }
            }
            KeyCode::Enter => {
                self.installer = None;
                self.install_agent(sel);
            }
            _ => {}
        }
    }

    fn open_settings(&mut self) {
        self.show_help = false;
        self.launcher = None;
        self.installer = None;
        self.leader = false;
        self.settings = Some(Theme::index_of(self.theme.id));
    }

    /// Tema que se dibuja: el de la lista si la configuración está abierta (vista previa).
    pub fn appearance(&self) -> &'static Theme {
        match self.settings {
            Some(i) => &THEMES[i.min(THEMES.len() - 1)],
            None => self.theme,
        }
    }

    fn settings_key(&mut self, key: KeyEvent) {
        let n = THEMES.len();
        let sel = self.settings.unwrap_or(0).min(n - 1);
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => self.settings = None,
            KeyCode::Up | KeyCode::Char('k') => self.settings = Some((sel + n - 1) % n),
            KeyCode::Down | KeyCode::Char('j') => self.settings = Some((sel + 1) % n),
            KeyCode::Enter | KeyCode::F(6) => {
                self.theme = &THEMES[sel];
                self.settings = None;
                self.notice = format!("tema «{}»", self.theme.name);
            }
            KeyCode::Char(c @ '1'..='9') => {
                let i = c as usize - '1' as usize;
                if i < n {
                    self.theme = &THEMES[i];
                    self.settings = None;
                    self.notice = format!("tema «{}»", self.theme.name);
                }
            }
            _ => {}
        }
    }

    /// Atajos Alt+tecla. Devuelve true si la tecla se consumió.
    fn open_file_picker(&mut self) {
        let files = crate::finder::list_files(&self.tree.root);
        if files.is_empty() {
            self.notice = "No hay archivos en esta carpeta".into();
            return;
        }
        let mut pinned = self.recent_files.clone();
        if let Some(cur) = self
            .editor
            .path
            .as_ref()
            .and_then(|p| p.strip_prefix(&self.tree.root).ok())
        {
            // El archivo abierto va al final: Ctrl+P + Enter salta al anterior.
            let cur = cur.to_string_lossy().replace('\\', "/");
            pinned.retain(|p| *p != cur);
        }
        self.picker = Some(crate::finder::Picker::new(
            crate::finder::PickKind::Files,
            files,
            pinned,
        ));
    }

    fn open_palette(&mut self) {
        let items = COMMANDS
            .iter()
            .map(|(l, k, _)| command_item(l, k))
            .collect();
        self.picker = Some(crate::finder::Picker::new(
            crate::finder::PickKind::Commands,
            items,
            vec![],
        ));
    }

    pub fn run_command(&mut self, cmd: Cmd) {
        match cmd {
            Cmd::OpenFile => self.open_file_picker(),
            Cmd::Preview => self.start_prompt(PromptKind::Preview),
            Cmd::SearchProject => self.open_project_search(),
            Cmd::SwitchRepo => self.open_repo_picker(),
            Cmd::Git => self.open_git(),
            Cmd::Parallel => self.open_parallel(),
            Cmd::NewChat => self.open_launcher(),
            Cmd::Review => {
                if self.open_chat.is_none() {
                    self.notice = "Abre un chat para revisar lo que cambió su agente".into();
                } else {
                    self.open_review();
                }
            }
            Cmd::Definition => self.goto_definition(),
            Cmd::NextError => self.next_diag(1),
            Cmd::Save => {
                self.editor.save();
                if let Some(p) = self.editor.path.clone() {
                    self.lsp.saved(&p);
                }
            }
            Cmd::CloseTab => self.close_editor_tab(),
            Cmd::Theme => self.open_settings(),
            Cmd::NewTerminal => self.spawn_shell(),
            Cmd::Rules => {
                let path = self.tree.root.join(crate::rules::FILE);
                if !path.exists() {
                    if let Err(e) = std::fs::write(&path, crate::rules::TEMPLATE) {
                        self.notice = format!("No se pudo crear ZK.md: {e}");
                        return;
                    }
                    self.tree.refresh();
                }
                self.open_file(path);
                self.notice = "ZK.md va con el primer mensaje de cada chat · paleta: «Generar AGENTS.md…» para los demás archivos".into();
            }
            Cmd::SyncRules => match crate::rules::sync(&self.tree.root) {
                Ok((wrote, kept)) => {
                    self.tree.refresh();
                    let mut n = format!(
                        "Escritos: {}",
                        if wrote.is_empty() {
                            "ninguno".into()
                        } else {
                            wrote.join(", ")
                        }
                    );
                    if !kept.is_empty() {
                        n.push_str(&format!(
                            " · sin tocar (tienen contenido propio): {}",
                            kept.join(", ")
                        ));
                    }
                    self.notice = n;
                    let paths: Vec<PathBuf> =
                        wrote.iter().map(|w| self.tree.root.join(w)).collect();
                    self.reload_files(&paths);
                }
                Err(e) => self.notice = e,
            },
            Cmd::Index => {
                self.start_index();
                self.notice = "Actualizando el mapa del proyecto en segundo plano…".into();
            }
            Cmd::Plugins => self.open_plugin_manager(),
            Cmd::Mcp => self.open_mcp_config(),
            Cmd::LocalModel => self.open_local_model_config(),
            Cmd::Help => self.show_help = true,
            Cmd::Quit => self.request_quit(),
        }
    }

    fn open_plugin_manager(&mut self) {
        self.show_help = false;
        self.launcher = None;
        self.settings = None;
        self.installer = None;
        self.leader = false;
        let mut ui = crate::plugins::PluginUi::new();
        if self.plugin_rx.is_some() {
            ui.loading = true;
            ui.message = "Descarga en curso; espera a que termine".into();
        }
        self.plugin_ui = Some(ui);
    }

    fn plugin_key(&mut self, key: KeyEvent) {
        let Some(page) = self.plugin_ui.as_ref().map(|ui| ui.page) else {
            return;
        };
        match page {
            crate::plugins::PluginPage::Plugins => match key.code {
                KeyCode::Esc | KeyCode::Char('q') => {
                    if self.plugin_rx.is_none() {
                        self.plugin_ui = None;
                    }
                }
                KeyCode::Up | KeyCode::Char('k') => {
                    if let Some(ui) = self.plugin_ui.as_mut() {
                        let n = ui.plugins.len();
                        if n > 0 {
                            ui.plugin_sel = (ui.plugin_sel + n - 1) % n;
                        }
                    }
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    if let Some(ui) = self.plugin_ui.as_mut() {
                        let n = ui.plugins.len();
                        if n > 0 {
                            ui.plugin_sel = (ui.plugin_sel + 1) % n;
                        }
                    }
                }
                KeyCode::Enter => {
                    if let Some(ui) = self.plugin_ui.as_mut() {
                        if !ui.plugins.is_empty() {
                            ui.page = crate::plugins::PluginPage::Entries;
                            ui.entry_sel = 0;
                            ui.message.clear();
                        }
                    }
                }
                KeyCode::Char('g') if self.plugin_rx.is_none() => {
                    if let Some(ui) = self.plugin_ui.as_mut() {
                        ui.page =
                            crate::plugins::PluginPage::Input(crate::plugins::PluginInput::Github);
                        ui.input.clear();
                        ui.message.clear();
                    }
                }
                KeyCode::Char('l') => {
                    if let Some(ui) = self.plugin_ui.as_mut() {
                        ui.page =
                            crate::plugins::PluginPage::Input(crate::plugins::PluginInput::Link);
                        ui.input.clear();
                        ui.message.clear();
                    }
                }
                KeyCode::Char('r') => {
                    if let Some(ui) = self.plugin_ui.as_mut() {
                        ui.plugins = crate::plugins::discover();
                        ui.plugin_sel = ui.plugin_sel.min(ui.plugins.len().saturating_sub(1));
                        ui.message = "Lista actualizada".into();
                    }
                }
                _ => {}
            },
            crate::plugins::PluginPage::Entries => match key.code {
                KeyCode::Esc | KeyCode::Backspace => {
                    if let Some(ui) = self.plugin_ui.as_mut() {
                        ui.page = crate::plugins::PluginPage::Plugins;
                    }
                }
                KeyCode::Up | KeyCode::Char('k') => {
                    if let Some(ui) = self.plugin_ui.as_mut() {
                        let n = ui.entries().len();
                        if n > 0 {
                            ui.entry_sel = (ui.entry_sel + n - 1) % n;
                        }
                    }
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    if let Some(ui) = self.plugin_ui.as_mut() {
                        let n = ui.entries().len();
                        if n > 0 {
                            ui.entry_sel = (ui.entry_sel + 1) % n;
                        }
                    }
                }
                KeyCode::Enter => {
                    if let Some(ui) = self.plugin_ui.as_mut() {
                        if let Some(command) = ui.entries().get(ui.entry_sel).cloned() {
                            ui.pending = Some(command);
                            ui.page = crate::plugins::PluginPage::Confirm;
                        }
                    }
                }
                _ => {}
            },
            crate::plugins::PluginPage::Input(kind) => match key.code {
                KeyCode::Esc => {
                    if let Some(ui) = self.plugin_ui.as_mut() {
                        ui.page = crate::plugins::PluginPage::Plugins;
                        ui.input.clear();
                    }
                }
                KeyCode::Backspace => {
                    if let Some(ui) = self.plugin_ui.as_mut() {
                        ui.input.pop();
                    }
                }
                KeyCode::Enter => {
                    let input = self
                        .plugin_ui
                        .as_ref()
                        .map(|ui| ui.input.trim().to_owned())
                        .unwrap_or_default();
                    self.submit_plugin_input(kind, input);
                }
                KeyCode::Char(c)
                    if !key.modifiers.contains(KeyModifiers::CONTROL) && !c.is_control() =>
                {
                    if let Some(ui) = self.plugin_ui.as_mut() {
                        if ui.input.len() < 512 {
                            ui.input.push(c);
                        }
                    }
                }
                _ => {}
            },
            crate::plugins::PluginPage::Confirm => match key.code {
                KeyCode::Esc | KeyCode::Char('n') => {
                    if let Some(ui) = self.plugin_ui.as_mut() {
                        ui.page = crate::plugins::PluginPage::Entries;
                        ui.pending = None;
                    }
                }
                KeyCode::Enter | KeyCode::Char('y') | KeyCode::Char('Y') => {
                    let command = self.plugin_ui.as_ref().and_then(|ui| ui.pending.clone());
                    if let Some(command) = command {
                        self.run_plugin_command(command);
                    }
                }
                _ => {}
            },
        }
    }

    fn submit_plugin_input(&mut self, kind: crate::plugins::PluginInput, input: String) {
        if input.is_empty() {
            if let Some(ui) = self.plugin_ui.as_mut() {
                ui.message = "El campo no puede quedar vacío".into();
            }
            return;
        }
        match kind {
            crate::plugins::PluginInput::Github => {
                let (tx, rx) = mpsc::channel();
                self.plugin_rx = Some(rx);
                std::thread::spawn(move || {
                    let result = crate::plugins::install_github(&input)
                        .map(|p| format!("Instalado: {}", p.manifest.name));
                    let _ = tx.send(result);
                });
                if let Some(ui) = self.plugin_ui.as_mut() {
                    ui.page = crate::plugins::PluginPage::Plugins;
                    ui.loading = true;
                    ui.message = "Descargando desde GitHub; no se ejecutan comandos de build automáticamente".into();
                }
            }
            crate::plugins::PluginInput::Link => {
                let path = PathBuf::from(&input);
                let path = if path.is_absolute() {
                    path
                } else {
                    self.tree.root.join(path)
                };
                let result = crate::plugins::link_local(&path)
                    .map(|p| format!("Vinculado: {}", p.manifest.name));
                if let Some(ui) = self.plugin_ui.as_mut() {
                    ui.page = crate::plugins::PluginPage::Plugins;
                    ui.input.clear();
                    ui.plugins = crate::plugins::discover();
                    ui.message = result.unwrap_or_else(|e| e);
                }
            }
        }
    }

    pub fn poll_plugins(&mut self) -> bool {
        let result = match self.plugin_rx.as_ref().map(Receiver::try_recv) {
            Some(Ok(result)) => Some(result),
            Some(Err(mpsc::TryRecvError::Disconnected)) => {
                Some(Err("falló la descarga del plugin".into()))
            }
            _ => None,
        };
        let Some(result) = result else { return false };
        self.plugin_rx = None;
        if let Some(ui) = self.plugin_ui.as_mut() {
            ui.loading = false;
            ui.plugins = crate::plugins::discover();
            ui.message = result.unwrap_or_else(|e| format!("No se pudo instalar: {e}"));
        }
        true
    }

    fn run_plugin_command(&mut self, command: crate::plugins::PluginCommand) {
        self.plugin_ui = None;
        let config = crate::plugins::plugin_dir()
            .join("config")
            .join(&command.plugin_id);
        let state = crate::plugins::plugin_dir()
            .join("state")
            .join(&command.plugin_id);
        if let Err(e) =
            std::fs::create_dir_all(&config).and_then(|()| std::fs::create_dir_all(&state))
        {
            self.notice = format!("No se pudo preparar el espacio del plugin: {e}");
            return;
        }
        let context = serde_json::json!({
            "workspace": self.tree.root,
            "plugin_id": command.plugin_id,
            "entrypoint_id": command.id,
            "contexts": command.contexts,
        })
        .to_string();
        let env = vec![
            ("ZK_TERMINAL_PLUGIN_ID".into(), command.plugin_id.clone()),
            (
                "ZK_TERMINAL_PLUGIN_ROOT".into(),
                command.plugin_root.to_string_lossy().into_owned(),
            ),
            ("ZK_TERMINAL_PLUGIN_ENTRYPOINT".into(), command.id.clone()),
            (
                "ZK_TERMINAL_PLUGIN_CONFIG_DIR".into(),
                config.to_string_lossy().into_owned(),
            ),
            (
                "ZK_TERMINAL_PLUGIN_STATE_DIR".into(),
                state.to_string_lossy().into_owned(),
            ),
            (
                "ZK_TERMINAL_WORKSPACE".into(),
                self.tree.root.to_string_lossy().into_owned(),
            ),
            ("ZK_TERMINAL_PLUGIN_CONTEXT_JSON".into(), context),
        ];
        let title = format!("{} · {}", command.plugin_name, command.title);
        match self
            .terms
            .spawn_argv(&title, &command.plugin_root, &command.command, &env)
        {
            Ok(()) => {
                self.shown[Panel::Terminal as usize] = true;
                self.focus(Panel::Terminal);
            }
            Err(e) => self.notice = format!("No se pudo ejecutar el plugin: {e}"),
        }
    }

    fn open_mention_picker(&mut self) {
        let files = crate::finder::list_files(&self.tree.root);
        if !files.is_empty() {
            let pinned = self.recent_files.clone();
            self.picker = Some(crate::finder::Picker::new(
                crate::finder::PickKind::Mention,
                files,
                pinned,
            ));
        }
    }

    fn open_repo_picker(&mut self) {
        let mut items: Vec<String> = self
            .open_roots
            .iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect();
        for r in crate::persist::recent_workspaces(&crate::persist::default_db_path(), 60) {
            if !items.contains(&r) {
                items.push(r);
            }
        }
        let here = self.tree.root.to_string_lossy().into_owned();
        if !items.contains(&here) {
            items.insert(0, here.clone());
        }
        // Primero los otros repos abiertos, luego los recientes; el actual al final.
        let mut pinned: Vec<String> = self
            .open_roots
            .iter()
            .map(|p| p.to_string_lossy().into_owned())
            .filter(|p| *p != here)
            .collect();
        let rest: Vec<String> = items
            .iter()
            .filter(|i| **i != here && !pinned.contains(i))
            .cloned()
            .collect();
        pinned.extend(rest);
        pinned.push(here);
        self.picker = Some(crate::finder::Picker::new(
            crate::finder::PickKind::Repos,
            items,
            pinned,
        ));
    }

    /// Ruta escrita a mano en Alt+O (empieza por / o ~) que existe como carpeta.
    fn typed_dir(query: &str) -> Option<PathBuf> {
        let q = query.trim();
        let p = if let Some(rest) = q.strip_prefix('~') {
            PathBuf::from(std::env::var_os("HOME")?).join(rest.trim_start_matches('/'))
        } else if q.starts_with('/') {
            PathBuf::from(q)
        } else {
            return None;
        };
        p.is_dir().then(|| std::fs::canonicalize(&p).unwrap_or(p))
    }

    fn picker_key(&mut self, key: KeyEvent) {
        let Some(p) = self.picker.as_mut() else {
            return;
        };
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Esc => self.picker = None,
            KeyCode::Up => p.move_sel(-1),
            KeyCode::Down | KeyCode::Tab => p.move_sel(1),
            KeyCode::Char('p') | KeyCode::Char('k') if ctrl => p.move_sel(-1),
            KeyCode::Char('n') | KeyCode::Char('j') if ctrl => p.move_sel(1),
            KeyCode::Backspace => p.backspace(),
            KeyCode::Char(c) if !ctrl => p.type_char(c),
            KeyCode::Enter => {
                let kind = p.kind;
                let query = p.query.clone();
                let chosen = p.selected().map(str::to_owned);
                self.picker = None;
                match kind {
                    crate::finder::PickKind::Files => {
                        let Some(rel) = chosen else { return };
                        let (_, line) = crate::finder::split_line(&query);
                        self.open_file(self.tree.root.join(&rel));
                        if let Some(n) = line {
                            if self.editor.path.as_ref() == Some(&self.tree.root.join(&rel)) {
                                self.editor.set_cursor(n - 1, 0);
                            }
                        }
                    }
                    crate::finder::PickKind::Commands => {
                        let cmd = chosen.and_then(|c| {
                            COMMANDS.iter().find(|(l, k, _)| command_item(l, k) == c)
                        });
                        if let Some((_, _, cmd)) = cmd {
                            self.run_command(*cmd);
                        }
                    }
                    crate::finder::PickKind::Mention => {
                        if let Some(rel) = chosen {
                            self.composer.push_str(&rel);
                            self.composer.push(' ');
                            self.touch_composer();
                        }
                    }
                    crate::finder::PickKind::Repos => {
                        let target = Self::typed_dir(&query).or_else(|| chosen.map(PathBuf::from));
                        match target {
                            Some(t) if t == self.tree.root => {
                                self.notice = "Ya estás en ese repo".into()
                            }
                            Some(t) => self.switch_to = Some(t),
                            None => {
                                self.notice =
                                    "Escribe una ruta (/… o ~/…) o elige un repo de la lista".into()
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }

    fn open_project_search(&mut self) {
        let seed = self
            .editor
            .selected_text()
            .filter(|t| !t.contains('\n') && !t.is_empty());
        match (&mut self.psearch, seed) {
            (Some(ps), Some(seed)) if seed.to_lowercase() != ps.query.to_lowercase() => {
                ps.query = seed;
                ps.start(&self.tree.root);
            }
            (Some(_), _) => {}
            (None, seed) => {
                let mut ps = crate::search::ProjectSearch::new(seed.clone().unwrap_or_default());
                if seed.is_some() {
                    ps.start(&self.tree.root);
                }
                self.psearch = Some(ps);
            }
        }
        self.psearch_open = true;
    }

    /// Recoge resultados de la búsqueda en el proyecto. Devuelve si hay que redibujar.
    pub fn poll_search(&mut self) -> bool {
        self.psearch.as_mut().is_some_and(|p| p.poll())
    }

    fn psearch_key(&mut self, key: KeyEvent) {
        let Some(ps) = self.psearch.as_mut() else {
            return;
        };
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Esc => self.psearch_open = false,
            KeyCode::Up => ps.move_sel(-1),
            KeyCode::Down => ps.move_sel(1),
            KeyCode::PageUp => ps.move_sel(-10),
            KeyCode::PageDown => ps.move_sel(10),
            KeyCode::Backspace => {
                ps.query.pop();
            }
            KeyCode::Char(c) if !ctrl => ps.query.push(c),
            KeyCode::Enter => {
                if ps.query != ps.searched || (ps.hits.is_empty() && ps.running.is_none()) {
                    let root = self.tree.root.clone();
                    ps.start(&root);
                    return;
                }
                let Some(hit) = ps.hits.get(ps.sel).cloned() else {
                    return;
                };
                let qlen = ps.searched.chars().count();
                self.psearch_open = false;
                let path = self.tree.root.join(&hit.path);
                self.open_file(path.clone());
                if self.editor.path.as_ref() == Some(&path) {
                    let y = hit.line.saturating_sub(1);
                    self.editor.select((y, hit.col), (y, hit.col + qlen));
                }
            }
            _ => {}
        }
    }

    fn open_find(&mut self) {
        let seed = self
            .editor
            .selected_text()
            .filter(|t| !t.contains('\n'))
            .unwrap_or_default();
        self.find = Some(seed);
        self.focus(Panel::Editor);
    }

    fn find_key(&mut self, key: KeyEvent) {
        let Some(q) = self.find.as_mut() else { return };
        let shift = key.modifiers.contains(KeyModifiers::SHIFT);
        match key.code {
            KeyCode::Esc => self.find = None,
            KeyCode::Enter | KeyCode::Down => {
                let q = q.clone();
                self.editor.find(&q, shift);
            }
            KeyCode::Up => {
                let q = q.clone();
                self.editor.find(&q, true);
            }
            KeyCode::Backspace => {
                q.pop();
            }
            KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                q.push(c);
                // Búsqueda mientras escribes, desde el inicio de la selección actual.
                let q = q.clone();
                if let Some(((y, x), _)) = self.editor.selection() {
                    self.editor.select((y, x), (y, x));
                }
                self.editor.find(&q, false);
            }
            _ => {}
        }
    }

    /// Clic o arrastre dentro del texto del editor: mueve el cursor / selecciona.
    fn editor_click(&mut self, x: u16, y: u16, drag: bool) -> bool {
        let (ex, ey, ew, eh) = self.editor_text;
        if ew == 0 || x < ex || y < ey || x >= ex + ew || y >= ey + eh {
            return false;
        }
        if self.active_panel != Panel::Editor {
            self.focus(Panel::Editor);
        }
        let row = self.editor.scroll_y + (y - ey) as usize;
        let col = self.editor.scroll_x + (x - ex) as usize;
        self.editor.click(row, col, drag);
        true
    }

    /// Arrastre con el botón izquierdo (selección en el editor).
    pub fn on_drag(&mut self, x: u16, y: u16) {
        if self.review.is_none() && self.active_panel == Panel::Editor {
            self.editor_click(x, y, true);
        }
    }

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
            KeyCode::Char('o') => self.open_repo_picker(),
            KeyCode::Char('v') => self.start_prompt(PromptKind::Preview),
            KeyCode::Char('f') => self.open_project_search(),
            KeyCode::Char('g') => self.open_git(),
            KeyCode::Char('a') => self.open_parallel(),
            KeyCode::Char('x') => self.open_palette(),
            KeyCode::Char('e') => self.next_diag(1),
            KeyCode::Char('E') => self.next_diag(-1),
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
            KeyCode::Char(',') => self.open_settings(),
            KeyCode::PageUp | KeyCode::PageDown => {
                let step = (self.pty(target).size.0 / 2).max(1) as isize;
                let delta = if key.code == KeyCode::PageUp {
                    step
                } else {
                    -step
                };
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

    fn chat_list_key(&mut self, key: KeyEvent) {
        let n = (self.chats.len() + 1 + self.open_roots.len()).max(1);
        self.agent_pick = self.agent_pick.min(n - 1);
        match key.code {
            KeyCode::Up | KeyCode::Char('k') => {
                self.agent_pick = (self.agent_pick + n - 1) % n;
            }
            KeyCode::Down | KeyCode::Char('j') => {
                self.agent_pick = (self.agent_pick + 1) % n;
            }
            KeyCode::Enter => self.activate_row(self.agent_pick),
            KeyCode::Char('n') => self.open_launcher(),
            KeyCode::Char('x') | KeyCode::Delete => {
                if let Some(chat) = self.chats.get(self.agent_pick) {
                    self.request_delete_chat(chat.id);
                }
            }
            KeyCode::Char('p') => self.open_parallel(),
            _ => {}
        }
    }

    fn activate_row(&mut self, i: usize) {
        if i < self.chats.len() {
            let id = self.chats[i].id;
            self.enter_chat(id);
            return;
        }
        if i == self.chats.len() {
            self.open_launcher();
            return;
        }
        let repo = i.saturating_sub(self.chats.len() + 1);
        if let Some(root) = self.open_roots.get(repo) {
            self.switch_to = Some(root.clone());
        }
    }

    fn chat_key(&mut self, key: KeyEvent) {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        if ctrl && key.code == KeyCode::Char('o') {
            let agent = self
                .chats
                .iter()
                .find(|c| Some(c.id) == self.open_chat)
                .and_then(|c| {
                    PRESETS
                        .iter()
                        .find(|p| !p.command.is_empty() && p.command == c.agent)
                });
            if let Some(preset) = agent {
                match self
                    .terms
                    .spawn(&self.tree.root, Some(preset.name), Some(preset.command))
                {
                    Ok(()) => {
                        self.shown[Panel::Terminal as usize] = true;
                        self.active_panel = Panel::Terminal;
                        self.notice =
                            "Terminal del agente · completa el acceso y vuelve al chat con Alt+1"
                                .into();
                    }
                    Err(e) => self.notice = format!("No se pudo abrir el agente: {e}"),
                }
            }
            return;
        }
        if ctrl && key.code == KeyCode::Char('d') {
            self.open_review();
            return;
        }
        if ctrl && key.code == KeyCode::Char('r') {
            self.retry_last();
            return;
        }
        if ctrl && matches!(key.code, KeyCode::Char('c')) {
            if let Some(job) = self.open_chat.and_then(|id| self.job(id)) {
                job.cancel();
                self.notice = "cancelando…".into();
            }
            return;
        }
        match key.code {
            KeyCode::Esc => {
                self.stash_draft();
                self.chat_tab_active = false;
                self.focus(Panel::Agents);
            }
            KeyCode::Char('w') if ctrl => {
                if let Some(id) = self.open_chat {
                    self.request_delete_chat(id);
                }
            }
            KeyCode::Enter => self.send_chat(),
            KeyCode::Backspace => {
                self.composer.pop();
                self.touch_composer();
            }
            KeyCode::Char(c) if !ctrl => {
                self.composer.push(c);
                self.touch_composer();
                // `@` al inicio de una palabra: elegir un archivo para mencionarlo.
                let at_word = self.composer.len() == 1
                    || self.composer[..self.composer.len() - 1].ends_with(char::is_whitespace);
                if c == '@' && at_word {
                    self.open_mention_picker();
                }
            }
            KeyCode::Up => self.scroll_chat(1),
            KeyCode::Down => self.scroll_chat(-1),
            KeyCode::PageUp => self.scroll_chat(8),
            KeyCode::PageDown => self.scroll_chat(-8),
            // Inicio: primer mensaje (se ajusta al dibujar). Fin: lo último.
            KeyCode::Home => self.chat_scroll = u16::MAX,
            KeyCode::End => self.chat_scroll = 0,
            _ => {}
        }
    }

    fn pty_key(&mut self, panel: Panel, key: KeyEvent) {
        let Some(s) = self.pty_mut(panel).active_mut() else {
            // Panel vacío: el menú se muestra dentro del panel.
            match (panel, key.code) {
                (Panel::Agents, KeyCode::Up | KeyCode::Char('k')) => {
                    let n = PRESETS.len().max(1);
                    self.agent_pick = (self.agent_pick + n - 1) % n;
                }
                (Panel::Agents, KeyCode::Down | KeyCode::Char('j')) => {
                    let n = PRESETS.len().max(1);
                    self.agent_pick = (self.agent_pick + 1) % n;
                }
                (Panel::Agents, KeyCode::Enter) => self.spawn_agent(self.agent_pick),
                (Panel::Agents, KeyCode::Char(c @ '1'..='9')) => {
                    let i = c as usize - '1' as usize;
                    if i < PRESETS.len() {
                        self.agent_pick = i;
                        self.spawn_agent(i);
                    }
                }
                (Panel::Terminal, KeyCode::Enter) => self.spawn_shell(),
                _ => {}
            }
            return;
        };
        if key.modifiers.contains(KeyModifiers::SHIFT) {
            let step = (s.rows / 2).max(1) as isize;
            match key.code {
                KeyCode::PageUp => return s.scroll_by(step),
                KeyCode::PageDown => return s.scroll_by(-step),
                _ => {}
            }
        }
        if s.exited() {
            if let Some(index) = s.installer {
                let Some(code) = s.exit_code else { return };
                match key.code {
                    KeyCode::Enter => {
                        self.agents.close_active();
                        self.show_agent_pty = false;
                        self.notice.clear();
                        if code == 0 {
                            self.spawn_agent(index);
                        } else {
                            self.installer = Some(index);
                        }
                    }
                    KeyCode::Esc => self.close_tab(panel),
                    _ => {}
                }
            } else if key.code == KeyCode::Enter {
                self.close_tab(panel);
            }
            return;
        }
        s.send_key(key);
    }

    /// Carpeta donde crear: la seleccionada, o la del archivo seleccionado.
    fn tree_base(&self) -> PathBuf {
        match self.tree.entries.get(self.tree.selected) {
            Some(e) if e.is_dir => e.path.clone(),
            Some(e) => e
                .path
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_else(|| self.tree.root.clone()),
            None => self.tree.root.clone(),
        }
    }

    fn rel(&self, p: &Path) -> String {
        p.strip_prefix(&self.tree.root)
            .unwrap_or(p)
            .to_string_lossy()
            .replace('\\', "/")
    }

    fn start_prompt(&mut self, kind: PromptKind) {
        let base = self.tree_base();
        let selected = self
            .tree
            .entries
            .get(self.tree.selected)
            .map(|e| e.path.clone());
        let (text, target) = match kind {
            PromptKind::Preview => ("http://localhost:3000".into(), base),
            PromptKind::NewFile | PromptKind::NewDir => {
                let r = self.rel(&base);
                (
                    if r.is_empty() {
                        String::new()
                    } else {
                        format!("{r}/")
                    },
                    base,
                )
            }
            PromptKind::Rename | PromptKind::Delete => {
                let Some(sel) = selected else { return };
                (self.rel(&sel), sel)
            }
        };
        self.prompt = Some(FilePrompt { kind, text, target });
    }

    fn prompt_key(&mut self, key: KeyEvent) {
        let Some(p) = self.prompt.as_mut() else {
            return;
        };
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Esc => self.prompt = None,
            KeyCode::Char('u') if ctrl && p.kind != PromptKind::Delete => p.text.clear(),
            KeyCode::Backspace if p.kind != PromptKind::Delete => {
                p.text.pop();
            }
            KeyCode::Char(c) if !ctrl && p.kind != PromptKind::Delete => p.text.push(c),
            KeyCode::Enter => {
                let p = self.prompt.take().unwrap();
                if let Err(e) = self.run_prompt(&p) {
                    self.notice = e;
                }
            }
            _ => {}
        }
    }

    fn run_prompt(&mut self, p: &FilePrompt) -> Result<(), String> {
        if p.kind == PromptKind::Preview {
            let url = p.text.trim();
            if !crate::chat::browser_url(url) {
                return Err(
                    "Escribe una URL HTTP o HTTPS válida (ej. http://localhost:3000)".into(),
                );
            }
            crate::chat::open_browser(url)
                .map_err(|e| format!("No se pudo abrir el navegador: {e}"))?;
            self.notice = format!("URL abierta en el navegador · {url}");
            return Ok(());
        }
        let clean = p.text.trim().trim_start_matches('/');
        let dest = self.tree.root.join(clean);
        if p.kind != PromptKind::Delete
            && (clean.is_empty() || clean.split('/').any(|s| s == "..") || dest == self.tree.root)
        {
            return Err("Ruta inválida (escribe una ruta dentro del repo)".into());
        }
        match p.kind {
            PromptKind::NewFile => {
                if dest.exists() {
                    return Err(format!("Ya existe: {clean}"));
                }
                if let Some(dir) = dest.parent() {
                    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
                }
                std::fs::write(&dest, "").map_err(|e| e.to_string())?;
                self.tree.refresh();
                self.tree.select_path(&dest);
                self.open_file(dest);
                self.notice = format!("Creado {clean}");
            }
            PromptKind::NewDir => {
                std::fs::create_dir_all(&dest).map_err(|e| e.to_string())?;
                self.tree.refresh();
                self.tree.select_path(&dest);
                self.notice = format!("Carpeta {clean} creada");
            }
            PromptKind::Rename => {
                if dest == p.target {
                    return Ok(());
                }
                if dest.exists() {
                    return Err(format!("Ya existe: {clean}"));
                }
                if let Some(dir) = dest.parent() {
                    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
                }
                std::fs::rename(&p.target, &dest).map_err(|e| e.to_string())?;
                // Las pestañas abiertas siguen al archivo (o a lo que había dentro de la carpeta).
                let fix = |e: &mut Editor| {
                    if let Some(rest) = e
                        .path
                        .as_ref()
                        .and_then(|ep| ep.strip_prefix(&p.target).ok())
                    {
                        e.path = Some(if rest.as_os_str().is_empty() {
                            dest.clone()
                        } else {
                            dest.join(rest)
                        });
                    }
                };
                fix(&mut self.editor);
                self.tabs.iter_mut().flatten().for_each(fix);
                self.tree.refresh();
                self.tree.select_path(&dest);
                self.notice = format!("Renombrado a {clean}");
            }
            PromptKind::Delete => {
                let name = self.rel(&p.target);
                if p.target.is_dir() {
                    std::fs::remove_dir_all(&p.target).map_err(|e| e.to_string())?;
                } else {
                    std::fs::remove_file(&p.target).map_err(|e| e.to_string())?;
                }
                // Cierra las pestañas de lo borrado (sin guardar nada encima).
                let gone = |e: &Editor| e.path.as_ref().is_some_and(|ep| ep.starts_with(&p.target));
                let mut i = 0;
                while i < self.tabs.len() {
                    if self.tabs[i].as_ref().is_some_and(gone) {
                        self.tabs.remove(i);
                        if i < self.tab {
                            self.tab -= 1;
                        }
                    } else {
                        i += 1;
                    }
                }
                if gone(&self.editor) {
                    self.editor.dirty = false;
                    self.close_editor_tab();
                }
                self.tree.refresh();
                self.notice = format!("Borrado {name}");
            }
            PromptKind::Preview => unreachable!("la vista web se maneja antes de las rutas"),
        }
        Ok(())
    }

    fn files_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Char('n') => self.start_prompt(PromptKind::NewFile),
            KeyCode::Char('N') => self.start_prompt(PromptKind::NewDir),
            KeyCode::Char('m') => self.start_prompt(PromptKind::Rename),
            KeyCode::Char('d') | KeyCode::Delete => self.start_prompt(PromptKind::Delete),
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
        self.chat_tab_active = false;
        if self.editor.path.as_ref() == Some(&path) {
            self.focus(Panel::Editor);
            return;
        }
        if let Some(rel) = path
            .strip_prefix(&self.tree.root)
            .ok()
            .map(|r| r.to_string_lossy().replace('\\', "/"))
        {
            self.recent_files.retain(|r| *r != rel);
            self.recent_files.insert(0, rel);
            self.recent_files.truncate(30);
        }
        if let Some(prev) = self
            .editor
            .path
            .as_ref()
            .and_then(|p| p.strip_prefix(&self.tree.root).ok())
        {
            let prev = prev.to_string_lossy().replace('\\', "/");
            if !self.recent_files.contains(&prev) {
                self.recent_files
                    .insert(1.min(self.recent_files.len()), prev);
            }
        }
        self.persist_tick(true); // confirma el borrador/estado del archivo actual
                                 // ¿Ya está abierto en otra pestaña? Se va a ella.
        if let Some(i) = self
            .tabs
            .iter()
            .position(|t| t.as_ref().is_some_and(|e| e.path.as_ref() == Some(&path)))
        {
            self.switch_tab(i);
            self.focus(Panel::Editor);
            return;
        }
        match Editor::open(&path) {
            Ok(e) => {
                // El buffer de bienvenida sin cambios se reemplaza; lo demás queda en su pestaña.
                let reuse = self.editor.path.is_none() && !self.editor.dirty;
                let old = std::mem::replace(&mut self.editor, e);
                if !reuse {
                    self.tabs[self.tab] = Some(old);
                    self.tabs.insert(self.tab + 1, None);
                    self.tab += 1;
                }
                self.restore_draft();
                self.after_editor_swap();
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
        let d = std::env::temp_dir().join(format!(
            "zk-app-{name}-{}",
            crate::persist::new_session_id()
        ));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn web_preview_shortcut_prompts_and_rejects_non_web_urls() {
        let dir = tmp("web-preview");
        let mut app = App::new(dir.clone(), None, None, false);
        app.intro = false;

        app.on_key(KeyEvent::new(KeyCode::Char('v'), KeyModifiers::ALT));
        let prompt = app.prompt.as_ref().unwrap();
        assert_eq!(prompt.kind, PromptKind::Preview);
        assert_eq!(prompt.text, "http://localhost:3000");

        app.on_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
        assert_eq!(app.prompt.as_ref().unwrap().text, "");
        app.prompt.as_mut().unwrap().text = "file:///etc/passwd".into();
        app.on_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(app.notice.contains("HTTP o HTTPS"));
        assert!(app.prompt.is_none());

        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn mcp_servers_require_approval_and_changed_config_requires_it_again() {
        let dir = tmp("mcp-consent");
        std::fs::create_dir_all(dir.join(".zk")).unwrap();
        let config_path = crate::mcp::Config::path(&dir);
        std::fs::write(
            &config_path,
            r#"{"mcpServers":{"local":{"command":"/bin/echo","args":["one"],"env":{"TOKEN":"secret"}}}}"#,
        )
        .unwrap();

        let mut app = App::new(dir.clone(), None, None, false);
        app.chats.push(StoredChat {
            id: 77,
            agent: "test-agent".into(),
            title: "Prueba".into(),
            cli_session: None,
            draft: String::new(),
            messages: Vec::new(),
        });
        app.open_chat = Some(77);
        app.composer = "revisa el repo".into();
        app.start_turn(77, "revisa el repo".into(), true);

        let confirmation = app.mcp_confirm.as_ref().unwrap();
        assert!(confirmation.message.contains("/bin/echo"));
        assert!(confirmation.message.contains("TOKEN"));
        assert!(!confirmation.message.contains("secret"));
        assert!(app.chats[0].messages.is_empty());
        assert!(app.chat_jobs.is_empty());
        app.on_key(key(KeyCode::Down));
        assert_eq!(app.mcp_confirm.as_ref().unwrap().scroll, 1);
        app.on_key(key(KeyCode::Up));
        assert_eq!(app.mcp_confirm.as_ref().unwrap().scroll, 0);

        app.on_key(key(KeyCode::Char('y')));
        assert!(app.mcp_confirm.is_none());
        assert_eq!(app.chats[0].messages[0].body, "revisa el repo");
        assert_eq!(app.chat_jobs.len(), 1);

        std::fs::write(
            &config_path,
            r#"{"mcpServers":{"local":{"command":"/bin/echo","args":["two"],"env":{"TOKEN":"secret"}}}}"#,
        )
        .unwrap();
        app.start_turn(77, "otro mensaje".into(), true);
        assert!(app.mcp_confirm.is_some());
        app.on_key(key(KeyCode::Char('n')));
        assert!(app.mcp_confirm.is_none());
        assert_eq!(app.chat_jobs.len(), 1);
        assert_eq!(app.chats[0].messages.len(), 1);
        std::fs::remove_dir_all(&dir).ok();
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
        assert!(
            app.editor.text().contains("XYZ"),
            "borrador no recuperado: {:?}",
            app.editor.text()
        );
        assert!(app.editor.dirty);
        assert!(!app.is_shown(Panel::Agents));
        assert_eq!(app.terms.sessions.len(), 1);
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            "hola\n",
            "no debe tocar el archivo"
        );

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

    #[test]
    fn chosen_theme_survives_restart_and_preview_does_not() {
        let dir = tmp("theme");
        let db = dir.join("zk.db");
        {
            let store = Store::open_at(&db, &dir).unwrap();
            let mut app = App::new(dir.clone(), None, Some(store), false);
            assert_eq!(app.theme.id, "negro");

            app.on_key(key(KeyCode::F(6)));
            assert_eq!(app.settings, Some(0));
            app.on_key(key(KeyCode::Down));
            assert_eq!(app.appearance().id, "monocromo");
            assert_eq!(app.theme.id, "negro", "la vista previa no se confirma");
            app.on_key(key(KeyCode::Esc));
            assert!(app.settings.is_none());
            assert_eq!(app.theme.id, "negro");

            app.on_key(key(KeyCode::F(6)));
            app.on_key(key(KeyCode::Char('4'))); // Ámbar
            assert_eq!(app.theme.id, "ambar");
            assert!(app.settings.is_none());
            app.persist_tick(true);
            app.store.clone().unwrap().flush();
        }
        let store = Store::open_at(&db, &dir).unwrap();
        let app = App::new(dir.clone(), None, Some(store), true);
        assert_eq!(app.theme.id, "ambar");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn two_chats_answer_at_the_same_time() {
        let dir = tmp("paralelo");
        let mut app = App::new(dir.clone(), None, None, false);
        for (id, agent) in [(1, "junie"), (2, "codex")] {
            app.chats.push(StoredChat {
                id,
                agent: agent.into(),
                title: format!("chat {id}"),
                cli_session: None,
                draft: String::new(),
                messages: vec![],
            });
        }
        for id in [1, 2] {
            app.open_chat = Some(id);
            app.composer = format!("hola {id}");
            app.send_chat();
        }
        assert_eq!(app.chat_jobs.len(), 2, "el segundo no espera al primero");
        let t0 = Instant::now();
        while app.chat_busy() {
            app.poll_chat();
            assert!(t0.elapsed() < Duration::from_secs(5));
            std::thread::sleep(Duration::from_millis(5));
        }
        for c in &app.chats {
            assert_eq!(
                c.messages.last().unwrap().body,
                format!("eco:hola {}", c.id)
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn at_sign_in_chat_mentions_a_file() {
        let dir = tmp("mencion");
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join("src/lib.rs"), "pub fn x() {}").unwrap();
        let mut app = App::new(dir.clone(), None, None, false);
        app.chats.push(StoredChat {
            id: 9,
            agent: "junie".into(),
            title: "t".into(),
            cli_session: None,
            draft: String::new(),
            messages: vec![],
        });
        app.open_chat = Some(9);
        app.chat_tab_active = true;
        app.focus(Panel::Editor);
        for c in "mira @".chars() {
            app.on_key(key(KeyCode::Char(c)));
        }
        assert!(matches!(
            app.picker.as_ref().map(|p| p.kind),
            Some(crate::finder::PickKind::Mention)
        ));
        for c in "lib".chars() {
            app.on_key(key(KeyCode::Char(c)));
        }
        app.on_key(key(KeyCode::Enter));
        assert_eq!(app.composer, "mira @src/lib.rs ");
        // Un correo no abre el buscador.
        app.composer.clear();
        for c in "a@b".chars() {
            app.on_key(key(KeyCode::Char(c)));
        }
        assert!(app.picker.is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn same_task_to_two_agents_in_isolated_copies() {
        use std::process::Command;
        let base = tmp("paralelo-wt");
        let repo = base.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        let run = |args: &[&str]| {
            assert!(Command::new("git")
                .arg("-C")
                .arg(&repo)
                .args(args)
                .status()
                .unwrap()
                .success())
        };
        run(&["init", "-q"]);
        run(&["config", "user.name", "P"]);
        run(&["config", "user.email", "p@e.com"]);
        std::fs::write(repo.join("a.txt"), "uno\n").unwrap();
        run(&["add", "."]);
        run(&["commit", "-q", "-m", "inicio"]);
        let repo = std::fs::canonicalize(&repo).unwrap();

        let mut app = App::new(repo.clone(), None, None, false);
        app.data = base.join("datos");
        app.on_key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::ALT));
        let p = app.parallel.as_mut().expect("Alt+A abre la ventana");
        // En el entorno de prueba se marcan dos agentes como instalados.
        p.agents = vec![
            ("junie", true, true),
            ("codex", true, true),
            ("claude", false, false),
        ];
        for c in "agrega dos".chars() {
            app.on_key(key(KeyCode::Char(c)));
        }
        app.on_key(key(KeyCode::Enter));
        assert!(
            app.parallel.is_none(),
            "{:?}",
            app.parallel.as_ref().map(|p| p.note.clone())
        );
        assert_eq!(app.chats.len(), 2);
        let ids: Vec<i64> = app.chats.iter().map(|c| c.id).collect();
        let w: Vec<_> = ids.iter().map(|id| app.worktree_of(*id).unwrap()).collect();
        assert_ne!(w[0].dir, w[1].dir, "cada agente en su copia");
        assert!(w[0].dir.join("a.txt").exists());

        let t0 = Instant::now();
        while app.chat_busy() {
            app.poll_chat();
            assert!(t0.elapsed() < Duration::from_secs(5));
        }
        assert!(app
            .chats
            .iter()
            .all(|c| c.messages.iter().any(|m| m.body == "eco:agrega dos")));

        // El «agente 1» cambió su copia; el repo sigue igual hasta traerlo.
        std::fs::write(w[0].dir.join("a.txt"), "uno\ndos\n").unwrap();
        assert_eq!(
            std::fs::read_to_string(repo.join("a.txt")).unwrap(),
            "uno\n"
        );
        app.bring_worktree(ids[0]);
        assert_eq!(
            std::fs::read_to_string(repo.join("a.txt")).unwrap(),
            "uno\ndos\n",
            "{}",
            app.notice
        );

        // Cerrar el chat borra su copia.
        app.close_chat(ids[1]);
        assert!(!w[1].wt.exists());
        app.close_chat(ids[0]);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn unanswered_message_is_flagged_and_ctrl_r_retries_without_duplicating() {
        let dir = tmp("reintento");
        let mut app = App::new(dir.clone(), None, None, false);
        app.chats.push(StoredChat {
            id: 5,
            agent: "codex".into(),
            title: "galería".into(),
            cli_session: None,
            draft: String::new(),
            messages: vec![crate::persist::StoredMsg {
                role: "user".into(),
                body: "arregla la galería".into(),
            }],
        });
        app.open_chat = Some(5);
        app.chat_tab_active = true;
        app.focus(Panel::Editor);
        assert!(app.unanswered(5));
        let mut t = ratatui::Terminal::new(ratatui::backend::TestBackend::new(90, 20)).unwrap();
        t.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
        let screen: String = t
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect();
        assert!(
            screen.contains("Esta respuesta no") && screen.contains("Ctrl+R"),
            "{screen}"
        );

        app.on_key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::CONTROL));
        assert!(app.chat_busy());
        let t0 = Instant::now();
        while app.chat_busy() {
            app.poll_chat();
            assert!(t0.elapsed() < Duration::from_secs(5));
        }
        let roles: Vec<&str> = app.chats[0]
            .messages
            .iter()
            .map(|m| m.role.as_str())
            .collect();
        assert_eq!(roles, vec!["user", "assistant"], "sin duplicar el mensaje");
        assert_eq!(app.chats[0].messages[1].body, "eco:arregla la galería");
        assert!(!app.unanswered(5));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn chat_comes_back_with_its_draft() {
        let dir = tmp("chatback");
        let db = dir.join("zk.db");
        {
            let store = Store::open_at(&db, &dir).unwrap();
            store.upsert_chat(42, "codex", "revisar búsqueda", None, "sin enviar");
            store.chat_message(42, "user", "el search falla");
            store.chat_message(42, "assistant", "uso el tsv");
            store.set_state("chat", "42");
            store.flush();
        }
        let store = Store::open_at(&db, &dir).unwrap();
        let app = App::new(dir.clone(), None, Some(store), true);
        assert_eq!(app.chats.len(), 1);
        assert_eq!(app.chats[0].messages.len(), 2);
        assert_eq!(app.chats[0].messages[1].body, "uso el tsv");
        assert_eq!(app.open_chat, Some(42));
        assert_eq!(app.composer, "sin enviar");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn f7_opens_the_agent_picker_and_sidebar_selects_new_agent() {
        let dir = tmp("chats");
        let mut app = App::new(dir.clone(), None, None, false);
        app.on_key(key(KeyCode::F(7)));
        assert_eq!(app.launcher, Some(0));
        assert_eq!(app.active_panel, Panel::Agents);
        app.on_key(key(KeyCode::Down));
        assert_eq!(app.launcher, Some(1));
        app.on_key(key(KeyCode::F(7)));
        assert!(app.launcher.is_none());

        app.agent_pick = 0;
        app.focus(Panel::Agents);
        app.on_key(key(KeyCode::Down));
        assert_eq!(
            app.agent_pick, 0,
            "la fila de Nuevo agente es la única fila"
        );
        app.on_key(key(KeyCode::Enter));
        assert!(app.launcher.is_some());
        for character in "nemotron".chars() {
            app.on_key(key(KeyCode::Char(character)));
        }
        let choices = app.agent_choices();
        assert_eq!(choices.len(), 1);
        assert_eq!(choices[0].id, PRESETS.len());
        app.on_key(key(KeyCode::Enter));
        assert_eq!(app.chats[0].agent, "local:nemotron");
        assert!(crate::local_model::Config::path(&dir).is_file());

        app.add_zone(4, 3, 8, 1, ZoneKind::NewAgent);
        app.on_click(5, 3);
        assert!(app.launcher.is_some());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn deleting_a_conversation_requires_confirmation() {
        let dir = tmp("delete-chat");
        let mut app = App::new(dir.clone(), None, None, false);
        app.chats.push(StoredChat {
            id: 21,
            agent: "codex".into(),
            title: "conversación de prueba".into(),
            cli_session: None,
            draft: String::new(),
            messages: Vec::new(),
        });
        app.open_chat = Some(21);
        app.chat_tab_active = true;
        app.focus(Panel::Editor);
        app.on_key(KeyEvent::new(KeyCode::Char('w'), KeyModifiers::CONTROL));
        assert!(app.confirming());
        app.on_key(key(KeyCode::Char('n')));
        assert_eq!(app.chats.len(), 1);
        assert!(app.chat_delete_confirm.is_none());

        app.on_key(KeyEvent::new(KeyCode::Char('w'), KeyModifiers::CONTROL));
        app.on_key(key(KeyCode::Char('y')));
        assert!(app.chats.is_empty());
        assert_eq!(app.notice, "Conversación eliminada");
        std::fs::remove_dir_all(&dir).ok();
    }
}
