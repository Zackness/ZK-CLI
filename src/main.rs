mod agents;
mod app;
mod editor;
mod highlight;
mod persist;
mod pty;
mod theme;
mod tree;
mod ui;

use std::io;
use std::path::PathBuf;
use std::time::Duration;

use crossterm::{
    cursor::SetCursorStyle,
    event::{self, DisableBracketedPaste, EnableBracketedPaste, Event, KeyEventKind},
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
        LeaveAlternateScreen
    );
}

const USAGE: &str = "zk-terminal — orquestador de agentes IA en terminal

Uso: zk-terminal [opciones] [directorio | archivo]

  --no-restore         no restaurar la sesión anterior (empieza limpio)
  --history [texto]    imprime el historial guardado (lo que escribiste en agentes y shells)
  -h, --help           esta ayuda

Tus datos se guardan en $ZK_DATA_DIR o ~/.local/share/zk-terminal/zk.db";

fn print_history(query: Option<&str>) -> io::Result<()> {
    match persist::history(&persist::default_db_path(), query, 200) {
        Ok(rows) if rows.is_empty() => println!("(sin historial)"),
        Ok(rows) => {
            for r in rows {
                let text = r.text.replace('\n', " ⏎ ");
                println!("{} | {} | {} | {}", persist::format_ts(r.ts), r.root, r.title, text);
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
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "-h" | "--help" => {
                println!("{USAGE}");
                return Ok(());
            }
            "--no-restore" => restore = false,
            "--history" => {
                let rest: Vec<String> = args.collect();
                let q = rest.join(" ");
                return print_history(if q.is_empty() { None } else { Some(&q) });
            }
            _ => arg = Some(PathBuf::from(a)),
        }
    }

    let (root, open) = match arg {
        Some(p) if p.is_file() => {
            let abs = std::fs::canonicalize(&p).unwrap_or(p);
            let root = abs.parent().map(|d| d.to_path_buf()).unwrap_or_else(|| PathBuf::from("."));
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
    execute!(stdout, EnterAlternateScreen, EnableBracketedPaste)?;
    let mut terminal = Terminal::new(CrosstermBackend::new(stdout))?;

    let mut app = App::new(root, open, store, restore);
    if let Some(e) = store_err {
        app.notice = format!("sin persistencia: {e}");
    }
    let result = run(&mut terminal, &mut app);
    app.finish();

    restore_terminal();
    terminal.show_cursor()?;
    result
}

fn handle_event(app: &mut App, ev: Event) {
    match ev {
        Event::Key(key) if key.kind != KeyEventKind::Release => app.on_key(key),
        Event::Paste(text) => app.on_paste(&text),
        _ => {}
    }
}

fn run(terminal: &mut Term, app: &mut App) -> io::Result<()> {
    let mut last_insert: Option<bool> = None;
    let mut needs_draw = true;

    loop {
        if needs_draw {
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
        if app.terms.take_dirty() | app.agents.take_dirty() {
            needs_draw = true;
        }

        app.persist_tick(false);

        if app.should_quit {
            break;
        }
    }
    Ok(())
}
