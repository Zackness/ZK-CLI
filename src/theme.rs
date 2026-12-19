use ratatui::style::{Color, Modifier, Style};

const CANVAS: Color = Color::Rgb(10, 13, 18);

const fn rgb(r: u8, g: u8, b: u8) -> Color {
    Color::Rgb(r, g, b)
}

/// Paleta de la interfaz: lienzo oscuro, superficies elevadas y acentos configurables.
#[derive(Debug, Clone, Copy)]
pub struct Theme {
    pub id: &'static str,
    pub name: &'static str,
    pub hint: &'static str,
    pub fg: Color,
    pub fg_dim: Color,
    pub fg_bright: Color,
    pub accent: Color,
    pub accent_alt: Color,
    pub warn: Color,
    pub ok: Color,
    pub bg: Color,
    pub panel_bg: Color,
    pub bar_bg: Color,
    pub bar_fg: Color,
    pub line_bg: Color,
    pub select_bg: Color,
}

const fn theme(
    id: &'static str,
    name: &'static str,
    hint: &'static str,
    accent: Color,
    accent_alt: Color,
    line_bg: Color,
    select_bg: Color,
) -> Theme {
    Theme {
        id,
        name,
        hint,
        fg: rgb(176, 176, 176),
        fg_dim: rgb(110, 110, 110),
        fg_bright: rgb(236, 236, 236),
        accent,
        accent_alt,
        warn: rgb(240, 196, 96),
        ok: rgb(126, 214, 140),
        bg: CANVAS,
        panel_bg: rgb(17, 22, 30),
        bar_bg: rgb(24, 30, 40),
        bar_fg: rgb(230, 230, 230),
        line_bg,
        select_bg,
    }
}

pub const THEMES: &[Theme] = &[
    theme(
        "negro",
        "Negro",
        "cian",
        rgb(80, 210, 220),
        rgb(150, 236, 242),
        rgb(16, 22, 24),
        rgb(28, 92, 100),
    ),
    theme(
        "monocromo",
        "Monocromo",
        "gris",
        rgb(210, 210, 210),
        rgb(255, 255, 255),
        rgb(22, 22, 22),
        rgb(84, 84, 84),
    ),
    theme(
        "medianoche",
        "Medianoche",
        "azul",
        rgb(110, 168, 255),
        rgb(176, 208, 255),
        rgb(12, 16, 28),
        rgb(38, 72, 132),
    ),
    theme(
        "ambar",
        "Ámbar",
        "ámbar",
        rgb(255, 176, 64),
        rgb(255, 214, 140),
        rgb(26, 18, 8),
        rgb(112, 74, 18),
    ),
    theme(
        "esmeralda",
        "Esmeralda",
        "verde",
        rgb(72, 214, 150),
        rgb(160, 240, 196),
        rgb(8, 24, 16),
        rgb(20, 98, 66),
    ),
    theme(
        "violeta",
        "Violeta",
        "violeta",
        rgb(196, 148, 255),
        rgb(224, 196, 255),
        rgb(22, 14, 30),
        rgb(86, 50, 122),
    ),
    theme(
        "carmesi",
        "Carmesí",
        "rojo",
        rgb(255, 108, 132),
        rgb(255, 176, 186),
        rgb(28, 10, 14),
        rgb(122, 34, 50),
    ),
];

impl Theme {
    pub fn by_id(id: &str) -> &'static Theme {
        THEMES.iter().find(|t| t.id == id).unwrap_or(&THEMES[0])
    }

    pub fn index_of(id: &str) -> usize {
        THEMES.iter().position(|t| t.id == id).unwrap_or(0)
    }

    pub fn surface(&self) -> Style {
        Style::default().fg(self.fg).bg(self.panel_bg)
    }

    pub fn canvas(&self) -> Style {
        Style::default().fg(self.fg).bg(self.bg)
    }

    pub fn title_bar(&self) -> Style {
        Style::default()
            .fg(self.bg)
            .bg(self.accent)
            .add_modifier(Modifier::BOLD)
    }

    pub fn status_bar(&self) -> Style {
        Style::default().fg(self.bar_fg).bg(self.bar_bg)
    }

    pub fn status_key(&self) -> Style {
        Style::default()
            .fg(self.accent)
            .bg(self.bar_bg)
            .add_modifier(Modifier::BOLD)
    }

    pub fn border_active(&self) -> Style {
        Style::default()
            .fg(self.accent)
            .bg(self.panel_bg)
            .add_modifier(Modifier::BOLD)
    }

    pub fn border_inactive(&self) -> Style {
        Style::default().fg(self.fg_dim).bg(self.panel_bg)
    }

    pub fn title_active(&self) -> Style {
        Style::default()
            .fg(self.accent_alt)
            .bg(self.panel_bg)
            .add_modifier(Modifier::BOLD)
    }

    pub fn title_inactive(&self) -> Style {
        Style::default().fg(self.fg).bg(self.panel_bg)
    }

    pub fn muted(&self) -> Style {
        Style::default().fg(self.fg_dim).bg(self.panel_bg)
    }

    pub fn body(&self) -> Style {
        Style::default().fg(self.fg_bright).bg(self.panel_bg)
    }

    /// Fila elegida en una lista: fondo de acento y texto oscuro, bien visible.
    pub fn selected(&self) -> Style {
        Style::default()
            .fg(self.panel_bg)
            .bg(self.accent)
            .add_modifier(Modifier::BOLD)
    }

    /// Texto seleccionado en el editor: fondo claro que deja ver los colores del código.
    pub fn text_selection(&self) -> Style {
        Style::default()
            .bg(self.select_bg)
            .add_modifier(Modifier::BOLD)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_theme_uses_layered_dark_surfaces_and_unique_ids() {
        let mut ids = std::collections::HashSet::new();
        assert!(!THEMES.is_empty());
        for t in THEMES {
            assert_eq!(t.bg, CANVAS, "{}", t.id);
            assert_ne!(t.bg, t.panel_bg, "{}", t.id);
            assert_ne!(t.panel_bg, t.bar_bg, "{}", t.id);
            assert!(ids.insert(t.id), "id repetido: {}", t.id);
            assert!(ids.insert(t.name), "nombre repetido: {}", t.name);
        }
        assert_eq!(Theme::by_id("no-existe").id, "negro");
        assert_eq!(Theme::by_id("ambar").name, "Ámbar");
        assert_eq!(Theme::index_of("violeta"), 5);
    }
}
