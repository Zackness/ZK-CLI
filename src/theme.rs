use ratatui::style::{Color, Modifier, Style};

/// Paleta terminal: contraste alto, sin “glow”, acento cian sobre fondo oscuro.
pub struct Theme;

impl Theme {
    pub const FG: Color = Color::Gray;
    pub const FG_DIM: Color = Color::DarkGray;
    pub const FG_BRIGHT: Color = Color::White;
    pub const ACCENT: Color = Color::Cyan;
    pub const ACCENT_ALT: Color = Color::LightCyan;
    pub const WARN: Color = Color::Yellow;
    pub const OK: Color = Color::Green;
    pub const BAR_BG: Color = Color::Rgb(20, 24, 28);
    pub const BAR_FG: Color = Color::White;

    pub fn title_bar() -> Style {
        Style::default()
            .fg(Self::ACCENT_ALT)
            .bg(Self::BAR_BG)
            .add_modifier(Modifier::BOLD)
    }

    pub fn status_bar() -> Style {
        Style::default().fg(Self::BAR_FG).bg(Self::BAR_BG)
    }

    pub fn status_key() -> Style {
        Style::default()
            .fg(Self::ACCENT)
            .bg(Self::BAR_BG)
            .add_modifier(Modifier::BOLD)
    }

    pub fn border_active() -> Style {
        Style::default()
            .fg(Self::ACCENT)
            .add_modifier(Modifier::BOLD)
    }

    pub fn border_inactive() -> Style {
        Style::default().fg(Self::FG_DIM)
    }

    pub fn title_active() -> Style {
        Style::default()
            .fg(Self::ACCENT_ALT)
            .add_modifier(Modifier::BOLD)
    }

    pub fn title_inactive() -> Style {
        Style::default().fg(Self::FG)
    }

    pub fn muted() -> Style {
        Style::default().fg(Self::FG_DIM)
    }

    pub fn body() -> Style {
        Style::default().fg(Self::FG_BRIGHT)
    }

    pub fn selected() -> Style {
        Style::default()
            .fg(Self::FG_BRIGHT)
            .bg(Color::Rgb(30, 40, 48))
            .add_modifier(Modifier::BOLD)
    }

}
