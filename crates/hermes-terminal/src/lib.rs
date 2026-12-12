//! A bounded VT screen for a remote PTY. No process, clipboard or GUI access.
use std::collections::VecDeque;
use unicode_width::UnicodeWidthChar;

mod ansi;

const HISTORY: usize = 4096;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Style {
    pub fg: Option<u32>,
    pub bg: Option<u32>,
    pub bold: bool,
    pub underline: bool,
    pub inverse: bool,
}

#[derive(Clone)]
pub struct Cell {
    pub ch: char,
    pub marks: Option<Box<String>>,
    pub style: Style,
    pub width: u8,
}

impl Cell {
    fn blank(style: Style) -> Self {
        Self {
            ch: ' ',
            marks: None,
            style,
            width: 1,
        }
    }

    pub fn append_to(&self, text: &mut String) {
        if self.width > 0 {
            text.push(self.ch);
            if let Some(marks) = &self.marks {
                text.push_str(marks);
            }
        }
    }
}

struct Line {
    cells: Vec<Cell>,
    // Number of occupied columns when the next row continues this one.
    wrapped: Option<usize>,
}

impl Line {
    fn new(cols: usize, style: Style) -> Self {
        Self {
            cells: vec![Cell::blank(style); cols],
            wrapped: None,
        }
    }

    fn erase(&mut self, start: usize, end: usize, style: Style) {
        let start = if self.cells.get(start).is_some_and(|c| c.width == 0) {
            start.saturating_sub(1)
        } else {
            start
        };
        let end = if self.cells.get(end).is_some_and(|c| c.width == 0) {
            end + 1
        } else {
            end
        };
        self.cells[start..end].fill(Cell::blank(style));
        if end == self.cells.len() {
            self.wrapped = None;
        }
    }
}

struct Screen {
    lines: VecDeque<Line>,
    history: VecDeque<Line>,
    x: usize,
    y: usize,
    saved: (usize, usize, Style),
    top: usize,
    bottom: usize,
    offset: usize,
    pending_wrap: bool,
}

impl Screen {
    fn new(cols: usize, rows: usize) -> Self {
        Self {
            lines: (0..rows)
                .map(|_| Line::new(cols, Style::default()))
                .collect(),
            history: VecDeque::new(),
            x: 0,
            y: 0,
            saved: Default::default(),
            top: 0,
            bottom: rows - 1,
            offset: 0,
            pending_wrap: false,
        }
    }

    fn remember(&mut self, line: Line) {
        if self.history.len() >= HISTORY {
            self.history.pop_front();
        }
        self.history.push_back(line);
        if self.offset != 0 {
            self.offset = (self.offset + 1).min(self.history.len());
        }
    }

    // Repack logical lines on the primary screen. Full-screen applications
    // instead receive the new bounds and repaint their fixed grid themselves.
    fn reflow(&mut self, cols: usize, rows: usize) {
        let cursor = (
            self.history.len() + self.y,
            self.x + usize::from(self.pending_wrap),
        );
        let mut old = std::mem::take(&mut self.history);
        old.append(&mut self.lines);
        // Empty rows below the prompt must not push text into history.
        while old.len() > cursor.0 + 1
            && old.back().is_some_and(|line| {
                line.cells
                    .iter()
                    .all(|c| c.ch == ' ' && c.style == Style::default())
            })
        {
            old.pop_back();
        }
        let mut line = Line::new(cols, Style::default());
        let mut used = 0;
        let mut mapped = None;
        for (row, source) in old.into_iter().enumerate() {
            let end = if let Some(used) = source.wrapped {
                used
            } else {
                source
                    .cells
                    .iter()
                    .rposition(|c| {
                        c.ch != ' ' || c.width != 1 || c.style.bg.is_some() || c.style.inverse
                    })
                    .map_or(0, |i| i + 1)
            };
            let end = if row == cursor.0 {
                end.max(cursor.1)
            } else {
                end
            };
            for (col, cell) in source.cells.into_iter().take(end).enumerate() {
                if used == cols || (cell.width == 2 && used + 1 == cols) {
                    line.wrapped = Some(used);
                    self.lines.push_back(line);
                    line = Line::new(cols, Style::default());
                    used = 0;
                }
                if (row, col) == cursor {
                    mapped = Some((self.lines.len(), used));
                }
                line.cells[used] = cell;
                used += 1;
            }
            if row == cursor.0 && mapped.is_none() {
                mapped = Some((self.lines.len(), used));
            }
            if source.wrapped.is_none() {
                self.lines.push_back(line);
                line = Line::new(cols, Style::default());
                used = 0;
            }
            if mapped.is_none() && self.lines.len() > HISTORY {
                self.lines.drain(..self.lines.len() - HISTORY);
            }
        }
        if used != 0 {
            self.lines.push_back(line);
        }
        let (y, x) = mapped.unwrap_or_default();
        let above = self.lines.len().saturating_sub(rows).min(y);
        self.lines.drain(..above.saturating_sub(HISTORY));
        self.history = self.lines.drain(..above.min(HISTORY)).collect();
        self.offset = self.offset.min(self.history.len());
        self.y = y - above;
        self.x = x.min(cols - 1);
        self.pending_wrap = x == cols;
    }

    fn resize(&mut self, cols: usize, rows: usize, primary: bool) {
        if primary && self.lines[0].cells.len() != cols {
            self.reflow(cols, rows);
        }
        while self.lines.len() > rows {
            if self.y >= rows {
                let line = self.lines.pop_front().unwrap();
                if primary {
                    self.remember(line);
                }
                self.y -= 1;
            } else {
                self.lines.pop_back();
            }
        }
        while self.lines.len() < rows {
            if let Some(line) = self.history.pop_back() {
                self.lines.push_front(line);
                self.y += 1;
                self.offset = self.offset.saturating_sub(1);
            } else {
                self.lines.push_back(Line::new(cols, Style::default()));
            }
        }
        for line in &mut self.lines {
            line.cells.resize(cols, Cell::blank(Style::default()));
            if line.cells[cols - 1].width == 2 {
                line.erase(cols - 1, cols, Style::default());
            }
        }
        self.x = self.x.min(cols - 1);
        self.top = 0;
        self.bottom = rows - 1;
        self.pending_wrap &= self.x == cols - 1;
    }

    fn line(&self, index: usize) -> &Line {
        self.history
            .get(index)
            .unwrap_or_else(|| &self.lines[index - self.history.len()])
    }
}

/// Positions are (line including history, column), in reading order.
pub type Position = (usize, usize);

pub struct Terminal {
    cols: usize,
    rows: usize,
    screen: Screen,
    primary: Option<Screen>,
    style: Style,
    auto_wrap: bool,
    insert: bool,
    visible: bool,
    pub application_cursor: bool,
    pub bracketed_paste: bool,
    parser: ansi::Parser,
}

impl Terminal {
    pub fn new(cols: usize, rows: usize) -> Self {
        let (cols, rows) = (cols.max(2), rows.max(2));
        Self {
            cols,
            rows,
            screen: Screen::new(cols, rows),
            primary: None,
            style: Style::default(),
            auto_wrap: true,
            insert: false,
            visible: true,
            application_cursor: false,
            bracketed_paste: false,
            parser: Default::default(),
        }
    }

    pub fn size(&self) -> (usize, usize) {
        (self.cols, self.rows)
    }

    pub fn resize(&mut self, cols: usize, rows: usize) {
        self.cols = cols.max(2);
        self.rows = rows.max(2);
        self.screen
            .resize(self.cols, self.rows, self.primary.is_none());
        if let Some(primary) = &mut self.primary {
            primary.resize(self.cols, self.rows, true);
        }
    }

    pub fn scroll(&mut self, lines: isize) {
        let s = &mut self.screen;
        s.offset = s.offset.saturating_add_signed(lines).min(s.history.len());
    }

    pub fn first_line(&self) -> usize {
        self.screen.history.len() - self.screen.offset
    }
    pub fn offset(&self) -> usize {
        self.screen.offset
    }
    pub fn line_count(&self) -> usize {
        self.screen.history.len() + self.rows
    }
    pub fn cells(&self, row: usize) -> &[Cell] {
        let cells = &self.screen.line(self.first_line() + row).cells;
        &cells[..cells.len().min(self.cols)]
    }

    pub fn cursor(&self) -> Option<Position> {
        let row = self.screen.y + self.offset();
        (self.visible && row < self.rows).then_some((row, self.screen.x))
    }

    pub fn text(&self, a: Position, b: Position) -> String {
        let ((first, x), (last, y)) = (a.min(b), a.max(b));
        let mut text = String::new();
        for row in first..=last.min(self.line_count() - 1) {
            let line = self.screen.line(row);
            let mut start = if row == first { x } else { 0 };
            if line.cells.get(start).is_some_and(|c| c.width == 0) {
                start = start.saturating_sub(1);
            }
            let end = if row == last {
                y.saturating_add(1)
            } else {
                usize::MAX
            };
            let mut slice = String::new();
            let end = end.min(line.wrapped.unwrap_or(usize::MAX));
            for cell in line.cells.iter().take(end).skip(start) {
                cell.append_to(&mut slice);
            }
            if line.wrapped.is_some() && row < last {
                text.push_str(&slice);
            } else {
                text.push_str(slice.trim_end_matches(' '));
                if row < last {
                    text.push('\n');
                }
            }
        }
        text
    }

    fn shift_lines(&mut self, top: usize, up: bool, n: usize) {
        let s = &mut self.screen;
        if top > s.bottom {
            return;
        }
        for _ in 0..n.min(s.bottom - top + 1) {
            let (from, to) = if up { (top, s.bottom) } else { (s.bottom, top) };
            let line = s.lines.remove(from).unwrap();
            if up && top == 0 && s.bottom == self.rows - 1 && self.primary.is_none() {
                s.remember(line);
            }
            s.lines.insert(to, Line::new(self.cols, self.style));
        }
    }

    fn line_feed(&mut self) {
        let s = &mut self.screen;
        s.pending_wrap = false;
        if s.y == s.bottom {
            let top = s.top;
            self.shift_lines(top, true, 1);
        } else {
            s.y = (s.y + 1).min(self.rows - 1);
        }
    }

    fn print(&mut self, ch: char) {
        let width = ch.width().unwrap_or(0);
        let s = &mut self.screen;
        if width == 0 {
            let mut x = if s.pending_wrap {
                s.x
            } else {
                s.x.saturating_sub(1)
            };
            let line = &mut s.lines[s.y];
            if line.cells[x].width == 0 {
                x = x.saturating_sub(1);
            }
            let marks = line.cells[x].marks.get_or_insert_with(Default::default);
            if marks.len() < 64 {
                marks.push(ch);
            }
            return;
        }
        if self.auto_wrap && (s.pending_wrap || s.x + width > self.cols) {
            s.lines[s.y].wrapped = Some(if s.pending_wrap { self.cols } else { s.x });
            s.x = 0;
            self.line_feed();
        }
        let s = &mut self.screen;
        let x = s.x.min(self.cols - width);
        let line = &mut s.lines[s.y];
        if self.insert {
            line.cells[x..].rotate_right(width);
        }
        line.erase(x, x + width, self.style);
        line.cells[x].ch = ch;
        line.cells[x].width = width as u8;
        if width == 2 {
            line.cells[x + 1].width = 0;
        }
        s.pending_wrap = x + width >= self.cols;
        s.x = (x + width).min(self.cols - 1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn incremental_bytes_and_cursor_edits() {
        let mut t = Terminal::new(10, 3);
        for byte in "test\r\x1b[2K\x1b[1;38;2;1;2;3m中e\u{301}\x1b[0m".bytes() {
            t.feed(&[byte]);
        }
        assert_eq!(t.text((0, 0), (0, 9)), "中e\u{301}");
        assert_eq!(t.cells(0)[0].style.fg, Some(0x010203));
        assert!(t.cells(0)[2].style.bold);
        assert_eq!(t.feed(b"\x1b[6n"), "\x1b[1;4R");
        assert_eq!(t.feed(b"\x1b]52;c;hidden\x07"), "");
        assert_eq!(t.cursor(), Some((0, 3)));
    }

    #[test]
    fn wrap_scrollback_and_alternate_buffer() {
        let mut t = Terminal::new(4, 2);
        t.feed(b"hello\r\nxyz");
        t.scroll(1);
        assert_eq!(t.first_line(), 0);
        assert_eq!(t.text((0, 0), (2, 3)), "hello\nxyz");
        t.feed(b"\x1b[?1049h\x1b[?25lalt");
        assert_eq!(t.cursor(), None);
        assert_eq!(t.text((0, 0), (0, 3)), "alt");
        t.resize(8, 4);
        t.feed(b"\x1b[?1049l\x1b[?25h");
        assert_eq!(t.text((0, 0), (1, 3)), "hello\nxyz");
        assert_eq!(t.cursor(), Some((1, 3)));
    }

    #[test]
    fn narrower_pane_preserves_wrapped_content_and_the_insertion_point() {
        let mut t = Terminal::new(12, 3);
        t.feed(b"abcdefghij");
        t.resize(5, 3);
        t.feed(b"k");
        assert_eq!(t.text((0, 0), (2, 4)), "abcdefghijk");
        t.resize(12, 3);
        assert_eq!(t.text((0, 0), (0, 11)), "abcdefghijk");
        assert_eq!(t.cursor(), Some((0, 11)));
    }

    #[test]
    fn copy_keeps_real_spaces_but_skips_padding_before_a_wide_character() {
        let mut t = Terminal::new(4, 3);
        t.feed("abc def中".as_bytes());
        assert_eq!(t.text((0, 0), (2, 3)), "abc def中");
        t.resize(10, 3);
        assert_eq!(t.text((0, 0), (0, 9)), "abc def中");
    }

    #[test]
    fn bounded_history_and_malformed_parameter_limits() {
        let mut t = Terminal::new(4, 2);
        for _ in 0..4200 {
            t.feed(b"abcd\r\n");
        }
        assert_eq!(t.line_count(), 4098);
        t.feed(b"\x1b[65535;65535H\x1b[99999999P\x1b[3J");
        assert_eq!(t.line_count(), 2);
    }
}
