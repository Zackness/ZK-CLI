//! Editor de texto con resaltado de sintaxis.
//!
//! Por defecto funciona como VS Code (modo Edición: escribes directamente,
//! Shift+flechas selecciona, Ctrl+C/X/V/Z/Y/A). Los modos NORMAL / INSERT
//! quedan solo para los tests antiguos.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::style::Style as RStyle;
use unicode_width::UnicodeWidthChar;

use crate::highlight::{detect_lang, HlCache, Lang};

pub const TAB: usize = 4;
const MAX_FILE_BYTES: u64 = 8 * 1024 * 1024;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    /// Estilo VS Code: siempre escribiendo.
    Edit,
    Normal,
    Insert,
}

impl Mode {
    /// ¿Las teclas escriben texto?
    pub fn writes(self) -> bool {
        matches!(self, Mode::Edit | Mode::Insert)
    }
}

/// Posición (línea, carácter).
pub type Pos = (usize, usize);

struct Snap {
    lines: Vec<String>,
    cx: usize,
    cy: usize,
}

pub struct Cell {
    pub ch: char,
    pub style: RStyle,
    pub width: usize,
}

pub struct Editor {
    pub path: Option<PathBuf>,
    pub lines: Vec<String>,
    pub cx: usize,
    pub cy: usize,
    want_x: usize,
    pub scroll_y: usize,
    pub scroll_x: usize,
    view_h: usize,
    pub mode: Mode,
    pub dirty: bool,
    pub message: String,
    pending: Option<char>,
    register: Option<String>,
    undo: Vec<Snap>,
    redo: Vec<Snap>,
    crlf: bool,
    final_nl: bool,
    /// Sube con cada cambio del texto o del estado de guardado (para autoguardar borradores).
    pub revision: u64,
    pub hl: HlCache,
    /// Inicio de la selección (modo Edición). La selección va de aquí al cursor.
    pub anchor: Option<Pos>,
    /// Escribiendo seguido: agrupa el deshacer por palabra/racha y no por letra.
    typing: bool,
    /// Texto copiado que la app debe enviar al portapapeles del sistema.
    pub clipboard_out: Option<String>,
    /// Buffer sin archivo recién abierto: se muestra la bienvenida en su lugar.
    pub welcome: bool,
}

fn char_len(s: &str) -> usize {
    s.chars().count()
}

fn byte_idx(s: &str, cx: usize) -> usize {
    s.char_indices().nth(cx).map(|(i, _)| i).unwrap_or(s.len())
}

fn char_width(c: char, col: usize) -> usize {
    if c == '\t' {
        TAB - col % TAB
    } else if c.is_control() {
        1
    } else {
        c.width().unwrap_or(0)
    }
}

pub fn display_col(s: &str, cx: usize) -> usize {
    let mut col = 0;
    for c in s.chars().take(cx) {
        col += char_width(c, col);
    }
    col
}

fn class(c: char) -> u8 {
    if c.is_whitespace() {
        0
    } else if c.is_alphanumeric() || c == '_' {
        1
    } else {
        2
    }
}

fn first_nonblank(s: &str) -> usize {
    s.chars().take_while(|c| c.is_whitespace()).count()
}

impl Editor {
    /// Buffer vacío con texto de bienvenida (sin archivo).
    pub fn scratch() -> Self {
        let mut e = Self::from_text(None, "");
        e.welcome = true;
        e
    }

    /// Al empezar a escribir sobre la bienvenida, queda un buffer vacío.
    fn leave_welcome(&mut self) {
        if self.welcome {
            self.welcome = false;
            self.lines = vec![String::new()];
            self.cx = 0;
            self.cy = 0;
            self.hl.invalidate_from(0);
        }
    }

    pub fn open(path: &Path) -> io::Result<Self> {
        let meta = fs::metadata(path)?;
        if meta.len() > MAX_FILE_BYTES {
            return Err(io::Error::other("archivo demasiado grande (> 8 MB)"));
        }
        let bytes = fs::read(path)?;
        let text =
            String::from_utf8(bytes).map_err(|_| io::Error::other("archivo binario o no UTF-8"))?;
        Ok(Self::from_text(Some(path.to_path_buf()), &text))
    }

    fn from_text(path: Option<PathBuf>, text: &str) -> Self {
        let crlf = text.contains("\r\n");
        let final_nl = text.ends_with('\n') || text.is_empty();
        let mut lines: Vec<String> = text.lines().map(|l| l.to_string()).collect();
        if lines.is_empty() {
            lines.push(String::new());
        }
        let lang = path.as_deref().map(detect_lang).unwrap_or(Lang::Plain);
        Self {
            path,
            lines,
            cx: 0,
            cy: 0,
            want_x: 0,
            scroll_y: 0,
            scroll_x: 0,
            view_h: 20,
            mode: Mode::Edit,
            dirty: false,
            message: String::new(),
            pending: None,
            register: None,
            undo: Vec::new(),
            redo: Vec::new(),
            crlf,
            final_nl,
            revision: 0,
            hl: HlCache::new(lang),
            anchor: None,
            typing: false,
            clipboard_out: None,
            welcome: false,
        }
    }

    /// Cambia entre estilo VS Code (false) y estilo Vim (true). Solo tests.
    #[cfg(test)]
    pub fn set_vim(&mut self, vim: bool) {
        self.anchor = None;
        self.typing = false;
        self.mode = if vim { Mode::Normal } else { Mode::Edit };
        self.clamp();
    }

    /// Texto completo del buffer (líneas unidas con `\n`, sin salto final).
    pub fn text(&self) -> String {
        self.lines.join("\n")
    }

    /// Clave del borrador: ruta del archivo, o vacío para el buffer sin nombre.
    pub fn draft_key(&self) -> String {
        self.path
            .as_ref()
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_default()
    }

    /// Sustituye el contenido por un borrador recuperado. `u` vuelve a la versión de disco.
    pub fn restore_draft(&mut self, text: &str) {
        self.checkpoint();
        self.lines = text.split('\n').map(|l| l.to_string()).collect();
        if self.lines.is_empty() {
            self.lines.push(String::new());
        }
        self.hl.invalidate_from(0);
        self.dirty = true;
        self.revision += 1;
        self.clamp();
    }

    /// Coloca el cursor (restaurar sesión), ajustándolo al contenido.
    pub fn set_cursor(&mut self, cy: usize, cx: usize) {
        self.cy = cy.min(self.lines.len() - 1);
        self.cx = cx;
        self.clamp();
        self.want_x = self.cx;
    }

    pub fn title(&self) -> String {
        let name = self
            .path
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "[sin nombre]".into());
        if self.dirty {
            format!("{name} [+]")
        } else {
            name
        }
    }

    pub fn lang_name(&self) -> String {
        self.hl.lang().name()
    }

    fn cur_len(&self) -> usize {
        char_len(&self.lines[self.cy])
    }

    fn clamp(&mut self) {
        self.cy = self.cy.min(self.lines.len() - 1);
        let len = self.cur_len();
        let max = if self.mode.writes() {
            len
        } else {
            len.saturating_sub(1)
        };
        self.cx = self.cx.min(max);
    }

    fn touch(&mut self, line: usize) {
        self.dirty = true;
        self.revision += 1;
        self.hl.invalidate_from(line);
    }

    // ------------------------------------------------------------ undo/redo

    fn snapshot(&self) -> Snap {
        Snap {
            lines: self.lines.clone(),
            cx: self.cx,
            cy: self.cy,
        }
    }

    fn checkpoint(&mut self) {
        let s = self.snapshot();
        self.undo.push(s);
        if self.undo.len() > 200 {
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    fn restore(&mut self, s: Snap) {
        self.lines = s.lines;
        self.cy = s.cy;
        self.cx = s.cx;
        self.hl.invalidate_from(0);
        self.dirty = true;
        self.revision += 1;
        self.clamp();
        self.want_x = self.cx;
    }

    fn undo(&mut self) {
        if let Some(s) = self.undo.pop() {
            let cur = self.snapshot();
            self.redo.push(cur);
            self.restore(s);
            self.message = "deshacer".into();
        } else {
            self.message = "nada que deshacer".into();
        }
    }

    fn redo(&mut self) {
        if let Some(s) = self.redo.pop() {
            let cur = self.snapshot();
            self.undo.push(cur);
            self.restore(s);
            self.message = "rehacer".into();
        } else {
            self.message = "nada que rehacer".into();
        }
    }

    // ----------------------------------------------------------------- save

    pub fn save(&mut self) {
        let Some(path) = self.path.clone() else {
            self.message = "buffer sin archivo: ábrelo desde el panel Archivos".into();
            return;
        };
        let nl = if self.crlf { "\r\n" } else { "\n" };
        let mut out = self.lines.join(nl);
        if self.final_nl {
            out.push_str(nl);
        }
        match write_atomic(&path, out.as_bytes()) {
            Ok(()) => {
                self.dirty = false;
                self.revision += 1;
                self.message = format!("guardado ({} líneas)", self.lines.len());
            }
            Err(e) => self.message = format!("error al guardar: {e}"),
        }
    }

    // ---------------------------------------------------------------- input

    pub fn on_key(&mut self, key: KeyEvent) {
        if self.welcome
            && !key.modifiers.contains(KeyModifiers::CONTROL)
            && matches!(key.code, KeyCode::Char(_) | KeyCode::Enter | KeyCode::Tab)
        {
            self.leave_welcome();
        }
        if self.mode == Mode::Edit {
            return self.edit(key);
        }
        if key.modifiers.contains(KeyModifiers::CONTROL) {
            match key.code {
                KeyCode::Char('s') => self.save(),
                KeyCode::Char('r') if self.mode == Mode::Normal => self.redo(),
                KeyCode::Char('d') if self.mode == Mode::Normal => {
                    self.move_vert((self.view_h / 2) as isize)
                }
                KeyCode::Char('u') if self.mode == Mode::Normal => {
                    self.move_vert(-((self.view_h / 2) as isize))
                }
                _ => {}
            }
            return;
        }
        match self.mode {
            Mode::Normal => self.normal(key),
            Mode::Insert => self.insert(key),
            Mode::Edit => self.edit(key),
        }
    }

    pub fn paste(&mut self, text: &str) {
        self.leave_welcome();
        if self.mode == Mode::Edit {
            self.checkpoint();
            self.typing = false;
            self.delete_selection();
            self.insert_text(text);
            return;
        }
        if self.mode != Mode::Insert {
            self.message = "pegar: entra en INSERT primero (i)".into();
            return;
        }
        self.insert_text(text);
    }

    // ------------------------------------------------------ modo Edición

    /// Selección ordenada (inicio, fin), o None si está vacía.
    pub fn selection(&self) -> Option<(Pos, Pos)> {
        let a = self.anchor?;
        let b = (self.cy, self.cx);
        if a == b {
            return None;
        }
        Some(if a < b { (a, b) } else { (b, a) })
    }

    /// Columnas (en caracteres) seleccionadas de la línea `idx`: [inicio, fin).
    pub fn selection_in_line(&self, idx: usize) -> Option<(usize, usize)> {
        let ((y1, x1), (y2, x2)) = self.selection()?;
        if idx < y1 || idx > y2 {
            return None;
        }
        let len = char_len(&self.lines[idx]);
        let start = if idx == y1 { x1 } else { 0 };
        // Las líneas intermedias marcan también el salto de línea (una celda más).
        let end = if idx == y2 { x2 } else { len + 1 };
        (end > start).then_some((start, end))
    }

    pub fn selected_text(&self) -> Option<String> {
        let ((y1, x1), (y2, x2)) = self.selection()?;
        if y1 == y2 {
            let l = &self.lines[y1];
            return Some(l[byte_idx(l, x1)..byte_idx(l, x2)].to_owned());
        }
        let mut out = String::new();
        let first = &self.lines[y1];
        out.push_str(&first[byte_idx(first, x1)..]);
        for l in &self.lines[y1 + 1..y2] {
            out.push('\n');
            out.push_str(l);
        }
        out.push('\n');
        let last = &self.lines[y2];
        out.push_str(&last[..byte_idx(last, x2)]);
        Some(out)
    }

    /// Borra la selección (sin checkpoint). Devuelve si había algo.
    fn delete_selection(&mut self) -> bool {
        let Some(((y1, x1), (y2, x2))) = self.selection() else {
            self.anchor = None;
            return false;
        };
        let tail = {
            let last = &self.lines[y2];
            last[byte_idx(last, x2)..].to_owned()
        };
        let first = &mut self.lines[y1];
        first.truncate(byte_idx(first, x1));
        first.push_str(&tail);
        self.lines.drain(y1 + 1..=y2);
        self.cy = y1;
        self.cx = x1;
        self.want_x = x1;
        self.anchor = None;
        self.touch(y1);
        true
    }

    fn select_all(&mut self) {
        self.anchor = Some((0, 0));
        self.cy = self.lines.len() - 1;
        self.cx = self.cur_len();
        self.want_x = self.cx;
    }

    /// Selecciona el texto [inicio, fin) (p. ej. un resultado de búsqueda).
    pub fn select(&mut self, from: Pos, to: Pos) {
        self.anchor = Some(from);
        self.cy = to.0.min(self.lines.len() - 1);
        self.cx = to.1;
        self.clamp();
        self.want_x = self.cx;
    }

    /// Reemplaza el texto entre `from` y el cursor (autocompletado).
    pub fn replace_before_cursor(&mut self, from: usize, text: &str) {
        self.checkpoint();
        self.typing = false;
        self.anchor = None;
        let from = from.min(self.cx);
        let line = &mut self.lines[self.cy];
        let (a, b) = (byte_idx(line, from), byte_idx(line, self.cx));
        line.replace_range(a..b, "");
        self.cx = from;
        self.insert_text(text);
    }

    /// Inicio de la palabra (letras, números, _) que termina en el cursor.
    pub fn word_start(&self) -> usize {
        let chars: Vec<char> = self.lines[self.cy].chars().collect();
        let mut x = self.cx.min(chars.len());
        while x > 0 && (chars[x - 1].is_alphanumeric() || chars[x - 1] == '_') {
            x -= 1;
        }
        x
    }

    /// Celdas de pantalla [inicio, fin) que ocupan los caracteres [from, to) de la línea.
    pub fn cell_range(&self, idx: usize, from: usize, to: usize) -> (usize, usize) {
        let mut col = 0;
        let (mut a, mut b) = (usize::MAX, usize::MAX);
        let mut cells = 0;
        for (i, c) in self.lines[idx].chars().enumerate() {
            if i == from {
                a = cells;
            }
            if i == to {
                b = cells;
            }
            let n = if c == '\t' { TAB - col % TAB } else { 1 };
            col += char_width(c, col);
            cells += n;
        }
        if a == usize::MAX {
            a = cells;
        }
        if b == usize::MAX {
            b = cells;
        }
        (a, b.max(a + 1))
    }

    /// Copia la selección, o la línea entera si no hay.
    fn copy(&mut self, cut: bool) {
        let (text, whole_line) = match self.selected_text() {
            Some(t) => (t, false),
            None => (format!("{}\n", self.lines[self.cy]), true),
        };
        self.register = Some(text.clone());
        self.clipboard_out = Some(text);
        if cut {
            self.checkpoint();
            self.typing = false;
            if whole_line {
                if self.lines.len() == 1 {
                    self.lines[0].clear();
                } else {
                    self.lines.remove(self.cy);
                    self.cy = self.cy.min(self.lines.len() - 1);
                }
                self.cx = 0;
                self.want_x = 0;
                self.touch(self.cy.saturating_sub(1));
            } else {
                self.delete_selection();
            }
            self.message = "cortado".into();
        } else {
            self.message = if whole_line {
                "línea copiada".into()
            } else {
                "copiado".into()
            };
        }
    }

    /// Busca `query` desde el cursor (o hacia atrás) y lo selecciona. Da la vuelta al final.
    pub fn find(&mut self, query: &str, backwards: bool) -> bool {
        if query.is_empty() {
            return false;
        }
        let q = query.to_lowercase();
        let n = self.lines.len();
        let qlen = char_len(query);
        let (sy, sx) = match (self.selection(), backwards) {
            (Some((a, _)), true) => a,
            (Some((_, b)), false) => b,
            _ => (self.cy, self.cx),
        };
        for step in 0..=n {
            let y = if backwards {
                (sy + n * 2 - step) % n
            } else {
                (sy + step) % n
            };
            let line = self.lines[y].to_lowercase();
            let hits: Vec<usize> = line
                .match_indices(&q)
                .map(|(b, _)| line[..b].chars().count())
                .collect();
            let pick = if backwards {
                hits.into_iter().rev().find(|x| step > 0 || *x < sx)
            } else {
                hits.into_iter().find(|x| step > 0 || *x >= sx)
            };
            if let Some(x) = pick {
                self.select((y, x), (y, x + qlen));
                self.message.clear();
                return true;
            }
        }
        self.message = format!("sin resultados para «{query}»");
        false
    }

    /// Lleva el cursor al carácter que se ve en la columna `col` de la línea `row` (clic).
    pub fn click(&mut self, row: usize, col: usize, extend: bool) {
        let cy = row.min(self.lines.len() - 1);
        let mut cx = 0;
        let mut acc = 0;
        for c in self.lines[cy].chars() {
            let w = char_width(c, acc);
            if acc + w > col {
                break;
            }
            acc += w;
            cx += 1;
        }
        if extend {
            self.anchor.get_or_insert((self.cy, self.cx));
        } else {
            self.anchor = None;
        }
        self.typing = false;
        self.cy = cy;
        self.cx = cx;
        self.clamp();
        self.want_x = self.cx;
    }

    fn indent_lines(&mut self, back: bool) {
        let (y1, y2) = match self.selection() {
            Some(((a, _), (b, bx))) => (a, if bx == 0 && b > a { b - 1 } else { b }),
            None => (self.cy, self.cy),
        };
        self.checkpoint();
        for y in y1..=y2 {
            if back {
                let n = self.lines[y]
                    .chars()
                    .take(TAB)
                    .take_while(|c| *c == ' ')
                    .count();
                self.lines[y].drain(..n);
                if y == self.cy {
                    self.cx = self.cx.saturating_sub(n);
                }
            } else {
                self.lines[y].insert_str(0, &" ".repeat(TAB));
                if y == self.cy {
                    self.cx += TAB;
                }
            }
        }
        if let Some((ay, ax)) = self.anchor {
            if (y1..=y2).contains(&ay) {
                self.anchor = Some((
                    ay,
                    if back {
                        ax.saturating_sub(TAB)
                    } else {
                        ax + TAB
                    },
                ));
            }
        }
        self.clamp();
        self.want_x = self.cx;
        self.touch(y1);
    }

    fn edit(&mut self, key: KeyEvent) {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let shift = key.modifiers.contains(KeyModifiers::SHIFT);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        // Moverse: con Shift amplía la selección; sin Shift la quita.
        let moving = matches!(
            key.code,
            KeyCode::Left
                | KeyCode::Right
                | KeyCode::Up
                | KeyCode::Down
                | KeyCode::Home
                | KeyCode::End
                | KeyCode::PageUp
                | KeyCode::PageDown
        );
        if moving {
            self.typing = false;
            if shift {
                self.anchor.get_or_insert((self.cy, self.cx));
            } else if let Some(((y1, x1), (y2, x2))) = self.selection() {
                // Sin Shift, ← y → colapsan la selección hacia su borde.
                self.anchor = None;
                match key.code {
                    KeyCode::Left if !ctrl => return self.set_pos(y1, x1),
                    KeyCode::Right if !ctrl => return self.set_pos(y2, x2),
                    _ => {}
                }
            } else {
                self.anchor = None;
            }
        }
        if ctrl {
            match key.code {
                KeyCode::Char('z') if shift => self.redo(),
                KeyCode::Char('Z') => self.redo(),
                KeyCode::Char('z') => self.undo(),
                KeyCode::Char('y') => self.redo(),
                KeyCode::Char('a') => self.select_all(),
                KeyCode::Char('c') => self.copy(false),
                KeyCode::Char('x') => self.copy(true),
                KeyCode::Char('v') => {
                    if let Some(t) = self.register.clone() {
                        self.paste(&t);
                    }
                }
                KeyCode::Char('k') => {
                    self.anchor = None;
                    self.copy(true);
                }
                KeyCode::Left => self.word_back_edit(),
                KeyCode::Right => self.word_forward_edit(),
                KeyCode::Home => self.set_pos(0, 0),
                KeyCode::End => {
                    let y = self.lines.len() - 1;
                    self.set_pos(y, char_len(&self.lines[y]));
                }
                KeyCode::Up => self.move_vert(-1),
                KeyCode::Down => self.move_vert(1),
                KeyCode::Backspace | KeyCode::Char('h') | KeyCode::Char('w') => {
                    // Borrar la palabra anterior.
                    self.checkpoint();
                    self.typing = false;
                    if !self.delete_selection() {
                        self.anchor = Some((self.cy, self.cx));
                        self.word_back_edit();
                        self.delete_selection();
                    }
                }
                _ => {}
            }
            return;
        }
        match key.code {
            KeyCode::Esc => {
                self.anchor = None;
                self.typing = false;
            }
            KeyCode::Char(c) if !alt => {
                self.begin_typing();
                self.insert_char(c);
            }
            KeyCode::Enter => {
                self.begin_typing();
                self.insert_newline();
            }
            KeyCode::Backspace => {
                if !self.begin_typing() {
                    self.backspace();
                }
            }
            KeyCode::Delete => {
                if !self.begin_typing() {
                    self.delete_forward();
                }
            }
            KeyCode::Tab if self.selection().is_some_and(|((a, _), (b, _))| a != b) => {
                self.indent_lines(false)
            }
            KeyCode::Tab => {
                self.begin_typing();
                let n = TAB - display_col(&self.lines[self.cy], self.cx) % TAB;
                for _ in 0..n {
                    self.insert_char(' ');
                }
            }
            KeyCode::BackTab => self.indent_lines(true),
            KeyCode::Left => {
                if self.cx > 0 {
                    self.cx -= 1;
                } else if self.cy > 0 {
                    self.cy -= 1;
                    self.cx = self.cur_len();
                }
                self.want_x = self.cx;
            }
            KeyCode::Right => {
                if self.cx < self.cur_len() {
                    self.cx += 1;
                } else if self.cy + 1 < self.lines.len() {
                    self.cy += 1;
                    self.cx = 0;
                }
                self.want_x = self.cx;
            }
            KeyCode::Up => self.move_vert(-1),
            KeyCode::Down => self.move_vert(1),
            KeyCode::Home => {
                // Primero al primer carácter visible; otra vez, a la columna 0.
                let nb = first_nonblank(&self.lines[self.cy]);
                self.cx = if self.cx == nb { 0 } else { nb };
                self.want_x = self.cx;
            }
            KeyCode::End => {
                self.cx = self.cur_len();
                self.want_x = self.cx;
            }
            KeyCode::PageDown => self.move_vert(self.view_h as isize),
            KeyCode::PageUp => self.move_vert(-(self.view_h as isize)),
            _ => {}
        }
    }

    /// Antes de escribir: agrupa el deshacer y reemplaza la selección.
    /// Devuelve true si borró una selección (Backspace/Delete ya no deben borrar más).
    fn begin_typing(&mut self) -> bool {
        if self.selection().is_some() {
            self.checkpoint();
            self.typing = true;
            return self.delete_selection();
        }
        self.anchor = None;
        if !self.typing {
            self.checkpoint();
            self.typing = true;
        }
        false
    }

    fn set_pos(&mut self, y: usize, x: usize) {
        self.cy = y.min(self.lines.len() - 1);
        self.cx = x;
        self.clamp();
        self.want_x = self.cx;
    }

    fn word_forward_edit(&mut self) {
        let chars: Vec<char> = self.lines[self.cy].chars().collect();
        let mut x = self.cx;
        if x >= chars.len() {
            if self.cy + 1 < self.lines.len() {
                self.set_pos(self.cy + 1, 0);
            }
            return;
        }
        while x < chars.len() && class(chars[x]) == 0 {
            x += 1;
        }
        if x < chars.len() {
            let cl = class(chars[x]);
            while x < chars.len() && class(chars[x]) == cl {
                x += 1;
            }
        }
        self.set_pos(self.cy, x);
    }

    fn word_back_edit(&mut self) {
        if self.cx == 0 {
            if self.cy > 0 {
                let y = self.cy - 1;
                self.set_pos(y, char_len(&self.lines[y]));
            }
            return;
        }
        let chars: Vec<char> = self.lines[self.cy].chars().collect();
        let mut x = self.cx;
        while x > 0 && class(chars[x - 1]) == 0 {
            x -= 1;
        }
        if x > 0 {
            let cl = class(chars[x - 1]);
            while x > 0 && class(chars[x - 1]) == cl {
                x -= 1;
            }
        }
        self.set_pos(self.cy, x);
    }

    fn normal(&mut self, key: KeyEvent) {
        let pend = self.pending.take();
        match key.code {
            KeyCode::Char('g') => {
                if pend == Some('g') {
                    self.cy = 0;
                    self.cx = first_nonblank(&self.lines[0]);
                    self.clamp();
                    self.want_x = self.cx;
                } else {
                    self.pending = Some('g');
                }
            }
            KeyCode::Char('d') => {
                if pend == Some('d') {
                    self.delete_line();
                } else {
                    self.pending = Some('d');
                }
            }
            KeyCode::Char('y') => {
                if pend == Some('y') {
                    self.register = Some(self.lines[self.cy].clone());
                    self.message = "línea copiada".into();
                } else {
                    self.pending = Some('y');
                }
            }
            KeyCode::Char('G') => {
                self.cy = self.lines.len() - 1;
                self.cx = first_nonblank(&self.lines[self.cy]);
                self.clamp();
                self.want_x = self.cx;
            }
            KeyCode::Char('h') | KeyCode::Left => self.move_horiz(-1),
            KeyCode::Char('l') | KeyCode::Right => self.move_horiz(1),
            KeyCode::Char('j') | KeyCode::Down => self.move_vert(1),
            KeyCode::Char('k') | KeyCode::Up => self.move_vert(-1),
            KeyCode::PageDown => self.move_vert(self.view_h as isize),
            KeyCode::PageUp => self.move_vert(-(self.view_h as isize)),
            KeyCode::Char('0') | KeyCode::Home => {
                self.cx = 0;
                self.want_x = 0;
            }
            KeyCode::Char('^') => {
                self.cx = first_nonblank(&self.lines[self.cy]);
                self.clamp();
                self.want_x = self.cx;
            }
            KeyCode::Char('$') | KeyCode::End => {
                self.cx = self.cur_len().saturating_sub(1);
                self.want_x = usize::MAX;
            }
            KeyCode::Char('w') => self.word_forward(),
            KeyCode::Char('b') => self.word_back(),
            KeyCode::Char('x') | KeyCode::Delete => {
                if self.cur_len() > 0 {
                    self.checkpoint();
                    let b = byte_idx(&self.lines[self.cy], self.cx);
                    self.lines[self.cy].remove(b);
                    self.touch(self.cy);
                    self.clamp();
                }
            }
            KeyCode::Char('p') => self.paste_line(true),
            KeyCode::Char('P') => self.paste_line(false),
            KeyCode::Char('u') => self.undo(),
            KeyCode::Char('i') => self.begin_insert(),
            KeyCode::Char('a') => {
                self.begin_insert();
                self.cx = (self.cx + 1).min(self.cur_len());
            }
            KeyCode::Char('I') => {
                self.begin_insert();
                self.cx = first_nonblank(&self.lines[self.cy]);
            }
            KeyCode::Char('A') => {
                self.begin_insert();
                self.cx = self.cur_len();
            }
            KeyCode::Char('o') => self.open_line(true),
            KeyCode::Char('O') => self.open_line(false),
            KeyCode::Enter => self.begin_insert(),
            _ => {}
        }
    }

    fn begin_insert(&mut self) {
        self.checkpoint();
        self.mode = Mode::Insert;
        self.want_x = self.cx;
    }

    fn leave_insert(&mut self) {
        self.mode = Mode::Normal;
        self.cx = self.cx.saturating_sub(1);
        self.clamp();
        self.want_x = self.cx;
    }

    fn open_line(&mut self, below: bool) {
        self.begin_insert();
        let indent: String = self.lines[self.cy]
            .chars()
            .take_while(|c| *c == ' ' || *c == '\t')
            .collect();
        let at = if below { self.cy + 1 } else { self.cy };
        self.lines.insert(at, indent.clone());
        self.cy = at;
        self.cx = char_len(&indent);
        self.want_x = self.cx;
        self.touch(at.saturating_sub(1));
    }

    fn delete_line(&mut self) {
        self.checkpoint();
        let removed = if self.lines.len() == 1 {
            std::mem::take(&mut self.lines[0])
        } else {
            self.lines.remove(self.cy)
        };
        self.register = Some(removed);
        self.cy = self.cy.min(self.lines.len() - 1);
        self.cx = first_nonblank(&self.lines[self.cy]);
        self.clamp();
        self.want_x = self.cx;
        self.touch(self.cy.saturating_sub(1));
    }

    fn paste_line(&mut self, below: bool) {
        let Some(text) = self.register.clone() else {
            self.message = "registro vacío (usa yy o dd)".into();
            return;
        };
        self.checkpoint();
        let at = if below { self.cy + 1 } else { self.cy };
        self.lines.insert(at, text);
        self.cy = at;
        self.cx = first_nonblank(&self.lines[at]);
        self.clamp();
        self.want_x = self.cx;
        self.touch(at.saturating_sub(1));
    }

    fn insert(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc => self.leave_insert(),
            KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::ALT) => self.insert_char(c),
            KeyCode::Enter => self.insert_newline(),
            KeyCode::Backspace => self.backspace(),
            KeyCode::Delete => self.delete_forward(),
            KeyCode::Tab => {
                let n = TAB - display_col(&self.lines[self.cy], self.cx) % TAB;
                for _ in 0..n {
                    self.insert_char(' ');
                }
            }
            KeyCode::BackTab => self.dedent(),
            KeyCode::Left => {
                if self.cx > 0 {
                    self.cx -= 1;
                } else if self.cy > 0 {
                    self.cy -= 1;
                    self.cx = self.cur_len();
                }
                self.want_x = self.cx;
            }
            KeyCode::Right => {
                if self.cx < self.cur_len() {
                    self.cx += 1;
                } else if self.cy + 1 < self.lines.len() {
                    self.cy += 1;
                    self.cx = 0;
                }
                self.want_x = self.cx;
            }
            KeyCode::Up => self.move_vert(-1),
            KeyCode::Down => self.move_vert(1),
            KeyCode::Home => {
                self.cx = 0;
                self.want_x = 0;
            }
            KeyCode::End => {
                self.cx = self.cur_len();
                self.want_x = self.cx;
            }
            KeyCode::PageDown => self.move_vert(self.view_h as isize),
            KeyCode::PageUp => self.move_vert(-(self.view_h as isize)),
            _ => {}
        }
    }

    fn insert_char(&mut self, c: char) {
        let b = byte_idx(&self.lines[self.cy], self.cx);
        self.lines[self.cy].insert(b, c);
        self.cx += 1;
        self.want_x = self.cx;
        self.touch(self.cy);
    }

    fn insert_newline(&mut self) {
        let line = &mut self.lines[self.cy];
        let b = byte_idx(line, self.cx);
        let tail = line.split_off(b);
        let mut indent: String = line
            .chars()
            .take(self.cx)
            .take_while(|c| *c == ' ' || *c == '\t')
            .collect();
        if line.trim_end().ends_with(['{', '(', '[']) {
            indent.push_str(&" ".repeat(TAB));
        }
        let new_line = format!("{indent}{tail}");
        self.cx = char_len(&indent);
        let at = self.cy;
        self.cy += 1;
        self.lines.insert(self.cy, new_line);
        self.want_x = self.cx;
        self.touch(at);
    }

    fn insert_text(&mut self, text: &str) {
        let text = text.replace("\r\n", "\n").replace('\r', "\n");
        let parts: Vec<&str> = text.split('\n').collect();
        let start = self.cy;
        let line = &mut self.lines[self.cy];
        let b = byte_idx(line, self.cx);
        let tail = line.split_off(b);
        line.push_str(parts[0]);
        if parts.len() == 1 {
            self.cx += char_len(parts[0]);
            self.lines[self.cy].push_str(&tail);
        } else {
            let mut at = self.cy + 1;
            let last = parts.len() - 1;
            let mut new_cx = 0;
            for (i, p) in parts.iter().enumerate().skip(1) {
                let mut l = p.to_string();
                if i == last {
                    new_cx = char_len(&l);
                    l.push_str(&tail);
                }
                self.lines.insert(at, l);
                at += 1;
            }
            self.cy = at - 1;
            self.cx = new_cx;
        }
        self.want_x = self.cx;
        self.touch(start);
    }

    fn backspace(&mut self) {
        if self.cx > 0 {
            let b = byte_idx(&self.lines[self.cy], self.cx - 1);
            self.lines[self.cy].remove(b);
            self.cx -= 1;
            self.touch(self.cy);
        } else if self.cy > 0 {
            let cur = self.lines.remove(self.cy);
            self.cy -= 1;
            self.cx = self.cur_len();
            self.lines[self.cy].push_str(&cur);
            self.touch(self.cy);
        }
        self.want_x = self.cx;
    }

    fn delete_forward(&mut self) {
        if self.cx < self.cur_len() {
            let b = byte_idx(&self.lines[self.cy], self.cx);
            self.lines[self.cy].remove(b);
            self.touch(self.cy);
        } else if self.cy + 1 < self.lines.len() {
            let next = self.lines.remove(self.cy + 1);
            self.lines[self.cy].push_str(&next);
            self.touch(self.cy);
        }
    }

    fn dedent(&mut self) {
        let line = &self.lines[self.cy];
        let n = line.chars().take(TAB).take_while(|c| *c == ' ').count();
        if n > 0 {
            self.lines[self.cy].drain(..n);
            self.cx = self.cx.saturating_sub(n);
            self.touch(self.cy);
        }
    }

    // ------------------------------------------------------------- movement

    fn move_horiz(&mut self, d: isize) {
        let len = self.cur_len() as isize;
        let max = (len - 1).max(0);
        self.cx = (self.cx as isize + d).clamp(0, max) as usize;
        self.want_x = self.cx;
    }

    fn move_vert(&mut self, d: isize) {
        let last = self.lines.len() as isize - 1;
        self.cy = (self.cy as isize + d).clamp(0, last) as usize;
        let len = self.cur_len();
        let max = if self.mode.writes() {
            len
        } else {
            len.saturating_sub(1)
        };
        self.cx = self.want_x.min(max);
    }

    fn word_forward(&mut self) {
        let chars: Vec<char> = self.lines[self.cy].chars().collect();
        let len = chars.len();
        let mut x = self.cx;
        if x < len {
            let cl = class(chars[x]);
            while x < len && class(chars[x]) == cl {
                x += 1;
            }
        }
        while x < len && class(chars[x]) == 0 {
            x += 1;
        }
        if x >= len {
            if self.cy + 1 < self.lines.len() {
                self.cy += 1;
                self.cx = first_nonblank(&self.lines[self.cy]);
                self.clamp();
            } else {
                self.cx = len.saturating_sub(1);
            }
        } else {
            self.cx = x;
        }
        self.want_x = self.cx;
    }

    fn word_back(&mut self) {
        if self.cx == 0 {
            if self.cy > 0 {
                self.cy -= 1;
                self.cx = self.cur_len().saturating_sub(1);
            }
            self.want_x = self.cx;
            return;
        }
        let chars: Vec<char> = self.lines[self.cy].chars().collect();
        let mut x = self.cx;
        while x > 0 && class(chars[x - 1]) == 0 {
            x -= 1;
        }
        if x > 0 {
            let cl = class(chars[x - 1]);
            while x > 0 && class(chars[x - 1]) == cl {
                x -= 1;
            }
        }
        self.cx = x;
        self.want_x = self.cx;
    }

    // ------------------------------------------------------------- viewport

    /// Ajusta el scroll para que el cursor sea visible.
    pub fn ensure_visible(&mut self, h: usize, w: usize) {
        let h = h.max(1);
        let w = w.max(1);
        self.view_h = h;
        self.clamp();
        if self.cy < self.scroll_y {
            self.scroll_y = self.cy;
        } else if self.cy >= self.scroll_y + h {
            self.scroll_y = self.cy + 1 - h;
        }
        let dc = display_col(&self.lines[self.cy], self.cx);
        if dc < self.scroll_x {
            self.scroll_x = dc;
        } else if dc >= self.scroll_x + w {
            self.scroll_x = dc + 1 - w;
        }
    }

    /// Rueda del ratón: desplaza la vista `lines` líneas (positivo baja) y lleva el
    /// cursor con ella solo si quedaría fuera de la pantalla.
    pub fn scroll_view(&mut self, lines: isize) {
        let h = self.view_h.max(1);
        let max = self.lines.len().saturating_sub(1) as isize;
        self.scroll_y = (self.scroll_y as isize + lines).clamp(0, max) as usize;
        if self.cy < self.scroll_y {
            self.cy = self.scroll_y;
        } else if self.cy >= self.scroll_y + h {
            self.cy = (self.scroll_y + h - 1).min(self.lines.len() - 1);
        }
        self.cx = self.want_x;
        self.clamp();
    }

    /// Calcula el resaltado de las líneas visibles.
    pub fn prepare(&mut self, h: usize) {
        self.hl.ensure(self.scroll_y + h, &self.lines);
    }

    pub fn cursor_display_col(&self) -> usize {
        display_col(&self.lines[self.cy], self.cx)
    }

    /// Celdas ya expandidas (tabs → espacios) y con estilo de sintaxis.
    #[cfg(test)]
    pub fn line_cells(&self, idx: usize, base: RStyle) -> Vec<Cell> {
        self.line_cells_sel(idx, base, None)
    }

    /// Como `line_cells`, pintando la selección con `sel` (si se da).
    pub fn line_cells_sel(&self, idx: usize, base: RStyle, sel: Option<RStyle>) -> Vec<Cell> {
        let raw = &self.lines[idx];
        let mut cells = Vec::with_capacity(raw.len());
        let mut col = 0usize;
        let range = sel.and(self.selection_in_line(idx));
        let mut ci = 0usize;

        let mut push = |c: char, style: RStyle, cells: &mut Vec<Cell>| {
            let style = match (range, sel) {
                (Some((a, b)), Some(s)) if ci >= a && ci < b => style.patch(s),
                _ => style,
            };
            ci += 1;
            if c == '\t' {
                let n = TAB - col % TAB;
                for _ in 0..n {
                    cells.push(Cell {
                        ch: ' ',
                        style,
                        width: 1,
                    });
                }
                col += n;
            } else {
                let ch = if c.is_control() { '·' } else { c };
                let width = char_width(c, col);
                cells.push(Cell { ch, style, width });
                col += width;
            }
        };

        match self.hl.get(idx) {
            Some(segs) if segs.iter().map(|(_, t)| t.len()).sum::<usize>() == raw.len() => {
                for (st, text) in segs {
                    let style = base.patch(*st);
                    for c in text.chars() {
                        push(c, style, &mut cells);
                    }
                }
            }
            _ => {
                for c in raw.chars() {
                    push(c, base, &mut cells);
                }
            }
        }
        // El salto de línea seleccionado se ve como una celda más.
        if let (Some((_, b)), Some(s)) = (range, sel) {
            if b > char_len(raw) {
                cells.push(Cell {
                    ch: ' ',
                    style: base.patch(s),
                    width: 1,
                });
            }
        }
        cells
    }
}

fn write_atomic(path: &Path, data: &[u8]) -> io::Result<()> {
    let target = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let mut tmp_name = target
        .file_name()
        .map(|n| n.to_os_string())
        .unwrap_or_default();
    tmp_name.push(".zk-tmp");
    let tmp = target.with_file_name(tmp_name);

    let result = (|| {
        let mut f = fs::File::create(&tmp)?;
        f.write_all(data)?;
        f.sync_all()?;
        if let Ok(meta) = fs::metadata(&target) {
            let _ = fs::set_permissions(&tmp, meta.permissions());
        }
        fs::rename(&tmp, &target)
    })();

    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::{KeyEventKind, KeyEventState};

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent {
            code,
            modifiers: KeyModifiers::NONE,
            kind: KeyEventKind::Press,
            state: KeyEventState::NONE,
        }
    }

    fn type_str(ed: &mut Editor, s: &str) {
        for c in s.chars() {
            ed.on_key(key(if c == '\n' {
                KeyCode::Enter
            } else {
                KeyCode::Char(c)
            }));
        }
    }

    #[test]
    fn insert_and_undo() {
        let mut ed = Editor::from_text(None, "hola");
        ed.set_vim(true);
        type_str(&mut ed, "A mundo");
        assert_eq!(ed.lines[0], "hola mundo");
        ed.on_key(key(KeyCode::Esc));
        type_str(&mut ed, "u");
        assert_eq!(ed.lines[0], "hola");
    }

    #[test]
    fn newline_autoindent_and_dd() {
        let mut ed = Editor::from_text(None, "fn main() {");
        ed.set_vim(true);
        type_str(&mut ed, "A\nx");
        assert_eq!(ed.lines[1], "    x");
        ed.on_key(key(KeyCode::Esc));
        type_str(&mut ed, "dd");
        assert_eq!(ed.lines.len(), 1);
        type_str(&mut ed, "p");
        assert_eq!(ed.lines[1], "    x");
    }

    #[test]
    fn paste_multiline_and_utf8() {
        let mut ed = Editor::from_text(None, "ñandú");
        ed.set_vim(true);
        type_str(&mut ed, "A");
        ed.paste("1\n2\n3");
        assert_eq!(ed.lines, vec!["ñandú1", "2", "3"]);
        type_str(&mut ed, "\u{e9}");
        assert_eq!(ed.lines[2], "3é");
    }

    #[test]
    fn save_roundtrip_crlf() {
        let dir = std::env::temp_dir().join(format!("zk-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let p = dir.join("a.txt");
        fs::write(&p, "uno\r\ndos\r\n").unwrap();
        let mut ed = Editor::open(&p).unwrap();
        ed.set_vim(true);
        type_str(&mut ed, "Ax");
        ed.save();
        assert_eq!(fs::read_to_string(&p).unwrap(), "unox\r\ndos\r\n");
        assert!(!ed.dirty);
        fs::remove_dir_all(&dir).unwrap();
    }

    fn ctrl(c: char) -> KeyEvent {
        KeyEvent {
            code: KeyCode::Char(c),
            modifiers: KeyModifiers::CONTROL,
            kind: KeyEventKind::Press,
            state: KeyEventState::NONE,
        }
    }
    fn shift(code: KeyCode) -> KeyEvent {
        KeyEvent {
            code,
            modifiers: KeyModifiers::SHIFT,
            kind: KeyEventKind::Press,
            state: KeyEventState::NONE,
        }
    }

    #[test]
    fn edit_mode_types_directly_and_undoes_by_burst() {
        let mut ed = Editor::from_text(None, "");
        assert_eq!(ed.mode, Mode::Edit);
        type_str(&mut ed, "hola mundo");
        assert_eq!(ed.text(), "hola mundo");
        ed.on_key(key(KeyCode::Left));
        ed.on_key(key(KeyCode::Right));
        type_str(&mut ed, "!");
        ed.on_key(ctrl('z'));
        assert_eq!(ed.text(), "hola mundo", "deshace solo la última racha");
        ed.on_key(ctrl('z'));
        assert_eq!(ed.text(), "");
        ed.on_key(ctrl('y'));
        assert_eq!(ed.text(), "hola mundo");
    }

    #[test]
    fn edit_mode_selection_copy_cut_paste_and_replace() {
        let mut ed = Editor::from_text(None, "uno dos\ntres");
        // Shift+End selecciona la línea y escribir la reemplaza.
        ed.on_key(shift(KeyCode::End));
        assert_eq!(ed.selected_text().as_deref(), Some("uno dos"));
        ed.on_key(ctrl('c'));
        assert_eq!(ed.clipboard_out.take().as_deref(), Some("uno dos"));
        type_str(&mut ed, "X");
        assert_eq!(ed.text(), "X\ntres");
        // Ctrl+V pega lo copiado; Ctrl+A + Backspace vacía todo.
        ed.on_key(ctrl('v'));
        assert_eq!(ed.text(), "Xuno dos\ntres");
        ed.on_key(ctrl('a'));
        assert_eq!(ed.selected_text().as_deref(), Some("Xuno dos\ntres"));
        ed.on_key(key(KeyCode::Backspace));
        assert_eq!(ed.text(), "");
        ed.on_key(ctrl('z'));
        assert_eq!(ed.text(), "Xuno dos\ntres");
        // Ctrl+X sin selección corta la línea entera.
        ed.select((0, 0), (0, 0));
        ed.on_key(ctrl('x'));
        assert_eq!(ed.text(), "tres");
        assert_eq!(ed.clipboard_out.as_deref(), Some("Xuno dos\n"));
    }

    #[test]
    fn edit_mode_find_tab_indent_and_click() {
        let mut ed = Editor::from_text(None, "fn a() {}\nfn b() {}\nlet a = 1;");
        assert!(ed.find("A", false));
        assert_eq!((ed.cy, ed.cx), (0, 4));
        assert!(ed.find("a", false));
        assert_eq!(ed.cy, 2);
        assert!(ed.find("a", false), "da la vuelta");
        assert_eq!(ed.cy, 0);
        assert!(!ed.find("zzz", false));
        // Tab con varias líneas seleccionadas indenta; Shift+Tab quita.
        ed.select((0, 0), (1, 3));
        ed.on_key(key(KeyCode::Tab));
        assert_eq!(
            &ed.lines[..2],
            &["    fn a() {}".to_string(), "    fn b() {}".to_string()]
        );
        ed.on_key(key(KeyCode::BackTab));
        assert_eq!(ed.lines[1], "fn b() {}");
        // Clic en la columna 3 de la línea 2.
        ed.click(2, 3, false);
        assert_eq!((ed.cy, ed.cx, ed.anchor), (2, 3, None));
        ed.click(2, 7, true);
        assert_eq!(ed.selected_text().as_deref(), Some(" a ="));
    }

    #[test]
    fn tabs_expand_in_cells() {
        let ed = Editor::from_text(None, "\tx");
        let cells = ed.line_cells(0, RStyle::default());
        assert_eq!(cells.len(), TAB + 1);
        assert_eq!(ed.lines[0].chars().count(), 2);
    }
}
