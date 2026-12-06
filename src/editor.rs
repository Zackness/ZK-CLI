//! Editor de texto modal (estilo Vim) con resaltado de sintaxis.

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
    Normal,
    Insert,
}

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
        let welcome = [
            "zk-terminal — editor",
            "",
            "  Archivos (panel 3)  Enter abre un archivo",
            "  i / a / o           entrar en modo INSERT (escribir)",
            "  Esc                 volver a modo NORMAL",
            "  Ctrl+S              guardar",
            "  u / Ctrl+R          deshacer / rehacer",
            "  ?                   ayuda completa",
        ]
        .join("\n");
        Self::from_text(None, &welcome)
    }

    pub fn open(path: &Path) -> io::Result<Self> {
        let meta = fs::metadata(path)?;
        if meta.len() > MAX_FILE_BYTES {
            return Err(io::Error::other("archivo demasiado grande (> 8 MB)"));
        }
        let bytes = fs::read(path)?;
        let text = String::from_utf8(bytes)
            .map_err(|_| io::Error::other("archivo binario o no UTF-8"))?;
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
            mode: Mode::Normal,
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
        }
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
        let max = if self.mode == Mode::Insert {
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
        if key.modifiers.contains(KeyModifiers::CONTROL) {
            match key.code {
                KeyCode::Char('s') => self.save(),
                KeyCode::Char('r') if self.mode == Mode::Normal => self.redo(),
                KeyCode::Char('d') if self.mode == Mode::Normal => self.move_vert((self.view_h / 2) as isize),
                KeyCode::Char('u') if self.mode == Mode::Normal => self.move_vert(-((self.view_h / 2) as isize)),
                _ => {}
            }
            return;
        }
        match self.mode {
            Mode::Normal => self.normal(key),
            Mode::Insert => self.insert(key),
        }
    }

    pub fn paste(&mut self, text: &str) {
        if self.mode != Mode::Insert {
            self.message = "pegar: entra en INSERT primero (i)".into();
            return;
        }
        self.insert_text(text);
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
        let max = if self.mode == Mode::Insert {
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

    /// Calcula el resaltado de las líneas visibles.
    pub fn prepare(&mut self, h: usize) {
        self.hl.ensure(self.scroll_y + h, &self.lines);
    }

    pub fn cursor_display_col(&self) -> usize {
        display_col(&self.lines[self.cy], self.cx)
    }

    /// Celdas ya expandidas (tabs → espacios) y con estilo de sintaxis.
    pub fn line_cells(&self, idx: usize, base: RStyle) -> Vec<Cell> {
        let raw = &self.lines[idx];
        let mut cells = Vec::with_capacity(raw.len());
        let mut col = 0usize;

        let mut push = |c: char, style: RStyle, cells: &mut Vec<Cell>| {
            if c == '\t' {
                let n = TAB - col % TAB;
                for _ in 0..n {
                    cells.push(Cell { ch: ' ', style, width: 1 });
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
            ed.on_key(key(if c == '\n' { KeyCode::Enter } else { KeyCode::Char(c) }));
        }
    }

    #[test]
    fn insert_and_undo() {
        let mut ed = Editor::from_text(None, "hola");
        type_str(&mut ed, "A mundo");
        assert_eq!(ed.lines[0], "hola mundo");
        ed.on_key(key(KeyCode::Esc));
        type_str(&mut ed, "u");
        assert_eq!(ed.lines[0], "hola");
    }

    #[test]
    fn newline_autoindent_and_dd() {
        let mut ed = Editor::from_text(None, "fn main() {");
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
        type_str(&mut ed, "Ax");
        ed.save();
        assert_eq!(fs::read_to_string(&p).unwrap(), "unox\r\ndos\r\n");
        assert!(!ed.dirty);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn tabs_expand_in_cells() {
        let ed = Editor::from_text(None, "\tx");
        let cells = ed.line_cells(0, RStyle::default());
        assert_eq!(cells.len(), TAB + 1);
        assert_eq!(ed.lines[0].chars().count(), 2);
    }
}
