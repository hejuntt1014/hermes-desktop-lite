use super::{Cell, Screen, Style, Terminal};
use std::fmt::Write;

#[derive(Default)]
enum State {
    #[default]
    Text,
    Escape,
    Designate,
    Csi,
    String,
    StringEscape,
}

#[derive(Default)]
pub(super) struct Parser {
    state: State,
    params: String,
    utf8: Vec<u8>,
}

impl Terminal {
    /// Preserve incomplete UTF-8 and VT sequences between WebSocket frames.
    /// The caller can discard query replies when rebuilding from a replay.
    pub fn feed(&mut self, bytes: &[u8]) -> String {
        let mut replies = String::new();
        for &byte in bytes {
            if byte < 128 && !self.parser.utf8.is_empty() {
                self.parser.utf8.clear();
                self.print('\u{fffd}');
            }
            match self.parser.state {
                // Never interpret arbitrary OSC, APC or DCS data (including OSC 52).
                State::String | State::StringEscape => {
                    self.parser.state = match byte {
                        7 | 24 | 26 => State::Text,
                        27 => State::StringEscape,
                        b'\\' if matches!(self.parser.state, State::StringEscape) => State::Text,
                        _ => State::String,
                    };
                }
                _ if byte == 27 => self.parser.state = State::Escape,
                _ if matches!(byte, 24 | 26) => self.parser.state = State::Text,
                State::Designate => self.parser.state = State::Text,
                State::Escape => {
                    self.parser.state = State::Text;
                    match byte {
                        b'[' => {
                            self.parser.params.clear();
                            self.parser.state = State::Csi;
                        }
                        b']' | b'P' | b'_' | b'^' | b'X' => self.parser.state = State::String,
                        b'(' | b')' | b'*' | b'+' | b'#' | b'%' => {
                            self.parser.state = State::Designate
                        }
                        b'7' => self.save(),
                        b'8' => self.restore(),
                        b'D' => self.line_feed(),
                        b'E' => {
                            self.screen.x = 0;
                            self.line_feed();
                        }
                        b'M' => {
                            let top = self.screen.top;
                            if self.screen.y == top {
                                self.shift_lines(top, false, 1);
                            } else {
                                self.screen.y = self.screen.y.saturating_sub(1);
                            }
                        }
                        b'c' => *self = Self::new(self.cols, self.rows),
                        _ => {}
                    }
                }
                State::Csi => {
                    if (0x40..=0x7e).contains(&byte) {
                        self.parser.state = State::Text;
                        self.csi(byte, &mut replies);
                    } else if self.parser.params.len() < 128 {
                        self.parser.params.push(byte as char);
                    }
                }
                State::Text => match byte {
                    8 => {
                        self.screen.x = self.screen.x.saturating_sub(1);
                        self.screen.pending_wrap = false;
                    }
                    9 => {
                        self.screen.x = ((self.screen.x / 8 + 1) * 8).min(self.cols - 1);
                        self.screen.pending_wrap = false;
                    }
                    10..=12 => self.line_feed(),
                    13 => {
                        self.screen.x = 0;
                        self.screen.pending_wrap = false;
                    }
                    0..=31 | 127 => {}
                    32..=126 => self.print(byte as char),
                    _ => {
                        self.parser.utf8.push(byte);
                        let ch = match std::str::from_utf8(&self.parser.utf8) {
                            Ok(text) => text.chars().next().unwrap(),
                            Err(e) if e.error_len().is_none() => continue,
                            Err(_) => '\u{fffd}',
                        };
                        self.parser.utf8.clear();
                        self.print(ch);
                    }
                },
            }
        }
        replies
    }

    fn save(&mut self) {
        self.screen.saved = (self.screen.x, self.screen.y, self.style);
    }

    fn restore(&mut self) {
        let (x, y, style) = self.screen.saved;
        self.screen.x = x.min(self.cols - 1);
        self.screen.y = y.min(self.rows - 1);
        self.style = style;
        self.screen.pending_wrap = false;
    }

    fn mode(&mut self, private: bool, mode: usize, on: bool) {
        match (private, mode) {
            (false, 4) => self.insert = on,
            (true, 1) => self.application_cursor = on,
            (true, 7) => self.auto_wrap = on,
            (true, 25) => self.visible = on,
            (true, 2004) => self.bracketed_paste = on,
            (true, 47 | 1047 | 1049) => {
                if on && self.primary.is_none() {
                    self.save();
                    self.primary = Some(std::mem::replace(
                        &mut self.screen,
                        Screen::new(self.cols, self.rows),
                    ));
                } else if !on && let Some(screen) = self.primary.take() {
                    self.screen = screen;
                    self.style = self.screen.saved.2;
                }
            }
            _ => {}
        }
    }

    fn csi(&mut self, command: u8, replies: &mut String) {
        let raw = &self.parser.params;
        let private = raw.starts_with('?');
        let args: Vec<usize> = raw
            .trim_start_matches('?')
            .split([';', ':'])
            .map(|p| p.parse::<u16>().unwrap_or(0) as usize)
            .collect();
        let arg = args[0];
        let n = arg.max(1);
        let s = &mut self.screen;
        let (x, y) = (s.x, s.y);
        if !matches!(command, b'm' | b'h' | b'l' | b'n' | b'c') {
            s.pending_wrap = false;
        }
        match command {
            b'A' => s.y = y.saturating_sub(n),
            b'B' | b'e' => s.y = (y + n).min(self.rows - 1),
            b'C' | b'a' => s.x = (x + n).min(self.cols - 1),
            b'D' => s.x = x.saturating_sub(n),
            b'E' => {
                s.x = 0;
                s.y = (y + n).min(self.rows - 1);
            }
            b'F' => {
                s.x = 0;
                s.y = y.saturating_sub(n);
            }
            b'G' | b'`' => s.x = n.min(self.cols) - 1,
            b'd' => s.y = n.min(self.rows) - 1,
            b'H' | b'f' => {
                s.y = n.min(self.rows) - 1;
                s.x = args.get(1).copied().unwrap_or(1).clamp(1, self.cols) - 1;
            }
            b'J' => match arg {
                0 => {
                    s.lines[y].erase(x, self.cols, self.style);
                    for row in y + 1..self.rows {
                        s.lines[row].erase(0, self.cols, self.style);
                    }
                }
                1 => {
                    s.lines[y].erase(0, x + 1, self.style);
                    for row in 0..y {
                        s.lines[row].erase(0, self.cols, self.style);
                    }
                }
                2 => {
                    for line in &mut s.lines {
                        line.erase(0, self.cols, self.style);
                    }
                }
                3 => {
                    s.history.clear();
                    s.offset = 0;
                }
                _ => {}
            },
            b'K' => match arg {
                0 => s.lines[y].erase(x, self.cols, self.style),
                1 => s.lines[y].erase(0, x + 1, self.style),
                2 => s.lines[y].erase(0, self.cols, self.style),
                _ => {}
            },
            b'X' => s.lines[y].erase(x, (x + n).min(self.cols), self.style),
            b'@' | b'P' => {
                let cells = &mut s.lines[y].cells[x..];
                let len = cells.len();
                let n = n.min(len);
                if command == b'@' {
                    cells.rotate_right(n);
                    cells[..n].fill(Cell::blank(self.style));
                } else {
                    cells.rotate_left(n);
                    cells[len - n..].fill(Cell::blank(self.style));
                }
            }
            b'r' => {
                let bottom = args.get(1).copied().filter(|&v| v > 0).unwrap_or(self.rows);
                if n < bottom && bottom <= self.rows {
                    s.top = n - 1;
                    s.bottom = bottom - 1;
                    s.x = 0;
                    s.y = 0;
                }
            }
            b'S' | b'T' => {
                let top = s.top;
                self.shift_lines(top, command == b'S', n);
            }
            b'L' | b'M' if y >= s.top => self.shift_lines(y, command == b'M', n),
            b's' => self.save(),
            b'u' => self.restore(),
            b'm' => self.style.sgr(&args),
            b'h' | b'l' => {
                for mode in args {
                    self.mode(private, mode, command == b'h');
                }
            }
            b'n' if arg == 6 => {
                let _ = write!(replies, "\x1b[{};{}R", y + 1, x + 1);
            }
            b'n' if arg == 5 => replies.push_str("\x1b[0n"),
            b'c' if raw.is_empty() || raw == "0" => replies.push_str("\x1b[?1;2c"),
            _ => {}
        }
    }
}

impl Style {
    fn sgr(&mut self, args: &[usize]) {
        let mut params = args.iter().copied();
        while let Some(code) = params.next() {
            match code {
                0 => *self = Self::default(),
                1 => self.bold = true,
                4 => self.underline = true,
                7 => self.inverse = true,
                22 => self.bold = false,
                24 => self.underline = false,
                27 => self.inverse = false,
                30..=37 => self.fg = Some(color(code - 30)),
                40..=47 => self.bg = Some(color(code - 40)),
                90..=97 => self.fg = Some(color(code - 90 + 8)),
                100..=107 => self.bg = Some(color(code - 100 + 8)),
                39 => self.fg = None,
                49 => self.bg = None,
                38 | 48 => {
                    let value = match params.next() {
                        Some(5) => params.next().map(color),
                        Some(2) => match (params.next(), params.next(), params.next()) {
                            (Some(r), Some(g), Some(b)) => {
                                Some(((r.min(255) << 16) | (g.min(255) << 8) | b.min(255)) as u32)
                            }
                            _ => None,
                        },
                        _ => None,
                    };
                    if code == 38 {
                        self.fg = value;
                    } else {
                        self.bg = value;
                    }
                }
                _ => {}
            }
        }
    }
}

fn color(index: usize) -> u32 {
    const PALETTE: [u32; 16] = [
        0x22272e, 0xb63132, 0x248365, 0x95611f, 0x185aff, 0x923995, 0x117781, 0xadb5bd, 0x707983,
        0xed5252, 0x20ab6f, 0xdca224, 0x608aff, 0xc469c9, 0x1eb0b7, 0xf7f7f7,
    ];
    match index {
        0..16 => PALETTE[index],
        16..232 => {
            let n = index - 16;
            let ch = |v| if v == 0 { 0 } else { 55 + 40 * v };
            ((ch(n / 36) << 16) | (ch(n / 6 % 6) << 8) | ch(n % 6)) as u32
        }
        _ => (8 + 10 * (index.min(255) - 232)) as u32 * 0x010101,
    }
}
