use std::time::{Duration, Instant};

use ratatui::{
    layout::{Alignment, Constraint, Direction, Layout, Position, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Clear, Padding, Paragraph, Wrap},
    Frame,
};

use crate::agents::PRESETS;
use crate::app::{App, Panel, ZoneKind};
use crate::editor::{Cell, Mode};
use crate::theme::{Theme, THEMES};

pub fn draw(frame: &mut Frame, app: &mut App) {
    app.clear_zones();
    let t = app.appearance();
    // Lienzo oscuro antes de dibujar las superficies de cada panel.
    frame.render_widget(Block::default().style(t.canvas()), frame.area());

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
        draw_launcher(frame, frame.area(), app, sel, t);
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
    if let Some(plugin_ui) = &app.plugin_ui {
        draw_plugins(frame, frame.area(), plugin_ui, t);
    }
    if app.show_help {
        draw_help_modal(frame, frame.area(), app, t);
    }
    if app.intro {
        draw_intro(frame, frame.area(), t);
    }
    draw_notice(frame, frame.area(), app, t);
    #[cfg(unix)]
    if let Some(prompt) = &app.remote_prompt {
        draw_remote_prompt(frame, frame.area(), prompt, t);
    }
}

#[cfg(unix)]
fn draw_remote_prompt(frame: &mut Frame, screen: Rect, prompt: &str, t: &Theme) {
    let width = screen.width.min(88);
    let height = screen.height.min(8);
    let area = Rect::new(
        screen.x + screen.width.saturating_sub(width) / 2,
        screen.y + screen.height.saturating_sub(height) / 2,
        width,
        height,
    );
    frame.render_widget(Clear, area);
    let block = Block::default()
        .title(" Sesión remota · SSH ")
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(t.accent))
        .style(t.surface());
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let lines = vec![
        Line::from(prompt.to_string()),
        Line::from(""),
        Line::from("HOST list | HOST attach ID | HOST kill ID"),
        Line::from("HOST new [--cwd DIR] [--title TEXTO] -- CMD [ARGS...]"),
        Line::from("Enter ejecutar · Esc cancelar"),
    ];
    frame.render_widget(
        Paragraph::new(lines)
            .style(t.surface())
            .wrap(Wrap { trim: false }),
        inner,
    );
}

fn draw_title(frame: &mut Frame, area: Rect, app: &App) {
    let t = app.appearance();
    let root_name = app
        .tree
        .root
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| app.tree.root.display().to_string());
    let bar = t.status_bar();
    let bold = Style::default()
        .fg(t.fg_bright)
        .bg(t.bar_bg)
        .add_modifier(Modifier::BOLD);

    // Izquierda: dónde estás (repo, rama, otros repos abiertos, paneles ocultos).
    let mut left = vec![
        Span::styled(" zk ", t.title_bar()),
        Span::styled(format!(" {root_name}"), bold),
    ];
    if let Some(b) = &app.branch {
        left.push(Span::styled(
            format!("  ⎇ {b}"),
            Style::default().fg(t.ok).bg(t.bar_bg),
        ));
    }
    let others = app.open_roots.len().saturating_sub(1);
    if others > 0 {
        left.push(Span::styled(
            format!(
                "   +{others} repo{} abierto{} (Alt+O)",
                if others == 1 { "" } else { "s" },
                if others == 1 { "" } else { "s" }
            ),
            Style::default().fg(t.accent_alt).bg(t.bar_bg),
        ));
    }
    let hidden: Vec<&str> = [
        (Panel::Agents, "chats F2"),
        (Panel::Editor, "editor F3"),
        (Panel::Files, "archivos F4"),
        (Panel::Terminal, "terminal F5"),
    ]
    .iter()
    .filter(|(p, _)| !app.is_shown(*p))
    .map(|(_, n)| *n)
    .collect();
    if !hidden.is_empty() {
        left.push(Span::styled(
            format!("   ocultos: {}", hidden.join(", ")),
            bar,
        ));
    }
    if app.zoom {
        left.push(Span::styled(
            "   ZOOM (Alt+Z)",
            Style::default()
                .fg(t.warn)
                .bg(t.bar_bg)
                .add_modifier(Modifier::BOLD),
        ));
    }

    // Derecha: lo único que hay que recordar para descubrir todo lo demás.
    let right = vec![
        Span::styled("Alt+X", t.status_key()),
        Span::styled(" comandos  ", bar),
        Span::styled("F1", t.status_key()),
        Span::styled(" ayuda ", bar),
    ];
    let lw: usize = left.iter().map(|s| s.content.chars().count()).sum();
    let rw: usize = right.iter().map(|s| s.content.chars().count()).sum();
    let mut spans = left;
    if lw + rw < area.width as usize {
        spans.push(Span::styled(" ".repeat(area.width as usize - lw - rw), bar));
        spans.extend(right);
    }
    frame.render_widget(
        Paragraph::new(Line::from(spans))
            .style(bar)
            .alignment(Alignment::Left),
        area,
    );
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
        .spacing(1)
        .constraints(cols.iter().map(|(_, c)| *c).collect::<Vec<_>>())
        .split(area);

    for ((kind, _), rect) in cols.iter().zip(rects.iter()) {
        match *kind {
            "agents" => {
                app.add_zone(
                    rect.x,
                    rect.y,
                    rect.width,
                    rect.height,
                    crate::app::ZoneKind::Panel(Panel::Agents),
                );
                if app.show_agent_pty {
                    draw_pty(frame, *rect, app, Panel::Agents);
                } else {
                    draw_chats(frame, *rect, app);
                }
            }
            "files" => {
                app.add_zone(
                    rect.x,
                    rect.y,
                    rect.width,
                    rect.height,
                    crate::app::ZoneKind::Panel(Panel::Files),
                );
                draw_files(frame, *rect, app);
            }
            _ => {
                // Centro: editor arriba, terminal abajo (como VS Code / Cursor).
                match (has(Panel::Editor), has(Panel::Terminal)) {
                    (true, true) => {
                        let rows = Layout::default()
                            .direction(Direction::Vertical)
                            .spacing(1)
                            .constraints([Constraint::Fill(62), Constraint::Fill(38)])
                            .split(*rect);
                        app.add_zone(
                            rows[0].x,
                            rows[0].y,
                            rows[0].width,
                            rows[0].height,
                            crate::app::ZoneKind::Panel(Panel::Editor),
                        );
                        app.add_zone(
                            rows[1].x,
                            rows[1].y,
                            rows[1].width,
                            rows[1].height,
                            crate::app::ZoneKind::Panel(Panel::Terminal),
                        );
                        draw_editor(frame, rows[0], app);
                        draw_pty(frame, rows[1], app, Panel::Terminal);
                    }
                    (true, false) => {
                        app.add_zone(
                            rect.x,
                            rect.y,
                            rect.width,
                            rect.height,
                            crate::app::ZoneKind::Panel(Panel::Editor),
                        );
                        draw_editor(frame, *rect, app);
                    }
                    (false, true) => {
                        app.add_zone(
                            rect.x,
                            rect.y,
                            rect.width,
                            rect.height,
                            crate::app::ZoneKind::Panel(Panel::Terminal),
                        );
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
        .border_type(BorderType::Rounded)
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
        title
            .split_whitespace()
            .next()
            .unwrap_or("chat")
            .to_string()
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
            format!(
                " {} {}{} ",
                i + 1,
                chat_name(title),
                if *exited { " ✗" } else { "" }
            )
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
    let panel = if is_agents {
        Panel::Agents
    } else {
        Panel::Terminal
    };

    let mut out = Vec::new();
    if labels.is_empty() {
        out.push(TabBit {
            text: if is_agents {
                " sin chats ".into()
            } else {
                " sin terminales ".into()
            },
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
        hit: Some(if is_agents {
            ZoneKind::NewAgent
        } else {
            ZoneKind::NewTerm
        }),
    });
    out
}

fn draw_chats(frame: &mut Frame, area: Rect, app: &mut App) {
    let t = app.appearance();
    let active = app.active_panel == Panel::Agents;
    let n = app.chats.len();
    let label = if n > 0 {
        format!("Agentes · {n}")
    } else {
        "Agentes y repos".into()
    };
    let block = bare_block(title_line('1', &label, active, t), active, t);
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.width < 4 || inner.height < 3 {
        return;
    }
    draw_chat_list(frame, inner, app, t, active);
}

fn agent_label(cmd: &str) -> String {
    if let Some(model) = cmd.strip_prefix("local:") {
        return format!("IA local · {model}");
    }
    PRESETS
        .iter()
        .find(|p| p.command == cmd)
        .map(|p| p.name.to_string())
        .unwrap_or_else(|| cmd.to_string())
}

fn fit_chars(text: &str, width: usize) -> String {
    let count = text.chars().count();
    if count <= width {
        text.to_owned()
    } else if width == 0 {
        String::new()
    } else {
        format!("{}…", text.chars().take(width - 1).collect::<String>())
    }
}

fn draw_chat_list(frame: &mut Frame, body: Rect, app: &mut App, t: &Theme, active: bool) {
    let total = app.chats.len() + 1 + app.open_roots.len();
    let pick = app.agent_pick.min(total.saturating_sub(1));
    let w = body.width as usize;
    let fit = |s: &str, n: usize| -> String {
        if s.chars().count() <= n {
            s.to_string()
        } else {
            format!(
                "{}…",
                s.chars().take(n.saturating_sub(1)).collect::<String>()
            )
        }
    };
    let mut lines: Vec<Line> = Vec::new();
    let mut hits: Vec<Option<ZoneKind>> = Vec::new();
    let push = |lines: &mut Vec<Line<'static>>,
                hits: &mut Vec<Option<ZoneKind>>,
                l: Line<'static>,
                h: Option<ZoneKind>| {
        lines.push(l);
        hits.push(h);
    };

    push(
        &mut lines,
        &mut hits,
        Line::from(Span::styled(" Agentes", t.title_active())),
        None,
    );
    for (i, c) in app.chats.iter().enumerate() {
        let on = i == pick;
        let style = row_style(on, active, t);
        let used = crate::chat::total_usage(
            c.messages
                .iter()
                .filter(|m| m.role == "usage")
                .map(|m| m.body.as_str()),
        );
        let mut info = agent_label(&c.agent);
        if !used.is_empty() {
            info.push_str(&format!(" · {}", used.label()));
        }
        let (state, color) = match app.job(c.id) {
            Some(j) if !j.questions.is_empty() => ("?", t.warn),
            Some(_) => ("●", t.ok),
            None => ("", t.fg_dim),
        };
        let kind = Some(ZoneKind::OpenChat(c.id));
        push(
            &mut lines,
            &mut hits,
            Line::from(vec![
                Span::styled(
                    format!(
                        " {} {}",
                        if on { "›" } else { " " },
                        fit(&c.title, w.saturating_sub(5 + state.chars().count()))
                    ),
                    style,
                ),
                Span::styled(state.to_string(), Style::default().fg(color).bg(t.bg)),
            ]),
            kind,
        );
        push(
            &mut lines,
            &mut hits,
            Line::from(Span::styled(fit(&format!("   {info}"), w), t.muted())),
            kind,
        );
    }
    if app.chats.is_empty() {
        push(
            &mut lines,
            &mut hits,
            Line::from(Span::styled("   Todavía no hay conversaciones", t.muted())),
            None,
        );
    }
    let on = app.chats.len() == pick;
    push(
        &mut lines,
        &mut hits,
        Line::from(Span::styled(
            fit(
                &format!(" {} Nuevo agente · F7 / n", if on { "›" } else { " " }),
                w,
            ),
            row_style(on, active, t),
        )),
        Some(ZoneKind::NewAgent),
    );
    push(
        &mut lines,
        &mut hits,
        Line::from(Span::styled(" Repositorios", t.title_active())),
        None,
    );
    for (i, root) in app.open_roots.iter().enumerate() {
        let on = app.chats.len() + 1 + i == pick;
        let current = root == &app.tree.root;
        let name = root
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| root.display().to_string());
        let indicator = if current { "●" } else { "○" };
        push(
            &mut lines,
            &mut hits,
            Line::from(Span::styled(
                format!(
                    " {} {}",
                    if on { "›" } else { " " },
                    fit(&format!("{indicator} {name}"), w.saturating_sub(3))
                ),
                row_style(on, active, t),
            )),
            Some(ZoneKind::SwitchRepo(i)),
        );
    }
    if app.open_roots.is_empty() {
        let root = app.tree.root.clone();
        let name = root
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| root.display().to_string());
        push(
            &mut lines,
            &mut hits,
            Line::from(Span::styled(fit(&format!("   ● {name}"), w), t.muted())),
            None,
        );
    }
    push(&mut lines, &mut hits, Line::from(""), None);
    push(
        &mut lines,
        &mut hits,
        Line::from(vec![
            Span::styled(" ⇉ ", t.title_active()),
            Span::styled(
                fit(
                    "Mismo encargo a varios agentes · Alt+A",
                    w.saturating_sub(3),
                ),
                t.body(),
            ),
        ]),
        Some(ZoneKind::Parallel),
    );
    push(&mut lines, &mut hits, Line::from(""), None);
    push(
        &mut lines,
        &mut hits,
        Line::from(Span::styled(
            fit(" ↑↓ elegir · Enter abrir · x eliminar · Alt+O repo", w),
            t.muted(),
        )),
        None,
    );

    let shown = lines.len().min(body.height as usize);
    for (i, hit) in hits.iter().take(shown).enumerate() {
        if let Some(kind) = hit {
            app.add_zone(body.x, body.y + i as u16, body.width, 1, *kind);
        }
    }
    frame.render_widget(Paragraph::new(lines).style(t.surface()), body);
}

fn row_style(on: bool, active: bool, t: &Theme) -> Style {
    if on && active {
        t.selected()
    } else if on {
        Style::default()
            .fg(t.fg_bright)
            .bg(t.line_bg)
            .add_modifier(Modifier::BOLD)
    } else {
        t.body()
    }
}

fn draw_transcript(frame: &mut Frame, body: Rect, app: &mut App, t: &Theme, active: bool) {
    let Some(id) = app.open_chat else { return };
    let Some(chat) = app.chats.iter().find(|c| c.id == id) else {
        return;
    };
    let agent = agent_label(&chat.agent);
    let running = app.job(id).is_some();
    let width = body.width.saturating_sub(2).max(8) as usize;
    let mut lines: Vec<Line> = Vec::new();
    if chat.messages.is_empty() && !running {
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled(
            format!("  {agent}"),
            t.title_active(),
        )));
        lines.push(Line::from(Span::styled(
            "  Escribe abajo y pulsa Enter. Usa /run <encargo> para descomponerlo,",
            t.muted(),
        )));
        lines.push(Line::from(Span::styled(
            "  guardarlo y ejecutarlo como tareas persistentes.",
            t.muted(),
        )));
        lines.push(Line::from(Span::styled(
            "  En tareas en revisión usa /approve para promover o /reject para descartarlas.",
            t.muted(),
        )));
    }
    for m in &chat.messages {
        if m.role == "changes" {
            push_changes(&mut lines, &m.body, t, width);
            continue;
        }
        if m.role == "usage" {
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
    if app.unanswered(id) {
        push_wrapped(
            &mut lines,
            "⚠ Esta respuesta no llegó: se cerró la app o la PC antes de terminar. Ctrl+R la vuelve a pedir.",
            Style::default().fg(t.warn).bg(t.bg),
            width,
        );
        lines.push(Line::from(""));
    }
    let job = app.job(id);
    let awaiting = job.is_some_and(|j| !j.questions.is_empty());
    let secret = job
        .and_then(|j| j.questions.front())
        .is_some_and(|q| q.secret);
    if let Some(j) = job {
        lines.push(Line::from(Span::styled(
            format!(" {agent}"),
            t.title_active(),
        )));
        push_wrapped(&mut lines, &j.text, t.body(), width);
        if !j.status.is_empty() {
            push_wrapped(&mut lines, &j.status, t.muted(), width);
        }
        let output = j.output();
        if !output.is_empty() {
            let mut preview = Vec::new();
            push_wrapped(&mut preview, &output, t.muted(), width);
            let rows = (body.height as usize / 3).clamp(2, 8);
            let start = preview.len().saturating_sub(rows);
            lines.push(Line::from(Span::styled(
                "  ─ Terminal en vivo",
                t.title_active(),
            )));
            lines.extend(preview.into_iter().skip(start));
        }
        for message in &j.access {
            push_wrapped(&mut lines, message, t.title_active(), width);
        }
        if let Some(q) = j.questions.front() {
            push_question(&mut lines, q, t, width);
        } else {
            lines.push(Line::from(Span::styled(
                "  Respondiendo… · Ctrl+C cancela",
                t.muted(),
            )));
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
    let view = Rect::new(
        body.x,
        body.y,
        body.width,
        body.height.saturating_sub(composer_h),
    );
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
    let shown = if secret {
        "•".repeat(
            app.composer
                .chars()
                .count()
                .min(body.width.saturating_sub(4) as usize),
        )
    } else {
        tail_chars(&app.composer, body.width.saturating_sub(4) as usize)
    };
    let second = if app.chat_scroll > 0 && app.composer.is_empty() {
        Line::from(Span::styled(
            format!("  ↑ {} líneas arriba · Fin baja", app.chat_scroll.min(9999)),
            t.title_active(),
        ))
    } else if app.composer.is_empty() {
        Line::from(Span::styled(
            if awaiting {
                "  ? Responde arriba · Ctrl+C cancela"
            } else {
                "  Enter envía · rueda/↑↓ historial · Ctrl+O terminal · Esc lista"
            },
            t.muted(),
        ))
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
    let modal = app.show_help
        || app.launcher.is_some()
        || app.settings.is_some()
        || app.installer.is_some()
        || app.review.is_some()
        || app.picker.is_some()
        || app.psearch_open
        || app.git.is_some()
        || app.parallel.is_some()
        || app.plugin_ui.is_some();
    if active && !app.composer.is_empty() && !modal {
        let col = 3 + shown.chars().count() as u16;
        let x = comp.x.saturating_add(col.min(comp.width.saturating_sub(1)));
        frame.set_cursor_position(Position::new(x, comp.y + 1));
    }
}

/// Resumen de lo que cambió el agente en un turno (mensaje `changes`).
fn push_changes(lines: &mut Vec<Line>, body: &str, t: &Theme, width: usize) {
    let Some(files) = crate::review::parse_summary(body) else {
        return;
    };
    let (add, del) = files
        .iter()
        .fold((0, 0), |(a, d), (c, _)| (a + c.added, d + c.removed));
    let pending = files
        .iter()
        .filter(|(_, d)| *d == crate::review::Decision::Pending)
        .count();
    lines.push(Line::from(vec![
        Span::styled(" Cambios", t.title_active()),
        Span::styled(
            format!(
                "  {} archivo{} ",
                files.len(),
                if files.len() == 1 { "" } else { "s" }
            ),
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
        lines.push(Line::from(Span::styled(
            format!("  … y {} más", files.len() - 8),
            t.muted(),
        )));
    }
    let hint = if pending > 0 {
        "  Ctrl+D revisar o deshacer"
    } else {
        "  revisado · Ctrl+D para ver"
    };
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
    let rect = Rect::new(
        area.x + (area.width - w) / 2,
        area.y + 1.min(area.height),
        w,
        h,
    );
    frame.render_widget(Clear, rect);
    let title = match p.kind {
        crate::finder::PickKind::Repos => " Cambiar de repo ",
        crate::finder::PickKind::Mention => " Mencionar archivo en el chat ",
        crate::finder::PickKind::Commands => " Comandos ",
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
        Line::from(vec![
            Span::styled(" › ", t.title_active()),
            Span::styled(placeholder, t.muted()),
        ])
    } else {
        Line::from(vec![
            Span::styled(" › ", t.title_active()),
            Span::styled(p.query.clone(), t.body()),
        ])
    }];
    let open: Vec<String> = app
        .open_roots
        .iter()
        .map(|r| r.to_string_lossy().into_owned())
        .collect();
    let here = app.tree.root.to_string_lossy().into_owned();
    let start = p.sel.saturating_sub(rows - 1);
    for (row, idx) in p.hits.iter().enumerate().skip(start).take(rows) {
        let item = &p.items[*idx];
        let on = row == p.sel;
        let style = if on { t.selected() } else { t.body() };
        let (dir, name) = match item.rsplit_once('/') {
            _ if p.kind == crate::finder::PickKind::Commands => match item.split_once("  ·  ") {
                Some((label, keys)) => (keys.to_owned(), label.to_owned()),
                None => (String::new(), item.clone()),
            },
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
    frame.render_widget(
        Paragraph::new(lines).style(t.surface()),
        Rect::new(
            inner.x,
            inner.y,
            inner.width,
            inner.height.saturating_sub(1),
        ),
    );
    let foot = if repos {
        "Enter cambia (● actual, ○ abierto: sigue corriendo) · ↑↓ elegir · Esc"
    } else {
        "Enter abre · ↑↓ elegir · Esc"
    };
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            format!(" {} resultados · {foot}", p.hits.len()),
            t.muted(),
        )))
        .style(t.surface()),
        Rect::new(
            inner.x,
            inner.y + inner.height.saturating_sub(1),
            inner.width,
            1,
        ),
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
        out.push(Line::from(Span::styled(
            "Archivo binario: sin vista de texto.",
            t.muted(),
        )));
        return out;
    }
    if d.hunks.is_empty() {
        out.push(Line::from(Span::styled(
            "Sin diferencias de texto (archivo vacío o solo permisos).",
            t.muted(),
        )));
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
    let Some(p) = app.parallel.as_ref() else {
        return;
    };
    let w = area.width.saturating_sub(4).min(90).max(30);
    let h = (p.agents.len() as u16 + 11).min(area.height);
    let rect = Rect::new(
        area.x + (area.width - w) / 2,
        area.y + (area.height.saturating_sub(h)) / 3,
        w,
        h,
    );
    frame.render_widget(Clear, rect);
    let block = Block::default()
        .title(Line::from(Span::styled(
            " Mismo encargo a varios agentes ",
            t.title_active(),
        )))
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
        let name = crate::agents::PRESETS
            .iter()
            .find(|x| x.command == *cmd)
            .map_or(*cmd, |x| x.name);
        let row = if i == p.sel { t.selected() } else { t.body() };
        let check = if *on { "[x]" } else { "[ ]" };
        let tail = if *installed { "" } else { "  (no instalado)" };
        lines.push(Line::from(vec![
            Span::styled(
                format!("{} {check} {name}", if i == p.sel { "›" } else { " " }),
                if *installed { row } else { t.muted() },
            ),
            Span::styled(tail, t.muted()),
        ]));
    }
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled("Encargo:", t.title_active())));
    lines.push(Line::from(vec![
        Span::styled(" › ", t.title_active()),
        Span::styled(p.text.clone(), t.body()),
    ]));
    lines.push(Line::from(""));
    let note = if p.note.is_empty() {
        "↑↓ elegir · Tab marcar · escribe el encargo · Enter lanzar · Esc cancelar".to_string()
    } else {
        p.note.clone()
    };
    lines.push(Line::from(Span::styled(
        note,
        if p.note.is_empty() {
            t.muted()
        } else {
            Style::default().fg(t.warn).bg(t.bg)
        },
    )));
    let input_row = inner.y + 2 + p.agents.len() as u16 + 2;
    frame.render_widget(
        Paragraph::new(lines)
            .wrap(Wrap { trim: false })
            .style(t.surface()),
        inner,
    );
    let x = inner.x
        + 3
        + p.text
            .chars()
            .count()
            .min(inner.width.saturating_sub(4) as usize) as u16;
    if input_row < inner.y + inner.height {
        frame.set_cursor_position(Position::new(x, input_row + 1));
    }
}

/// Panel de git (Alt+G): archivos cambiados, diff, preparar y commit.
fn draw_git(frame: &mut Frame, area: Rect, app: &App, t: &Theme) {
    let Some(g) = app.git.as_ref() else { return };
    // Pantalla completa (menos la barra de título): nada de fondo asomando.
    let rect = Rect::new(
        area.x,
        area.y + 1.min(area.height),
        area.width,
        area.height.saturating_sub(1),
    );
    frame.render_widget(Clear, rect);
    let branch = if g.branch.is_empty() {
        String::new()
    } else {
        format!("· {} ", g.branch)
    };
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
    let list_w = (inner.width / 3)
        .clamp(22, 46)
        .min(inner.width.saturating_sub(10));
    let list = Rect::new(inner.x, inner.y, list_w, body_h);
    let diff_area = Rect::new(
        inner.x + list_w + 1,
        inner.y,
        inner.width.saturating_sub(list_w + 1),
        body_h,
    );

    // Archivos: ● preparado (entrará al commit), letra del cambio.
    let staged_n = g.entries.iter().filter(|e| e.staged()).count();
    let mut rows = vec![Line::from(Span::styled(
        format!(" {} cambios · {} preparados", g.entries.len(), staged_n),
        t.muted(),
    ))];
    if g.entries.is_empty() {
        rows.push(Line::from(Span::styled(
            " Todo limpio: no hay cambios.",
            t.body(),
        )));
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
        let color = if e.staged() {
            Style::default().fg(t.ok).bg(t.bg)
        } else {
            t.muted()
        };
        rows.push(Line::from(vec![
            Span::styled(if on { "›" } else { " " }, style),
            Span::styled(format!("{mark} "), if on { style } else { color }),
            Span::styled(
                format!("{} ", e.letter()),
                if on { style } else { t.muted() },
            ),
            Span::styled(
                tail_chars(&e.path, list_w.saturating_sub(6) as usize),
                style,
            ),
        ]));
    }
    frame.render_widget(Paragraph::new(rows).style(t.surface()), list);

    // Diff del archivo elegido.
    let mut out = vec![];
    if let Some(e) = g.current() {
        let view = if g.show_staged {
            "preparado (entra al commit)"
        } else {
            "sin preparar"
        };
        let other = if e.staged() && e.unstaged() {
            " · Tab ver el otro"
        } else {
            ""
        };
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
    frame.render_widget(
        Paragraph::new(out.into_iter().skip(start).collect::<Vec<_>>()).style(t.surface()),
        diff_area,
    );

    // Pie: mensaje del commit o teclas.
    let foot = Rect::new(inner.x, inner.y + body_h, inner.width, footer_h);
    let note_style = if g.confirm_discard {
        Style::default().fg(t.warn).bg(t.bg)
    } else {
        t.title_active()
    };
    let lines = if let Some(msg) = &g.message {
        vec![
            Line::from(Span::styled(
                format!(" Mensaje del commit ({staged_n} archivos preparados):"),
                t.title_active(),
            )),
            Line::from(vec![
                Span::styled(" › ", t.title_active()),
                Span::styled(msg.clone(), t.body()),
            ]),
            Line::from(Span::styled(
                if g.note.is_empty() {
                    " Enter commit · Esc cancelar".to_string()
                } else {
                    format!(" {}", g.note)
                },
                t.muted(),
            )),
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
        let x = foot.x
            + 3
            + msg
                .chars()
                .count()
                .min(foot.width.saturating_sub(4) as usize) as u16;
        frame.set_cursor_position(Position::new(x, foot.y + 1));
    }
}

/// Búsqueda en el proyecto (Alt+F): resultados `archivo:línea` con la coincidencia resaltada.
fn draw_project_search(frame: &mut Frame, area: Rect, app: &App, t: &Theme) {
    let Some(ps) = app.psearch.as_ref() else {
        return;
    };
    let w = area.width.saturating_sub(4).min(130).max(30);
    let h = area.height.saturating_sub(2).max(6);
    let rect = Rect::new(
        area.x + (area.width - w) / 2,
        area.y + 1.min(area.height),
        w,
        h,
    );
    frame.render_widget(Clear, rect);
    let block = Block::default()
        .title(Line::from(Span::styled(
            " Buscar en el proyecto ",
            t.title_active(),
        )))
        .borders(Borders::ALL)
        .border_style(t.border_active())
        .style(t.surface());
    let inner = block.inner(rect);
    frame.render_widget(block, rect);
    let iw = inner.width as usize;
    let rows = (inner.height as usize).saturating_sub(2).max(1);

    let mut lines = vec![if ps.query.is_empty() {
        Line::from(vec![
            Span::styled(" › ", t.title_active()),
            Span::styled("texto a buscar en todos los archivos", t.muted()),
        ])
    } else {
        Line::from(vec![
            Span::styled(" › ", t.title_active()),
            Span::styled(ps.query.clone(), t.body()),
        ])
    }];
    let hl = Style::default().fg(t.bar_bg).bg(t.warn);
    let qlen = ps.searched.chars().count();
    let start = ps.sel.saturating_sub(rows - 1);
    for (i, hit) in ps.hits.iter().enumerate().skip(start).take(rows) {
        let on = i == ps.sel;
        let base = if on { t.selected() } else { t.body() };
        let loc = format!(
            "{}{}:{} ",
            if on { "›" } else { " " },
            tail_chars(&hit.path, iw / 3),
            hit.line
        );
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
    frame.render_widget(
        Paragraph::new(lines).style(t.surface()),
        Rect::new(
            inner.x,
            inner.y,
            inner.width,
            inner.height.saturating_sub(1),
        ),
    );
    let state = if ps.note.is_empty() {
        "Enter busca".to_string()
    } else {
        ps.note.clone()
    };
    let keys = if ps.query != ps.searched {
        "Enter buscar · Esc cerrar"
    } else {
        "Enter abrir · ↑↓ RePág AvPág · Esc cerrar (Alt+F la reabre)"
    };
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(format!(" {state}"), t.title_active()),
            Span::styled(format!(" · {keys}"), t.muted()),
        ]))
        .style(t.surface()),
        Rect::new(
            inner.x,
            inner.y + inner.height.saturating_sub(1),
            inner.width,
            1,
        ),
    );
    let x = inner.x + 3 + ps.query.chars().count().min(iw.saturating_sub(4)) as u16;
    frame.set_cursor_position(Position::new(x, inner.y));
}

/// Pantalla de revisión: archivos a la izquierda, diff del archivo a la derecha.
fn draw_review(frame: &mut Frame, area: Rect, app: &App, t: &Theme) {
    let Some(r) = app.review.as_ref() else { return };
    // Pantalla completa (menos la barra de título): nada de fondo asomando.
    let rect = Rect::new(
        area.x,
        area.y + 1.min(area.height),
        area.width,
        area.height.saturating_sub(1),
    );
    frame.render_widget(Clear, rect);
    let block = Block::default()
        .title(Line::from(Span::styled(
            " Revisar cambios del agente ",
            t.title_active(),
        )))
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
    let list_w = (inner.width / 3)
        .clamp(20, 42)
        .min(inner.width.saturating_sub(10));
    let list = Rect::new(inner.x, inner.y, list_w, body_h);
    let diff_area = Rect::new(
        inner.x + list_w + 1,
        inner.y,
        inner.width.saturating_sub(list_w + 1),
        body_h,
    );

    // Lista de archivos.
    let mut rows = vec![];
    for (i, f) in r.files.iter().enumerate() {
        let on = i == r.sel;
        let style = if on { t.selected() } else { t.body() };
        let name = tail_chars(&f.change.path, list_w.saturating_sub(14) as usize);
        rows.push(Line::from(vec![
            Span::styled(
                format!(
                    "{} {} {} ",
                    if on { "›" } else { " " },
                    f.decision.mark(),
                    f.change.status
                ),
                style,
            ),
            Span::styled(name, style),
            Span::styled(
                format!(" +{} −{}", f.change.added, f.change.removed),
                if on { style } else { t.muted() },
            ),
        ]));
    }
    let skip = r.sel.saturating_sub(body_h as usize - 1);
    frame.render_widget(
        Paragraph::new(rows.into_iter().skip(skip).collect::<Vec<_>>()).style(t.surface()),
        list,
    );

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
                                Span::styled(
                                    text,
                                    if i == r.hunk {
                                        t.title_active()
                                    } else {
                                        t.muted()
                                    },
                                ),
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
        let pending = r
            .files
            .iter()
            .filter(|f| f.decision == crate::review::Decision::Pending)
            .count();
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
            Line::from(Span::styled(
                note,
                if r.confirm_all {
                    Style::default().fg(t.warn).bg(t.bg)
                } else {
                    t.title_active()
                },
            )),
            Line::from(Span::styled(keys, t.muted())),
        ])
        .style(t.surface()),
        Rect::new(inner.x, inner.y + body_h, inner.width, footer_h),
    );
}

/// Pregunta del agente como tarjeta: qué pide, el detalle y las opciones numeradas.
fn push_question(lines: &mut Vec<Line>, q: &crate::chat::Question, t: &Theme, width: usize) {
    let warn = Style::default()
        .fg(t.warn)
        .bg(t.bg)
        .add_modifier(Modifier::BOLD);
    let bar = Style::default().fg(t.warn).bg(t.bg);
    let inner = width.saturating_sub(3).max(8);
    lines.push(Line::from(""));
    let header = if q.header.is_empty() {
        "El agente necesita tu respuesta".to_string()
    } else {
        q.header.clone()
    };
    for (i, part) in wrap_words(&format!("? {header}"), inner.saturating_sub(1))
        .into_iter()
        .enumerate()
    {
        let lead = if i == 0 { " ┌ " } else { " │ " };
        lines.push(Line::from(vec![
            Span::styled(lead, bar),
            Span::styled(part, warn),
        ]));
    }
    let mut body: Vec<Line> = vec![];
    push_wrapped(&mut body, &q.title, t.body(), inner);
    for l in body {
        let mut spans = vec![Span::styled(" │", bar)];
        spans.extend(l.spans);
        lines.push(Line::from(spans));
    }
    lines.push(Line::from(Span::styled(" │", bar)));
    let key = Style::default()
        .fg(t.accent)
        .bg(t.bg)
        .add_modifier(Modifier::BOLD);
    for (i, c) in q.choices.iter().enumerate() {
        let mut opt: Vec<Line> = vec![];
        push_wrapped(&mut opt, &c.label, t.body(), inner.saturating_sub(4));
        for (k, l) in opt.into_iter().enumerate() {
            let num = if k == 0 {
                format!(" {:>2} ", i + 1)
            } else {
                "    ".into()
            };
            let mut spans = vec![Span::styled(" │", bar), Span::styled(num, key)];
            spans.extend(l.spans);
            lines.push(Line::from(spans));
        }
    }
    let how = if q.takes_text() {
        "Escribe tu respuesta abajo y Enter · o el número de una opción"
    } else {
        "Escribe el número de la opción abajo y Enter"
    };
    let parts = wrap_words(how, inner.saturating_sub(1));
    let last = parts.len() - 1;
    for (i, part) in parts.into_iter().enumerate() {
        let lead = if i == last { " └ " } else { " │ " };
        lines.push(Line::from(vec![
            Span::styled(lead, bar),
            Span::styled(part, t.muted()),
        ]));
    }
}

fn push_wrapped(lines: &mut Vec<Line>, text: &str, style: Style, width: usize) {
    let width = width.max(1);
    for para in text.split('\n') {
        if para.is_empty() {
            lines.push(Line::from(""));
            continue;
        }
        for piece in wrap_words(para, width) {
            lines.push(Line::from(Span::styled(format!("  {piece}"), style)));
        }
    }
}

/// Parte un párrafo en líneas de `width` caracteres sin cortar palabras (salvo las
/// que solas no caben, como una URL larga).
pub fn wrap_words(para: &str, width: usize) -> Vec<String> {
    let width = width.max(1);
    let mut out = vec![];
    let mut cur = String::new();
    let mut cur_len = 0;
    // Conserva la sangría inicial del párrafo (listas, código).
    let indent: String = para.chars().take_while(|c| *c == ' ').collect();
    for word in para.trim_start_matches(' ').split(' ') {
        let wlen = word.chars().count();
        let sep = if cur_len == 0 { 0 } else { 1 };
        if cur_len > 0 && cur_len + sep + wlen > width {
            out.push(std::mem::take(&mut cur));
            cur_len = 0;
        }
        if cur_len == 0 && out.is_empty() && !indent.is_empty() && indent.len() < width / 2 {
            cur.push_str(&indent);
            cur_len = indent.chars().count();
        }
        if cur_len > 0 && !cur.ends_with(' ') {
            cur.push(' ');
            cur_len += 1;
        }
        // Palabra más larga que la línea: se corta a la fuerza.
        let mut rest: Vec<char> = word.chars().collect();
        while cur_len + rest.len() > width && !rest.is_empty() {
            let take = width.saturating_sub(cur_len).max(1).min(rest.len());
            cur.extend(rest.drain(..take));
            out.push(std::mem::take(&mut cur));
            cur_len = 0;
        }
        cur_len += rest.len();
        cur.extend(rest);
    }
    if !cur.is_empty() || out.is_empty() {
        out.push(cur);
    }
    out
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
    let installer = app
        .pty(which)
        .sessions
        .get(app.pty(which).active)
        .and_then(|s| s.installer)
        .and_then(|i| PRESETS.get(i));
    let label = if let Some(preset) = installer {
        format!("Instalar {}", preset.name)
    } else if count > 1 {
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
    let footer = u16::from(installer.is_some() && inner.height >= 4);
    let body = Rect::new(inner.x, inner.y + 1, inner.width, inner.height - 1 - footer);

    let titles: Vec<(String, bool)> = app
        .pty(which)
        .sessions
        .iter()
        .map(|s| (s.title.clone(), s.exited() && s.exit_code != Some(0)))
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
    frame.render_widget(
        Paragraph::new(Line::from(spans)).style(t.surface()),
        tab_area,
    );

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
                    Style::default()
                        .fg(t.fg_bright)
                        .bg(t.line_bg)
                        .add_modifier(Modifier::BOLD)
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
            msg.push(Line::from(Span::styled(
                "  No hay terminales abiertas.",
                t.body(),
            )));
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

    let show_cursor =
        active && !show_help && !leader && !launcher_open && !settings_open && !installer_open;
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
    if footer > 0 {
        let (message, style) = match session.exit_code {
            Some(0) => (
                "Instalado · Enter abre el chat".to_owned(),
                t.title_active(),
            ),
            Some(code) => (
                format!("Error {code} · Enter reintenta · Esc salir"),
                warn_bar,
            ),
            None => ("Instalando… · Ctrl+C cancela".to_owned(), t.muted()),
        };
        let area = Rect::new(body.x, body.bottom(), body.width, 1);
        frame.render_widget(Paragraph::new(message).style(style), area);
    }
    if exited && footer == 0 {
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

fn draw_launcher(frame: &mut Frame, area: Rect, app: &App, sel: usize, t: &Theme) {
    let choices = app.agent_choices();
    let width = area.width.clamp(30, 76);
    let height = (choices.len() as u16 + 7).min(area.height);
    let x = area.x + (area.width.saturating_sub(width)) / 2;
    let y = area.y + (area.height.saturating_sub(height)) / 2;
    let rect = Rect::new(x, y, width.min(area.width), height);

    frame.render_widget(Clear, rect);
    let block = Block::default()
        .title(Line::from(vec![Span::styled(
            " Nuevo agente ",
            t.title_active(),
        )]))
        .borders(Borders::ALL)
        .border_style(t.border_active())
        .style(t.surface())
        .padding(Padding::uniform(1));

    let mut lines: Vec<Line> = Vec::new();
    lines.push(Line::from(vec![
        Span::styled("Buscar: ", t.title_active()),
        Span::styled(app.agent_query.clone(), t.body()),
    ]));
    lines.push(Line::from(""));
    for (i, choice) in choices.iter().enumerate() {
        let selected = i == sel;
        let style = if selected { t.selected() } else { t.body() };
        let marker = if selected { "›" } else { " " };
        lines.push(Line::from(vec![
            Span::styled(format!("{marker} "), style),
            Span::styled(format!("{}  ", choice.name), style),
            Span::styled(choice.description.clone(), t.muted()),
        ]));
    }
    if choices.is_empty() {
        lines.push(Line::from(Span::styled("Sin resultados", t.muted())));
    }
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        "↑↓ elegir · escribe para filtrar · Enter crear · Esc cerrar",
        t.muted(),
    )));

    frame.render_widget(Paragraph::new(lines).block(block), rect);
}

// ------------------------------------------------------------------- editor

fn clip_cells(
    cells: &[Cell],
    scroll_x: usize,
    width: usize,
    bg: Option<Color>,
) -> Vec<Span<'static>> {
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
        // El fondo de la línea solo donde la celda no trae uno propio (la selección sí).
        if let (Some(bg), None) = (bg, st.bg) {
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
    let shown_path = match app.editor.path.as_ref() {
        Some(p) => {
            let rel = p
                .strip_prefix(&app.tree.root)
                .unwrap_or(p)
                .display()
                .to_string();
            if app.editor.dirty {
                format!("{rel} ●")
            } else {
                rel
            }
        }
        None if app.editor.dirty => "[sin nombre] ●".to_string(),
        None => "bienvenida".to_string(),
    };
    #[cfg(unix)]
    let remote_index = if active { app.remote_tab_active } else { None };
    #[cfg(not(unix))]
    let remote_index: Option<usize> = None;
    let panel_title = if let Some(index) = remote_index {
        app.remote_tabs
            .get(index)
            .map(|tab| format!("Remoto · {}", tab.title()))
            .unwrap_or_else(|| format!("Editor · {shown_path}"))
    } else if app.chat_tab_active {
        app.open_chat
            .and_then(|id| app.chats.iter().find(|c| c.id == id))
            .map(|chat| format!("Agente · {}", chat.title))
            .unwrap_or_else(|| format!("Editor · {shown_path}"))
    } else {
        format!("Editor · {shown_path}")
    };
    let title = title_line('2', &panel_title, active, t);
    let block = panel_block(title, active, t);
    let mut inner = block.inner(area);
    frame.render_widget(block, area);

    // El chat abierto es una pestaña virtual junto a las pestañas de código.
    let titles = app.tab_titles();
    #[cfg(unix)]
    let has_remote_tabs = !app.remote_tabs.is_empty();
    #[cfg(not(unix))]
    let has_remote_tabs = false;
    if (titles.len() > 1 || app.open_chat.is_some() || has_remote_tabs) && inner.height > 2 {
        let label = |(name, dirty, _): &(String, bool, bool)| {
            format!(" {name}{} ", if *dirty { " ●" } else { "" })
        };
        let widths: Vec<u16> = titles
            .iter()
            .map(|t| label(t).chars().count() as u16 + 1)
            .collect();
        let active_i = titles.iter().position(|t| t.2).unwrap_or(0);
        let mut x = inner.x;
        let mut spans = vec![];
        if let Some(chat) = app
            .open_chat
            .and_then(|id| app.chats.iter().find(|c| c.id == id))
        {
            let name = format!(
                " {} ",
                fit_chars(&chat.title, inner.width.saturating_div(3) as usize)
            );
            let w = (name.chars().count() as u16).min(inner.width.saturating_sub(1));
            let style = if app.chat_tab_active {
                Style::default()
                    .fg(t.bg)
                    .bg(t.accent)
                    .add_modifier(Modifier::BOLD)
            } else {
                t.muted()
            };
            app.add_zone(x, inner.y, w, 1, crate::app::ZoneKind::ChatTab);
            spans.push(Span::styled(name, style));
            spans.push(Span::styled("│", t.muted()));
            x = x.saturating_add(w + 1);
        }
        let room = inner
            .width
            .saturating_sub(x.saturating_sub(inner.x))
            .saturating_sub(12);
        let (mut a, mut b) = (active_i, active_i + 1);
        let mut used = widths[active_i];
        loop {
            let mut grew = false;
            if b < titles.len() && used + widths[b] <= room {
                used += widths[b];
                b += 1;
                grew = true;
            }
            if a > 0 && used + widths[a - 1] <= room {
                a -= 1;
                used += widths[a];
                grew = true;
            }
            if !grew {
                break;
            }
        }
        let more = Style::default()
            .fg(t.accent)
            .bg(t.bg)
            .add_modifier(Modifier::BOLD);
        if a > 0 {
            let s = format!("‹ {a} ");
            app.add_zone(
                x,
                inner.y,
                s.chars().count() as u16,
                1,
                crate::app::ZoneKind::Tab {
                    panel: Panel::Editor,
                    index: a - 1,
                },
            );
            x += s.chars().count() as u16;
            spans.push(Span::styled(s, more));
        }
        for i in a..b {
            let text = label(&titles[i]);
            let style = if titles[i].2 && !app.chat_tab_active {
                Style::default()
                    .fg(t.bg)
                    .bg(t.accent)
                    .add_modifier(Modifier::BOLD)
            } else {
                t.muted()
            };
            let w = text.chars().count() as u16;
            app.add_zone(
                x,
                inner.y,
                w,
                1,
                crate::app::ZoneKind::Tab {
                    panel: Panel::Editor,
                    index: i,
                },
            );
            spans.push(Span::styled(text, style));
            spans.push(Span::styled("│", t.muted()));
            x += w + 1;
        }
        if b < titles.len() {
            let s = format!(" {} ›", titles.len() - b);
            app.add_zone(
                x,
                inner.y,
                s.chars().count() as u16,
                1,
                crate::app::ZoneKind::Tab {
                    panel: Panel::Editor,
                    index: b,
                },
            );
            spans.push(Span::styled(s, more));
        }
        frame.render_widget(
            Paragraph::new(Line::from(spans)).style(t.surface()),
            Rect::new(inner.x, inner.y, inner.width, 1),
        );
        inner = Rect::new(inner.x, inner.y + 1, inner.width, inner.height - 1);
    }

    if app.chat_tab_active && app.open_chat.is_some() {
        app.editor_cursor = None;
        app.editor_text = (0, 0, 0, 0);
        draw_transcript(frame, inner, app, t, active);
        return;
    }

    #[cfg(unix)]
    if let Some(index) = remote_index {
        app.editor_cursor = None;
        app.editor_text = (0, 0, 0, 0);
        if inner.width < 1 || inner.height < 1 {
            return;
        }
        let show_cursor = active && !app.show_help;
        if let Some(tab) = app.remote_tabs.get_mut(index) {
            tab.resize(inner.height, inner.width);
            tab.parser.set_scrollback(tab.scroll);
            let (lines, cursor, hidden_cursor, scrollback) = {
                let screen = tab.parser.screen();
                (
                    screen_lines(screen, inner.height, inner.width, t),
                    screen.cursor_position(),
                    screen.hide_cursor(),
                    screen.scrollback(),
                )
            };
            tab.scroll = scrollback;
            frame.render_widget(Paragraph::new(lines), inner);
            let interrupted = tab
                .session
                .as_ref()
                .is_some_and(|session| session.interrupted);
            let status = if interrupted {
                Some("Sesión interrumpida al reiniciar el daemon · historial recuperado".into())
            } else {
                tab.error
                    .as_ref()
                    .map(|error| format!("Error remoto: {error}"))
                    .or_else(|| {
                        tab.exit_code
                            .map(|code| format!("Proceso terminado · código {code}"))
                    })
            };
            if let Some(status) = status {
                let y = inner.y.saturating_add(inner.height.saturating_sub(1));
                frame.render_widget(
                    Paragraph::new(status)
                        .style(Style::default().fg(t.warn).bg(t.bg))
                        .wrap(Wrap { trim: true }),
                    Rect::new(inner.x, y, inner.width, 1),
                );
            }
            if show_cursor
                && !hidden_cursor
                && scrollback == 0
                && tab.exit_code.is_none()
                && !interrupted
            {
                let (row, col) = cursor;
                if row < inner.height && col < inner.width {
                    frame.set_cursor_position(Position::new(inner.x + col, inner.y + row));
                }
            }
        }
        return;
    }

    if inner.width < 10 || inner.height < 1 {
        return;
    }

    let show_cursor = active && !app.show_help && app.settings.is_none() && app.installer.is_none();
    app.editor_cursor = None;
    if app.editor.welcome {
        app.editor_text = (0, 0, 0, 0);
        draw_welcome(frame, inner, app, t);
        return;
    }
    let ed = &mut app.editor;

    let digits = ed.lines.len().to_string().len().max(3);
    let gutter_w = digits + 3; // "NNN │ "
    let text_w = (inner.width as usize).saturating_sub(gutter_w).max(1);
    let h = inner.height as usize;
    app.editor_text = (
        inner.x + gutter_w as u16,
        inner.y,
        text_w as u16,
        inner.height,
    );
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
        let worst = diags
            .iter()
            .filter(|d| d.line == idx)
            .map(|d| d.severity)
            .min();
        let diag_color = |sev: u8| match sev {
            1 => t.warn,
            2 => t.accent_alt,
            _ => t.fg_dim,
        };
        let num_style = if let Some(sev) = worst {
            Style::default()
                .fg(diag_color(sev))
                .bg(row_bg)
                .add_modifier(Modifier::BOLD)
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
            Span::styled(format!("{:>digits$}{mark}", idx + 1), num_style),
            Span::styled("│ ", Style::default().fg(t.fg_dim).bg(row_bg)),
        ];

        let sel = t.text_selection();
        let mut cells =
            ed.line_cells_sel(idx, Style::default().fg(t.fg_bright).bg(row_bg), Some(sel));
        // Subraya el tramo de cada error o advertencia.
        for d in diags.iter().filter(|d| d.line <= idx && d.end_line >= idx) {
            let line = &ed.lines[idx];
            let len = line.chars().count();
            let from = if d.line == idx {
                crate::lsp::from_utf16(line, d.start16)
            } else {
                0
            };
            let to = if d.end_line == idx {
                crate::lsp::from_utf16(line, d.end16)
            } else {
                len
            };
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

/// Avisos: confirmaciones como tarjeta en el centro; el resto, en un recuadro abajo
/// a la derecha que se oculta solo a los 8 segundos (o con la siguiente tecla).
fn draw_notice(frame: &mut Frame, area: Rect, app: &mut App, t: &Theme) {
    let text = app
        .chat_delete_confirm
        .as_ref()
        .map(|_| app.notice.clone())
        .or_else(|| {
            app.mcp_confirm
                .as_ref()
                .map(|confirm| confirm.message.clone())
        })
        .unwrap_or_else(|| {
            if !app.notice.is_empty() {
                app.notice.clone()
            } else {
                app.editor.message.clone()
            }
        });
    if text.is_empty() {
        return;
    }
    if app.notice_seen.0 != text {
        app.notice_seen = (text.clone(), Instant::now());
    }
    let confirm = app.confirming();
    if !confirm && app.notice_seen.1.elapsed() > Duration::from_secs(8) {
        return;
    }
    let max_w = if confirm { 62 } else { 56 };
    let w = area.width.saturating_sub(4).min(max_w).max(20);
    let inner_w = w.saturating_sub(4) as usize;
    // Altura según el texto ajustado.
    let rows: usize = text
        .split('\n')
        .map(|l| (l.chars().count().max(1) + inner_w - 1) / inner_w.max(1))
        .sum::<usize>()
        + if confirm { 4 } else { 2 };
    let h = (rows as u16).min(area.height.saturating_sub(2)).max(3);
    let rect = if confirm {
        Rect::new(
            area.x + (area.width - w) / 2,
            area.y + area.height.saturating_sub(h) / 2,
            w,
            h,
        )
    } else {
        Rect::new(
            area.x + area.width.saturating_sub(w + 1),
            area.y + area.height.saturating_sub(h + 1),
            w,
            h,
        )
    };
    frame.render_widget(Clear, rect);
    let color = if confirm { t.warn } else { t.accent };
    let mut block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(color).bg(t.bg))
        .style(t.surface())
        .padding(Padding::horizontal(1));
    if confirm {
        block = block
            .title(Line::from(Span::styled(
                " Confirmar ",
                Style::default()
                    .fg(t.warn)
                    .bg(t.bg)
                    .add_modifier(Modifier::BOLD),
            )))
            .padding(Padding::new(1, 1, 1, 0));
    }
    let mut lines: Vec<Line> = text
        .split('\n')
        .map(|l| Line::from(Span::styled(l.to_string(), t.body())))
        .collect();
    if confirm {
        let instructions = if app.chat_delete_confirm.is_some() {
            "y/Enter eliminar · n/Esc conservar"
        } else {
            "↑↓/PgUp/PgDn revisar · y permitir · n/Esc cancelar"
        };
        lines.push(Line::from(Span::styled(instructions, t.muted())));
    }
    let scroll = app
        .mcp_confirm
        .as_ref()
        .map(|confirmation| confirmation.scroll.min(u16::MAX as usize) as u16)
        .unwrap_or(0);
    frame.render_widget(
        Paragraph::new(lines)
            .wrap(Wrap { trim: false })
            .scroll((scroll, 0))
            .block(block),
        rect,
    );
}

/// Tarjeta de la primera vez: qué es y las cuatro cosas que hay que saber.
fn draw_intro(frame: &mut Frame, area: Rect, t: &Theme) {
    let w = area.width.saturating_sub(4).min(66).max(30);
    let h = 16u16.min(area.height);
    let rect = Rect::new(
        area.x + (area.width - w) / 2,
        area.y + area.height.saturating_sub(h) / 2,
        w,
        h,
    );
    frame.render_widget(Clear, rect);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(t.border_active())
        .style(t.surface())
        .padding(Padding::new(2, 2, 1, 0));
    let key = Style::default()
        .fg(t.accent)
        .bg(t.bg)
        .add_modifier(Modifier::BOLD);
    let row = |k: &str, d: &str| {
        Line::from(vec![
            Span::styled(format!("{k:<9}"), key),
            Span::styled(d.to_string(), t.body()),
        ])
    };
    let lines = vec![
        Line::from(Span::styled("Bienvenido a zk-terminal", t.title_active())),
        Line::from(Span::styled(
            "Un IDE en tu terminal, con agentes de IA.",
            t.muted(),
        )),
        Line::from(""),
        row("Escribe", "directo en el editor, como en VS Code"),
        row("Ctrl+P", "abre archivos · Alt+F busca en todo el proyecto"),
        row("F7", "chat con un agente · Ctrl+D revisa lo que cambió"),
        row("Alt+V", "abre una URL local en el navegador del sistema"),
        #[cfg(unix)]
        row(
            "Alt+R",
            "conecta sesiones remotas por SSH en pestañas del editor",
        ),
        row("Alt+O", "cambia de repo sin cerrar nada"),
        row("Alt+X", "todas las acciones por nombre · F1 ayuda"),
        Line::from(""),
        Line::from(Span::styled(
            "Con el ratón: clic en paneles y pestañas, rueda para desplazarte.",
            t.muted(),
        )),
        Line::from(""),
        Line::from(Span::styled(
            "Pulsa cualquier tecla para empezar",
            t.title_active(),
        )),
    ];
    frame.render_widget(
        Paragraph::new(lines)
            .wrap(Wrap { trim: false })
            .block(block),
        rect,
    );
}

/// Lo primero que se ve sin archivo abierto: qué hacer para empezar.
fn draw_welcome(frame: &mut Frame, area: Rect, app: &App, t: &Theme) {
    let key = Style::default()
        .fg(t.accent)
        .bg(t.bg)
        .add_modifier(Modifier::BOLD);
    let row = |k: &str, d: &str| {
        Line::from(vec![
            Span::styled(format!("    {k:<10}"), key),
            Span::styled(d.to_string(), t.body()),
        ])
    };
    let mut lines = vec![
        Line::from(""),
        Line::from(Span::styled("  Abre algo para empezar", t.title_active())),
        row("Ctrl+P", "abrir un archivo del repo"),
        row("Alt+3", "explorar las carpetas"),
        row("Alt+O", "abrir otro repo"),
        Line::from(""),
        Line::from(Span::styled("  Trabaja con IA", t.title_active())),
        row("F7", "chat con un agente"),
        row("Alt+A", "el mismo encargo a varios agentes"),
        Line::from(""),
        Line::from(Span::styled("  ¿Buscas algo más?", t.title_active())),
        row("Alt+X", "todas las acciones por nombre"),
        row("F1", "ayuda"),
        Line::from(""),
        Line::from(Span::styled(
            "  O empieza a escribir: esto se vuelve una hoja en blanco.",
            t.muted(),
        )),
    ];
    let open_tabs = app.tab_titles().len();
    if open_tabs > 1 {
        lines.insert(
            1,
            Line::from(Span::styled(
                format!(
                    "  Tienes {} pestañas abiertas · Alt+N para ir a ellas",
                    open_tabs - 1
                ),
                t.muted(),
            )),
        );
    }
    frame.render_widget(
        Paragraph::new(lines)
            .wrap(Wrap { trim: false })
            .style(t.surface()),
        area,
    );
}

/// Lista de autocompletado debajo (o encima) del cursor del editor.
fn draw_completion(frame: &mut Frame, area: Rect, app: &App, t: &Theme) {
    let (Some(c), Some((cx, cy))) = (app.completion.as_ref(), app.editor_cursor) else {
        return;
    };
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
    let y = if below {
        cy + 1
    } else {
        cy.saturating_sub(rows)
    };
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
            let style = if on {
                t.selected()
            } else {
                Style::default().fg(t.fg_bright).bg(t.line_bg)
            };
            let room = (w as usize).saturating_sub(it.label.chars().count() + 2);
            let detail: String = it.detail.chars().take(room.saturating_sub(1)).collect();
            Line::from(vec![
                Span::styled(format!(" {}", it.label), style),
                Span::styled(
                    format!("{:>room$}", detail),
                    if on {
                        style
                    } else {
                        Style::default().fg(t.fg_dim).bg(t.line_bg)
                    },
                ),
            ])
        })
        .collect();
    frame.render_widget(
        Paragraph::new(lines).style(Style::default().bg(t.line_bg)),
        rect,
    );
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

    let (chip_text, chip_bg) = if app.mcp_confirm.is_some() {
        (" MCP ".to_string(), t.warn)
    } else if app.installer.is_some() {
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

    // Los avisos no van en esta barra: salen en un recuadro (draw_notice).
    spans.push(Span::styled(" │", txt));
    if app.mcp_confirm.is_some() {
        hint(&mut spans, "y", "permitir MCP");
        hint(&mut spans, "n/Esc", "cancelar");
    } else if app.chat_delete_confirm.is_some() {
        hint(&mut spans, "y/Enter", "eliminar chat");
        hint(&mut spans, "n/Esc", "conservar");
    } else if app.installer.is_some() {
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
            let what = if p.target.is_dir() {
                "la carpeta y todo su contenido"
            } else {
                "el archivo"
            };
            spans.push(Span::styled(
                format!(" ¿Borrar {what} «{}»?", p.text),
                Style::default().fg(t.warn).bg(t.bar_bg),
            ));
            hint(&mut spans, "Enter", "borrar");
        } else {
            spans.push(Span::styled(
                format!(" {}▏", p.text),
                Style::default().fg(t.fg_bright).bg(t.bar_bg),
            ));
            if p.kind == crate::app::PromptKind::Preview {
                hint(&mut spans, "Enter", "abrir web");
                hint(&mut spans, "Ctrl+U", "limpiar");
            } else {
                hint(&mut spans, "Enter", "aceptar");
            }
        }
        hint(&mut spans, "Esc", "cancelar");
    } else if let Some(q) = &app.find {
        spans.push(Span::styled(
            format!(" «{q}»▏"),
            Style::default().fg(t.fg_bright).bg(t.bar_bg),
        ));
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
        let here = diags
            .iter()
            .filter(|d| d.line == ed.cy)
            .min_by_key(|d| d.severity);
        let mut r = String::new();
        if let Some(d) = here {
            let room = (area.width as usize / 2).max(20);
            let msg: String = d.message.chars().take(room).collect();
            r.push_str(&format!(
                " {} {msg} ",
                if d.severity == 1 { "✖" } else { "▲" }
            ));
        } else if !app.lsp.status.is_empty() {
            r.push_str(&format!(
                " {} ",
                app.lsp.status.chars().take(50).collect::<String>()
            ));
        }
        if errs + warns > 0 {
            r.push_str(&format!(" ✖{errs} ▲{warns} "));
        }
        r.push_str(&format!(
            " {}  Ln {}, Col {} ",
            ed.lang_name(),
            ed.cy + 1,
            ed.cx + 1
        ));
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

/// Ayuda (F1): secciones de lo esencial a lo avanzado. (teclas, qué hace)
pub const HELP: &[(&str, &[(&str, &str)])] = &[
    ("Empezar", &[
        ("Alt+X", "paleta de comandos: todas las acciones por nombre"),
        ("Ctrl+P", "abrir un archivo por nombre (archivo:42 va a la línea)"),
        ("F7", "nuevo chat con un agente (Junie, Codex, Claude, Gemini)"),
        #[cfg(unix)]
        ("Alt+R", "sesiones remotas: list, attach/recover ID, kill ID o new -- CMD"),
        ("Alt+V", "abrir una URL local en el navegador del sistema"),
        ("Alt+O", "cambiar de repo; los demás siguen abiertos y corriendo"),
        ("F1", "esta ayuda · escribe para filtrar"),
    ]),
    ("Editor", &[
        ("Escribir", "edita directo, como en VS Code"),
        ("Shift+flechas", "seleccionar (también arrastrando con el ratón) · Ctrl+A todo"),
        ("Ctrl+C / X / V", "copiar / cortar / pegar; sin selección, la línea entera"),
        ("Ctrl+Z / Ctrl+Y", "deshacer / rehacer"),
        ("Ctrl+S", "guardar"),
        ("Ctrl+F", "buscar en el archivo; Enter va al siguiente"),
        ("Ctrl+W", "cerrar la pestaña"),
        ("Alt+N / Alt+P", "pestaña siguiente / anterior (o Ctrl+RePág/AvPág, o clic)"),
        ("Tab / Shift+Tab", "sangría de las líneas seleccionadas"),
    ]),
    ("Código", &[
        ("F12", "ir a la definición"),
        ("Ctrl+Espacio", "autocompletar (también se abre tras . y ::)"),
        ("Alt+E", "siguiente error del archivo · Alt+Shift+E el anterior"),
    ]),
    ("Proyecto", &[
        ("Alt+F", "buscar texto en todo el proyecto"),
        ("Alt+G", "git: cambios, preparar (Espacio), commit (c), descartar (d)"),
        ("Archivos", "en el panel: n archivo nuevo · N carpeta · m renombrar · d borrar"),
    ]),
    ("Agentes", &[
        ("Enter", "envía el mensaje · Esc vuelve a la lista de chats"),
        ("@", "mencionar un archivo: su contenido va con el mensaje"),
        ("1, 2…", "responder cuando el agente pide permiso o pregunta; si acepta texto, escríbelo"),
        ("Ctrl+R", "reintentar el último mensaje (por ejemplo, si la respuesta no llegó)"),
        ("Ctrl+D", "revisar lo que cambió el agente: aceptar o rechazar por archivo o bloque; R R deshace el turno"),
        ("Alt+A", "mismo encargo a varios agentes, cada uno en su copia del repo; T trae el que elijas"),
        ("Ctrl+C", "cancelar la respuesta"),
        ("Ctrl+O", "abrir el agente en una terminal (iniciar sesión, autorizar un MCP)"),
        ("F8 / F9", "chat siguiente / anterior"),
        ("Rueda / ↑↓", "subir por el historial · Inicio / Fin"),
        ("ZK.md", "reglas del proyecto: van con el primer mensaje de cada chat"),
    ]),
    ("Paneles", &[
        ("Alt+1..4", "ir a chats · editor · archivos · terminal"),
        ("Alt+h/j/k/l", "moverse entre paneles (funciona también dentro de una terminal)"),
        ("Clic", "en un panel o en una pestaña para ir ahí"),
        ("F2 … F5", "ocultar o mostrar cada panel · Alt+Z zoom del panel activo"),
        ("F6", "tema de colores"),
        ("Ctrl+B", "modo navegación: t nueva terminal · a agente · x cerrar · Esc salir"),
        ("Ctrl+Q", "salir (avisa si hay cambios sin guardar o sesiones abiertas)"),
    ]),
];

/// Líneas de la ayuda, filtradas por `filter` y ajustadas a `width`.
pub fn help_lines(filter: &str, width: usize, t: &Theme) -> Vec<Line<'static>> {
    const KEYS: usize = 20;
    let f = filter.to_lowercase();
    let desc_w = width.saturating_sub(KEYS + 3).max(10);
    let mut out = vec![];
    for (section, rows) in HELP {
        let rows: Vec<_> = rows
            .iter()
            .filter(|(k, d)| {
                f.is_empty()
                    || k.to_lowercase().contains(&f)
                    || d.to_lowercase().contains(&f)
                    || section.to_lowercase().contains(&f)
            })
            .collect();
        if rows.is_empty() {
            continue;
        }
        if !out.is_empty() {
            out.push(Line::from(""));
        }
        out.push(Line::from(Span::styled(
            section.to_string(),
            t.title_active(),
        )));
        for (k, d) in rows {
            // Descripción con sangría colgante: las líneas siguientes quedan bajo la primera.
            let mut chunks: Vec<String> = vec![];
            let mut cur = String::new();
            for word in d.split(' ') {
                if !cur.is_empty() && cur.chars().count() + 1 + word.chars().count() > desc_w {
                    chunks.push(std::mem::take(&mut cur));
                }
                if !cur.is_empty() {
                    cur.push(' ');
                }
                cur.push_str(word);
            }
            chunks.push(cur);
            for (i, c) in chunks.into_iter().enumerate() {
                let key = if i == 0 {
                    format!("  {k:<KEYS$} ")
                } else {
                    " ".repeat(KEYS + 3)
                };
                out.push(Line::from(vec![
                    Span::styled(
                        key,
                        Style::default()
                            .fg(t.accent)
                            .bg(t.bg)
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(c, t.body()),
                ]));
            }
        }
    }
    if out.is_empty() {
        out.push(Line::from(Span::styled(
            format!("Nada coincide con «{filter}»"),
            t.muted(),
        )));
    }
    out
}

fn draw_help_modal(frame: &mut Frame, area: Rect, app: &mut App, t: &Theme) {
    let width = area.width.saturating_sub(4).clamp(30, 92);
    let height = area.height.saturating_sub(2).max(8);
    let rect = Rect::new(
        area.x + (area.width.saturating_sub(width)) / 2,
        area.y + (area.height.saturating_sub(height)) / 2,
        width,
        height,
    );
    frame.render_widget(Clear, rect);
    let block = Block::default()
        .title(Line::from(Span::styled(" Ayuda ", t.title_active())))
        .borders(Borders::ALL)
        .border_style(t.border_active())
        .style(t.surface())
        .padding(Padding::horizontal(1));
    let inner = block.inner(rect);
    frame.render_widget(block, rect);
    let body_h = inner.height.saturating_sub(2) as usize;
    let lines = help_lines(&app.help_filter, inner.width as usize, t);
    let max = lines.len().saturating_sub(body_h);
    app.help_scroll = app.help_scroll.min(max);
    let shown: Vec<Line> = lines
        .into_iter()
        .skip(app.help_scroll)
        .take(body_h)
        .collect();
    frame.render_widget(
        Paragraph::new(shown).style(t.surface()),
        Rect::new(inner.x, inner.y, inner.width, body_h as u16),
    );
    let more = if app.help_scroll < max {
        "  ↓ hay más"
    } else {
        ""
    };
    let input = if app.help_filter.is_empty() {
        Line::from(vec![
            Span::styled(" Buscar: ", t.muted()),
            Span::styled("escribe para filtrar", t.muted()),
            Span::styled(
                format!("   ↑↓ RePág AvPág rueda · Esc cerrar{more}"),
                t.muted(),
            ),
        ])
    } else {
        Line::from(vec![
            Span::styled(" Buscar: ", t.title_active()),
            Span::styled(app.help_filter.clone(), t.body()),
            Span::styled(format!("   Retroceso borra · Esc cerrar{more}"), t.muted()),
        ])
    };
    let foot_y = inner.y + inner.height.saturating_sub(1);
    frame.render_widget(
        Paragraph::new(input).style(t.surface()),
        Rect::new(inner.x, foot_y, inner.width, 1),
    );
}

fn draw_settings(frame: &mut Frame, area: Rect, sel: usize, t: &Theme) {
    let width = area.width.clamp(42, 68);
    let height = (THEMES.len() as u16 + 8).min(area.height);
    let x = area.x + (area.width.saturating_sub(width)) / 2;
    let y = area.y + (area.height.saturating_sub(height)) / 2;
    let rect = Rect::new(x, y, width.min(area.width), height);

    frame.render_widget(Clear, rect);
    let block = Block::default()
        .title(Line::from(Span::styled(
            " Configuración ",
            t.title_active(),
        )))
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

fn draw_plugins(frame: &mut Frame, area: Rect, ui: &crate::plugins::PluginUi, t: &Theme) {
    use crate::plugins::{PluginInput, PluginPage};

    let width = area
        .width
        .saturating_sub(4)
        .min(100)
        .max(24)
        .min(area.width);
    let height = area.height.min(26).max(1);
    let rect = Rect::new(
        area.x + area.width.saturating_sub(width) / 2,
        area.y + area.height.saturating_sub(height) / 2,
        width,
        height,
    );
    frame.render_widget(Clear, rect);

    let title = match ui.page {
        PluginPage::Plugins => " Plugins de Herdr ",
        PluginPage::Entries => " Entrypoints del plugin ",
        PluginPage::Input(PluginInput::Github) => " Instalar desde GitHub ",
        PluginPage::Input(PluginInput::Link) => " Vincular plugin local ",
        PluginPage::Confirm => " Confirmar ejecución ",
    };
    let block = Block::default()
        .title(Line::from(Span::styled(title, t.title_active())))
        .borders(Borders::ALL)
        .border_style(t.border_active())
        .style(t.surface())
        .padding(Padding::uniform(1));
    let inner = block.inner(rect);
    frame.render_widget(block, rect);

    let mut lines = Vec::new();
    match ui.page {
        PluginPage::Plugins => {
            lines.push(Line::from(Span::styled(
                "Instala desde GitHub o vincula una carpeta con herdr-plugin.toml.",
                t.body(),
            )));
            lines.push(Line::from(Span::styled(
                "g GitHub · l ruta local · Enter abrir · r actualizar · Esc cerrar",
                t.muted(),
            )));
            lines.push(Line::from(""));
            if ui.plugins.is_empty() {
                lines.push(Line::from(Span::styled(
                    "No hay plugins instalados o vinculados.",
                    t.muted(),
                )));
            } else {
                for (i, plugin) in ui.plugins.iter().enumerate() {
                    let style = if i == ui.plugin_sel {
                        t.selected()
                    } else {
                        t.body()
                    };
                    let marker = if i == ui.plugin_sel { "›" } else { " " };
                    lines.push(Line::from(Span::styled(
                        format!(
                            "{marker} {}  v{}  ({})",
                            plugin.manifest.name, plugin.manifest.version, plugin.manifest.id
                        ),
                        style,
                    )));
                }
                if let Some(plugin) = ui.plugins.get(ui.plugin_sel) {
                    lines.push(Line::from(""));
                    lines.push(Line::from(Span::styled(
                        plugin.manifest.description.clone(),
                        t.muted(),
                    )));
                    lines.push(Line::from(Span::styled(
                        format!(
                            "{} acciones · {} panes · {} builds · {} hooks · {} link handlers",
                            plugin.manifest.actions.len(),
                            plugin.manifest.panes.len(),
                            plugin.manifest.build.len(),
                            plugin.manifest.startup.len() + plugin.manifest.events.len(),
                            plugin.manifest.link_handlers.len()
                        ),
                        t.muted(),
                    )));
                    for handler in plugin.manifest.link_handlers.iter().take(3) {
                        let name = if handler.title.is_empty() {
                            &handler.id
                        } else {
                            &handler.title
                        };
                        lines.push(Line::from(Span::styled(
                            format!(
                                "link handler {name}: {} · {}",
                                handler.action, handler.pattern
                            ),
                            t.muted(),
                        )));
                    }
                }
            }
            if ui.loading {
                lines.push(Line::from(Span::styled(
                    "Descargando desde GitHub…",
                    t.title_active(),
                )));
            }
            if !ui.message.is_empty() {
                lines.push(Line::from(Span::styled(ui.message.clone(), t.warn)));
            }
        }
        PluginPage::Entries => {
            if let Some(plugin) = ui.plugins.get(ui.plugin_sel) {
                lines.push(Line::from(Span::styled(
                    format!(
                        "{} · v{} · requiere Herdr {}",
                        plugin.manifest.name,
                        plugin.manifest.version,
                        plugin.manifest.min_herdr_version
                    ),
                    t.body(),
                )));
            }
            lines.push(Line::from(Span::styled(
                "La API IPC de Herdr no está implementada; cada entrypoint corre como proceso en PTY.",
                t.warn,
            )));
            let entries = ui.entries();
            if entries.is_empty() {
                lines.push(Line::from(Span::styled(
                    "El manifiesto no declara comandos ejecutables.",
                    t.muted(),
                )));
            } else {
                for (i, entry) in entries.iter().enumerate() {
                    let style = if i == ui.entry_sel {
                        t.selected()
                    } else {
                        t.body()
                    };
                    let marker = if i == ui.entry_sel { "›" } else { " " };
                    lines.push(Line::from(Span::styled(
                        format!("{marker} [{}] {}", entry.category, entry.title),
                        style,
                    )));
                }
            }
            lines.push(Line::from(Span::styled(
                "Enter revisar y confirmar · Esc volver · build/hooks se ejecutan solo manualmente",
                t.muted(),
            )));
        }
        PluginPage::Input(kind) => {
            let prompt = match kind {
                PluginInput::Github => "GitHub: owner/repo o owner/repo/subdirectorio",
                PluginInput::Link => "Ruta a la carpeta del plugin (relativa al repo o absoluta)",
            };
            lines.push(Line::from(Span::styled(prompt, t.body())));
            lines.push(Line::from(""));
            lines.push(Line::from(vec![
                Span::styled("› ", t.title_active()),
                Span::styled(ui.input.clone(), t.body()),
            ]));
            lines.push(Line::from(""));
            if kind == PluginInput::Github {
                lines.push(Line::from(Span::styled(
                    "Se clona el código, pero no se ejecutan builds al instalar.",
                    t.warn,
                )));
            }
            lines.push(Line::from(Span::styled(
                "Enter continuar · Esc cancelar",
                t.muted(),
            )));
        }
        PluginPage::Confirm => {
            if let Some(command) = &ui.pending {
                lines.push(Line::from(Span::styled(
                    format!("{} · {}", command.plugin_name, command.title),
                    t.body(),
                )));
                lines.push(Line::from(Span::styled(
                    format!("Directorio: {}", command.plugin_root.display()),
                    t.muted(),
                )));
                lines.push(Line::from(Span::styled(
                    format!("argv: {:?}", command.command),
                    t.title_active(),
                )));
                if !command.description.is_empty() {
                    lines.push(Line::from(Span::styled(
                        command.description.clone(),
                        t.muted(),
                    )));
                }
            }
            lines.push(Line::from(""));
            lines.push(Line::from(Span::styled(
                "El plugin ejecutará código de terceros con tu usuario y entorno.",
                t.warn,
            )));
            lines.push(Line::from(Span::styled(
                "Ejecuta solo si revisaste el proyecto y confías en su autor.",
                t.warn,
            )));
            lines.push(Line::from(Span::styled(
                "y / Enter ejecutar · n / Esc cancelar",
                t.muted(),
            )));
        }
    }

    frame.render_widget(
        Paragraph::new(lines)
            .style(t.surface())
            .wrap(Wrap { trim: false }),
        inner,
    );
    if let PluginPage::Input(_) = ui.page {
        let x = inner.x
            + 2
            + ui.input
                .chars()
                .count()
                .min(inner.width.saturating_sub(4) as usize) as u16;
        frame.set_cursor_position(Position::new(x, inner.y.saturating_add(2)));
    }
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
            "Verás la salida del instalador en tiempo real.",
            t.muted(),
        )),
        Line::from(Span::styled(
            "Al terminar, se comprobará la versión del agente.",
            t.muted(),
        )),
        Line::from(""),
        Line::from(Span::styled(
            "Instalar, visible en el panel:",
            t.title_active(),
        )),
        Line::from(Span::styled(format!("  {}", p.install), t.body())),
        Line::from(Span::styled(format!("  {}", p.install_note), t.muted())),
        Line::from(""),
        Line::from(Span::styled(
            "Enter instalar · s abrir shell · Esc cancelar",
            t.muted(),
        )),
    ];
    frame.render_widget(
        Paragraph::new(lines)
            .block(block)
            .wrap(Wrap { trim: false }),
        rect,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyCode;
    use crossterm::event::{KeyEvent, KeyEventKind, KeyEventState, KeyModifiers};
    use ratatui::{backend::TestBackend, Terminal};

    fn screen_text(t: &Terminal<TestBackend>) -> String {
        let buf = t.backend().buffer();
        (0..buf.area.height)
            .map(|y| {
                (0..buf.area.width)
                    .map(|x| buf[(x, y)].symbol())
                    .collect::<String>()
            })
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
        assert!(
            screen.contains("Abrir archivo") && screen.contains("mod.rs"),
            "{screen}"
        );
        assert!(!screen.contains("mod.js"), "node_modules no aparece");
        app.on_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(app.picker.is_none());
        assert_eq!(
            app.editor.path.as_deref(),
            Some(base.join("src/ui/mod.rs").as_path())
        );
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
        assert_eq!(
            app.tabs.len(),
            2,
            "la bienvenida se reemplaza; dos pestañas"
        );
        assert_eq!(app.editor.lines[0], "dos");

        let mut t = Terminal::new(TestBackend::new(120, 30)).unwrap();
        t.draw(|f| draw(f, &mut app)).unwrap();
        let screen = screen_text(&t);
        assert!(
            screen.contains("uno.txt ●") && screen.contains("dos.txt"),
            "{screen}"
        );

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
            .find(|z| {
                matches!(
                    z.kind,
                    crate::app::ZoneKind::Tab {
                        panel: Panel::Editor,
                        index: 0
                    }
                )
            })
            .expect("pestaña clicable");
        app.on_click(zone.x + 1, zone.y);
        assert_eq!(app.editor.lines[0], "1uno");

        // Ctrl+W con cambios pide confirmar; la segunda vez cierra.
        app.on_key(KeyEvent::new(KeyCode::Char('w'), KeyModifiers::CONTROL));
        assert_eq!(app.tabs.len(), 2);
        app.on_key(KeyEvent::new(KeyCode::Char('w'), KeyModifiers::CONTROL));
        assert_eq!(app.tabs.len(), 1);
        assert_eq!(app.editor.lines[0], "dos");
        assert_eq!(
            std::fs::read_to_string(base.join("uno.txt")).unwrap(),
            "uno\n"
        );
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
        std::fs::write(
            base.join("src/a.rs"),
            "uno\n    let total = calcular_total();\n",
        )
        .unwrap();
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
        assert!(
            screen.contains("src/a.rs:2") && screen.contains("1 resultados"),
            "{screen}"
        );
        app.on_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(!app.psearch_open);
        assert_eq!(
            app.editor.path.as_deref(),
            Some(base.join("src/a.rs").as_path())
        );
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
        let typ = |app: &mut App, s: &str| {
            s.chars()
                .for_each(|c| app.on_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE)))
        };

        // Nuevo archivo dentro de la carpeta seleccionada (src/): se crea y se abre.
        app.focus(Panel::Files);
        app.tree.select_path(&base.join("src"));
        k(&mut app, KeyCode::Char('n'));
        assert_eq!(app.prompt.as_ref().unwrap().text, "src/");
        typ(&mut app, "nuevo.rs");
        k(&mut app, KeyCode::Enter);
        assert!(base.join("src/nuevo.rs").is_file());
        assert_eq!(
            app.editor.path.as_deref(),
            Some(base.join("src/nuevo.rs").as_path())
        );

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
        assert_eq!(
            app.editor.path.as_deref(),
            Some(base.join("src/lib/otro.rs").as_path())
        );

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
        let run = |args: &[&str]| {
            assert!(Command::new("git")
                .arg("-C")
                .arg(&base)
                .args(args)
                .status()
                .unwrap()
                .success())
        };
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
        assert!(
            screen_text(&t).contains("trabajo"),
            "la rama se ve en la barra"
        );

        app.on_key(KeyEvent::new(KeyCode::Char('g'), KeyModifiers::ALT));
        t.draw(|f| draw(f, &mut app)).unwrap();
        let screen = screen_text(&t);
        if std::env::var_os("ZK_SHOW").is_some() {
            println!("{screen}");
        }
        assert!(
            screen.contains("2 cambios · 0 preparados") && screen.contains("+agregado"),
            "{screen}"
        );

        // Preparar a.txt y hacer commit con un mensaje.
        app.on_key(KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE));
        app.on_key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::NONE));
        for c in "Agrega línea".chars() {
            app.on_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
        }
        app.on_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        let log = Command::new("git")
            .arg("-C")
            .arg(&base)
            .args(["log", "-1", "--format=%s"])
            .output()
            .unwrap();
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
        std::fs::write(
            base.join("Cargo.toml"),
            "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
        )
        .unwrap();
        let src = "fn doble(x: i32) -> i32 {\n    x * 2\n}\n\nfn main() {\n    let n: i32 = \"texto\";\n    let s = String::new();\n    println!(\"{}\", doble(n));\n    s\n}\n";
        std::fs::write(base.join("src/main.rs"), src).unwrap();
        let base = std::fs::canonicalize(&base).unwrap();
        let main = base.join("src/main.rs");
        let mut app = App::new(base.clone(), Some(main.clone()), None, false);
        let wait = |app: &mut App, what: &str, ok: &dyn Fn(&App) -> bool| {
            let t0 = Instant::now();
            while !ok(app) {
                app.lsp_tick();
                assert!(
                    t0.elapsed() < Duration::from_secs(180),
                    "rust-analyzer no respondió: {what}"
                );
                std::thread::sleep(Duration::from_millis(50));
            }
            println!("{:5.1}s {what}", t0.elapsed().as_secs_f32());
        };
        wait(&mut app, "error de tipos en la línea 6", &|a| {
            a.diags().iter().any(|d| d.line == 5 && d.severity == 1)
        });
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
        assert!(
            c.items[c.shown[0]].label.starts_with("push"),
            "{:?}",
            c.items[c.shown[0]].label
        );
        app.on_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(
            app.editor.lines[8].trim_start().starts_with("s.push"),
            "{}",
            app.editor.lines[8]
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn alt_x_palette_finds_commands_and_creates_rules() {
        let base = std::env::temp_dir().join(format!("zk-ui-palette-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let mut app = App::new(base.clone(), None, None, false);
        app.on_key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::ALT));
        for c in "reglas".chars() {
            app.on_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
        }
        let mut t = Terminal::new(TestBackend::new(120, 24)).unwrap();
        t.draw(|f| draw(f, &mut app)).unwrap();
        let screen = screen_text(&t);
        assert!(
            screen.contains("Comandos")
                && screen.contains("Reglas del proyecto para los agentes (ZK.md)"),
            "{screen}"
        );
        app.on_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(base.join("ZK.md").is_file());
        assert_eq!(
            app.editor.path.as_deref(),
            Some(base.join("ZK.md").as_path())
        );
        // «git» encuentra el panel y muestra su atajo.
        app.on_key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::ALT));
        for c in "git".chars() {
            app.on_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
        }
        t.draw(|f| draw(f, &mut app)).unwrap();
        assert!(screen_text(&t).contains("Alt+G"));
        app.on_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        let _ = std::fs::remove_dir_all(&base);
    }

    /// Capturas para revisar la interfaz: `cargo test ux_screens -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn ux_screens() {
        let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let (w, h) = (
            std::env::var("ZK_W")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(120),
            std::env::var("ZK_H")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(32),
        );
        let show = |title: &str, app: &mut App| {
            let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
            t.draw(|f| draw(f, app)).unwrap();
            println!("===== {title}\n{}", screen_text(&t));
        };
        let mut app = App::new(root.clone(), None, None, false);
        show("inicio sin archivo", &mut app);
        app.on_key(KeyEvent::new(KeyCode::F(1), KeyModifiers::NONE));
        show("ayuda F1", &mut app);
        for c in "pegar".chars() {
            app.on_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
        }
        show("ayuda filtrada «pegar»", &mut app);
        app.on_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        app.intro = true;
        show("primera vez", &mut app);
        app.on_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        let mut app = App::new(root.clone(), Some(root.join("src/finder.rs")), None, false);
        show("archivo abierto", &mut app);
        app.focus(Panel::Agents);
        show("panel de chats", &mut app);
        app.focus(Panel::Terminal);
        show("terminal", &mut app);

        // Chat con una pregunta de Codex en curso.
        let (events, rx) = std::sync::mpsc::channel();
        let (tx, _wire) = std::sync::mpsc::channel();
        app.chats.push(crate::persist::StoredChat { id: 77, agent: "codex".into(), title: "galería".into(), cli_session: None, draft: String::new(), messages: vec![crate::persist::StoredMsg { role: "user".into(), body: "ok esta pasando algo que esta mal, y es que la galeria que agregamos para el proyecto se ve negra y no combina con el resto de la web".into() }] });
        app.chat_jobs.push(crate::chat::Running::new(77, tx, rx));
        events
            .send(crate::chat::Event::Delta(
                "Voy a revisar la galería.".into(),
            ))
            .unwrap();
        events.send(crate::chat::Event::Question(crate::chat::Question {
            id: serde_json::json!(1),
            header: "Codex quiere ejecutar un comando".into(),
            title: "/bin/bash -lc 'npm run build'\nen /home/zackness/restructure-startupven\nMotivo: necesito compilar para revisar la galería".into(),
            choices: ["Permitir una vez", "Permitir siempre en esta sesión", "No permitir (el agente sigue)", "No permitir y detener el turno"].iter().map(|l| crate::chat::Choice { label: l.to_string(), ..Default::default() }).collect(),
            ..Default::default()
        })).unwrap();
        app.poll_chat();
        app.open_chat = Some(77);
        app.focus(Panel::Agents);
        show("pregunta de codex", &mut app);
    }

    #[test]
    fn wheel_scrolls_editor_and_files_and_tabs_show_hidden_counts() {
        let base = std::env::temp_dir().join(format!("zk-ui-wheel-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let long: String = (1..=200).map(|i| format!("línea {i}\n")).collect();
        std::fs::write(base.join("largo.txt"), &long).unwrap();
        for i in 0..40 {
            std::fs::write(base.join(format!("archivo_{i:02}.txt")), "x").unwrap();
        }
        let mut app = App::new(base.clone(), Some(base.join("largo.txt")), None, false);
        let mut t = Terminal::new(TestBackend::new(120, 30)).unwrap();
        t.draw(|f| draw(f, &mut app)).unwrap();
        let zone = |app: &App, p: Panel| {
            *app.zones
                .iter()
                .find(|z| matches!(z.kind, crate::app::ZoneKind::Panel(q) if q == p))
                .unwrap()
        };

        // Rueda en el editor: la vista baja y el cursor la acompaña.
        let ed = zone(&app, Panel::Editor);
        for _ in 0..10 {
            app.on_wheel(ed.x + 5, ed.y + 5, -3);
        }
        t.draw(|f| draw(f, &mut app)).unwrap();
        assert_eq!(app.editor.scroll_y, 30);
        assert!(screen_text(&t).contains("línea 31"));
        assert!(app.editor.cy >= 30);

        // Rueda en el árbol de archivos.
        let files = zone(&app, Panel::Files);
        let before = app.tree.scroll;
        assert!(before > 0, "el archivo abierto (el último) está a la vista");
        for _ in 0..5 {
            app.on_wheel(files.x + 2, files.y + 3, 3);
        }
        assert!(app.tree.scroll < before);

        // Muchas pestañas: la activa siempre se ve, con contadores de las ocultas.
        for i in 0..12 {
            app.on_key(KeyEvent::new(KeyCode::Char('p'), KeyModifiers::CONTROL));
            for c in format!("archivo_{i:02}").chars() {
                app.on_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
            }
            app.on_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        }
        t.draw(|f| draw(f, &mut app)).unwrap();
        let screen = screen_text(&t);
        assert!(screen.contains("archivo_11.txt"), "{screen}");
        assert!(
            screen.contains("‹ "),
            "indicador de pestañas a la izquierda: {screen}"
        );
        // Clic en «‹ n» lleva a la anterior oculta.
        let left = *app
            .zones
            .iter()
            .find(|z| {
                matches!(
                    z.kind,
                    crate::app::ZoneKind::Tab {
                        panel: Panel::Editor,
                        ..
                    }
                )
            })
            .unwrap();
        app.on_click(left.x, left.y);
        assert!(app.tab < 12);

        // Aviso normal en recuadro; Ctrl+W con cambios, como tarjeta «Confirmar».
        app.on_key(KeyEvent::new(KeyCode::Char('z'), KeyModifiers::NONE));
        app.on_key(KeyEvent::new(KeyCode::Char('w'), KeyModifiers::CONTROL));
        t.draw(|f| draw(f, &mut app)).unwrap();
        let screen = screen_text(&t);
        assert!(
            screen.contains("Confirmar")
                && screen.contains("Ctrl+W otra vez")
                && screen.contains("Esc cancela"),
            "{screen}"
        );
        app.on_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(!app.confirming());
        app.notice = "Traídos 3 archivos al repo · Alt+G para verlos o descartarlos".into();
        t.draw(|f| draw(f, &mut app)).unwrap();
        let screen = screen_text(&t);
        assert!(
            screen.contains("Traídos 3 archivos") && screen.contains("descartarlos"),
            "el aviso se lee completo: {screen}"
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn selected_text_really_gets_the_selection_background() {
        let base = std::env::temp_dir().join(format!("zk-ui-sel-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        std::fs::write(base.join("a.rs"), "fn main() {}\nlet x = 1;\n").unwrap();
        let mut app = App::new(base.clone(), Some(base.join("a.rs")), None, false);
        app.focus(Panel::Editor);
        app.editor.select((0, 0), (0, 7)); // «fn main»
        let mut t = Terminal::new(TestBackend::new(120, 24)).unwrap();
        t.draw(|f| draw(f, &mut app)).unwrap();
        let (ex, ey, _, _) = app.editor_text;
        let buf = t.backend().buffer().clone();
        let sel = app.appearance().select_bg;
        for x in ex..ex + 7 {
            assert_eq!(
                buf[(x, ey)].bg,
                sel,
                "la celda {} seleccionada tiene el fondo de selección",
                x - ex
            );
        }
        assert_ne!(
            buf[(ex + 8, ey)].bg,
            sel,
            "lo no seleccionado conserva su fondo"
        );
        assert_ne!(buf[(ex, ey + 1)].bg, sel);
        // En las listas, la fila elegida lleva el fondo de acento.
        app.focus(Panel::Files);
        t.draw(|f| draw(f, &mut app)).unwrap();
        let buf = t.backend().buffer().clone();
        let accent = app.appearance().accent;
        let found = (0..24u16)
            .any(|y| (0..120u16).any(|x| buf[(x, y)].bg == accent && buf[(x, y)].symbol() == "a"));
        assert!(found, "la fila elegida de Archivos tiene fondo de acento");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn chat_text_wraps_between_words() {
        let text = "ok esta pasando algo que esta mal, y es que la galeria que agregamos para el proyecto se ve negra";
        let lines = wrap_words(text, 30);
        assert!(lines.iter().all(|l| l.chars().count() <= 30), "{lines:?}");
        assert_eq!(
            lines.join(" "),
            text,
            "no se pierde ni se parte ninguna palabra"
        );
        assert_eq!(
            wrap_words("  - item con sangría que sigue y sigue", 16)[0],
            "  - item con"
        );
        let url = "https://example.com/una/ruta/muy/larga/que/no/cabe";
        assert!(wrap_words(url, 20).iter().all(|l| l.chars().count() <= 20));
        assert_eq!(wrap_words("", 10), vec![String::new()]);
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
                crate::persist::StoredMsg {
                    role: "assistant".into(),
                    body: "Listo".into(),
                },
                crate::persist::StoredMsg {
                    role: "changes".into(),
                    body,
                },
            ],
        });
        app.open_chat = Some(3);
        app.chat_tab_active = true;
        app.focus(Panel::Editor);
        let mut t = Terminal::new(TestBackend::new(140, 34)).unwrap();
        t.draw(|f| draw(f, &mut app)).unwrap();
        let screen = screen_text(&t);
        assert!(
            screen.contains("Cambios") && screen.contains("2 archivos"),
            "{screen}"
        );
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
        assert_eq!(
            std::fs::read_to_string(root.join("main.rs")).unwrap(),
            "fn main() {}\n"
        );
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
                role: if i % 2 == 1 {
                    "user".into()
                } else {
                    "assistant".into()
                },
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
        app.chat_tab_active = true;
        app.focus(Panel::Editor);
        let mut t = Terminal::new(TestBackend::new(120, 30)).unwrap();
        t.draw(|f| draw(f, &mut app)).unwrap();
        let screen = screen_text(&t);
        assert!(screen.contains("mensaje numero 60"));
        assert!(!screen.contains("mensaje numero 10 "));

        let zone = *app
            .zones
            .iter()
            .find(|z| matches!(z.kind, crate::app::ZoneKind::Panel(Panel::Editor)))
            .expect("zona del chat");
        for _ in 0..80 {
            app.on_wheel(zone.x + zone.w / 2, zone.y + zone.h / 2, 3);
        }
        t.draw(|f| draw(f, &mut app)).unwrap();
        let screen = screen_text(&t);
        assert!(
            screen.contains("mensaje numero 1\u{20}") || screen.contains("mensaje numero 1 "),
            "{screen}"
        );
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
            .map(|y| {
                (0..buf.area.width)
                    .map(|x| buf[(x, y)].symbol().to_string())
                    .collect::<String>()
            })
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
        assert!(s.contains("ocultos: editor F3"), "{s}");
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
    fn plugin_manager_requires_confirmation_before_running_an_entrypoint() {
        use crate::plugins::{CommandSpec, LinkHandler, Manifest, Plugin, PluginPage, PluginUi};

        let base = std::env::temp_dir().join(format!("zk-ui-plugin-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let manifest = Manifest {
            id: "sample-plugin".into(),
            name: "Sample plugin".into(),
            version: "1.0.0".into(),
            min_herdr_version: "0.9.0".into(),
            description: "Test plugin".into(),
            platforms: Vec::new(),
            build: Vec::new(),
            startup: Vec::new(),
            actions: vec![CommandSpec {
                id: "run".into(),
                title: "Run action".into(),
                description: String::new(),
                on: String::new(),
                command: vec!["/bin/true".into()],
                contexts: vec!["workspace".into()],
                placement: String::new(),
            }],
            events: Vec::new(),
            panes: Vec::new(),
            link_handlers: Vec::<LinkHandler>::new(),
        };
        let mut app = App::new(base.clone(), None, None, false);
        app.intro = false;
        app.plugin_ui = Some(PluginUi {
            page: PluginPage::Plugins,
            plugins: vec![Plugin {
                root: base.clone(),
                manifest,
            }],
            plugin_sel: 0,
            entry_sel: 0,
            input: String::new(),
            message: String::new(),
            loading: false,
            pending: None,
        });

        app.on_key(key(KeyCode::Enter));
        assert_eq!(app.plugin_ui.as_ref().unwrap().page, PluginPage::Entries);
        app.on_key(key(KeyCode::Enter));
        assert_eq!(app.plugin_ui.as_ref().unwrap().page, PluginPage::Confirm);
        let confirmation = screen(&mut app);
        assert!(
            confirmation.contains("código de terceros"),
            "{confirmation}"
        );
        assert!(
            confirmation.contains("argv: [\"/bin/true\"]"),
            "{confirmation}"
        );

        app.on_key(key(KeyCode::Char('n')));
        assert_eq!(app.plugin_ui.as_ref().unwrap().page, PluginPage::Entries);
        let _ = std::fs::remove_dir_all(&base);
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
        let agents = find(&s, "Agentes").expect("panel de agentes");
        let editor = find(&s, "Editor ·").expect("panel del editor");
        let term = find(&s, "Terminal").expect("panel de terminal");
        let files = find(&s, "Archivos").expect("panel de archivos");
        assert!(agents.1 < editor.1, "agentes a la izquierda del editor");
        assert!(editor.1 < files.1, "archivos a la derecha");
        assert!(term.0 > editor.0, "la terminal está debajo del editor");
        assert!(
            term.1 >= editor.1 - 2 && term.1 <= editor.1 + 2,
            "misma columna que el editor"
        );
    }

    #[test]
    fn hiding_terminal_gives_editor_full_height() {
        let mut app = new_app();
        let before = screen(&mut app);
        assert!(before.contains("Terminal"));
        app.on_key(key(KeyCode::F(5)));
        let after = screen(&mut app);
        assert!(!after.contains("Terminal ·") && !after.contains("1:zsh"));
        let _ = (before, after);
        let editor_h = |app: &mut App| {
            screen(app);
            app.zones
                .iter()
                .find(|z| matches!(z.kind, crate::app::ZoneKind::Panel(Panel::Editor)))
                .map(|z| z.h)
                .unwrap()
        };
        app.on_key(key(KeyCode::F(5)));
        let with_terminal = editor_h(&mut app);
        app.on_key(key(KeyCode::F(5)));
        assert!(editor_h(&mut app) > with_terminal, "el editor gana altura");
    }

    #[test]
    fn launcher_starts_agent_in_its_own_pty() {
        let mut app = new_app();
        app.on_key(ctrl('b'));
        app.on_key(key(KeyCode::Char('a'))); // abre selector
        assert!(app.launcher.is_some());
        assert!(screen(&mut app).contains("Nuevo agente"));
        app.on_key(key(KeyCode::Enter)); // Claude Code (primer preset)
        assert!(app.launcher.is_none());
        if !crate::agents::is_installed("claude") {
            assert!(
                app.installer.is_some(),
                "sin el CLI debe ofrecer instalarlo"
            );
            assert!(screen(&mut app).contains("No está instalado"));
            assert!(app.agents.sessions.is_empty());
            return;
        }
        assert!(
            app.open_chat.is_some(),
            "entra al chat propio, no al TUI del CLI"
        );
        assert_eq!(app.chats[0].agent, "claude");
        assert!(app.agents.sessions.is_empty());
        assert_eq!(app.active_panel, crate::app::Panel::Editor);
        let view = screen(&mut app);
        assert!(
            view.contains("escribe") || view.contains("Claude"),
            "{view}"
        );
        assert_eq!(app.terms.sessions.len(), 0);
    }

    #[test]
    fn empty_agents_panel_opens_searchable_agent_picker() {
        let mut app = new_app();
        app.focus(crate::app::Panel::Agents);
        let s = screen(&mut app);
        assert!(s.contains("Nuevo agente"));
        app.on_key(key(KeyCode::Char('n')));
        for character in "codex".chars() {
            app.on_key(key(KeyCode::Char(character)));
        }
        let picker = screen(&mut app);
        assert!(picker.contains("Codex") && !picker.contains("Claude Code"));
        app.on_key(key(KeyCode::Enter));
        if crate::agents::is_installed("codex") {
            assert!(app.open_chat.is_some());
            assert_eq!(app.chats[0].agent, "codex");
            assert!(
                app.agents.sessions.is_empty(),
                "no se abre la interfaz de Codex"
            );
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
        app.on_key(key(KeyCode::Char('n')));
        for character in "codex".chars() {
            app.on_key(key(KeyCode::Char(character)));
        }
        app.on_key(key(KeyCode::Enter));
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
            app.chats[0]
                .messages
                .iter()
                .any(|m| m.body.contains("eco:hola")),
            "la respuesta queda en el chat: {:?}",
            app.chats[0].messages
        );
        assert_eq!(app.chats[0].cli_session.as_deref(), Some("test-session"));
        let view = screen(&mut app);
        assert!(view.contains("hola"), "{view}");
        assert!(view.contains("Tú"), "{view}");
        app.on_key(key(KeyCode::Esc));
        assert_eq!(app.open_chat, Some(app.chats[0].id));
        assert!(!app.chat_tab_active);
        let list = screen(&mut app);
        assert!(
            list.contains("hola"),
            "el listado muestra la conversación: {list}"
        );
        assert!(
            list.contains("Codex") && list.contains("Nuevo agente"),
            "{list}"
        );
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
        assert_eq!(
            app.active_panel, Editor,
            "Alt+k: arriba (terminal → editor)"
        );
        app.on_key(alt('j'));
        assert_eq!(app.active_panel, Terminal, "Alt+j: abajo");
        app.on_key(alt('h'));
        assert_eq!(app.active_panel, Agents, "Alt+h: izquierda");
        app.on_key(alt('l'));
        assert_eq!(
            app.active_panel, Terminal,
            "Alt+l vuelve al último panel del centro"
        );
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
        assert!(
            !text.contains("\u{1b}h")
                && !text
                    .lines()
                    .any(|l| l.trim_end().ends_with('h') && l.contains('%'))
        );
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
    fn layered_surfaces_and_settings_apply_a_theme() {
        use ratatui::style::Color;
        let mut app = new_app();
        let mut term = Terminal::new(TestBackend::new(140, 30)).unwrap();
        term.draw(|f| draw(f, &mut app)).unwrap();
        let buf = term.backend().buffer().clone();
        assert_eq!(buf[(0, 0)].bg, Color::Rgb(80, 210, 220));
        assert_eq!(buf[(20, 24)].bg, Color::Rgb(17, 22, 30));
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
        assert_eq!(term.backend().buffer()[(20, 24)].bg, Color::Rgb(17, 22, 30));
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
        let mut app = App::new(
            std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")),
            None,
            None,
            false,
        );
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
            let line: String = (0..buf.area.width)
                .map(|x| buf[(x, y)].symbol().to_string())
                .collect();
            println!("{}", line.trim_end());
        }
    }
}
