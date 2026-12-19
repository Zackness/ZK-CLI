//! Resaltado de sintaxis (syntect + gramáticas extra de `two-face`).
//!
//! - Carga perezosa: las gramáticas solo se cargan al abrir el primer archivo.
//! - Caché incremental por línea: al editar la línea N solo se recalcula de N hacia abajo,
//!   y solo hasta la última línea visible.
//! - Astro: frontmatter (`---`) como TypeScript + plantilla como HTML (con <script>/<style>).

use std::path::Path;
use std::sync::OnceLock;

use ratatui::style::{Color, Modifier, Style as RStyle};
use syntect::highlighting::{
    FontStyle, HighlightIterator, HighlightState, Highlighter, Style as SStyle, Theme,
};
use syntect::parsing::{ParseState, ScopeStack, SyntaxReference, SyntaxSet};
use two_face::theme::EmbeddedThemeName;

pub struct Assets {
    pub syntaxes: SyntaxSet,
    pub theme: Theme,
}

static ASSETS: OnceLock<Assets> = OnceLock::new();

pub fn assets() -> &'static Assets {
    ASSETS.get_or_init(|| {
        let syntaxes = two_face::syntax::extra_newlines();
        let theme = two_face::theme::extra()
            .get(EmbeddedThemeName::OneHalfDark)
            .clone();
        Assets { syntaxes, theme }
    })
}

#[derive(Clone, Copy)]
pub enum Lang {
    Plain,
    Single(&'static SyntaxReference),
    Astro {
        ts: &'static SyntaxReference,
        html: &'static SyntaxReference,
    },
}

impl Lang {
    pub fn name(&self) -> String {
        match self {
            Lang::Plain => "texto".into(),
            Lang::Single(s) => s.name.clone(),
            Lang::Astro { .. } => "Astro".into(),
        }
    }
}

fn by_ext(ext: &str) -> Option<&'static SyntaxReference> {
    assets().syntaxes.find_syntax_by_extension(ext)
}

/// Detecta el lenguaje por extensión o nombre de archivo.
pub fn detect_lang(path: &Path) -> Lang {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .unwrap_or_default();
    let fname = path.file_name().and_then(|f| f.to_str()).unwrap_or("");

    let ts = by_ext("ts");
    let tsx = by_ext("tsx");
    let html = by_ext("html");

    let pick = match ext.as_str() {
        "astro" => {
            return match (ts, html) {
                (Some(ts), Some(html)) => Lang::Astro { ts, html },
                (_, Some(html)) => Lang::Single(html),
                _ => Lang::Plain,
            };
        }
        // JSX / React / Next.js: la gramática TSX entiende JSX y TypeScript.
        "jsx" | "tsx" => tsx,
        "mjs" | "cjs" => by_ext("js"),
        "mts" | "cts" => ts,
        "mdx" => by_ext("md"),
        "htm" | "xhtml" => html,
        "jsonc" | "json5" | "webmanifest" => by_ext("json"),
        "yml" | "yaml" => by_ext("yaml"),
        "svg" | "xml" => by_ext("xml"),
        "env" => by_ext("sh"),
        "" => None,
        other => by_ext(other),
    };

    let found = pick
        .or_else(|| by_ext(fname)) // Makefile, Dockerfile, etc.
        .or_else(|| match fname {
            ".gitignore" | ".dockerignore" | ".npmrc" | ".env" => by_ext("sh"),
            ".prettierrc" | ".eslintrc" | "tsconfig.json" => by_ext("json"),
            _ => None,
        });

    match found {
        Some(s) => Lang::Single(s),
        None => Lang::Plain,
    }
}

fn convert(st: SStyle) -> RStyle {
    let mut s = RStyle::default().fg(Color::Rgb(
        st.foreground.r,
        st.foreground.g,
        st.foreground.b,
    ));
    if st.font_style.contains(FontStyle::BOLD) {
        s = s.add_modifier(Modifier::BOLD);
    }
    if st.font_style.contains(FontStyle::ITALIC) {
        s = s.add_modifier(Modifier::ITALIC);
    }
    if st.font_style.contains(FontStyle::UNDERLINE) {
        s = s.add_modifier(Modifier::UNDERLINED);
    }
    s
}

pub type Segs = Vec<(RStyle, String)>;

#[derive(Clone)]
struct Checkpoint {
    parse: ParseState,
    hl: HighlightState,
    /// Solo Astro: 0 = antes del frontmatter, 1 = dentro, 2 = plantilla HTML.
    fm: u8,
}

pub struct HlCache {
    lang: Lang,
    lines: Vec<Segs>,
    cps: Vec<Checkpoint>,
}

const MAX_HL_LINE: usize = 3000;

impl HlCache {
    pub fn new(lang: Lang) -> Self {
        let mut c = Self {
            lang,
            lines: Vec::new(),
            cps: Vec::new(),
        };
        c.reset();
        c
    }

    pub fn lang(&self) -> Lang {
        self.lang
    }

    fn reset(&mut self) {
        self.lines.clear();
        self.cps.clear();
        let first = match self.lang {
            Lang::Plain => return,
            Lang::Single(s) => s,
            Lang::Astro { html, .. } => html,
        };
        let a = assets();
        let h = Highlighter::new(&a.theme);
        self.cps.push(Checkpoint {
            parse: ParseState::new(first),
            hl: HighlightState::new(&h, ScopeStack::new()),
            fm: 0,
        });
    }

    /// Invalida el caché desde la línea `n` (inclusive).
    pub fn invalidate_from(&mut self, n: usize) {
        if matches!(self.lang, Lang::Plain) {
            return;
        }
        self.lines.truncate(n);
        self.cps.truncate(n + 1);
        if self.cps.is_empty() {
            self.reset();
        }
    }

    pub fn get(&self, idx: usize) -> Option<&Segs> {
        self.lines.get(idx)
    }

    /// Calcula el resaltado hasta la línea `upto` (exclusive).
    pub fn ensure(&mut self, upto: usize, text: &[String]) {
        if matches!(self.lang, Lang::Plain) {
            return;
        }
        let a = assets();
        let h = Highlighter::new(&a.theme);
        let upto = upto.min(text.len());

        while self.lines.len() < upto {
            let i = self.lines.len();
            let mut cp = self.cps[i].clone();
            let raw = &text[i];
            let segs = if raw.len() > MAX_HL_LINE {
                vec![(RStyle::default(), raw.clone())]
            } else {
                step(self.lang, &mut cp, raw, &h, &a.syntaxes)
            };
            self.lines.push(segs);
            self.cps.push(cp);
        }
    }
}

fn reset_state(cp: &mut Checkpoint, syn: &'static SyntaxReference, h: &Highlighter) {
    cp.parse = ParseState::new(syn);
    cp.hl = HighlightState::new(h, ScopeStack::new());
}

fn plain(raw: &str, style: RStyle) -> Segs {
    if raw.is_empty() {
        Vec::new()
    } else {
        vec![(style, raw.to_string())]
    }
}

fn step(lang: Lang, cp: &mut Checkpoint, raw: &str, h: &Highlighter, ss: &SyntaxSet) -> Segs {
    match lang {
        Lang::Plain => plain(raw, RStyle::default()),
        Lang::Single(_) => hl_line(cp, raw, h, ss),
        Lang::Astro { ts, html } => {
            let trimmed = raw.trim();
            let delim = RStyle::default()
                .fg(Color::Magenta)
                .add_modifier(Modifier::BOLD);
            match cp.fm {
                0 => {
                    if trimmed.is_empty() {
                        plain(raw, RStyle::default())
                    } else if trimmed == "---" {
                        cp.fm = 1;
                        reset_state(cp, ts, h);
                        plain(raw, delim)
                    } else {
                        cp.fm = 2;
                        reset_state(cp, html, h);
                        hl_line(cp, raw, h, ss)
                    }
                }
                1 => {
                    if trimmed == "---" {
                        cp.fm = 2;
                        reset_state(cp, html, h);
                        plain(raw, delim)
                    } else {
                        hl_line(cp, raw, h, ss)
                    }
                }
                _ => hl_line(cp, raw, h, ss),
            }
        }
    }
}

fn hl_line(cp: &mut Checkpoint, raw: &str, h: &Highlighter, ss: &SyntaxSet) -> Segs {
    let mut s = String::with_capacity(raw.len() + 1);
    s.push_str(raw);
    s.push('\n');
    let ops = cp.parse.parse_line(&s, ss).unwrap_or_default();
    HighlightIterator::new(&mut cp.hl, &ops, &s, h)
        .filter_map(|(st, t)| {
            let t = t.trim_end_matches('\n');
            if t.is_empty() {
                None
            } else {
                Some((convert(st), t.to_string()))
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn colors(lang: Lang, src: &str) -> usize {
        let lines: Vec<String> = src.lines().map(String::from).collect();
        let mut c = HlCache::new(lang);
        c.ensure(lines.len(), &lines);
        let mut set = std::collections::HashSet::new();
        for i in 0..lines.len() {
            let segs = c.get(i).expect("línea resaltada");
            let joined: String = segs.iter().map(|(_, t)| t.as_str()).collect();
            assert_eq!(joined, lines[i], "el resaltado no debe alterar el texto");
            for (st, _) in segs {
                set.insert(format!("{:?}", st.fg));
            }
        }
        set.len()
    }

    #[test]
    fn detects_popular_languages() {
        for f in [
            "a.rs",
            "a.tsx",
            "a.jsx",
            "a.ts",
            "a.js",
            "a.mjs",
            "a.html",
            "a.css",
            "a.scss",
            "a.json",
            "a.py",
            "a.go",
            "a.c",
            "a.cpp",
            "a.java",
            "a.vue",
            "a.svelte",
            "a.md",
            "a.mdx",
            "a.toml",
            "a.yml",
            "a.sh",
            "a.sql",
            "a.php",
            "a.rb",
            "a.astro",
            "Dockerfile",
            "Makefile",
        ] {
            assert!(
                !matches!(detect_lang(Path::new(f)), Lang::Plain),
                "sin resaltado para {f}"
            );
        }
    }

    #[test]
    fn rust_has_colors() {
        let l = detect_lang(Path::new("m.rs"));
        assert!(
            colors(
                l,
                "fn main() {\n    let x: u32 = 5; // hi\n    println!(\"a\");\n}"
            ) >= 4
        );
    }

    #[test]
    fn tsx_react_has_colors() {
        let l = detect_lang(Path::new("App.tsx"));
        let src = "import React from 'react';\nexport default function App() {\n  return <div className=\"a\">{x}</div>;\n}";
        assert!(colors(l, src) >= 4);
    }

    #[test]
    fn astro_frontmatter_and_template() {
        let l = detect_lang(Path::new("index.astro"));
        assert!(matches!(l, Lang::Astro { .. }));
        let src = "---\nconst title = \"Hola\";\nimport X from './X.astro';\n---\n<html>\n  <body class=\"a\"><h1>{title}</h1></body>\n</html>\n<style>\n  h1 { color: red; }\n</style>";
        assert!(colors(l, src) >= 4);
    }

    #[test]
    fn css_html_have_colors() {
        assert!(
            colors(
                detect_lang(Path::new("a.css")),
                "a { color: #fff; margin: 0 }"
            ) >= 3
        );
        assert!(
            colors(
                detect_lang(Path::new("a.html")),
                "<div class=\"x\">hi</div>"
            ) >= 3
        );
    }
}
