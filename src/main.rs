mod agents;
mod app;
mod chat;
mod checkpoint;
mod clipboard;
mod daemon;
mod editor;
mod finder;
mod git;
mod highlight;
mod knowledge;
mod local_model;
mod lsp;
mod mcp;
mod parallel;
mod persist;
mod plugins;
mod pty;
mod remote;
mod review;
mod rules;
mod search;
mod theme;
mod tree;
mod ui;
mod validation;

use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crossterm::{
    cursor::SetCursorStyle,
    event::{
        self, DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
        Event, KeyEventKind, MouseButton, MouseEventKind,
    },
    execute,
    terminal::{disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen},
};
use ratatui::{backend::CrosstermBackend, Terminal};

use app::App;

type Term = Terminal<CrosstermBackend<io::Stdout>>;

fn restore_terminal() {
    let _ = disable_raw_mode();
    let _ = execute!(
        io::stdout(),
        SetCursorStyle::DefaultUserShape,
        DisableBracketedPaste,
        DisableMouseCapture,
        LeaveAlternateScreen
    );
}

const USAGE: &str = "zk-terminal — orquestador de agentes IA en terminal

Uso: zk-terminal [opciones] [directorio | archivo]

  --no-restore         no restaurar la sesión anterior (empieza limpio)
  --history [texto]    imprime el historial guardado (lo que escribiste en agentes y shells)
  --index [dir]        crea el mapa del proyecto (.zk/INDEX.md y la base vectorial)
  --search texto       busca fragmentos en ese mapa, sin abrir el IDE
  daemon start|status|stop [--all]  administra el daemon y las sesiones PTY
  remote HOST ...      administra sesiones PTY en otro equipo mediante SSH
  -V, --version        versión instalada
  -h, --help           esta ayuda

Tus datos se guardan en $ZK_DATA_DIR o ~/.local/share/zk-terminal/zk.db";

fn print_history(query: Option<&str>) -> io::Result<()> {
    match persist::history(&persist::default_db_path(), query, 200) {
        Ok(rows) if rows.is_empty() => println!("(sin historial)"),
        Ok(rows) => {
            for r in rows {
                let text = r.text.replace('\n', " ⏎ ");
                println!(
                    "{} | {} | {} | {}",
                    persist::format_ts(r.ts),
                    r.root,
                    r.title,
                    text
                );
            }
        }
        Err(e) => {
            eprintln!("no se pudo leer el historial: {e}");
            std::process::exit(1);
        }
    }
    Ok(())
}

fn main() -> io::Result<()> {
    let mut restore = true;
    let mut arg: Option<PathBuf> = None;
    let raw_args: Vec<String> = std::env::args().skip(1).collect();
    if let Some(command) = raw_args.first() {
        match command.as_str() {
            "daemon" => return daemon::run(&raw_args[1..]),
            "remote" => return daemon::remote(&raw_args[1..]),
            _ => {}
        }
    }
    let mut args = raw_args.into_iter();
    while let Some(a) = args.next() {
        match a.as_str() {
            "-h" | "--help" => {
                println!("{USAGE}");
                return Ok(());
            }
            "-V" | "--version" => {
                println!("zk-terminal {}", env!("CARGO_PKG_VERSION"));
                return Ok(());
            }
            "--no-restore" => restore = false,
            "--history" => {
                let rest: Vec<String> = args.collect();
                let q = rest.join(" ");
                return print_history(if q.is_empty() { None } else { Some(&q) });
            }
            "--index" => {
                let dir = args
                    .next()
                    .map(PathBuf::from)
                    .unwrap_or(std::env::current_dir()?);
                let root = if dir.is_dir() {
                    dir
                } else {
                    dir.parent().unwrap_or(Path::new(".")).to_path_buf()
                };
                match persist::Store::open(&root).and_then(|s| knowledge::refresh(&s, &root)) {
                    Ok(n) => println!(
                        "índice listo: {n} fragmentos en {} , .zk/INDEX.md y .zk/search.tsv",
                        persist::default_db_path().display()
                    ),
                    Err(e) => {
                        eprintln!("no se pudo indexar: {e}");
                        std::process::exit(1);
                    }
                }
                return Ok(());
            }
            "--search" => {
                let rest: Vec<String> = args.collect();
                let q = rest.join(" ");
                if q.is_empty() {
                    eprintln!("uso: zk-terminal --search texto");
                    std::process::exit(1);
                }
                if let Err(e) = knowledge::print_search(&std::env::current_dir()?, &q) {
                    eprintln!("no se pudo buscar: {e}");
                    std::process::exit(1);
                }
                return Ok(());
            }
            _ => arg = Some(PathBuf::from(a)),
        }
    }

    let (root, open) = match arg {
        Some(p) if p.is_file() => {
            let abs = std::fs::canonicalize(&p).unwrap_or(p);
            let root = abs
                .parent()
                .map(|d| d.to_path_buf())
                .unwrap_or_else(|| PathBuf::from("."));
            (root, Some(abs))
        }
        Some(p) if p.is_dir() => (std::fs::canonicalize(&p).unwrap_or(p), None),
        _ => (std::env::current_dir()?, None),
    };

    // Si la base de datos falla, la app sigue funcionando sin persistencia.
    let (store, store_err) = match persist::Store::open(&root) {
        Ok(s) => (Some(s), None),
        Err(e) => (None, Some(e)),
    };

    // Si algo revienta, deja la terminal usable antes de mostrar el error.
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        restore_terminal();
        default_hook(info);
    }));

    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(
        stdout,
        EnterAlternateScreen,
        EnableBracketedPaste,
        EnableMouseCapture
    )?;
    let mut terminal = Terminal::new(CrosstermBackend::new(stdout))?;

    let mut app = App::new(root, open, store, restore);
    app.start_index();
    if let Some(e) = store_err {
        app.notice = format!("sin persistencia: {e}");
    }
    let mut ws = Workspaces {
        apps: vec![app],
        active: 0,
    };
    let result = run(&mut terminal, &mut ws);
    for app in &mut ws.apps {
        app.finish();
    }

    restore_terminal();
    terminal.show_cursor()?;
    result
}

fn handle_event(app: &mut App, ev: Event) {
    match ev {
        Event::Key(key) if key.kind != KeyEventKind::Release => app.on_key(key),
        Event::Paste(text) => app.on_paste(&text),
        Event::Mouse(m) if m.kind == MouseEventKind::Down(MouseButton::Left) => {
            app.on_click(m.column, m.row)
        }
        Event::Mouse(m) if m.kind == MouseEventKind::Drag(MouseButton::Left) => {
            app.on_drag(m.column, m.row)
        }
        Event::Mouse(m) if m.kind == MouseEventKind::ScrollUp => app.on_wheel(m.column, m.row, 3),
        Event::Mouse(m) if m.kind == MouseEventKind::ScrollDown => {
            app.on_wheel(m.column, m.row, -3)
        }
        _ => {}
    }
}

/// Repos abiertos en esta ventana. Solo se dibuja el activo; los demás siguen
/// vivos (terminales, agentes, chats) y se puede volver con Alt+O.
struct Workspaces {
    apps: Vec<App>,
    active: usize,
}

impl Workspaces {
    fn switch(&mut self, target: PathBuf) {
        self.apps[self.active].persist_tick(true);
        if let Some(i) = self.apps.iter().position(|a| a.tree.root == target) {
            self.active = i;
        } else {
            let (store, err) = if cfg!(test) {
                (None, None)
            } else {
                match persist::Store::open(&target) {
                    Ok(s) => (Some(s), None),
                    Err(e) => (None, Some(e)),
                }
            };
            let mut app = App::new(target, None, store, true);
            app.start_index();
            if let Some(e) = err {
                app.notice = format!("sin persistencia: {e}");
            }
            self.apps.push(app);
            self.active = self.apps.len() - 1;
        }
        let n = self.apps.len();
        let app = &mut self.apps[self.active];
        let name = app
            .tree
            .root
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        if app.notice.is_empty() {
            app.notice = format!("Repo {name} · {n} abiertos · Alt+O para cambiar");
        }
    }

    /// Lo que el repo activo necesita saber de los demás.
    fn share(&mut self) {
        let roots: Vec<PathBuf> = self.apps.iter().map(|a| a.tree.root.clone()).collect();
        let alive: Vec<usize> = self.apps.iter().map(|a| a.sessions_alive()).collect();
        let others = alive.iter().sum::<usize>() - alive[self.active];
        let app = &mut self.apps[self.active];
        app.open_roots = roots;
        app.others_alive = others;
    }

    /// Mantiene al día los repos en segundo plano. Devuelve si hay que redibujar.
    fn tick_background(&mut self) {
        for (i, a) in self.apps.iter_mut().enumerate() {
            if i != self.active {
                a.terms.take_dirty();
                a.agents.take_dirty();
                a.poll_chat();
                a.poll_remote();
                a.lsp.poll();
                a.lsp.events.clear();
                a.persist_tick(false);
            }
        }
    }
}

fn run(terminal: &mut Term, ws: &mut Workspaces) -> io::Result<()> {
    let mut last_insert: Option<bool> = None;
    let mut last_overlay: Option<(usize, u16)> = None;
    let mut needs_draw = true;

    loop {
        ws.share();
        let app = &mut ws.apps[ws.active];
        if needs_draw {
            let sig = (ws.active, app.overlay_sig());
            if last_overlay != Some(sig) {
                terminal.clear()?;
                last_overlay = Some(sig);
            }
            terminal.draw(|frame| ui::draw(frame, app))?;
            needs_draw = false;

            // Cursor: barra en INSERT, bloque en el resto (como Vim).
            let insert = app.is_inserting();
            if last_insert != Some(insert) {
                let style = if insert {
                    SetCursorStyle::BlinkingBar
                } else {
                    SetCursorStyle::SteadyBlock
                };
                execute!(terminal.backend_mut(), style)?;
                last_insert = Some(insert);
            }
        }

        // Espera teclas, pero se despierta cada ~16 ms para pintar la salida de los PTY.
        if event::poll(Duration::from_millis(16))? {
            handle_event(app, event::read()?);
            // Vacía el resto de eventos pendientes antes de redibujar (pegados, ráfagas).
            while event::poll(Duration::ZERO)? {
                handle_event(app, event::read()?);
            }
            needs_draw = true;
        }

        // `|` (no `||`) para consumir las marcas de ambos grupos de PTY.
        if app.terms.take_dirty()
            | app.agents.take_dirty()
            | app.poll_chat()
            | app.poll_search()
            | app.poll_plugins()
            | app.poll_remote()
            | app.lsp_tick()
        {
            needs_draw = true;
        }

        if app.notice.is_empty() {
            if let Some(note) = app.take_kb_note() {
                app.notice = note;
                needs_draw = true;
            }
        }

        app.persist_tick(false);

        // Los avisos se ocultan solos a los 8 s (las confirmaciones esperan respuesta).
        if (!app.notice.is_empty() || !app.editor.message.is_empty())
            && !app.confirming()
            && &app.notice_seen.0
                == if app.notice.is_empty() {
                    &app.editor.message
                } else {
                    &app.notice
                }
            && app.notice_seen.1.elapsed() > Duration::from_secs(8)
        {
            app.notice.clear();
            app.editor.message.clear();
            needs_draw = true;
        }

        if app.should_quit {
            break;
        }
        if let Some(target) = app.switch_to.take() {
            ws.switch(target);
            needs_draw = true;
        }
        ws.tick_background();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    #[test]
    fn switching_repos_keeps_each_one_alive_with_its_state() {
        let base = std::env::temp_dir().join(format!("zk-ws-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (a, b) = (base.join("repo-a"), base.join("repo-b"));
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        std::fs::write(a.join("a.txt"), "uno\n").unwrap();
        let a = std::fs::canonicalize(&a).unwrap();
        let b = std::fs::canonicalize(&b).unwrap();
        let mut ws = Workspaces {
            apps: vec![App::new(a.clone(), Some(a.join("a.txt")), None, false)],
            active: 0,
        };
        // Editar en A sin guardar.
        ws.apps[0].on_key(KeyEvent::new(KeyCode::Char('X'), KeyModifiers::NONE));
        assert_eq!(ws.apps[0].editor.lines[0], "Xuno");

        // Alt+O con una ruta escrita cambia a B.
        ws.share();
        ws.apps[0].on_key(KeyEvent::new(KeyCode::Char('o'), KeyModifiers::ALT));
        assert!(ws.apps[0].picker.is_some());
        for c in b.to_string_lossy().chars() {
            ws.apps[0].on_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
        }
        ws.apps[0].on_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        let target = ws.apps[0].switch_to.take().expect("debe pedir el cambio");
        ws.switch(target);
        assert_eq!(ws.apps.len(), 2);
        assert_eq!(ws.apps[ws.active].tree.root, b);

        // Volver a A: es la misma instancia, con su edición sin guardar intacta.
        ws.switch(a.clone());
        assert_eq!(ws.active, 0);
        assert_eq!(ws.apps[0].editor.lines[0], "Xuno");
        ws.share();
        assert_eq!(ws.apps[0].open_roots, vec![a, b]);
        let _ = std::fs::remove_dir_all(&base);
    }
}
