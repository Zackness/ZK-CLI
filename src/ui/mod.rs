use ratatui::{
    layout::{Alignment, Constraint, Direction, Layout, Position, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, Padding, Paragraph, Wrap},
    Frame,
};

use crate::agents::PRESETS;
use crate::app::{App, Panel};
use crate::editor::{Cell, Mode};
use crate::theme::Theme;

const CURRENT_LINE_BG: Color = Color::Rgb(34, 40, 49);

pub fn draw(frame: &mut Frame, app: &mut App) {
    let root = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1), // título
            Constraint::Min(3),    // cuerpo
            Constraint::Length(1), // status
        ])
        .split(frame.area());

    draw_title(frame, root[0], app);
    draw_body(frame, root[1], app);
    draw_status(frame, root[2], app);

    if let Some(sel) = app.launcher {
        draw_launcher(frame, frame.area(), sel);
    }
    if app.show_help {
        draw_help_modal(frame, frame.area());
    }
}

fn draw_title(frame: &mut Frame, area: Rect, app: &App) {
    let root_name = app
        .tree
        .root
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| app.tree.root.display().to_string());

    let line = Line::from(vec![
        Span::styled(" zk ", Theme::title_bar()),
        Span::styled(
            "terminal",
            Style::default().fg(Theme::FG_BRIGHT).bg(Theme::BAR_BG),
        ),
        Span::styled("  ·  ", Theme::status_bar()),
        Span::styled(root_name, Theme::status_bar()),
        Span::styled("  ·  ", Theme::status_bar()),
        Span::styled("F1", Theme::status_key()),
        Span::styled(" ayuda  ", Theme::status_bar()),
        Span::styled("ocultar/mostrar:  ", Theme::status_bar()),
        Span::styled("F2", Theme::status_key()),
        Span::styled(format!(" agentes{}  ", mark(app, Panel::Agents)), Theme::status_bar()),
        Span::styled("F3", Theme::status_key()),
        Span::styled(format!(" editor{}  ", mark(app, Panel::Editor)), Theme::status_bar()),
        Span::styled("F4", Theme::status_key()),
        Span::styled(format!(" archivos{}  ", mark(app, Panel::Files)), Theme::status_bar()),
        Span::styled("F5", Theme::status_key()),
        Span::styled(format!(" terminal{}  ", mark(app, Panel::Terminal)), Theme::status_bar()),
        Span::styled(
            if app.zoom { " ZOOM (^B z) " } else { "" },
            Style::default()
                .fg(Theme::WARN)
                .bg(Theme::BAR_BG)
                .add_modifier(Modifier::BOLD),
        ),
    ]);

    frame.render_widget(
        Paragraph::new(line)
            .style(Theme::status_bar())
            .alignment(Alignment::Left),
        area,
    );
}

/// Marca ✓ si el panel está visible, ✗ si está oculto.
fn mark(app: &App, p: Panel) -> &'static str {
    if app.is_shown(p) {
        ""
    } else {
        " (oculto)"
    }
}

fn draw_body(frame: &mut Frame, area: Rect, app: &mut App) {
    // Agentes IA (izq) | Editor arriba + Terminal abajo (centro) | Archivos (der).
    // Solo se dibujan los paneles visibles y el espacio se reparte entre ellos.
    let panels = app.laid_out();
    let has = |p: Panel| panels.contains(&p);
    let has_center = has(Panel::Editor) || has(Panel::Terminal);

    let mut cols: Vec<(&str, Constraint)> = Vec::new();
    if has(Panel::Agents) {
        cols.push(("agents", Constraint::Fill(30)));
    }
    if has_center {
        cols.push(("center", Constraint::Fill(50)));
    }
    if has(Panel::Files) {
        cols.push(("files", Constraint::Fill(20)));
    }

    let rects = Layout::default()
        .direction(Direction::Horizontal)
        .constraints(cols.iter().map(|(_, c)| *c).collect::<Vec<_>>())
        .split(area);

    for ((kind, _), rect) in cols.iter().zip(rects.iter()) {
        match *kind {
            "agents" => draw_pty(frame, *rect, app, Panel::Agents),
            "files" => draw_files(frame, *rect, app),
            _ => {
                // Centro: editor arriba, terminal abajo (como VS Code / Cursor).
                match (has(Panel::Editor), has(Panel::Terminal)) {
                    (true, true) => {
                        let rows = Layout::default()
                            .direction(Direction::Vertical)
                            .constraints([Constraint::Fill(62), Constraint::Fill(38)])
                            .split(*rect);
                        draw_editor(frame, rows[0], app);
                        draw_pty(frame, rows[1], app, Panel::Terminal);
                    }
                    (true, false) => draw_editor(frame, *rect, app),
                    (false, true) => draw_pty(frame, *rect, app, Panel::Terminal),
                    (false, false) => {}
                }
            }
        }
    }
}

fn panel_block<'a>(title: Line<'a>, active: bool) -> Block<'a> {
    Block::default()
        .title(title)
        .title_alignment(Alignment::Left)
        .borders(Borders::ALL)
        .border_style(if active {
            Theme::border_active()
        } else {
            Theme::border_inactive()
        })
        .padding(Padding::horizontal(1))
}

fn bare_block<'a>(title: Line<'a>, active: bool) -> Block<'a> {
    panel_block(title, active).padding(Padding::ZERO)
}

fn title_line(shortcut: char, label: &str, active: bool) -> Line<'static> {
    let sc_style = if active {
        Style::default()
            .fg(Theme::BAR_BG)
            .bg(Theme::ACCENT)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(Theme::FG_DIM)
    };
    let label_style = if active {
        Theme::title_active()
    } else {
        Theme::title_inactive()
    };

    Line::from(vec![
        Span::raw(" "),
        Span::styled(format!(" {shortcut} "), sc_style),
        Span::styled(format!(" {label} "), label_style),
    ])
}

// ----------------------------------------------------------------- terminal

fn vt_color(c: vt100::Color) -> Color {
    match c {
        vt100::Color::Default => Color::Reset,
        vt100::Color::Idx(i) => Color::Indexed(i),
        vt100::Color::Rgb(r, g, b) => Color::Rgb(r, g, b),
    }
}

fn cell_style(cell: &vt100::Cell) -> Style {
    let mut st = Style::default()
        .fg(vt_color(cell.fgcolor()))
        .bg(vt_color(cell.bgcolor()));
    if cell.bold() {
        st = st.add_modifier(Modifier::BOLD);
    }
    if cell.italic() {
        st = st.add_modifier(Modifier::ITALIC);
    }
    if cell.underline() {
        st = st.add_modifier(Modifier::UNDERLINED);
    }
    if cell.inverse() {
        st = st.add_modifier(Modifier::REVERSED);
    }
    st
}

/// Convierte la pantalla del emulador en líneas de ratatui.
fn screen_lines(screen: &vt100::Screen, rows: u16, cols: u16) -> Vec<Line<'static>> {
    let mut lines = Vec::with_capacity(rows as usize);
    for r in 0..rows {
        let mut spans: Vec<Span<'static>> = Vec::new();
        let mut buf = String::new();
        let mut cur: Option<Style> = None;
        for c in 0..cols {
            let Some(cell) = screen.cell(r, c) else {
                continue;
            };
            if cell.is_wide_continuation() {
                continue;
            }
            let st = cell_style(cell);
            if cur != Some(st) {
                if let Some(prev) = cur {
                    spans.push(Span::styled(std::mem::take(&mut buf), prev));
                }
                cur = Some(st);
            }
            let text = cell.contents();
            if text.is_empty() {
                buf.push(' ');
            } else {
                buf.push_str(&text);
            }
        }
        if let Some(prev) = cur {
            spans.push(Span::styled(buf, prev));
        }
        lines.push(Line::from(spans));
    }
    lines
}

fn draw_pty(frame: &mut Frame, area: Rect, app: &mut App, which: Panel) {
    let active = app.active_panel == which;
    let is_agents = which == Panel::Agents;
    let count = app.pty(which).sessions.len();
    let (chip, base) = if is_agents {
        ('1', "Agentes IA")
    } else {
        ('4', "Terminal")
    };
    let label = if count > 1 {
        format!("{base} · {count}")
    } else {
        base.to_string()
    };
    let block = bare_block(title_line(chip, &label, active), active);
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.width < 4 || inner.height < 3 {
        return;
    }

    let show_help = app.show_help;
    let leader = app.leader;
    let launcher_open = app.launcher.is_some();

    // Fila de pestañas.
    let tab_area = Rect::new(inner.x, inner.y, inner.width, 1);
    let body = Rect::new(inner.x, inner.y + 1, inner.width, inner.height - 1);

    let terms = app.pty_mut(which);
    let mut tabs: Vec<Span<'static>> = Vec::new();
    if terms.sessions.is_empty() {
        tabs.push(Span::styled(
            if is_agents { " sin agentes " } else { " sin terminales " },
            Theme::muted(),
        ));
    }
    for (i, s) in terms.sessions.iter().enumerate() {
        let is_cur = i == terms.active;
        let mark = if s.exited() { " ✗" } else { "" };
        let text = format!(" {}:{}{} ", i + 1, s.title, mark);
        let st = if is_cur && active {
            Style::default()
                .fg(Theme::BAR_BG)
                .bg(Theme::ACCENT)
                .add_modifier(Modifier::BOLD)
        } else if is_cur {
            Style::default()
                .fg(Theme::FG_BRIGHT)
                .bg(CURRENT_LINE_BG)
                .add_modifier(Modifier::BOLD)
        } else {
            Theme::muted()
        };
        tabs.push(Span::styled(text, st));
        tabs.push(Span::raw(" "));
    }
    tabs.push(Span::styled(
        if is_agents { " ^B a nuevo agente " } else { " ^B t nueva " },
        Theme::muted(),
    ));
    frame.render_widget(Paragraph::new(Line::from(tabs)), tab_area);

    // Cuerpo: pantalla del PTY.
    terms.size = (body.height, body.width);

    if terms.sessions.is_empty() {
        let mut msg = vec![Line::from("")];
        if is_agents {
            msg.push(Line::from(Span::styled(
                "  Agentes IA en pestañas (cada uno en su PTY)",
                Theme::body(),
            )));
            msg.push(Line::from(""));
            for (i, p) in PRESETS.iter().enumerate() {
                msg.push(Line::from(vec![
                    Span::styled(format!("  {} ", i + 1), Theme::title_active()),
                    Span::styled(format!("{:<12}", p.name), Theme::body()),
                    Span::styled(p.desc, Theme::muted()),
                ]));
            }
            msg.push(Line::from(""));
            msg.push(Line::from(vec![
                Span::styled("  Enter", Theme::title_active()),
                Span::styled(" o ", Theme::muted()),
                Span::styled("Ctrl+B a", Theme::title_active()),
                Span::styled("  elegir agente", Theme::muted()),
            ]));
        } else {
            msg.push(Line::from(Span::styled("  No hay terminales abiertas.", Theme::body())));
            msg.push(Line::from(""));
            msg.push(Line::from(vec![
                Span::styled("  Enter", Theme::title_active()),
                Span::styled(" o ", Theme::muted()),
                Span::styled("Ctrl+B t", Theme::title_active()),
                Span::styled("  nueva terminal", Theme::muted()),
            ]));
        }
        frame.render_widget(Paragraph::new(msg), body);
        return;
    }

    let show_cursor = active && !show_help && !leader && !launcher_open;
    let idx = terms.active;
    let session = &mut terms.sessions[idx];
    session.resize(body.height, body.width);
    let exited = session.exited();
    let (mut lines, cursor, hidden_cursor, scrolled) = session.with_screen(|screen| {
        (
            screen_lines(screen, body.height, body.width),
            screen.cursor_position(),
            screen.hide_cursor(),
            screen.scrollback() > 0,
        )
    });

    let warn_bar = Style::default()
        .fg(Theme::BAR_BG)
        .bg(Theme::WARN)
        .add_modifier(Modifier::BOLD);
    if exited {
        if let Some(last) = lines.last_mut() {
            *last = Line::from(Span::styled(
                " [proceso terminado — Enter cierra la pestaña] ",
                warn_bar,
            ));
        }
    } else if scrolled {
        if let Some(first) = lines.first_mut() {
            *first = Line::from(Span::styled(
                " ↑ historial (Shift+PgDn para volver) ",
                warn_bar,
            ));
        }
    }
    frame.render_widget(Paragraph::new(lines), body);

    if show_cursor && !hidden_cursor && !scrolled && !exited {
        let (row, col) = cursor;
        if row < body.height && col < body.width {
            frame.set_cursor_position(Position::new(body.x + col, body.y + row));
        }
    }
}

fn draw_launcher(frame: &mut Frame, area: Rect, sel: usize) {
    let width = area.width.clamp(30, 62);
    let height = (PRESETS.len() as u16 + 6).min(area.height);
    let x = area.x + (area.width.saturating_sub(width)) / 2;
    let y = area.y + (area.height.saturating_sub(height)) / 2;
    let rect = Rect::new(x, y, width.min(area.width), height);

    frame.render_widget(Clear, rect);
    let block = Block::default()
        .title(Line::from(vec![Span::styled(
            " nuevo agente ",
            Theme::title_active(),
        )]))
        .borders(Borders::ALL)
        .border_style(Theme::border_active())
        .padding(Padding::uniform(1));

    let mut lines: Vec<Line> = Vec::new();
    for (i, p) in PRESETS.iter().enumerate() {
        let selected = i == sel;
        let style = if selected {
            Theme::selected()
        } else {
            Theme::body()
        };
        let marker = if selected { "›" } else { " " };
        lines.push(Line::from(vec![
            Span::styled(format!("{marker} {} ", i + 1), style),
            Span::styled(format!("{:<12}", p.name), style),
            Span::styled(p.desc, Theme::muted()),
        ]));
    }
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        "↑↓ elegir · Enter lanzar · 1-5 directo · Esc cancelar",
        Theme::muted(),
    )));

    frame.render_widget(Paragraph::new(lines).block(block), rect);
}

// ------------------------------------------------------------------- editor

fn clip_cells(cells: &[Cell], scroll_x: usize, width: usize, bg: Option<Color>) -> Vec<Span<'static>> {
    let mut spans: Vec<Span<'static>> = Vec::new();
    let mut buf = String::new();
    let mut cur_style: Option<Style> = None;
    let mut col = 0usize;
    let mut shown = 0usize;

    for cell in cells {
        if col < scroll_x {
            col += cell.width;
            continue;
        }
        if shown + cell.width > width {
            break;
        }
        let mut st = cell.style;
        if let Some(bg) = bg {
            st = st.bg(bg);
        }
        if cur_style != Some(st) {
            if let Some(prev) = cur_style {
                spans.push(Span::styled(std::mem::take(&mut buf), prev));
            }
            cur_style = Some(st);
        }
        buf.push(cell.ch);
        col += cell.width;
        shown += cell.width;
    }
    if let Some(prev) = cur_style {
        spans.push(Span::styled(buf, prev));
    }
    if let Some(bg) = bg {
        if shown < width {
            spans.push(Span::styled(
                " ".repeat(width - shown),
                Style::default().bg(bg),
            ));
        }
    }
    spans
}

fn draw_editor(frame: &mut Frame, area: Rect, app: &mut App) {
    let active = app.active_panel == Panel::Editor;
    let title = title_line('2', &format!("Editor · {}", app.editor.title()), active);
    let block = panel_block(title, active);
    let inner = block.inner(area);
    frame.render_widget(block, area);

    if inner.width < 10 || inner.height < 1 {
        return;
    }

    let show_cursor = active && !app.show_help;
    let ed = &mut app.editor;

    let digits = ed.lines.len().to_string().len().max(3);
    let gutter_w = digits + 3; // "NNN │ "
    let text_w = (inner.width as usize).saturating_sub(gutter_w).max(1);
    let h = inner.height as usize;

    ed.ensure_visible(h, text_w);
    ed.prepare(h);

    let mut lines: Vec<Line> = Vec::with_capacity(h);
    for row in 0..h {
        let idx = ed.scroll_y + row;
        if idx >= ed.lines.len() {
            lines.push(Line::from(Span::styled("~", Theme::muted())));
            continue;
        }
        let is_cur = idx == ed.cy;
        let num_style = if is_cur {
            Style::default()
                .fg(Theme::ACCENT)
                .add_modifier(Modifier::BOLD)
        } else {
            Theme::muted()
        };

        let mut spans = vec![
            Span::styled(format!("{:>digits$} ", idx + 1), num_style),
            Span::styled("│ ", Theme::muted()),
        ];

        let cells = ed.line_cells(idx, Style::default().fg(Theme::FG_BRIGHT));
        let bg = if is_cur { Some(CURRENT_LINE_BG) } else { None };
        spans.extend(clip_cells(&cells, ed.scroll_x, text_w, bg));
        lines.push(Line::from(spans));
    }
    frame.render_widget(Paragraph::new(lines), inner);

    if show_cursor {
        let col = ed.cursor_display_col().saturating_sub(ed.scroll_x);
        let x = inner.x + gutter_w as u16 + col.min(text_w) as u16;
        let y = inner.y + (ed.cy - ed.scroll_y) as u16;
        if x < inner.x + inner.width && y < inner.y + inner.height {
            frame.set_cursor_position(Position::new(x, y));
        }
    }
}

// ----------------------------------------------------------------- archivos

fn draw_files(frame: &mut Frame, area: Rect, app: &mut App) {
    let active = app.active_panel == Panel::Files;
    let block = panel_block(title_line('3', "Archivos", active), active);
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.height < 2 {
        return;
    }

    let root_name = app
        .tree
        .root
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "/".into());
    let header = Line::from(Span::styled(format!("{root_name}/"), Theme::muted()));

    let list_h = inner.height as usize - 1;
    app.tree.ensure_visible(list_h);

    let current_path = app.editor.path.clone();
    let mut lines: Vec<Line> = vec![header];

    for (i, entry) in app
        .tree
        .entries
        .iter()
        .enumerate()
        .skip(app.tree.scroll)
        .take(list_h)
    {
        let selected = i == app.tree.selected;
        let is_open_file = current_path.as_deref() == Some(entry.path.as_path());
        let indent = "  ".repeat(entry.depth);
        let icon = if entry.is_dir {
            if app.tree.is_expanded(&entry.path) {
                "▾"
            } else {
                "▸"
            }
        } else {
            " "
        };
        let suffix = if entry.is_dir { "/" } else { "" };

        let style = if selected && active {
            Theme::selected()
        } else if selected {
            Style::default()
                .fg(Theme::FG_BRIGHT)
                .add_modifier(Modifier::BOLD)
        } else if entry.is_dir {
            Style::default().fg(Theme::ACCENT)
        } else if is_open_file {
            Style::default().fg(Theme::OK)
        } else {
            Theme::body()
        };
        let prefix = if selected { "›" } else { " " };

        lines.push(Line::from(vec![Span::styled(
            format!("{prefix}{indent}{icon} {}{suffix}", entry.name),
            style,
        )]));
    }

    frame.render_widget(Paragraph::new(lines), inner);
}

// ------------------------------------------------------------------- estado

fn draw_status(frame: &mut Frame, area: Rect, app: &App) {
    let ed = &app.editor;
    let editing_panel = app.active_panel == Panel::Editor;

    let (chip_text, chip_bg) = if app.show_help {
        (" AYUDA ".to_string(), Theme::ACCENT)
    } else if app.leader {
        (" NAV ".to_string(), Theme::WARN)
    } else if editing_panel {
        match ed.mode {
            Mode::Normal => (" NORMAL ".to_string(), Theme::ACCENT),
            Mode::Insert => (" INSERT ".to_string(), Theme::OK),
        }
    } else {
        (format!(" {} ", app.active_panel.label()), Theme::ACCENT)
    };

    let mut spans = vec![Span::styled(
        chip_text,
        Style::default()
            .fg(Theme::BAR_BG)
            .bg(chip_bg)
            .add_modifier(Modifier::BOLD),
    )];

    let key = Theme::status_key();
    let txt = Theme::status_bar();
    let hint = |spans: &mut Vec<Span<'static>>, k: &str, t: &str| {
        spans.push(Span::styled(format!(" {k}"), key));
        spans.push(Span::styled(format!(" {t} "), txt));
    };

    let msg = if !app.notice.is_empty() {
        app.notice.as_str()
    } else {
        ed.message.as_str()
    };
    if !msg.is_empty() {
        spans.push(Span::styled(
            format!("  {msg}  "),
            Style::default()
                .fg(Theme::WARN)
                .bg(Theme::BAR_BG)
                .add_modifier(Modifier::BOLD),
        ));
    }

    spans.push(Span::styled(" │", txt));
    if app.show_help {
        hint(&mut spans, "Esc", "cerrar");
    } else if app.leader {
        hint(&mut spans, "Tab/hjkl", "mover");
        hint(&mut spans, "n/p", "pestaña");
        hint(&mut spans, "1-4", "ir a panel");
        hint(&mut spans, "a", "agente");
        hint(&mut spans, "t", "terminal");
        hint(&mut spans, "x", "cerrar");
        hint(&mut spans, "z", "zoom");
        hint(&mut spans, "Esc", "salir del modo");
    } else {
        match app.active_panel {
            Panel::Editor => match ed.mode {
                Mode::Normal => {
                    hint(&mut spans, "i", "editar");
                    hint(&mut spans, "hjkl", "mover");
                    hint(&mut spans, "dd", "borrar línea");
                    hint(&mut spans, "u", "deshacer");
                    hint(&mut spans, "^S", "guardar");
                    hint(&mut spans, "Tab", "panel");
                }
                Mode::Insert => {
                    hint(&mut spans, "Esc", "modo normal");
                    hint(&mut spans, "^S", "guardar");
                }
            },
            Panel::Files => {
                hint(&mut spans, "j/k", "mover");
                hint(&mut spans, "Enter", "abrir");
                hint(&mut spans, "h/l", "plegar");
                hint(&mut spans, "q", "salir");
            }
            Panel::Agents => {
                hint(&mut spans, "Alt+hjkl", "mover panel");
                hint(&mut spans, "Alt+n/p", "pestaña");
                hint(&mut spans, "^B", "navegar");
                hint(&mut spans, "^B a", "nuevo agente");
            }
            Panel::Terminal => {
                hint(&mut spans, "Alt+hjkl", "mover panel");
                hint(&mut spans, "Alt+n/p", "pestaña");
                hint(&mut spans, "^B", "navegar");
                hint(&mut spans, "^B t", "nueva");
            }
        }
    }

    // Derecha: lenguaje + posición (solo con el editor enfocado).
    let right = if editing_panel {
        format!(" {}  Ln {}, Col {} ", ed.lang_name(), ed.cy + 1, ed.cx + 1)
    } else {
        String::new()
    };
    let left_w: usize = spans.iter().map(|s| s.content.chars().count()).sum();
    let total = area.width as usize;
    if left_w + right.chars().count() < total {
        let pad = total - left_w - right.chars().count();
        spans.push(Span::styled(" ".repeat(pad), txt));
        spans.push(Span::styled(
            right,
            Style::default().fg(Theme::ACCENT_ALT).bg(Theme::BAR_BG),
        ));
    }

    frame.render_widget(Paragraph::new(Line::from(spans)).style(txt), area);
}

fn draw_help_modal(frame: &mut Frame, area: Rect) {
    let width = area.width.clamp(40, 70);
    let height = area.height.clamp(12, 36);
    let x = area.x + (area.width.saturating_sub(width)) / 2;
    let y = area.y + (area.height.saturating_sub(height)) / 2;
    let rect = Rect::new(x, y, width.min(area.width), height.min(area.height));

    frame.render_widget(Clear, rect);

    let block = Block::default()
        .title(Line::from(vec![Span::styled(" ayuda ", Theme::title_active())]))
        .borders(Borders::ALL)
        .border_style(Theme::border_active())
        .padding(Padding::uniform(1));

    let h = |t: &'static str| Line::from(Span::styled(t, Theme::title_active()));

    let body = Paragraph::new(vec![
        h("Moverse entre paneles (funciona SIEMPRE, también en terminal)"),
        Line::from("  Alt+h/j/k/l   izquierda / abajo / arriba / derecha"),
        Line::from("  Alt+1..4      agentes · editor · archivos · terminal"),
        Line::from("  Alt+n / Alt+p pestaña siguiente / anterior   Alt+z zoom"),
        Line::from("  Sin terminal activa: Tab / Shift+Tab, 1-4, ocultar con F2-F5"),
        Line::from(""),
        h("Modo navegación: Ctrl+B (se queda activo)"),
        Line::from("  Tab / Shift+Tab / h j k l / flechas   moverse entre paneles"),
        Line::from("  n / p   pestañas      1-4   ir a panel (y sale)"),
        Line::from("  a nuevo agente   t nueva terminal   x cerrar   z zoom"),
        Line::from("  PgUp / PgDn historial     Esc o Enter  salir del modo"),
        Line::from("  F2 agentes · F3 editor · F4 archivos · F5 terminal (ocultar)"),
        Line::from("  Ctrl+C va al proceso (para parar `npm run dev`)"),
        Line::from("  Ctrl+S guardar   Ctrl+Q salir"),
        Line::from(""),
        h("Archivos (panel 3)"),
        Line::from("  j/k ↑↓  mover    Enter/l  abrir o desplegar"),
        Line::from("  h       plegar / ir al padre    r  refrescar"),
        Line::from(""),
        h("Editor · modo NORMAL"),
        Line::from("  i a I A o O   entrar a INSERT (escribir)"),
        Line::from("  h j k l  w b  0 ^ $  gg G   moverse"),
        Line::from("  x  dd  yy  p P   borrar / copiar / pegar línea"),
        Line::from("  u  Ctrl+R        deshacer / rehacer"),
        Line::from("  Ctrl+D / Ctrl+U  media página"),
        Line::from(""),
        h("Editor · modo INSERT"),
        Line::from("  Esc  volver a NORMAL    Tab  4 espacios"),
        Line::from("  Shift+Tab  quitar sangría"),
        Line::from(""),
        Line::from(Span::styled("Esc / q / ?  cerrar", Theme::muted())),
    ])
    .block(block)
    .wrap(Wrap { trim: false });

    frame.render_widget(body, rect);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::{KeyEvent, KeyEventKind, KeyEventState, KeyModifiers};
    use crossterm::event::KeyCode;
    use ratatui::{backend::TestBackend, Terminal};

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent {
            code,
            modifiers: KeyModifiers::NONE,
            kind: KeyEventKind::Press,
            state: KeyEventState::NONE,
        }
    }

    fn screen(app: &mut App) -> String {
        let mut t = Terminal::new(TestBackend::new(140, 30)).unwrap();
        t.draw(|f| draw(f, app)).unwrap();
        let buf = t.backend().buffer().clone();
        (0..buf.area.height)
            .map(|y| (0..buf.area.width).map(|x| buf[(x, y)].symbol().to_string()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn new_app() -> App {
        App::new(std::env::temp_dir(), None, None, false)
    }

    #[test]
    fn hide_and_show_panels_changes_layout() {
        let mut app = new_app();
        let full = screen(&mut app);
        assert!(full.contains("Editor") && full.contains("Archivos") && full.contains("Terminal"));

        app.on_key(key(KeyCode::F(3))); // oculta editor
        let s = screen(&mut app);
        assert!(!s.contains("Editor ·"), "el editor debería estar oculto");
        assert!(s.contains("editor (oculto)"));
        assert!(s.contains("Archivos"));

        app.on_key(key(KeyCode::F(4))); // oculta archivos
        app.on_key(key(KeyCode::F(2))); // oculta agentes
        app.on_key(key(KeyCode::F(5))); // oculta terminal: no debe dejar 0 paneles
        assert_eq!(app.laid_out().len(), 1, "siempre queda un panel visible");
        assert!(app.notice.contains("último panel"));

        app.on_key(key(KeyCode::F(3))); // muestra editor otra vez
        assert!(screen(&mut app).contains("Editor ·"));
    }

    #[test]
    fn zoom_shows_only_active_panel() {
        let mut app = new_app();
        app.focus(crate::app::Panel::Files);
        app.on_key(KeyEvent {
            code: KeyCode::Char('b'),
            modifiers: KeyModifiers::CONTROL,
            kind: KeyEventKind::Press,
            state: KeyEventState::NONE,
        });
        app.on_key(key(KeyCode::Char('z')));
        assert_eq!(app.laid_out(), vec![crate::app::Panel::Files]);
        let s = screen(&mut app);
        assert!(s.contains("ZOOM") && !s.contains("Editor ·"));
    }

    fn ctrl(c: char) -> KeyEvent {
        KeyEvent {
            code: KeyCode::Char(c),
            modifiers: KeyModifiers::CONTROL,
            kind: KeyEventKind::Press,
            state: KeyEventState::NONE,
        }
    }

    fn find(screen: &str, needle: &str) -> Option<(usize, usize)> {
        screen
            .lines()
            .enumerate()
            .find_map(|(y, l)| l.find(needle).map(|b| (y, l[..b].chars().count())))
    }

    #[test]
    fn terminal_is_below_editor_and_agents_on_the_left() {
        let mut app = new_app();
        app.focus(crate::app::Panel::Terminal);
        let s = screen(&mut app);
        let agents = find(&s, "Agentes IA").expect("panel de agentes");
        let editor = find(&s, "Editor ·").expect("panel del editor");
        let term = find(&s, "Terminal").expect("panel de terminal");
        let files = find(&s, "Archivos").expect("panel de archivos");
        assert!(agents.1 < editor.1, "agentes a la izquierda del editor");
        assert!(editor.1 < files.1, "archivos a la derecha");
        assert!(term.0 > editor.0, "la terminal está debajo del editor");
        assert!(term.1 >= editor.1 - 2 && term.1 <= editor.1 + 2, "misma columna que el editor");
    }

    #[test]
    fn hiding_terminal_gives_editor_full_height() {
        let mut app = new_app();
        let before = screen(&mut app);
        assert!(before.contains("Terminal"));
        app.on_key(key(KeyCode::F(5)));
        let after = screen(&mut app);
        assert!(!after.contains("Terminal ·") && !after.contains("1:zsh"));
        let rows = |s: &str| s.lines().filter(|l| l.contains("~")).count();
        assert!(rows(&after) > rows(&before), "el editor gana altura");
    }

    #[test]
    fn launcher_starts_agent_in_its_own_pty() {
        let mut app = new_app();
        app.on_key(ctrl('b'));
        app.on_key(key(KeyCode::Char('a'))); // abre selector
        assert!(app.launcher.is_some());
        assert!(screen(&mut app).contains("nuevo agente"));
        app.on_key(key(KeyCode::Enter)); // Claude Code (primer preset)
        assert!(app.launcher.is_none());
        assert_eq!(app.agents.sessions.len(), 1);
        assert_eq!(app.active_panel, crate::app::Panel::Agents);
        assert!(app.agents.sessions[0].title.starts_with("claude"));
        screen(&mut app); // dimensiona el PTY
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            let text = app.agents.sessions[0].with_screen(|s| s.contents());
            if text.contains("claude") {
                break;
            }
            assert!(std::time::Instant::now() < deadline, "el comando no llegó al PTY: {text:?}");
            std::thread::sleep(std::time::Duration::from_millis(30));
        }
        // La terminal de abajo es independiente de los agentes.
        assert_eq!(app.terms.sessions.len(), 0);
    }

    #[test]
    fn empty_agents_panel_shows_menu_and_digit_launches() {
        let mut app = new_app();
        app.focus(crate::app::Panel::Agents);
        let s = screen(&mut app);
        assert!(s.contains("Claude Code") && s.contains("Codex") && s.contains("Gemini CLI") && s.contains("Junie"));
        app.on_key(key(KeyCode::Char('2'))); // Codex
        assert_eq!(app.agents.sessions.len(), 1);
        assert!(app.agents.sessions[0].title.starts_with("codex"));
    }

    fn alt(c: char) -> KeyEvent {
        KeyEvent {
            code: KeyCode::Char(c),
            modifiers: KeyModifiers::ALT,
            kind: KeyEventKind::Press,
            state: KeyEventState::NONE,
        }
    }

    #[test]
    fn alt_keys_move_between_panels_even_from_inside_a_terminal() {
        use crate::app::Panel::*;
        let mut app = new_app();
        app.focus(Terminal); // abre un shell y el foco queda dentro del PTY
        assert_eq!(app.active_panel, Terminal);

        app.on_key(alt('k'));
        assert_eq!(app.active_panel, Editor, "Alt+k: arriba (terminal → editor)");
        app.on_key(alt('j'));
        assert_eq!(app.active_panel, Terminal, "Alt+j: abajo");
        app.on_key(alt('h'));
        assert_eq!(app.active_panel, Agents, "Alt+h: izquierda");
        app.on_key(alt('l'));
        assert_eq!(app.active_panel, Terminal, "Alt+l vuelve al último panel del centro");
        app.on_key(alt('l'));
        assert_eq!(app.active_panel, Files, "Alt+l: derecha");
        app.on_key(alt('h'));
        assert_eq!(app.active_panel, Terminal);

        for (c, p) in [('1', Agents), ('2', Editor), ('3', Files), ('4', Terminal)] {
            app.on_key(alt(c));
            assert_eq!(app.active_panel, p, "Alt+{c}");
        }
    }

    #[test]
    fn alt_keys_are_not_typed_into_the_pty() {
        let mut app = new_app();
        app.focus(crate::app::Panel::Terminal);
        screen(&mut app);
        app.on_key(alt('h')); // sale hacia agentes, no escribe "h" en el shell
        app.on_key(alt('4'));
        std::thread::sleep(std::time::Duration::from_millis(400));
        let text = app.terms.sessions[0].with_screen(|s| s.contents());
        assert!(!text.contains("\u{1b}h") && !text.lines().any(|l| l.trim_end().ends_with('h') && l.contains('%')));
    }

    #[test]
    fn nav_skips_hidden_panels() {
        use crate::app::Panel::*;
        let mut app = new_app();
        app.on_key(key(KeyCode::F(3))); // oculta editor
        app.on_key(key(KeyCode::F(5))); // oculta terminal → el centro desaparece
        app.focus(Agents);
        app.on_key(alt('l'));
        assert_eq!(app.active_panel, Files, "salta el centro oculto");
        app.on_key(alt('h'));
        assert_eq!(app.active_panel, Agents);
    }

    #[test]
    fn ctrl_b_is_a_sticky_navigation_mode() {
        use crate::app::Panel::*;
        let mut app = new_app();
        app.focus(Terminal);
        app.on_key(ctrl('b'));
        assert!(app.leader);
        app.on_key(key(KeyCode::Tab)); // Terminal → Files
        assert!(app.leader, "Tab mantiene el modo");
        assert_eq!(app.active_panel, Files);
        app.on_key(key(KeyCode::Tab)); // Files → Agents (ciclo)
        assert_eq!(app.active_panel, Agents);
        app.on_key(key(KeyCode::Char('l'))); // derecha → centro
        assert!(app.leader);
        assert_eq!(app.active_panel, Terminal);
        app.on_key(key(KeyCode::Char('k'))); // arriba → editor
        assert_eq!(app.active_panel, Editor);
        app.on_key(key(KeyCode::Esc)); // sale del modo
        assert!(!app.leader);
        assert_eq!(app.active_panel, Editor);

        app.focus(Terminal);
        app.on_key(ctrl('b'));
        app.on_key(key(KeyCode::Char('3'))); // ir a panel: ejecuta y sale
        assert_eq!(app.active_panel, Files);
        assert!(!app.leader);
    }

    #[test]
    fn tab_navigation_still_works_in_non_pty_panels() {
        use crate::app::Panel::*;
        let mut app = new_app();
        app.focus(Editor);
        app.on_key(key(KeyCode::Tab));
        assert_eq!(app.active_panel, Terminal);
        app.on_key(alt('l'));
        app.on_key(key(KeyCode::Tab)); // Files → Agents
        assert_eq!(app.active_panel, Agents);
    }
}

#[cfg(test)]
mod dump {
    use super::*;
    use ratatui::{backend::TestBackend, Terminal};

    /// Utilidad de desarrollo: `cargo test dump_screen -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn dump_screen() {
        let mut app = App::new(std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")), None, None, false);
        app.focus(Panel::Terminal);
        app.on_key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Char('1'),
            crossterm::event::KeyModifiers::NONE,
        ));
        app.focus(Panel::Agents);
        app.on_key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Char('3'),
            crossterm::event::KeyModifiers::NONE,
        ));
        let mut t = Terminal::new(TestBackend::new(130, 28)).unwrap();
        t.draw(|f| draw(f, &mut app)).unwrap(); // fija el tamaño del PTY
        app.terms.sessions[0].write_bytes(b"echo hola desde el PTY; ls src\r");
        app.focus(Panel::Terminal);
        std::thread::sleep(std::time::Duration::from_millis(600));
        t.draw(|f| draw(f, &mut app)).unwrap();
        let buf = t.backend().buffer().clone();
        for y in 0..buf.area.height {
            let line: String = (0..buf.area.width).map(|x| buf[(x, y)].symbol().to_string()).collect();
            println!("{}", line.trim_end());
        }
    }
}
