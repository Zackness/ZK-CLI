use ratatui::{
    layout::{Alignment, Constraint, Direction, Layout, Position, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, Padding, Paragraph, Wrap},
    Frame,
};

use crate::agents::PRESETS;
use crate::app::{App, Panel, ZoneKind};
use crate::editor::{Cell, Mode};
use crate::theme::{Theme, THEMES};

pub fn draw(frame: &mut Frame, app: &mut App) {
    app.clear_zones();
    let t = app.appearance();
    // Lienzo negro (o el fondo del tema) antes de cualquier panel.
    frame.render_widget(Block::default().style(t.surface()), frame.area());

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
        draw_launcher(frame, frame.area(), sel, t);
    }
    if let Some(sel) = app.settings {
        draw_settings(frame, frame.area(), sel, t);
    }
    if let Some(sel) = app.installer {
        draw_installer(frame, frame.area(), sel, t);
    }
    if app.completion.is_some() && app.active_panel == Panel::Editor {
        draw_completion(frame, frame.area(), app, t);
    }
    if app.review.is_some() {
        draw_review(frame, frame.area(), app, t);
    }
    if app.picker.is_some() {
        draw_picker(frame, frame.area(), app, t);
    }
    if app.psearch_open {
        draw_project_search(frame, frame.area(), app, t);
    }
    if app.git.is_some() {
        draw_git(frame, frame.area(), app, t);
    }
    if app.parallel.is_some() {
        draw_parallel(frame, frame.area(), app, t);
    }
    if app.show_help {
        draw_help_modal(frame, frame.area(), t);
    }
}

fn draw_title(frame: &mut Frame, area: Rect, app: &App) {
    let t = app.appearance();
    let root_name = app
        .tree
        .root
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| app.tree.root.display().to_string());

    let line = Line::from(vec![
        Span::styled(" zk ", t.title_bar()),
        Span::styled(
            "terminal",
            Style::default().fg(t.fg_bright).bg(t.bar_bg),
        ),
        Span::styled("  ·  ", t.status_bar()),
        Span::styled(
            t.name,
            Style::default()
                .fg(t.accent)
                .bg(t.bar_bg)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled("  ·  ", t.status_bar()),
        Span::styled(root_name, t.status_bar()),
        Span::styled(
            app.branch.as_ref().map(|b| format!("  {b}")).unwrap_or_default(),
            Style::default().fg(t.ok).bg(t.bar_bg),
        ),
        Span::styled("  ·  ", t.status_bar()),
        Span::styled("F1", t.status_key()),
        Span::styled(" ayuda  ", t.status_bar()),
        Span::styled("F6", t.status_key()),
        Span::styled(" tema  ", t.status_bar()),
        Span::styled("ocultar/mostrar:  ", t.status_bar()),
        Span::styled("F2", t.status_key()),
        Span::styled(format!(" agentes{}  ", mark(app, Panel::Agents)), t.status_bar()),
        Span::styled("F3", t.status_key()),
        Span::styled(format!(" editor{}  ", mark(app, Panel::Editor)), t.status_bar()),
        Span::styled("F4", t.status_key()),
        Span::styled(format!(" archivos{}  ", mark(app, Panel::Files)), t.status_bar()),
        Span::styled("F5", t.status_key()),
        Span::styled(format!(" terminal{}  ", mark(app, Panel::Terminal)), t.status_bar()),
        Span::styled(
            if app.zoom { " ZOOM (^B z) " } else { "" },
            Style::default()
                .fg(t.warn)
                .bg(t.bar_bg)
                .add_modifier(Modifier::BOLD),
        ),
    ]);

    frame.render_widget(
        Paragraph::new(line)
            .style(t.status_bar())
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
            "agents" => {
                app.add_zone(rect.x, rect.y, rect.width, rect.height, crate::app::ZoneKind::Panel(Panel::Agents));
                if app.show_agent_pty {
                    draw_pty(frame, *rect, app, Panel::Agents);
                } else {
                    draw_chats(frame, *rect, app);
                }
            }
            "files" => {
                app.add_zone(rect.x, rect.y, rect.width, rect.height, crate::app::ZoneKind::Panel(Panel::Files));
                draw_files(frame, *rect, app);
            }
            _ => {
                // Centro: editor arriba, terminal abajo (como VS Code / Cursor).
                match (has(Panel::Editor), has(Panel::Terminal)) {
                    (true, true) => {
                        let rows = Layout::default()
                            .direction(Direction::Vertical)
                            .constraints([Constraint::Fill(62), Constraint::Fill(38)])
                            .split(*rect);
                        app.add_zone(rows[0].x, rows[0].y, rows[0].width, rows[0].height, crate::app::ZoneKind::Panel(Panel::Editor));
                        app.add_zone(rows[1].x, rows[1].y, rows[1].width, rows[1].height, crate::app::ZoneKind::Panel(Panel::Terminal));
                        draw_editor(frame, rows[0], app);
                        draw_pty(frame, rows[1], app, Panel::Terminal);
                    }
                    (true, false) => {
                        app.add_zone(rect.x, rect.y, rect.width, rect.height, crate::app::ZoneKind::Panel(Panel::Editor));
                        draw_editor(frame, *rect, app);
                    }
                    (false, true) => {
                        app.add_zone(rect.x, rect.y, rect.width, rect.height, crate::app::ZoneKind::Panel(Panel::Terminal));
                        draw_pty(frame, *rect, app, Panel::Terminal);
                    }
                    (false, false) => {}
                }
            }
        }
    }
}

fn panel_block<'a>(title: Line<'a>, active: bool, t: &Theme) -> Block<'a> {
    Block::default()
        .title(title)
        .title_alignment(Alignment::Left)
        .borders(Borders::ALL)
        .border_style(if active {
            t.border_active()
        } else {
            t.border_inactive()
        })
        .style(t.surface())
        .padding(Padding::horizontal(1))
}

fn bare_block<'a>(title: Line<'a>, active: bool, t: &Theme) -> Block<'a> {
    panel_block(title, active, t).padding(Padding::ZERO)
}

fn title_line(shortcut: char, label: &str, active: bool, t: &Theme) -> Line<'static> {
    let sc_style = if active {
        Style::default()
            .fg(t.bar_bg)
            .bg(t.accent)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(t.fg_dim).bg(t.bg)
    };
    let label_style = if active {
        t.title_active()
    } else {
        t.title_inactive()
    };

    Line::from(vec![
        Span::styled(" ", t.surface()),
        Span::styled(format!(" {shortcut} "), sc_style),
        Span::styled(format!(" {label} "), label_style),
    ])
}

// ----------------------------------------------------------------- terminal

fn vt_color(c: vt100::Color, fallback: Color) -> Color {
    match c {
        vt100::Color::Default => fallback,
        vt100::Color::Idx(i) => Color::Indexed(i),
        vt100::Color::Rgb(r, g, b) => Color::Rgb(r, g, b),
    }
}

fn cell_style(cell: &vt100::Cell, t: &Theme) -> Style {
    let mut st = Style::default()
        .fg(vt_color(cell.fgcolor(), t.fg_bright))
        .bg(vt_color(cell.bgcolor(), t.bg));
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
fn screen_lines(screen: &vt100::Screen, rows: u16, cols: u16, t: &Theme) -> Vec<Line<'static>> {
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
            let st = cell_style(cell, t);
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

struct TabBit {
    text: String,
    style: Style,
    hit: Option<ZoneKind>,
}

fn chat_name(title: &str) -> String {
    let l = title.to_ascii_lowercase();
    if l.starts_with("instalar") {
        "Instalar".into()
    } else if l.contains("claude") {
        "Claude".into()
    } else if l.contains("codex") {
        "Codex".into()
    } else if l.contains("gemini") {
        "Gemini".into()
    } else if l.contains("junie") {
        "Junie".into()
    } else {
        title.split_whitespace().next().unwrap_or("chat").to_string()
    }
}

/// Pestañas que caben en la fila, siempre con el chat activo y el botón de crear.
fn chat_tabs(
    titles: &[(String, bool)],
    active_i: usize,
    is_agents: bool,
    panel_active: bool,
    area: Rect,
    t: &Theme,
) -> Vec<TabBit> {
    let plus = if is_agents { " + Nuevo " } else { " + Nueva " };
    let plus_w = plus.chars().count() as u16;
    let limit = area.width.saturating_sub(plus_w);
    let labels: Vec<String> = titles
        .iter()
        .enumerate()
        .map(|(i, (title, exited))| {
            format!(" {} {}{} ", i + 1, chat_name(title), if *exited { " ✗" } else { "" })
        })
        .collect();
    let widths: Vec<u16> = labels.iter().map(|s| s.chars().count() as u16).collect();

    let mut start = 0usize;
    if !labels.is_empty() && limit > 0 {
        let cur = active_i.min(labels.len() - 1);
        start = cur;
        let mut used = widths[cur];
        while start > 0 && used.saturating_add(widths[start - 1]) <= limit {
            start -= 1;
            used = used.saturating_add(widths[start]);
        }
    }

    let idle = Style::default().fg(t.fg).bg(t.bg);
    let current = if panel_active {
        Style::default()
            .fg(t.bar_bg)
            .bg(t.accent)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default()
            .fg(t.fg_bright)
            .bg(t.line_bg)
            .add_modifier(Modifier::BOLD)
    };
    let plus_style = Style::default()
        .fg(t.bar_bg)
        .bg(t.accent)
        .add_modifier(Modifier::BOLD);
    let panel = if is_agents { Panel::Agents } else { Panel::Terminal };

    let mut out = Vec::new();
    if labels.is_empty() {
        out.push(TabBit {
            text: if is_agents { " sin chats ".into() } else { " sin terminales ".into() },
            style: t.muted(),
            hit: None,
        });
    }
    let mut used = 0u16;
    for i in start..labels.len() {
        let keep = i == active_i.min(labels.len().saturating_sub(1));
        if limit > 0 && used.saturating_add(widths[i]) > limit && !keep {
            break;
        }
        if limit > 0 && used >= limit {
            break;
        }
        out.push(TabBit {
            text: labels[i].clone(),
            style: if i == active_i { current } else { idle },
            hit: Some(ZoneKind::Tab { panel, index: i }),
        });
        used = used.saturating_add(widths[i]);
    }
    out.push(TabBit {
        text: plus.to_string(),
        style: plus_style,
        hit: Some(if is_agents { ZoneKind::NewAgent } else { ZoneKind::NewTerm }),
    });
    out
}

fn draw_chats(frame: &mut Frame, area: Rect, app: &mut App) {
    let t = app.appearance();
    let active = app.active_panel == Panel::Agents;
    let n = app.chats.len();
    let label = if n > 1 { format!("Chats · {n}") } else { "Chats".into() };
    let block = bare_block(title_line('1', &label, active, t), active, t);
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.width < 4 || inner.height < 3 {
        return;
    }

    let tab_area = Rect::new(inner.x, inner.y, inner.width, 1);
    let body = Rect::new(inner.x, inner.y + 1, inner.width, inner.height - 1);
    let titles: Vec<(String, bool)> = app.chats.iter().map(|c| (short_title(&c.title), false)).collect();
    let active_i = app
        .open_chat
        .and_then(|id| app.chats.iter().position(|c| c.id == id))
        .unwrap_or(usize::MAX);
    let tabs = chat_tabs(&titles, active_i, true, active, tab_area, t);
    let mut spans = Vec::new();
    let mut x = tab_area.x;
    for bit in tabs {
        let w = bit.text.chars().count() as u16;
        if let Some(kind) = bit.hit {
            let room = tab_area.width.saturating_sub(x.saturating_sub(tab_area.x));
            app.add_zone(x, tab_area.y, w.min(room), 1, kind);
        }
        x = x.saturating_add(w);
        spans.push(Span::styled(bit.text, bit.style));
    }
    frame.render_widget(Paragraph::new(Line::from(spans)).style(t.surface()), tab_area);

    if app.open_chat.is_some() {
        draw_transcript(frame, body, app, t, active);
    } else {
        draw_chat_list(frame, body, app, t, active);
    }
}

fn short_title(title: &str) -> String {
    let t: String = title.chars().take(22).collect();
    if title.chars().count() > 22 { format!("{t}…") } else { t }
}

fn agent_label(cmd: &str) -> &str {
    PRESETS.iter().find(|p| p.command == cmd).map(|p| p.name).unwrap_or(cmd)
}

fn draw_chat_list(frame: &mut Frame, body: Rect, app: &mut App, t: &Theme, active: bool) {
    let total = app.chats.len() + PRESETS.len();
    let pick = if total == 0 { 0 } else { app.agent_pick.min(total - 1) };
    let mut lines: Vec<Line> = Vec::new();
    let mut hits: Vec<Option<ZoneKind>> = Vec::new();
    lines.push(Line::from(Span::styled("  Tus conversaciones", t.body())));
    hits.push(None);
    if app.chats.is_empty() {
        lines.push(Line::from(Span::styled("  Aún no hay ninguna. Elige un agente.", t.muted())));
        hits.push(None);
    }
    for (i, c) in app.chats.iter().enumerate() {
        let on = i == pick;
        let style = row_style(on, active, t);
        let marker = if on { "›" } else { " " };
        let state = match app.job(c.id) {
            Some(j) if !j.questions.is_empty() => Span::styled("  ? espera tu respuesta", Style::default().fg(t.warn).bg(t.bg)),
            Some(_) => Span::styled("  ● respondiendo…", Style::default().fg(t.ok).bg(t.bg)),
            None => Span::raw(""),
        };
        lines.push(Line::from(vec![
            Span::styled(format!(" {marker} {}  · {}", c.title, agent_label(&c.agent)), style),
            state,
        ]));
        hits.push(Some(ZoneKind::OpenChat(c.id)));
    }
    lines.push(Line::from(""));
    hits.push(None);
    lines.push(Line::from(Span::styled("  Nuevo  ·  ↑↓ elegir  ·  Enter  ·  1-5 directo", t.muted())));
    hits.push(None);
    for (i, p) in PRESETS.iter().enumerate() {
        let on = app.chats.len() + i == pick;
        let style = row_style(on, active, t);
        let marker = if on { "›" } else { " " };
        lines.push(Line::from(vec![
            Span::styled(format!(" {marker} {}  {:<14}", i + 1, p.name), style),
            Span::styled(p.desc, if on { style } else { t.muted() }),
        ]));
        hits.push(Some(ZoneKind::PickPreset(i)));
    }
    lines.push(Line::from(""));
    hits.push(None);
    lines.push(Line::from(Span::styled(
        "  Al entrar ves este chat. El CLI corre por debajo y la conversación se guarda.",
        t.muted(),
    )));
    hits.push(None);

    let shown = lines.len().min(body.height as usize);
    for (i, hit) in hits.iter().take(shown).enumerate() {
        if let Some(kind) = hit {
            app.add_zone(body.x, body.y + i as u16, body.width, 1, *kind);
        }
    }
    frame.render_widget(
        Paragraph::new(lines).style(t.surface()),
        body,
    );
}

fn row_style(on: bool, active: bool, t: &Theme) -> Style {
    if on && active {
        t.selected()
    } else if on {
        Style::default().fg(t.fg_bright).bg(t.line_bg).add_modifier(Modifier::BOLD)
    } else {
        t.body()
    }
}

fn draw_transcript(frame: &mut Frame, body: Rect, app: &mut App, t: &Theme, active: bool) {
    let Some(id) = app.open_chat else { return };
    let Some(chat) = app.chats.iter().find(|c| c.id == id) else { return };
    let agent = agent_label(&chat.agent).to_string();
    let running = app.job(id).is_some();
    let width = body.width.saturating_sub(2).max(8) as usize;
    let mut lines: Vec<Line> = Vec::new();
    if chat.messages.is_empty() && !running {
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled(format!("  {agent}"), t.title_active())));
        lines.push(Line::from(Span::styled(
            "  Escribe abajo y pulsa Enter. El programa corre por debajo,",
            t.muted(),
        )));
        lines.push(Line::from(Span::styled(
            "  sin su propia pantalla. Lo que hables se guarda.",
            t.muted(),
        )));
    }
    for m in &chat.messages {
        if m.role == "changes" {
            push_changes(&mut lines, &m.body, t, width);
            continue;
        }
        if m.role == "worktree" {
            lines.push(Line::from(Span::styled(
                " ⇉ Trabaja en una copia aislada del repo. Ctrl+D revisa; T en la revisión trae sus cambios al repo.",
                t.muted(),
            )));
            lines.push(Line::from(""));
            continue;
        }
        let (who, style) = match m.role.as_str() {
            "user" => ("Tú", t.title_active()),
            "error" => ("Error", Style::default().fg(t.warn).bg(t.bg)),
            _ => (agent.as_str(), t.title_active()),
        };
        lines.push(Line::from(Span::styled(format!(" {who}"), style)));
        push_wrapped(&mut lines, &m.body, t.body(), width);
        lines.push(Line::from(""));
    }
    let job = app.job(id);
    let awaiting = job.is_some_and(|j| !j.questions.is_empty());
    if let Some(j) = job {
        lines.push(Line::from(Span::styled(format!(" {agent}"), t.title_active())));
        push_wrapped(&mut lines, &j.text, t.body(), width);
        push_wrapped(&mut lines, &j.status, t.muted(), width);
        for message in &j.access {
            push_wrapped(&mut lines, message, t.title_active(), width);
        }
        if let Some(q) = j.questions.front() {
            lines.push(Line::from(Span::styled(" Autorización pendiente", t.title_active())));
            push_wrapped(&mut lines, &q.title, t.body(), width);
            for (index, choice) in q.choices.iter().enumerate() {
                push_wrapped(&mut lines, &format!("/{}  {}", index+1, choice.label), t.body(), width);
            }
        } else {
            lines.push(Line::from(Span::styled("  Respondiendo… · Ctrl+C cancela", t.muted())));
        }
    }
    let composer_h = 2u16.min(body.height);
    let view_h = body.height.saturating_sub(composer_h) as usize;
    // Si estás leyendo más arriba y llega texto nuevo, la vista no se mueve.
    if app.chat_scroll > 0 && lines.len() > app.chat_lines {
        let grown = (lines.len() - app.chat_lines).min(u16::MAX as usize) as u16;
        app.chat_scroll = app.chat_scroll.saturating_add(grown);
    }
    app.chat_lines = lines.len();
    let max_off = lines.len().saturating_sub(view_h);
    if app.chat_scroll as usize > max_off {
        app.chat_scroll = max_off as u16;
    }
    let off = app.chat_scroll as usize;
    let end = lines.len().saturating_sub(off);
    let start = end.saturating_sub(view_h);
    let view = Rect::new(body.x, body.y, body.width, body.height.saturating_sub(composer_h));
    let slice = if start < end && end <= lines.len() {
        lines[start..end].to_vec()
    } else {
        Vec::new()
    };
    frame.render_widget(Paragraph::new(slice).style(t.surface()), view);

    let comp = Rect::new(
        body.x,
        body.y + body.height.saturating_sub(composer_h),
        body.width,
        composer_h,
    );
    let bar = "─".repeat(body.width as usize);
    let shown = tail_chars(&app.composer, body.width.saturating_sub(4) as usize);
    let second = if app.chat_scroll > 0 && app.composer.is_empty() {
        Line::from(Span::styled(
            format!("  ↑ {} líneas arriba · Fin baja", app.chat_scroll.min(9999)),
            t.title_active(),
        ))
    } else if app.composer.is_empty() {
        Line::from(Span::styled(if awaiting { "  /n + Enter para responder · Ctrl+C cancela" } else { "  Enter envía · rueda/↑↓ historial · Ctrl+O terminal · Esc lista" }, t.muted()))
    } else {
        Line::from(vec![
            Span::styled(" › ", t.title_active()),
            Span::styled(shown.clone(), t.body()),
        ])
    };
    frame.render_widget(
        Paragraph::new(vec![Line::from(Span::styled(bar, t.muted())), second]).style(t.surface()),
        comp,
    );
    let modal = app.show_help || app.launcher.is_some() || app.settings.is_some() || app.installer.is_some() || app.review.is_some() || app.picker.is_some() || app.psearch_open || app.git.is_some() || app.parallel.is_some();
    if active && !app.composer.is_empty() && !modal {
        let col = 3 + shown.chars().count() as u16;
        let x = comp.x.saturating_add(col.min(comp.width.saturating_sub(1)));
        frame.set_cursor_position(Position::new(x, comp.y + 1));
    }
}

/// Resumen de lo que cambió el agente en un turno (mensaje `changes`).
fn push_changes(lines: &mut Vec<Line>, body: &str, t: &Theme, width: usize) {
    let Some(files) = crate::review::parse_summary(body) else { return };
    let (add, del) = files.iter().fold((0, 0), |(a, d), (c, _)| (a + c.added, d + c.removed));
    let pending = files.iter().filter(|(_, d)| *d == crate::review::Decision::Pending).count();
    lines.push(Line::from(vec![
        Span::styled(" Cambios", t.title_active()),
        Span::styled(
            format!("  {} archivo{} ", files.len(), if files.len() == 1 { "" } else { "s" }),
            t.body(),
        ),
        Span::styled(format!("+{add}"), Style::default().fg(t.ok).bg(t.bg)),
        Span::styled(format!(" −{del}"), Style::default().fg(t.warn).bg(t.bg)),
    ]));
    for (c, d) in files.iter().take(8) {
        let path = tail_chars(&c.path, width.saturating_sub(16).max(8));
        lines.push(Line::from(vec![
            Span::styled(format!("  {} {} ", d.mark(), c.status), t.muted()),
            Span::styled(path, t.body()),
            Span::styled(format!(" +{} −{}", c.added, c.removed), t.muted()),
        ]));
    }
    if files.len() > 8 {
        lines.push(Line::from(Span::styled(format!("  … y {} más", files.len() - 8), t.muted())));
    }
    let hint = if pending > 0 { "  Ctrl+D revisar o deshacer" } else { "  revisado · Ctrl+D para ver" };
    lines.push(Line::from(Span::styled(hint, t.muted())));
    lines.push(Line::from(""));
}

/// Selector flotante (Ctrl+P archivos, Alt+O repos), arriba y al centro como en VS Code.
fn draw_picker(frame: &mut Frame, area: Rect, app: &App, t: &Theme) {
    let Some(p) = app.picker.as_ref() else { return };
    let repos = p.kind == crate::finder::PickKind::Repos;
    let w = area.width.saturating_sub(4).min(100).max(30);
    let rows = (area.height.saturating_sub(6) as usize).min(18).max(3);
    let h = (rows as u16 + 4).min(area.height);
    let rect = Rect::new(area.x + (area.width - w) / 2, area.y + 1.min(area.height), w, h);
    frame.render_widget(Clear, rect);
    let title = match p.kind {
        crate::finder::PickKind::Repos => " Cambiar de repo ",
        crate::finder::PickKind::Mention => " Mencionar archivo en el chat ",
        crate::finder::PickKind::Files => " Abrir archivo ",
    };
    let block = Block::default()
        .title(Line::from(Span::styled(title, t.title_active())))
        .borders(Borders::ALL)
        .border_style(t.border_active())
        .style(t.surface());
    let inner = block.inner(rect);
    frame.render_widget(block, rect);
    let iw = inner.width as usize;

    let placeholder = if repos {
        "nombre del repo, o una ruta /… ~/…"
    } else {
        "nombre del archivo (archivo:línea salta a esa línea)"
    };
    let mut lines = vec![if p.query.is_empty() {
        Line::from(vec![Span::styled(" › ", t.title_active()), Span::styled(placeholder, t.muted())])
    } else {
        Line::from(vec![Span::styled(" › ", t.title_active()), Span::styled(p.query.clone(), t.body())])
    }];
    let open: Vec<String> = app.open_roots.iter().map(|r| r.to_string_lossy().into_owned()).collect();
    let here = app.tree.root.to_string_lossy().into_owned();
    let start = p.sel.saturating_sub(rows - 1);
    for (row, idx) in p.hits.iter().enumerate().skip(start).take(rows) {
        let item = &p.items[*idx];
        let on = row == p.sel;
        let style = if on { t.selected() } else { t.body() };
        let (dir, name) = match item.rsplit_once('/') {
            Some((d, n)) => (d.to_owned(), n.to_owned()),
            None => (String::new(), item.clone()),
        };
        let mark = if repos && *item == here {
            "● "
        } else if repos && open.contains(item) {
            "○ "
        } else {
            "  "
        };
        let name_w = name.chars().count() + 3;
        let dir_short = tail_chars(&dir, iw.saturating_sub(name_w + 4));
        lines.push(Line::from(vec![
            Span::styled(format!("{}{mark}", if on { "›" } else { " " }), style),
            Span::styled(name, style.add_modifier(Modifier::BOLD)),
            Span::styled(format!("  {dir_short}"), if on { style } else { t.muted() }),
        ]));
    }
    if p.hits.is_empty() {
        lines.push(Line::from(Span::styled("  sin coincidencias", t.muted())));
    }
    frame.render_widget(Paragraph::new(lines).style(t.surface()), Rect::new(inner.x, inner.y, inner.width, inner.height.saturating_sub(1)));
    let foot = if repos {
        "Enter cambia (● actual, ○ abierto: sigue corriendo) · ↑↓ elegir · Esc"
    } else {
        "Enter abre · ↑↓ elegir · Esc"
    };
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(format!(" {} resultados · {foot}", p.hits.len()), t.muted()))).style(t.surface()),
        Rect::new(inner.x, inner.y + inner.height.saturating_sub(1), inner.width, 1),
    );
    if app.picker.is_some() {
        let x = inner.x + 3 + p.query.chars().count().min(iw.saturating_sub(4)) as u16;
        frame.set_cursor_position(Position::new(x, inner.y));
    }
}

/// Líneas coloreadas de un diff (verde añadido, rojo quitado, @@ en tono suave).
fn diff_lines(d: &crate::checkpoint::FileDiff, width: usize, t: &Theme) -> Vec<Line<'static>> {
    let add = Style::default().fg(t.ok).bg(t.bg);
    let del = Style::default().fg(t.warn).bg(t.bg);
    let mut out = vec![];
    if d.binary {
        out.push(Line::from(Span::styled("Archivo binario: sin vista de texto.", t.muted())));
        return out;
    }
    if d.hunks.is_empty() {
        out.push(Line::from(Span::styled("Sin diferencias de texto (archivo vacío o solo permisos).", t.muted())));
    }
    for hunk in &d.hunks {
        for line in hunk.lines() {
            let text: String = line.chars().take(width.saturating_sub(1)).collect();
            let style = if line.starts_with("@@") {
                t.muted()
            } else if line.starts_with('+') {
                add
            } else if line.starts_with('-') {
                del
            } else {
                t.body()
            };
            out.push(Line::from(Span::styled(format!(" {text}"), style)));
        }
    }
    out
}

/// Ventana «mismo encargo a varios agentes» (Alt+A).
fn draw_parallel(frame: &mut Frame, area: Rect, app: &App, t: &Theme) {
    let Some(p) = app.parallel.as_ref() else { return };
    let w = area.width.saturating_sub(4).min(90).max(30);
    let h = (p.agents.len() as u16 + 11).min(area.height);
    let rect = Rect::new(area.x + (area.width - w) / 2, area.y + (area.height.saturating_sub(h)) / 3, w, h);
    frame.render_widget(Clear, rect);
    let block = Block::default()
        .title(Line::from(Span::styled(" Mismo encargo a varios agentes ", t.title_active())))
        .borders(Borders::ALL)
        .border_style(t.border_active())
        .style(t.surface())
        .padding(Padding::horizontal(1));
    let inner = block.inner(rect);
    frame.render_widget(block, rect);
    let mut lines = vec![
        Line::from(Span::styled(
            "Cada agente trabaja en su propia copia del repo, sin pisarse. Luego revisas cada uno (Ctrl+D) y traes el que te convenza (T).",
            t.muted(),
        )),
        Line::from(""),
    ];
    for (i, (cmd, installed, on)) in p.agents.iter().enumerate() {
        let name = crate::agents::PRESETS.iter().find(|x| x.command == *cmd).map_or(*cmd, |x| x.name);
        let row = if i == p.sel { t.selected() } else { t.body() };
        let check = if *on { "[x]" } else { "[ ]" };
        let tail = if *installed { "" } else { "  (no instalado)" };
        lines.push(Line::from(vec![
            Span::styled(format!("{} {check} {name}", if i == p.sel { "›" } else { " " }), if *installed { row } else { t.muted() }),
            Span::styled(tail, t.muted()),
        ]));
    }
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled("Encargo:", t.title_active())));
    lines.push(Line::from(vec![Span::styled(" › ", t.title_active()), Span::styled(p.text.clone(), t.body())]));
    lines.push(Line::from(""));
    let note = if p.note.is_empty() { "↑↓ elegir · Tab marcar · escribe el encargo · Enter lanzar · Esc cancelar".to_string() } else { p.note.clone() };
    lines.push(Line::from(Span::styled(note, if p.note.is_empty() { t.muted() } else { Style::default().fg(t.warn).bg(t.bg) })));
    let input_row = inner.y + 2 + p.agents.len() as u16 + 2;
    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }).style(t.surface()), inner);
    let x = inner.x + 3 + p.text.chars().count().min(inner.width.saturating_sub(4) as usize) as u16;
    if input_row < inner.y + inner.height {
        frame.set_cursor_position(Position::new(x, input_row + 1));
    }
}

/// Panel de git (Alt+G): archivos cambiados, diff, preparar y commit.
fn draw_git(frame: &mut Frame, area: Rect, app: &App, t: &Theme) {
    let Some(g) = app.git.as_ref() else { return };
    let w = area.width.saturating_sub(4).max(20);
    let h = area.height.saturating_sub(2).max(8);
    let rect = Rect::new(area.x + (area.width - w) / 2, area.y + (area.height - h) / 2, w, h);
    frame.render_widget(Clear, rect);
    let branch = if g.branch.is_empty() { String::new() } else { format!("· {} ", g.branch) };
    let block = Block::default()
        .title(Line::from(vec![
            Span::styled(" Git ", t.title_active()),
            Span::styled(branch, Style::default().fg(t.ok).bg(t.bg)),
        ]))
        .borders(Borders::ALL)
        .border_style(t.border_active())
        .style(t.surface());
    let inner = block.inner(rect);
    frame.render_widget(block, rect);
    if inner.height < 5 {
        return;
    }
    let footer_h = 3u16;
    let body_h = inner.height - footer_h;
    let list_w = (inner.width / 3).clamp(22, 46).min(inner.width.saturating_sub(10));
    let list = Rect::new(inner.x, inner.y, list_w, body_h);
    let diff_area = Rect::new(inner.x + list_w + 1, inner.y, inner.width.saturating_sub(list_w + 1), body_h);

    // Archivos: ● preparado (entrará al commit), letra del cambio.
    let staged_n = g.entries.iter().filter(|e| e.staged()).count();
    let mut rows = vec![Line::from(Span::styled(
        format!(" {} cambios · {} preparados", g.entries.len(), staged_n),
        t.muted(),
    ))];
    if g.entries.is_empty() {
        rows.push(Line::from(Span::styled(" Todo limpio: no hay cambios.", t.body())));
    }
    let skip = g.sel.saturating_sub(body_h.saturating_sub(2) as usize);
    for (i, e) in g.entries.iter().enumerate().skip(skip) {
        let on = i == g.sel;
        let style = if on { t.selected() } else { t.body() };
        let mark = match (e.staged(), e.unstaged()) {
            (true, false) => "●",
            (true, true) => "◐",
            _ => "○",
        };
        let color = if e.staged() { Style::default().fg(t.ok).bg(t.bg) } else { t.muted() };
        rows.push(Line::from(vec![
            Span::styled(if on { "›" } else { " " }, style),
            Span::styled(format!("{mark} "), if on { style } else { color }),
            Span::styled(format!("{} ", e.letter()), if on { style } else { t.muted() }),
            Span::styled(tail_chars(&e.path, list_w.saturating_sub(6) as usize), style),
        ]));
    }
    frame.render_widget(Paragraph::new(rows).style(t.surface()), list);

    // Diff del archivo elegido.
    let mut out = vec![];
    if let Some(e) = g.current() {
        let view = if g.show_staged { "preparado (entra al commit)" } else { "sin preparar" };
        let other = if e.staged() && e.unstaged() { " · Tab ver el otro" } else { "" };
        out.push(Line::from(vec![
            Span::styled(format!(" {} ", e.path), t.title_active()),
            Span::styled(format!("· {view}{other}"), t.muted()),
        ]));
        if let Some(d) = &g.diff {
            out.extend(diff_lines(d, diff_area.width as usize, t));
        }
    }
    let max = out.len().saturating_sub(body_h as usize);
    let start = g.scroll.min(max);
    frame.render_widget(Paragraph::new(out.into_iter().skip(start).collect::<Vec<_>>()).style(t.surface()), diff_area);

    // Pie: mensaje del commit o teclas.
    let foot = Rect::new(inner.x, inner.y + body_h, inner.width, footer_h);
    let note_style = if g.confirm_discard { Style::default().fg(t.warn).bg(t.bg) } else { t.title_active() };
    let lines = if let Some(msg) = &g.message {
        vec![
            Line::from(Span::styled(format!(" Mensaje del commit ({staged_n} archivos preparados):"), t.title_active())),
            Line::from(vec![Span::styled(" › ", t.title_active()), Span::styled(msg.clone(), t.body())]),
            Line::from(Span::styled(if g.note.is_empty() { " Enter commit · Esc cancelar".to_string() } else { format!(" {}", g.note) }, t.muted())),
        ]
    } else {
        vec![
            Line::from(Span::styled(format!(" {}", g.note), note_style)),
            Line::from(Span::styled(
                " ↑↓ archivo · Espacio/s preparar o sacar · a preparar todo · c commit · Tab vista · d descartar · Enter abrir · Esc",
                t.muted(),
            )),
            Line::from(Span::styled(" ● preparado · ○ sin preparar · ◐ ambos · U archivo nuevo", t.muted())),
        ]
    };
    frame.render_widget(Paragraph::new(lines).style(t.surface()), foot);
    if let Some(msg) = &g.message {
        let x = foot.x + 3 + msg.chars().count().min(foot.width.saturating_sub(4) as usize) as u16;
        frame.set_cursor_position(Position::new(x, foot.y + 1));
    }
}

/// Búsqueda en el proyecto (Alt+F): resultados `archivo:línea` con la coincidencia resaltada.
fn draw_project_search(frame: &mut Frame, area: Rect, app: &App, t: &Theme) {
    let Some(ps) = app.psearch.as_ref() else { return };
    let w = area.width.saturating_sub(4).min(130).max(30);
    let h = area.height.saturating_sub(2).max(6);
    let rect = Rect::new(area.x + (area.width - w) / 2, area.y + 1.min(area.height), w, h);
    frame.render_widget(Clear, rect);
    let block = Block::default()
        .title(Line::from(Span::styled(" Buscar en el proyecto ", t.title_active())))
        .borders(Borders::ALL)
        .border_style(t.border_active())
        .style(t.surface());
    let inner = block.inner(rect);
    frame.render_widget(block, rect);
    let iw = inner.width as usize;
    let rows = (inner.height as usize).saturating_sub(2).max(1);

    let mut lines = vec![if ps.query.is_empty() {
        Line::from(vec![Span::styled(" › ", t.title_active()), Span::styled("texto a buscar en todos los archivos", t.muted())])
    } else {
        Line::from(vec![Span::styled(" › ", t.title_active()), Span::styled(ps.query.clone(), t.body())])
    }];
    let hl = Style::default().fg(t.bar_bg).bg(t.warn);
    let qlen = ps.searched.chars().count();
    let start = ps.sel.saturating_sub(rows - 1);
    for (i, hit) in ps.hits.iter().enumerate().skip(start).take(rows) {
        let on = i == ps.sel;
        let base = if on { t.selected() } else { t.body() };
        let loc = format!("{}{}:{} ", if on { "›" } else { " " }, tail_chars(&hit.path, iw / 3), hit.line);
        let room = iw.saturating_sub(loc.chars().count() + 1);
        // Recorta el texto alrededor de la coincidencia.
        let chars: Vec<char> = hit.text.chars().collect();
        let lead = chars.iter().take_while(|c| c.is_whitespace()).count();
        let from = lead.max(hit.col.saturating_sub(room / 3)).min(hit.col);
        let a = hit.col.saturating_sub(from);
        let shown: Vec<char> = chars.iter().skip(from).take(room).copied().collect();
        let b = (a + qlen).min(shown.len());
        let a = a.min(b);
        let s = |r: std::ops::Range<usize>| shown[r].iter().collect::<String>();
        lines.push(Line::from(vec![
            Span::styled(loc, if on { base } else { t.muted() }),
            Span::styled(s(0..a), base),
            Span::styled(s(a..b), hl),
            Span::styled(s(b..shown.len()), base),
        ]));
    }
    frame.render_widget(Paragraph::new(lines).style(t.surface()), Rect::new(inner.x, inner.y, inner.width, inner.height.saturating_sub(1)));
    let state = if ps.note.is_empty() { "Enter busca".to_string() } else { ps.note.clone() };
    let keys = if ps.query != ps.searched { "Enter buscar · Esc cerrar" } else { "Enter abrir · ↑↓ RePág AvPág · Esc cerrar (Alt+F la reabre)" };
    frame.render_widget(
        Paragraph::new(Line::from(vec![Span::styled(format!(" {state}"), t.title_active()), Span::styled(format!(" · {keys}"), t.muted())])).style(t.surface()),
        Rect::new(inner.x, inner.y + inner.height.saturating_sub(1), inner.width, 1),
    );
    let x = inner.x + 3 + ps.query.chars().count().min(iw.saturating_sub(4)) as u16;
    frame.set_cursor_position(Position::new(x, inner.y));
}

/// Pantalla de revisión: archivos a la izquierda, diff del archivo a la derecha.
fn draw_review(frame: &mut Frame, area: Rect, app: &App, t: &Theme) {
    let Some(r) = app.review.as_ref() else { return };
    let w = area.width.saturating_sub(4).max(20);
    let h = area.height.saturating_sub(2).max(8);
    let rect = Rect::new(area.x + (area.width - w) / 2, area.y + (area.height - h) / 2, w, h);
    frame.render_widget(Clear, rect);
    let block = Block::default()
        .title(Line::from(Span::styled(" Revisar cambios del agente ", t.title_active())))
        .borders(Borders::ALL)
        .border_style(t.border_active())
        .style(t.surface());
    let inner = block.inner(rect);
    frame.render_widget(block, rect);
    if inner.height < 4 {
        return;
    }
    let footer_h = 2u16;
    let body_h = inner.height - footer_h;
    let list_w = (inner.width / 3).clamp(20, 42).min(inner.width.saturating_sub(10));
    let list = Rect::new(inner.x, inner.y, list_w, body_h);
    let diff_area = Rect::new(inner.x + list_w + 1, inner.y, inner.width.saturating_sub(list_w + 1), body_h);

    // Lista de archivos.
    let mut rows = vec![];
    for (i, f) in r.files.iter().enumerate() {
        let on = i == r.sel;
        let style = if on { t.selected() } else { t.body() };
        let name = tail_chars(&f.change.path, list_w.saturating_sub(14) as usize);
        rows.push(Line::from(vec![
            Span::styled(format!("{} {} {} ", if on { "›" } else { " " }, f.decision.mark(), f.change.status), style),
            Span::styled(name, style),
            Span::styled(format!(" +{} −{}", f.change.added, f.change.removed), if on { style } else { t.muted() }),
        ]));
    }
    let skip = r.sel.saturating_sub(body_h as usize - 1);
    frame.render_widget(Paragraph::new(rows.into_iter().skip(skip).collect::<Vec<_>>()).style(t.surface()), list);

    // Diff del archivo seleccionado.
    let mut out: Vec<Line> = vec![];
    if let Some(f) = r.current() {
        match &f.diff {
            Some(d) if d.binary => out.push(Line::from(Span::styled(
                "Archivo binario: r lo rechaza entero, a lo acepta.",
                t.muted(),
            ))),
            Some(d) if d.hunks.is_empty() => out.push(Line::from(Span::styled(
                "Sin diferencias de texto (permisos o archivo vacío).",
                t.muted(),
            ))),
            Some(d) => {
                let add = Style::default().fg(t.ok).bg(t.bg);
                let del = Style::default().fg(t.warn).bg(t.bg);
                let dw = diff_area.width as usize;
                for (i, hunk) in d.hunks.iter().enumerate() {
                    let rejected = f.rejected_hunks.get(i) == Some(&true);
                    for (j, line) in hunk.lines().enumerate() {
                        let text: String = line.chars().take(dw.saturating_sub(2)).collect();
                        if j == 0 {
                            let mark = if i == r.hunk { "▶ " } else { "  " };
                            let tag = if rejected { "  ✗ rechazado" } else { "" };
                            out.push(Line::from(vec![
                                Span::styled(mark, t.title_active()),
                                Span::styled(text, if i == r.hunk { t.title_active() } else { t.muted() }),
                                Span::styled(tag, Style::default().fg(t.warn).bg(t.bg)),
                            ]));
                            continue;
                        }
                        let style = if rejected {
                            t.muted()
                        } else if line.starts_with('+') {
                            add
                        } else if line.starts_with('-') {
                            del
                        } else {
                            t.body()
                        };
                        out.push(Line::from(Span::styled(format!("  {text}"), style)));
                    }
                }
            }
            None => out.push(Line::from(Span::styled("Cargando…", t.muted()))),
        }
    }
    let max = out.len().saturating_sub(body_h as usize);
    let start = r.scroll.min(max);
    frame.render_widget(
        Paragraph::new(out.into_iter().skip(start).collect::<Vec<_>>()).style(t.surface()),
        diff_area,
    );

    // Pie: nota y teclas.
    let note = if r.note.is_empty() {
        let pending = r.files.iter().filter(|f| f.decision == crate::review::Decision::Pending).count();
        format!("{pending} de {} archivos sin decidir", r.files.len())
    } else {
        r.note.clone()
    };
    let keys = if app.worktree_of(r.chat_id).is_some() {
        "↑↓ archivo · Tab bloque · a/r/x en la copia · T TRAER todo al repo · Enter abre · Esc"
    } else {
        "↑↓ archivo · Tab bloque · a acepta · r rechaza archivo · x rechaza bloque · A/R todo · Enter abre · Esc"
    };
    frame.render_widget(
        Paragraph::new(vec![
            Line::from(Span::styled(note, if r.confirm_all { Style::default().fg(t.warn).bg(t.bg) } else { t.title_active() })),
            Line::from(Span::styled(keys, t.muted())),
        ])
        .style(t.surface()),
        Rect::new(inner.x, inner.y + body_h, inner.width, footer_h),
    );
}

fn push_wrapped(lines: &mut Vec<Line>, text: &str, style: Style, width: usize) {
    let width = width.max(1);
    for para in text.split('\n') {
        if para.is_empty() {
            lines.push(Line::from(""));
            continue;
        }
        let chars: Vec<char> = para.chars().collect();
        let mut i = 0;
        while i < chars.len() {
            let end = (i + width).min(chars.len());
            let piece: String = chars[i..end].iter().collect();
            lines.push(Line::from(Span::styled(format!("  {piece}"), style)));
            i = end;
        }
    }
}

fn tail_chars(s: &str, n: usize) -> String {
    let count = s.chars().count();
    if count <= n {
        s.to_string()
    } else {
        s.chars().skip(count - n).collect()
    }
}

fn draw_pty(frame: &mut Frame, area: Rect, app: &mut App, which: Panel) {
    let t = app.appearance();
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
    let block = bare_block(title_line(chip, &label, active, t), active, t);
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.width < 4 || inner.height < 3 {
        return;
    }

    let show_help = app.show_help;
    let leader = app.leader;
    let launcher_open = app.launcher.is_some();
    let settings_open = app.settings.is_some();
    let installer_open = app.installer.is_some();

    // Fila de pestañas: cada chat es un botón, y «+ Nuevo» crea otro.
    let tab_area = Rect::new(inner.x, inner.y, inner.width, 1);
    let body = Rect::new(inner.x, inner.y + 1, inner.width, inner.height - 1);

    let titles: Vec<(String, bool)> = app
        .pty(which)
        .sessions
        .iter()
        .map(|s| (s.title.clone(), s.exited()))
        .collect();
    let active_i = app.pty(which).active;
    let tabs = chat_tabs(&titles, active_i, is_agents, active, tab_area, t);
    let mut spans = Vec::new();
    let mut x = tab_area.x;
    for bit in tabs {
        let w = bit.text.chars().count() as u16;
        if let Some(kind) = bit.hit {
            let room = tab_area.width.saturating_sub(x.saturating_sub(tab_area.x));
            app.add_zone(x, tab_area.y, w.min(room), 1, kind);
        }
        x = x.saturating_add(w);
        spans.push(Span::styled(bit.text, bit.style));
    }
    frame.render_widget(Paragraph::new(Line::from(spans)).style(t.surface()), tab_area);

    // Cuerpo: pantalla del PTY.
    let terms = app.pty_mut(which);
    terms.size = (body.height, body.width);

    if terms.sessions.is_empty() {
        let mut msg = vec![Line::from("")];
        if is_agents {
            msg.push(Line::from(Span::styled(
                "  Nuevo chat  ·  ↑↓ elegir  ·  Enter crear",
                t.body(),
            )));
            msg.push(Line::from(Span::styled(
                "  F7 abre este menú desde cualquier sitio. Puedes tener varios.",
                t.muted(),
            )));
            msg.push(Line::from(""));
            let pick = app.agent_pick.min(PRESETS.len().saturating_sub(1));
            for (i, p) in PRESETS.iter().enumerate() {
                let on = i == pick;
                let style = if on && active {
                    t.selected()
                } else if on {
                    Style::default().fg(t.fg_bright).bg(t.line_bg).add_modifier(Modifier::BOLD)
                } else {
                    t.body()
                };
                let marker = if on { "›" } else { " " };
                msg.push(Line::from(vec![
                    Span::styled(format!(" {marker} {}  {:<14}", i + 1, p.name), style),
                    Span::styled(p.desc, if on { style } else { t.muted() }),
                ]));
            }
            msg.push(Line::from(""));
            msg.push(Line::from(Span::styled(
                "  Si el programa no está instalado, el siguiente paso te lo instala.",
                t.muted(),
            )));
        } else {
            msg.push(Line::from(Span::styled("  No hay terminales abiertas.", t.body())));
            msg.push(Line::from(""));
            msg.push(Line::from(vec![
                Span::styled("  Enter", t.title_active()),
                Span::styled(" o ", t.muted()),
                Span::styled("Ctrl+B t", t.title_active()),
                Span::styled("  nueva terminal", t.muted()),
            ]));
        }
        frame.render_widget(Paragraph::new(msg), body);
        return;
    }

    let show_cursor = active && !show_help && !leader && !launcher_open && !settings_open && !installer_open;
    let idx = terms.active;
    let session = &mut terms.sessions[idx];
    session.resize(body.height, body.width);
    let exited = session.exited();
    let (mut lines, cursor, hidden_cursor, scrolled) = session.with_screen(|screen| {
        (
            screen_lines(screen, body.height, body.width, t),
            screen.cursor_position(),
            screen.hide_cursor(),
            screen.scrollback() > 0,
        )
    });

    let warn_bar = Style::default()
        .fg(t.bar_bg)
        .bg(t.warn)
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

fn draw_launcher(frame: &mut Frame, area: Rect, sel: usize, t: &Theme) {
    let width = area.width.clamp(30, 62);
    let height = (PRESETS.len() as u16 + 6).min(area.height);
    let x = area.x + (area.width.saturating_sub(width)) / 2;
    let y = area.y + (area.height.saturating_sub(height)) / 2;
    let rect = Rect::new(x, y, width.min(area.width), height);

    frame.render_widget(Clear, rect);
    let block = Block::default()
        .title(Line::from(vec![Span::styled(
            " Nuevo chat ",
            t.title_active(),
        )]))
        .borders(Borders::ALL)
        .border_style(t.border_active())
        .style(t.surface())
        .padding(Padding::uniform(1));

    let mut lines: Vec<Line> = Vec::new();
    for (i, p) in PRESETS.iter().enumerate() {
        let selected = i == sel;
        let style = if selected {
            t.selected()
        } else {
            t.body()
        };
        let marker = if selected { "›" } else { " " };
        lines.push(Line::from(vec![
            Span::styled(format!("{marker} {} ", i + 1), style),
            Span::styled(format!("{:<12}", p.name), style),
            Span::styled(p.desc, t.muted()),
        ]));
    }
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        "↑↓ elegir · Enter crear · 1-5 directo · Esc cerrar",
        t.muted(),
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
    let t = app.appearance();
    let active = app.active_panel == Panel::Editor;
    let title = title_line('2', &format!("Editor · {}", app.editor.title()), active, t);
    let block = panel_block(title, active, t);
    let mut inner = block.inner(area);
    frame.render_widget(block, area);

    // Pestañas de archivos abiertos (solo si hay más de una).
    let titles = app.tab_titles();
    if titles.len() > 1 && inner.height > 2 {
        let mut x = inner.x;
        let mut spans = vec![];
        for (i, (name, dirty, on)) in titles.iter().enumerate() {
            let label = format!(" {name}{} ", if *dirty { " ●" } else { "" });
            let w = label.chars().count() as u16;
            if x + w > inner.x + inner.width {
                spans.push(Span::styled("…", t.muted()));
                break;
            }
            let style = if *on {
                Style::default().fg(t.bar_bg).bg(t.accent).add_modifier(Modifier::BOLD)
            } else {
                t.muted()
            };
            spans.push(Span::styled(label, style));
            app.add_zone(x, inner.y, w, 1, crate::app::ZoneKind::Tab { panel: Panel::Editor, index: i });
            x += w;
            if x < inner.x + inner.width {
                spans.push(Span::styled("│", t.muted()));
                x += 1;
            }
        }
        frame.render_widget(Paragraph::new(Line::from(spans)).style(t.surface()), Rect::new(inner.x, inner.y, inner.width, 1));
        inner = Rect::new(inner.x, inner.y + 1, inner.width, inner.height - 1);
    }

    if inner.width < 10 || inner.height < 1 {
        return;
    }

    let show_cursor = active && !app.show_help && app.settings.is_none() && app.installer.is_none();
    app.editor_cursor = None;
    let ed = &mut app.editor;

    let digits = ed.lines.len().to_string().len().max(3);
    let gutter_w = digits + 3; // "NNN │ "
    let text_w = (inner.width as usize).saturating_sub(gutter_w).max(1);
    let h = inner.height as usize;
    app.editor_text = (inner.x + gutter_w as u16, inner.y, text_w as u16, inner.height);
    let diags: Vec<crate::lsp::Diag> = app.diags().to_vec();
    let ed = &mut app.editor;

    ed.ensure_visible(h, text_w);
    ed.prepare(h);

    let mut lines: Vec<Line> = Vec::with_capacity(h);
    for row in 0..h {
        let idx = ed.scroll_y + row;
        if idx >= ed.lines.len() {
            lines.push(Line::from(Span::styled("~", t.muted())));
            continue;
        }
        let is_cur = idx == ed.cy;
        let row_bg = if is_cur { t.line_bg } else { t.bg };
        let worst = diags.iter().filter(|d| d.line == idx).map(|d| d.severity).min();
        let diag_color = |sev: u8| match sev {
            1 => t.warn,
            2 => t.accent_alt,
            _ => t.fg_dim,
        };
        let num_style = if let Some(sev) = worst {
            Style::default().fg(diag_color(sev)).bg(row_bg).add_modifier(Modifier::BOLD)
        } else if is_cur {
            Style::default()
                .fg(t.accent)
                .bg(row_bg)
                .add_modifier(Modifier::BOLD)
        } else {
            t.muted()
        };
        let mark = match worst {
            Some(1) => "●",
            Some(2) => "▲",
            Some(_) => "·",
            None => " ",
        };

        let mut spans = vec![
            Span::styled(format!("{:>w$}{mark}", idx + 1, w = digits.saturating_sub(1)), num_style),
            Span::styled("│ ", Style::default().fg(t.fg_dim).bg(row_bg)),
        ];

        let sel = Style::default().bg(t.select_bg).fg(t.fg_bright);
        let mut cells = ed.line_cells_sel(idx, Style::default().fg(t.fg_bright).bg(row_bg), Some(sel));
        // Subraya el tramo de cada error o advertencia.
        for d in diags.iter().filter(|d| d.line <= idx && d.end_line >= idx) {
            let line = &ed.lines[idx];
            let len = line.chars().count();
            let from = if d.line == idx { crate::lsp::from_utf16(line, d.start16) } else { 0 };
            let to = if d.end_line == idx { crate::lsp::from_utf16(line, d.end16) } else { len };
            let (a, b) = ed.cell_range(idx, from, to.max(from + 1).min(len.max(from + 1)));
            let ul = Style::default()
                .add_modifier(Modifier::UNDERLINED)
                .underline_color(diag_color(d.severity));
            for c in cells.iter_mut().take(b).skip(a) {
                c.style = c.style.patch(ul);
            }
        }
        let bg = Some(row_bg);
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
            app.editor_cursor = Some((x, y));
        }
    }
}

/// Lista de autocompletado debajo (o encima) del cursor del editor.
fn draw_completion(frame: &mut Frame, area: Rect, app: &App, t: &Theme) {
    let (Some(c), Some((cx, cy))) = (app.completion.as_ref(), app.editor_cursor) else { return };
    let rows = c.shown.len().min(8) as u16;
    if rows == 0 {
        return;
    }
    let w = c
        .shown
        .iter()
        .take(50)
        .map(|i| c.items[*i].label.chars().count() + c.items[*i].detail.chars().count().min(30) + 4)
        .max()
        .unwrap_or(20)
        .clamp(16, 70) as u16;
    let w = w.min(area.width);
    let x = cx.saturating_sub(1).min(area.x + area.width - w);
    let below = cy + 1 + rows <= area.y + area.height;
    let y = if below { cy + 1 } else { cy.saturating_sub(rows) };
    let rect = Rect::new(x, y, w, rows);
    frame.render_widget(Clear, rect);
    let start = c.sel.saturating_sub(rows as usize - 1);
    let lines: Vec<Line> = c
        .shown
        .iter()
        .enumerate()
        .skip(start)
        .take(rows as usize)
        .map(|(n, i)| {
            let it = &c.items[*i];
            let on = n == c.sel;
            let style = if on { t.selected() } else { Style::default().fg(t.fg_bright).bg(t.line_bg) };
            let room = (w as usize).saturating_sub(it.label.chars().count() + 2);
            let detail: String = it.detail.chars().take(room.saturating_sub(1)).collect();
            Line::from(vec![
                Span::styled(format!(" {}", it.label), style),
                Span::styled(format!("{:>room$}", detail), if on { style } else { Style::default().fg(t.fg_dim).bg(t.line_bg) }),
            ])
        })
        .collect();
    frame.render_widget(Paragraph::new(lines).style(Style::default().bg(t.line_bg)), rect);
}

// ----------------------------------------------------------------- archivos

fn draw_files(frame: &mut Frame, area: Rect, app: &mut App) {
    let t = app.appearance();
    let active = app.active_panel == Panel::Files;
    let block = panel_block(title_line('3', "Archivos", active, t), active, t);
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
    let header = Line::from(Span::styled(format!("{root_name}/"), t.muted()));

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
            t.selected()
        } else if selected {
            Style::default()
                .fg(t.fg_bright)
                .bg(t.line_bg)
                .add_modifier(Modifier::BOLD)
        } else if entry.is_dir {
            Style::default().fg(t.accent).bg(t.bg)
        } else if is_open_file {
            Style::default().fg(t.ok).bg(t.bg)
        } else {
            t.body()
        };
        let prefix = if selected { "›" } else { " " };
        let mut label = format!("{prefix}{indent}{icon} {}{suffix}", entry.name);
        if selected {
            let width = inner.width as usize;
            let n = label.chars().count();
            if n < width {
                label.push_str(&" ".repeat(width - n));
            }
        }

        lines.push(Line::from(vec![Span::styled(label, style)]));
    }

    frame.render_widget(Paragraph::new(lines), inner);
}

// ------------------------------------------------------------------- estado

fn draw_status(frame: &mut Frame, area: Rect, app: &App) {
    let t = app.appearance();
    let ed = &app.editor;
    let editing_panel = app.active_panel == Panel::Editor;

    let (chip_text, chip_bg) = if app.installer.is_some() {
        (" INSTALAR ".to_string(), t.warn)
    } else if app.settings.is_some() {
        (" TEMA ".to_string(), t.accent)
    } else if app.show_help {
        (" AYUDA ".to_string(), t.accent)
    } else if let Some(p) = &app.prompt {
        (p.label().to_string(), t.warn)
    } else if app.find.is_some() {
        (" BUSCAR ".to_string(), t.warn)
    } else if app.leader {
        (" NAV ".to_string(), t.warn)
    } else if editing_panel {
        match ed.mode {
            Mode::Edit => (" EDITAR ".to_string(), t.ok),
            Mode::Normal => (" NORMAL ".to_string(), t.accent),
            Mode::Insert => (" INSERT ".to_string(), t.ok),
        }
    } else {
        (format!(" {} ", app.active_panel.label()), t.accent)
    };

    let mut spans = vec![Span::styled(
        chip_text,
        Style::default()
            .fg(t.bar_bg)
            .bg(chip_bg)
            .add_modifier(Modifier::BOLD),
    )];

    let key = t.status_key();
    let txt = t.status_bar();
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
                .fg(t.warn)
                .bg(t.bar_bg)
                .add_modifier(Modifier::BOLD),
        ));
    }

    spans.push(Span::styled(" │", txt));
    if app.installer.is_some() {
        hint(&mut spans, "Enter", "instalar");
        hint(&mut spans, "s", "solo shell");
        hint(&mut spans, "Esc", "cancelar");
    } else if app.settings.is_some() {
        hint(&mut spans, "↑↓", "elegir");
        hint(&mut spans, "Enter", "aplicar");
        hint(&mut spans, "1-7", "directo");
        hint(&mut spans, "Esc", "cancelar");
    } else if app.show_help {
        hint(&mut spans, "Esc", "cerrar");
    } else if let Some(p) = &app.prompt {
        if p.kind == crate::app::PromptKind::Delete {
            let what = if p.target.is_dir() { "la carpeta y todo su contenido" } else { "el archivo" };
            spans.push(Span::styled(format!(" ¿Borrar {what} «{}»?", p.text), Style::default().fg(t.warn).bg(t.bar_bg)));
            hint(&mut spans, "Enter", "borrar");
        } else {
            spans.push(Span::styled(format!(" {}▏", p.text), Style::default().fg(t.fg_bright).bg(t.bar_bg)));
            hint(&mut spans, "Enter", "aceptar");
        }
        hint(&mut spans, "Esc", "cancelar");
    } else if let Some(q) = &app.find {
        spans.push(Span::styled(format!(" «{q}»▏"), Style::default().fg(t.fg_bright).bg(t.bar_bg)));
        hint(&mut spans, "Enter/↓", "siguiente");
        hint(&mut spans, "↑", "anterior");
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
                Mode::Edit => {
                    hint(&mut spans, "^P", "abrir archivo");
                    hint(&mut spans, "^F", "buscar");
                    hint(&mut spans, "^Z/^Y", "deshacer/rehacer");
                    hint(&mut spans, "^S", "guardar");
                    hint(&mut spans, "Alt+O", "repos");
                    hint(&mut spans, "Alt+1..4", "paneles");
                }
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
                hint(&mut spans, "n/N", "nuevo archivo/carpeta");
                hint(&mut spans, "m", "renombrar");
                hint(&mut spans, "d", "borrar");
                hint(&mut spans, "h/l", "plegar");
                hint(&mut spans, "q", "salir");
            }
            Panel::Agents => {
                if app.open_chat.is_some() && !app.show_agent_pty {
                    hint(&mut spans, "Enter", "enviar");
                    hint(&mut spans, "Esc", "lista");
                    hint(&mut spans, "F8/F9", "cambiar");
                    hint(&mut spans, "Alt+hjkl", "panel");
                } else {
                    hint(&mut spans, "F7", "nuevo");
                    hint(&mut spans, "↑↓", "elegir");
                    hint(&mut spans, "Enter", "abrir");
                    hint(&mut spans, "F8/F9", "cambiar");
                }
            }
            Panel::Terminal => {
                hint(&mut spans, "F8/F9", "cambiar");
                hint(&mut spans, "clic", "pestaña");
                hint(&mut spans, "Alt+hjkl", "panel");
                hint(&mut spans, "^B", "navegar");
                hint(&mut spans, "^B t", "nueva");
            }
        }
    }

    // Derecha: error de la línea, estado del servidor, conteo, lenguaje y posición.
    let right = if editing_panel {
        let diags = app.diags();
        let errs = diags.iter().filter(|d| d.severity == 1).count();
        let warns = diags.iter().filter(|d| d.severity == 2).count();
        let here = diags.iter().filter(|d| d.line == ed.cy).min_by_key(|d| d.severity);
        let mut r = String::new();
        if let Some(d) = here {
            let room = (area.width as usize / 2).max(20);
            let msg: String = d.message.chars().take(room).collect();
            r.push_str(&format!(" {} {msg} ", if d.severity == 1 { "✖" } else { "▲" }));
        } else if !app.lsp.status.is_empty() {
            r.push_str(&format!(" {} ", app.lsp.status.chars().take(50).collect::<String>()));
        }
        if errs + warns > 0 {
            r.push_str(&format!(" ✖{errs} ▲{warns} "));
        }
        r.push_str(&format!(" {}  Ln {}, Col {} ", ed.lang_name(), ed.cy + 1, ed.cx + 1));
        r
    } else {
        String::new()
    };
    let total = area.width as usize;
    let right: String = right.chars().take(total.saturating_sub(12)).collect();
    // Si no cabe, se recortan las pistas de teclas (lo de la derecha importa más).
    let mut left_w: usize = spans.iter().map(|s| s.content.chars().count()).sum();
    while left_w + right.chars().count() >= total && spans.len() > 2 {
        spans.pop();
        left_w = spans.iter().map(|s| s.content.chars().count()).sum();
    }
    if left_w + right.chars().count() < total {
        let pad = total - left_w - right.chars().count();
        spans.push(Span::styled(" ".repeat(pad), txt));
        spans.push(Span::styled(
            right,
            Style::default().fg(t.accent_alt).bg(t.bar_bg),
        ));
    }

    frame.render_widget(Paragraph::new(Line::from(spans)).style(txt), area);
}

fn draw_help_modal(frame: &mut Frame, area: Rect, t: &Theme) {
    let width = area.width.clamp(40, 70);
    let height = area.height.clamp(12, 36);
    let x = area.x + (area.width.saturating_sub(width)) / 2;
    let y = area.y + (area.height.saturating_sub(height)) / 2;
    let rect = Rect::new(x, y, width.min(area.width), height.min(area.height));

    frame.render_widget(Clear, rect);

    let block = Block::default()
        .title(Line::from(vec![Span::styled(" ayuda ", t.title_active())]))
        .borders(Borders::ALL)
        .border_style(t.border_active())
        .style(t.surface())
        .padding(Padding::uniform(1));

    let h = |label: &'static str| Line::from(Span::styled(label, t.title_active()));

    let body = Paragraph::new(vec![
        h("Lo más rápido"),
        Line::from("  Ctrl+P        abrir archivo por nombre (archivo:42 va a la línea)"),
        Line::from("  Alt+O         cambiar de repo: los demás siguen abiertos y corriendo"),
        Line::from("  Ctrl+F        buscar en el archivo · Alt+F buscar en todo el proyecto"),
        Line::from("  Pestañas      Alt+N/P o Ctrl+RePág/AvPág · Ctrl+W cerrar · clic"),
        Line::from("  Alt+V         editor estilo Vim / estilo VS Code"),
        Line::from("  Alt+G         git: ver cambios, preparar, commit y descartar"),
        Line::from("  F12           ir a la definición · Ctrl+Espacio autocompletar"),
        Line::from("  Alt+E / Alt+Shift+E  siguiente / anterior error del archivo"),
        Line::from("  Editor        escribe directo · Shift+flechas o arrastrar selecciona"),
        Line::from("                Ctrl+C/X/V copiar/cortar/pegar · Ctrl+Z/Y · Ctrl+A"),
        Line::from(""),
        h("Chats"),
        Line::from("  F7            nuevo chat (o clic en + Nuevo)"),
        Line::from("  F8 / F9       chat siguiente / anterior"),
        Line::from("  Clic          en la pestaña o en el panel para ir ahí"),
        Line::from("  ↑↓ Enter      elegir en la lista. Puedes abrir varios del mismo."),
        Line::from("  Enter         envía el mensaje. Esc vuelve a la lista."),
        Line::from("  @             mencionar un archivo: su contenido va con el mensaje"),
        Line::from("  Varios chats pueden responder a la vez (● en la lista)."),
        Line::from("  Alt+A (o p en la lista)  mismo encargo a varios agentes, cada uno"),
        Line::from("                en su copia del repo; T en su revisión lo trae al repo"),
        Line::from("  Rueda ↑↓      historial · Inicio/Fin primero/último"),
        Line::from("  Ctrl+D        revisar lo que cambió el agente: aceptar o"),
        Line::from("                rechazar por archivo o bloque, o deshacer el turno"),
        Line::from(""),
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
        Line::from("  F6 o ,   configuración: elegir tema (el fondo sigue negro)"),
        Line::from("  El chat es de zk. Por debajo corre tu CLI (Codex, Claude…) y se guarda."),
        Line::from("  Si falta el comando, Enter lo instala. El texto sin enviar se guarda solo."),
        Line::from("  Mapa del proyecto: .zk/INDEX.md   y   zk-terminal --search \"texto\""),
        Line::from("  Ctrl+C va al proceso (para parar `npm run dev`)"),
        Line::from("  Ctrl+S guardar   Ctrl+Q salir"),
        Line::from(""),
        h("Archivos (panel 3)"),
        Line::from("  j/k ↑↓  mover    Enter/l  abrir o desplegar"),
        Line::from("  h       plegar / ir al padre    r  refrescar"),
        Line::from("  n / N   archivo / carpeta nueva    m  renombrar o mover    d  borrar"),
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
        Line::from(Span::styled("Esc / q / ?  cerrar", t.muted())),
    ])
    .block(block)
    .wrap(Wrap { trim: false });

    frame.render_widget(body, rect);
}

fn draw_settings(frame: &mut Frame, area: Rect, sel: usize, t: &Theme) {
    let width = area.width.clamp(42, 68);
    let height = (THEMES.len() as u16 + 8).min(area.height);
    let x = area.x + (area.width.saturating_sub(width)) / 2;
    let y = area.y + (area.height.saturating_sub(height)) / 2;
    let rect = Rect::new(x, y, width.min(area.width), height);

    frame.render_widget(Clear, rect);
    let block = Block::default()
        .title(Line::from(Span::styled(" Configuración ", t.title_active())))
        .borders(Borders::ALL)
        .border_style(t.border_active())
        .style(t.surface())
        .padding(Padding::uniform(1));

    let mut lines = vec![
        Line::from(Span::styled("Tema", t.title_active())),
        Line::from(Span::styled(
            "El fondo se queda negro. Cambia el acento.",
            t.muted(),
        )),
        Line::from(""),
    ];
    for (i, p) in THEMES.iter().enumerate() {
        let selected = i == sel;
        let row = if selected { t.selected() } else { t.body() };
        let hint = if selected { row } else { t.muted() };
        let marker = if selected { "›" } else { " " };
        lines.push(Line::from(vec![
            Span::styled(format!(" {marker} {} ", i + 1), row),
            Span::styled("  ", Style::default().bg(p.accent)),
            Span::styled(format!(" {:<12}", p.name), row),
            Span::styled(p.hint, hint),
        ]));
    }
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        "↑↓ elegir · Enter aplicar · 1-7 directo · Esc cancelar",
        t.muted(),
    )));

    frame.render_widget(Paragraph::new(lines).block(block).style(t.surface()), rect);
}

fn draw_installer(frame: &mut Frame, area: Rect, sel: usize, t: &Theme) {
    let Some(p) = PRESETS.get(sel) else { return };
    let width = area.width.clamp(52, 78);
    let height = 16.min(area.height);
    let x = area.x + (area.width.saturating_sub(width)) / 2;
    let y = area.y + (area.height.saturating_sub(height)) / 2;
    let rect = Rect::new(x, y, width.min(area.width), height);

    frame.render_widget(Clear, rect);
    let block = Block::default()
        .title(Line::from(Span::styled(
            format!(" {} ", p.name),
            t.title_active(),
        )))
        .borders(Borders::ALL)
        .border_style(t.border_active())
        .style(t.surface())
        .padding(Padding::uniform(1));

    let lines = vec![
        Line::from(Span::styled("No está instalado en tu PATH.", t.body())),
        Line::from(""),
        Line::from(Span::styled(
            "El chat es tu terminal. Por dentro corre el CLI oficial,",
            t.muted(),
        )),
        Line::from(Span::styled(
            "y lo que escribes (aunque no lo envíes) queda en SQLite.",
            t.muted(),
        )),
        Line::from(""),
        Line::from(Span::styled("Instalar, visible en el panel:", t.title_active())),
        Line::from(Span::styled(format!("  {}", p.install), t.body())),
        Line::from(Span::styled(format!("  {}", p.install_note), t.muted())),
        Line::from(""),
        Line::from(Span::styled(
            "Enter instalar · s abrir shell · Esc cancelar",
            t.muted(),
        )),
    ];
    frame.render_widget(
        Paragraph::new(lines).block(block).wrap(Wrap { trim: false }),
        rect,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::{KeyEvent, KeyEventKind, KeyEventState, KeyModifiers};
    use crossterm::event::KeyCode;
    use ratatui::{backend::TestBackend, Terminal};

    fn screen_text(t: &Terminal<TestBackend>) -> String {
        let buf = t.backend().buffer();
        (0..buf.area.height)
            .map(|y| (0..buf.area.width).map(|x| buf[(x, y)].symbol()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn ctrl_p_opens_files_by_name_and_line_and_click_moves_cursor() {
        let base = std::env::temp_dir().join(format!("zk-ui-ctrlp-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("src/ui")).unwrap();
        std::fs::create_dir_all(base.join("node_modules/pkg")).unwrap();
        std::fs::write(base.join("src/ui/mod.rs"), "uno\ndos\ntres\ncuatro\n").unwrap();
        std::fs::write(base.join("src/app.rs"), "fn main() {}\n").unwrap();
        std::fs::write(base.join("node_modules/pkg/mod.js"), "x").unwrap();
        let mut app = App::new(base.clone(), None, None, false);
        let mut t = Terminal::new(TestBackend::new(120, 30)).unwrap();

        app.on_key(KeyEvent::new(KeyCode::Char('p'), KeyModifiers::CONTROL));
        for c in "uimod:3".chars() {
            app.on_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
        }
        t.draw(|f| draw(f, &mut app)).unwrap();
        let screen = screen_text(&t);
        if std::env::var_os("ZK_SHOW").is_some() {
            println!("{screen}");
        }
        assert!(screen.contains("Abrir archivo") && screen.contains("mod.rs"), "{screen}");
        assert!(!screen.contains("mod.js"), "node_modules no aparece");
        app.on_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(app.picker.is_none());
        assert_eq!(app.editor.path.as_deref(), Some(base.join("src/ui/mod.rs").as_path()));
        assert_eq!(app.editor.cy, 2, "salta a la línea 3");

        // Escribir directo (estilo VS Code) y clic para mover el cursor.
        app.on_key(KeyEvent::new(KeyCode::Char('>'), KeyModifiers::NONE));
        assert_eq!(app.editor.lines[2], ">tres");
        t.draw(|f| draw(f, &mut app)).unwrap();
        let (ex, ey, _, _) = app.editor_text;
        app.on_click(ex + 2, ey);
        assert_eq!((app.editor.cy, app.editor.cx), (0, 2));
        app.on_drag(ex + 1, ey + 1);
        assert_eq!(app.editor.selected_text().as_deref(), Some("o\nd"));

        // Ctrl+F busca y selecciona.
        app.on_key(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::CONTROL));
        for c in "cua".chars() {
            app.on_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
        }
        assert_eq!(app.editor.selected_text().as_deref(), Some("cua"));
        app.on_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(app.find.is_none());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn editor_tabs_keep_each_file_and_close_with_confirmation() {
        let base = std::env::temp_dir().join(format!("zk-ui-tabs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        std::fs::write(base.join("uno.txt"), "uno\n").unwrap();
        std::fs::write(base.join("dos.txt"), "dos\n").unwrap();
        let mut app = App::new(base.clone(), None, None, false);
        let open = |app: &mut App, q: &str| {
            app.on_key(KeyEvent::new(KeyCode::Char('p'), KeyModifiers::CONTROL));
            for c in q.chars() {
                app.on_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
            }
            app.on_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        };
        open(&mut app, "uno");
        app.on_key(KeyEvent::new(KeyCode::Char('1'), KeyModifiers::NONE));
        open(&mut app, "dos");
        assert_eq!(app.tabs.len(), 2, "la bienvenida se reemplaza; dos pestañas");
        assert_eq!(app.editor.lines[0], "dos");

        let mut t = Terminal::new(TestBackend::new(120, 30)).unwrap();
        t.draw(|f| draw(f, &mut app)).unwrap();
        let screen = screen_text(&t);
        assert!(screen.contains("uno.txt ●") && screen.contains("dos.txt"), "{screen}");

        // Ctrl+AvPág / Alt+N alternan; la edición sin guardar sigue ahí.
        app.on_key(KeyEvent::new(KeyCode::PageDown, KeyModifiers::CONTROL));
        assert_eq!(app.editor.lines[0], "1uno");
        app.on_key(KeyEvent::new(KeyCode::Char('n'), KeyModifiers::ALT));
        assert_eq!(app.editor.lines[0], "dos");

        // Clic en la pestaña «uno.txt».
        t.draw(|f| draw(f, &mut app)).unwrap();
        let zone = *app
            .zones
            .iter()
            .find(|z| matches!(z.kind, crate::app::ZoneKind::Tab { panel: Panel::Editor, index: 0 }))
            .expect("pestaña clicable");
        app.on_click(zone.x + 1, zone.y);
        assert_eq!(app.editor.lines[0], "1uno");

        // Ctrl+W con cambios pide confirmar; la segunda vez cierra.
        app.on_key(KeyEvent::new(KeyCode::Char('w'), KeyModifiers::CONTROL));
        assert_eq!(app.tabs.len(), 2);
        app.on_key(KeyEvent::new(KeyCode::Char('w'), KeyModifiers::CONTROL));
        assert_eq!(app.tabs.len(), 1);
        assert_eq!(app.editor.lines[0], "dos");
        assert_eq!(std::fs::read_to_string(base.join("uno.txt")).unwrap(), "uno\n");
        // Abrir de nuevo un archivo ya abierto no duplica la pestaña.
        open(&mut app, "dos");
        assert_eq!(app.tabs.len(), 1);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn alt_f_searches_the_project_and_opens_the_hit_selected() {
        let base = std::env::temp_dir().join(format!("zk-ui-psearch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("src")).unwrap();
        std::fs::write(base.join("src/a.rs"), "uno\n    let total = calcular_total();\n").unwrap();
        std::fs::write(base.join("notas.md"), "nada aquí\n").unwrap();
        let mut app = App::new(base.clone(), None, None, false);
        app.on_key(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::ALT));
        assert!(app.psearch_open);
        for c in "Calcular".chars() {
            app.on_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
        }
        app.on_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        let t0 = std::time::Instant::now();
        while !app.poll_search() {
            assert!(t0.elapsed().as_secs() < 10, "la búsqueda no terminó");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let mut t = Terminal::new(TestBackend::new(120, 24)).unwrap();
        t.draw(|f| draw(f, &mut app)).unwrap();
        let screen = screen_text(&t);
        assert!(screen.contains("src/a.rs:2") && screen.contains("1 resultados"), "{screen}");
        app.on_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(!app.psearch_open);
        assert_eq!(app.editor.path.as_deref(), Some(base.join("src/a.rs").as_path()));
        assert_eq!(app.editor.selected_text().as_deref(), Some("calcular"));
        // Alt+F de nuevo muestra la misma búsqueda con sus resultados.
        app.on_key(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::ALT));
        assert_eq!(app.psearch.as_ref().unwrap().hits.len(), 1);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn files_panel_creates_renames_and_deletes_with_open_tabs_following() {
        let base = std::env::temp_dir().join(format!("zk-ui-tree-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("src")).unwrap();
        std::fs::write(base.join("src/viejo.rs"), "x\n").unwrap();
        let base = std::fs::canonicalize(&base).unwrap();
        let mut app = App::new(base.clone(), None, None, false);
        let k = |app: &mut App, code: KeyCode| app.on_key(KeyEvent::new(code, KeyModifiers::NONE));
        let typ = |app: &mut App, s: &str| s.chars().for_each(|c| app.on_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE)));

        // Nuevo archivo dentro de la carpeta seleccionada (src/): se crea y se abre.
        app.focus(Panel::Files);
        app.tree.select_path(&base.join("src"));
        k(&mut app, KeyCode::Char('n'));
        assert_eq!(app.prompt.as_ref().unwrap().text, "src/");
        typ(&mut app, "nuevo.rs");
        k(&mut app, KeyCode::Enter);
        assert!(base.join("src/nuevo.rs").is_file());
        assert_eq!(app.editor.path.as_deref(), Some(base.join("src/nuevo.rs").as_path()));

        // Renombrar (mover) un archivo abierto: la pestaña sigue al archivo.
        app.focus(Panel::Files);
        app.tree.select_path(&base.join("src/nuevo.rs"));
        k(&mut app, KeyCode::Char('m'));
        for _ in 0.."nuevo.rs".len() {
            k(&mut app, KeyCode::Backspace);
        }
        typ(&mut app, "lib/otro.rs");
        k(&mut app, KeyCode::Enter);
        assert!(base.join("src/lib/otro.rs").is_file() && !base.join("src/nuevo.rs").exists());
        assert_eq!(app.editor.path.as_deref(), Some(base.join("src/lib/otro.rs").as_path()));

        // Borrar pide confirmar con Enter; Esc cancela.
        app.focus(Panel::Files);
        app.tree.select_path(&base.join("src/viejo.rs"));
        k(&mut app, KeyCode::Char('d'));
        k(&mut app, KeyCode::Esc);
        assert!(base.join("src/viejo.rs").exists());
        k(&mut app, KeyCode::Char('d'));
        let mut t = Terminal::new(TestBackend::new(140, 24)).unwrap();
        t.draw(|f| draw(f, &mut app)).unwrap();
        assert!(screen_text(&t).contains("¿Borrar el archivo «src/viejo.rs»?"));
        k(&mut app, KeyCode::Enter);
        assert!(!base.join("src/viejo.rs").exists());
        // Rutas que salen del repo no se aceptan.
        k(&mut app, KeyCode::Char('n'));
        typ(&mut app, "../fuera.txt");
        k(&mut app, KeyCode::Enter);
        assert!(!base.parent().unwrap().join("fuera.txt").exists());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn alt_g_shows_changes_stages_commits_and_discards() {
        use std::process::Command;
        let base = std::env::temp_dir().join(format!("zk-ui-git-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let run = |args: &[&str]| assert!(Command::new("git").arg("-C").arg(&base).args(args).status().unwrap().success());
        run(&["init", "-q", "-b", "trabajo"]);
        run(&["config", "user.name", "Prueba"]);
        run(&["config", "user.email", "prueba@example.com"]);
        std::fs::write(base.join("a.txt"), "uno\n").unwrap();
        std::fs::write(base.join("b.txt"), "be\n").unwrap();
        run(&["add", "."]);
        run(&["commit", "-q", "-m", "inicio"]);
        let base = std::fs::canonicalize(&base).unwrap();
        std::fs::write(base.join("a.txt"), "uno\nagregado\n").unwrap();
        std::fs::write(base.join("b.txt"), "be cambiado\n").unwrap();

        let mut app = App::new(base.clone(), Some(base.join("b.txt")), None, false);
        let mut t = Terminal::new(TestBackend::new(140, 30)).unwrap();
        t.draw(|f| draw(f, &mut app)).unwrap();
        assert!(screen_text(&t).contains("trabajo"), "la rama se ve en la barra");

        app.on_key(KeyEvent::new(KeyCode::Char('g'), KeyModifiers::ALT));
        t.draw(|f| draw(f, &mut app)).unwrap();
        let screen = screen_text(&t);
        if std::env::var_os("ZK_SHOW").is_some() {
            println!("{screen}");
        }
        assert!(screen.contains("2 cambios · 0 preparados") && screen.contains("+agregado"), "{screen}");

        // Preparar a.txt y hacer commit con un mensaje.
        app.on_key(KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE));
        app.on_key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::NONE));
        for c in "Agrega línea".chars() {
            app.on_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
        }
        app.on_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        let log = Command::new("git").arg("-C").arg(&base).args(["log", "-1", "--format=%s"]).output().unwrap();
        assert_eq!(String::from_utf8_lossy(&log.stdout).trim(), "Agrega línea");
        assert_eq!(app.git.as_ref().unwrap().entries.len(), 1);

        // Descartar b.txt (abierto en el editor): pide confirmar y el editor se recarga.
        assert_eq!(app.editor.lines[0], "be cambiado");
        app.on_key(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::NONE));
        app.on_key(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::NONE));
        assert_eq!(std::fs::read_to_string(base.join("b.txt")).unwrap(), "be\n");
        assert_eq!(app.editor.lines[0], "be");
        app.on_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(app.git.is_none());
        let _ = std::fs::remove_dir_all(&base);
    }

    /// Con rust-analyzer real: `ZK_LSP_LIVE=1 cargo test lsp_live -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn lsp_live_rust_analyzer_errors_definition_and_completion() {
        use std::time::{Duration, Instant};
        let base = std::env::temp_dir().join(format!("zk-lsp-live-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("src")).unwrap();
        std::fs::write(base.join("Cargo.toml"), "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2021\"\n").unwrap();
        let src = "fn doble(x: i32) -> i32 {\n    x * 2\n}\n\nfn main() {\n    let n: i32 = \"texto\";\n    let s = String::new();\n    println!(\"{}\", doble(n));\n    s\n}\n";
        std::fs::write(base.join("src/main.rs"), src).unwrap();
        let base = std::fs::canonicalize(&base).unwrap();
        let main = base.join("src/main.rs");
        let mut app = App::new(base.clone(), Some(main.clone()), None, false);
        let wait = |app: &mut App, what: &str, ok: &dyn Fn(&App) -> bool| {
            let t0 = Instant::now();
            while !ok(app) {
                app.lsp_tick();
                assert!(t0.elapsed() < Duration::from_secs(180), "rust-analyzer no respondió: {what}");
                std::thread::sleep(Duration::from_millis(50));
            }
            println!("{:5.1}s {what}", t0.elapsed().as_secs_f32());
        };
        wait(&mut app, "error de tipos en la línea 6", &|a| a.diags().iter().any(|d| d.line == 5 && d.severity == 1));
        if std::env::var_os("ZK_SHOW").is_some() {
            app.editor.select((5, 8), (5, 8));
            app.editor.anchor = None;
            app.focus(Panel::Editor);
            let mut t = Terminal::new(TestBackend::new(130, 22)).unwrap();
            t.draw(|f| draw(f, &mut app)).unwrap();
            println!("{}", screen_text(&t));
        }

        // F12 sobre `doble` (línea 8) va a su definición (línea 1).
        let col = app.editor.lines[7].find("doble").unwrap() + 1;
        app.editor.select((7, col), (7, col));
        app.editor.anchor = None;
        app.on_key(KeyEvent::new(KeyCode::F(12), KeyModifiers::NONE));
        wait(&mut app, "definición", &|a| a.editor.cy == 0);
        assert_eq!(app.editor.cx, 3);

        // Autocompletado tras `s.` sugiere métodos de String.
        app.editor.select((8, 5), (8, 5));
        app.editor.anchor = None;
        app.focus(Panel::Editor);
        app.on_key(KeyEvent::new(KeyCode::Char('.'), KeyModifiers::NONE));
        wait(&mut app, "autocompletado", &|a| a.completion.is_some());
        for c in "pus".chars() {
            app.on_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
        }
        let c = app.completion.as_ref().expect("sigue abierto al filtrar");
        assert!(c.items[c.shown[0]].label.starts_with("push"), "{:?}", c.items[c.shown[0]].label);
        app.on_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(app.editor.lines[8].trim_start().starts_with("s.push"), "{}", app.editor.lines[8]);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn agent_changes_show_in_chat_and_can_be_rejected() {
        let base = std::env::temp_dir().join(format!("zk-ui-review-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let root = base.join("proyecto");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("main.rs"), "fn main() {}\n").unwrap();
        let shadow = crate::checkpoint::Shadow::open(&base.join("datos"), &root).unwrap();
        let before = shadow.snapshot("antes").unwrap();
        std::fs::write(root.join("main.rs"), "fn main() { println!(\"hola\"); }\n").unwrap();
        std::fs::write(root.join("nuevo.rs"), "pub fn x() {}\n").unwrap();
        let after = shadow.snapshot("después").unwrap();
        let changes = shadow.changes(&before, &after).unwrap();
        let body = crate::review::summary_body(&before, &after, &changes);

        let mut app = App::new(root.clone(), None, None, false);
        app.set_checkpoints(shadow);
        app.chats.push(crate::persist::StoredChat {
            id: 3,
            agent: "junie".into(),
            title: "t".into(),
            cli_session: None,
            draft: String::new(),
            messages: vec![
                crate::persist::StoredMsg { role: "assistant".into(), body: "Listo".into() },
                crate::persist::StoredMsg { role: "changes".into(), body },
            ],
        });
        app.open_chat = Some(3);
        app.focus(Panel::Agents);
        let mut t = Terminal::new(TestBackend::new(140, 34)).unwrap();
        t.draw(|f| draw(f, &mut app)).unwrap();
        let screen = screen_text(&t);
        assert!(screen.contains("Cambios") && screen.contains("2 archivos"), "{screen}");
        assert!(screen.contains("Ctrl+D"), "{screen}");

        // Ctrl+D abre la revisión con el diff coloreado del primer archivo.
        app.on_key(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL));
        assert!(app.review.is_some(), "{}", app.notice);
        t.draw(|f| draw(f, &mut app)).unwrap();
        let screen = screen_text(&t);
        if std::env::var_os("ZK_SHOW").is_some() {
            println!("{screen}");
        }
        assert!(screen.contains("Revisar cambios del agente"), "{screen}");
        assert!(screen.contains("println!"), "{screen}");

        // Rechazar main.rs y deshacer el resto del turno (R dos veces).
        app.on_key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE));
        assert_eq!(std::fs::read_to_string(root.join("main.rs")).unwrap(), "fn main() {}\n");
        app.on_key(KeyEvent::new(KeyCode::Char('R'), KeyModifiers::SHIFT));
        app.on_key(KeyEvent::new(KeyCode::Char('R'), KeyModifiers::SHIFT));
        assert!(!root.join("nuevo.rs").exists());
        app.on_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(app.review.is_none());
        t.draw(|f| draw(f, &mut app)).unwrap();
        let screen = screen_text(&t);
        if std::env::var_os("ZK_SHOW").is_some() {
            println!("{screen}");
        }
        assert!(screen.contains("✗ M main.rs"), "{screen}");
        assert!(screen.contains("revisado"), "{screen}");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn chat_scrolls_with_mouse_wheel_and_keys() {
        let mut app = App::new(std::env::temp_dir(), None, None, false);
        let messages = (1..=60)
            .map(|i| crate::persist::StoredMsg {
                role: if i % 2 == 1 { "user".into() } else { "assistant".into() },
                body: format!("mensaje numero {i}"),
            })
            .collect();
        app.chats.push(crate::persist::StoredChat {
            id: 7,
            agent: "junie".into(),
            title: "largo".into(),
            cli_session: None,
            draft: String::new(),
            messages,
        });
        app.open_chat = Some(7);
        app.focus(Panel::Agents);
        let mut t = Terminal::new(TestBackend::new(120, 30)).unwrap();
        t.draw(|f| draw(f, &mut app)).unwrap();
        let screen = screen_text(&t);
        assert!(screen.contains("mensaje numero 60"));
        assert!(!screen.contains("mensaje numero 10 "));

        let zone = *app
            .zones
            .iter()
            .find(|z| matches!(z.kind, crate::app::ZoneKind::Panel(Panel::Agents)))
            .expect("zona del chat");
        for _ in 0..80 {
            app.on_wheel(zone.x + zone.w / 2, zone.y + zone.h / 2, 3);
        }
        t.draw(|f| draw(f, &mut app)).unwrap();
        let screen = screen_text(&t);
        assert!(screen.contains("mensaje numero 1\u{20}") || screen.contains("mensaje numero 1 "), "{screen}");
        assert!(!screen.contains("mensaje numero 60"));
        assert!(screen.contains("Fin baja"), "{screen}");

        app.on_key(KeyEvent::new(KeyCode::End, KeyModifiers::NONE));
        t.draw(|f| draw(f, &mut app)).unwrap();
        assert!(screen_text(&t).contains("mensaje numero 60"));

        app.on_key(KeyEvent::new(KeyCode::Home, KeyModifiers::NONE));
        t.draw(|f| draw(f, &mut app)).unwrap();
        assert!(screen_text(&t).contains("mensaje numero 1 "));
    }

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
        let agents = find(&s, "Chats").expect("panel de chats");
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
        assert!(screen(&mut app).contains("Nuevo chat"));
        app.on_key(key(KeyCode::Enter)); // Claude Code (primer preset)
        assert!(app.launcher.is_none());
        if !crate::agents::is_installed("claude") {
            assert!(app.installer.is_some(), "sin el CLI debe ofrecer instalarlo");
            assert!(screen(&mut app).contains("No está instalado"));
            assert!(app.agents.sessions.is_empty());
            return;
        }
        assert!(app.open_chat.is_some(), "entra al chat propio, no al TUI del CLI");
        assert_eq!(app.chats[0].agent, "claude");
        assert!(app.agents.sessions.is_empty());
        assert_eq!(app.active_panel, crate::app::Panel::Agents);
        let view = screen(&mut app);
        assert!(view.contains("escribe") || view.contains("Claude"), "{view}");
        assert_eq!(app.terms.sessions.len(), 0);
    }

    #[test]
    fn empty_agents_panel_shows_menu_and_digit_launches() {
        let mut app = new_app();
        app.focus(crate::app::Panel::Agents);
        let s = screen(&mut app);
        assert!(s.contains("Claude Code") && s.contains("Codex") && s.contains("Gemini CLI") && s.contains("Junie"));
        app.on_key(key(KeyCode::Char('2'))); // Codex
        if crate::agents::is_installed("codex") {
            assert!(app.open_chat.is_some());
            assert_eq!(app.chats[0].agent, "codex");
            assert!(app.agents.sessions.is_empty(), "no se abre la interfaz de Codex");
            let view = screen(&mut app);
            assert!(view.contains("escribe") || view.contains("Codex"), "{view}");
        } else {
            assert!(app.installer == Some(1));
            assert!(screen(&mut app).contains("No está instalado"));
            assert!(app.agents.sessions.is_empty());
        }
    }

    #[test]
    fn own_chat_stores_the_turn_and_returns_to_the_list() {
        if !crate::agents::is_installed("codex") {
            return;
        }
        let mut app = new_app();
        app.focus(crate::app::Panel::Agents);
        app.on_key(key(KeyCode::Char('2')));
        for c in "hola".chars() {
            app.on_key(key(KeyCode::Char(c)));
        }
        app.on_key(key(KeyCode::Enter));
        assert_eq!(app.chats[0].messages[0].body, "hola");
        assert!(app.chats[0].messages[0].role == "user");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while app.chat_busy() && std::time::Instant::now() < deadline {
            app.poll_chat();
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(!app.chat_busy());
        assert!(
            app.chats[0].messages.iter().any(|m| m.body.contains("eco:hola")),
            "la respuesta queda en el chat: {:?}",
            app.chats[0].messages
        );
        assert_eq!(app.chats[0].cli_session.as_deref(), Some("test-session"));
        let view = screen(&mut app);
        assert!(view.contains("hola"), "{view}");
        assert!(view.contains("Tú"), "{view}");
        app.on_key(key(KeyCode::Esc));
        assert!(app.open_chat.is_none());
        let list = screen(&mut app);
        assert!(list.contains("hola"), "el listado muestra la conversación: {list}");
        assert!(list.contains("Codex") && list.contains("Claude Code"), "{list}");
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
        // El editor (estilo VS Code) usa Tab para indentar; los demás paneles para moverse.
        app.focus(Editor);
        app.on_key(key(KeyCode::Tab));
        assert_eq!(app.active_panel, Editor);
        app.on_key(alt('l'));
        app.on_key(key(KeyCode::Tab)); // Files → Agents
        assert_eq!(app.active_panel, Agents);
    }

    #[test]
    fn canvas_is_black_and_settings_apply_a_theme() {
        use ratatui::style::Color;
        let mut app = new_app();
        let mut term = Terminal::new(TestBackend::new(140, 30)).unwrap();
        term.draw(|f| draw(f, &mut app)).unwrap();
        let buf = term.backend().buffer().clone();
        assert_eq!(buf[(0, 0)].bg, Color::Rgb(0, 0, 0));
        assert_eq!(buf[(20, 8)].bg, Color::Rgb(0, 0, 0));
        let before = buf[(0, 29)].bg;

        app.on_key(key(KeyCode::F(6)));
        let preview = screen(&mut app);
        assert!(preview.contains("Configuración"));
        assert!(preview.contains("Ámbar") && preview.contains("Medianoche"));
        assert_eq!(app.theme.id, "negro");

        app.on_key(key(KeyCode::Char('4')));
        assert_eq!(app.theme.id, "ambar");
        assert!(app.settings.is_none());
        term.draw(|f| draw(f, &mut app)).unwrap();
        let after = term.backend().buffer()[(0, 29)].bg;
        assert_ne!(before, after, "el acento del tema tiene que cambiar");
        assert_eq!(term.backend().buffer()[(10, 4)].bg, Color::Rgb(0, 0, 0));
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
