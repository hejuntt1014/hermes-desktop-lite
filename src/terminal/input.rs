use super::{Command, Status, Tab};
use gpui::{
    App, Bounds, ClipboardItem, Context, EntityInputHandler, FocusHandle, InputPreference,
    Keystroke, Pixels, Point, Subscription, UTF16Selection, Window,
};
use std::ops::Range;

fn key_sequence(key: &Keystroke, application: bool) -> Option<String> {
    let m = key.modifiers;
    let k = key.key.as_str();
    let modifier = 1 + m.shift as u8 + 2 * m.alt as u8 + 4 * m.control as u8;
    let cursor = match k {
        "up" => "A",
        "down" => "B",
        "right" => "C",
        "left" => "D",
        "home" => "H",
        "end" => "F",
        "f1" => "P",
        "f2" => "Q",
        "f3" => "R",
        "f4" => "S",
        _ => "",
    };
    if !cursor.is_empty() {
        let prefix = if modifier > 1 {
            format!("\x1b[1;{modifier}")
        } else if application || k.starts_with('f') {
            "\x1bO".into()
        } else {
            "\x1b[".into()
        };
        return Some(format!("{prefix}{cursor}"));
    }
    let code = match k {
        "insert" => 2,
        "delete" => 3,
        "pageup" => 5,
        "pagedown" => 6,
        "f5" => 15,
        "f6" => 17,
        "f7" => 18,
        "f8" => 19,
        "f9" => 20,
        "f10" => 21,
        "f11" => 23,
        "f12" => 24,
        _ => 0,
    };
    if code != 0 {
        return Some(if modifier == 1 {
            format!("\x1b[{code}~")
        } else {
            format!("\x1b[{code};{modifier}~")
        });
    }
    let text = match k {
        "escape" => "\x1b".into(),
        "enter" | "return" => "\r".into(),
        "tab" if m.shift => "\x1b[Z".into(),
        "tab" => "\t".into(),
        "backspace" if m.control => "\x08".into(),
        "backspace" => "\x7f".into(),
        "space" | "@" | "2" if m.control => "\0".into(),
        "?" if m.control => "\x7f".into(),
        _ if m.control && k.len() == 1 => {
            let ch = k.as_bytes()[0].to_ascii_uppercase();
            if !(b'@'..=b'_').contains(&ch) {
                return None;
            }
            char::from(ch & 31).to_string()
        }
        _ if m.alt && k.chars().count() == 1 => k.to_owned(),
        // Ordinary text arrives through the native input handler, including IME commits.
        _ => return None,
    };
    Some(if m.alt { format!("\x1b{text}") } else { text })
}

fn paste_text(text: &str, bracketed: bool) -> String {
    let text = text
        .replace("\r\n", "\n")
        .replace('\n', "\r")
        .replace('\x1b', "");
    if bracketed {
        format!("\x1b[200~{text}\x1b[201~")
    } else {
        text
    }
}

impl Tab {
    // Intercept before desktop bindings (Ctrl-K, Ctrl-P etc.) only when
    // this specific terminal is mounted and owns the keyboard.
    pub(super) fn bind_keys(focus: &FocusHandle, cx: &mut Context<Self>) -> Subscription {
        let focus = focus.clone();
        let tab = cx.weak_entity();
        cx.intercept_keystrokes(move |event, window, cx| {
            if !focus.is_focused(window)
                || !event
                    .context_stack
                    .iter()
                    .any(|ctx| ctx.contains("HermesTerminal"))
                || event.input_preference == InputPreference::CharacterInput
            {
                return;
            }
            let _ = tab.update(cx, |this, cx| {
                let key = &event.keystroke;
                let m = key.modifiers;
                let shortcut = (cfg!(target_os = "macos") && m.platform) || (m.control && m.shift);
                match key.key.as_str() {
                    "c" if shortcut || (m.control && this.selection.is_some()) => this.copy(cx),
                    "v" if shortcut => this.paste_clipboard(cx),
                    "insert" if m.shift => this.paste_clipboard(cx),
                    "insert" if m.control => this.copy(cx),
                    "a" if shortcut => {
                        this.selection = Some(((0, 0), (this.grid.line_count() - 1, usize::MAX)));
                    }
                    "pageup" if m.shift => this.grid.scroll(this.grid.size().1 as isize),
                    "pagedown" if m.shift => this.grid.scroll(-(this.grid.size().1 as isize)),
                    _ if m.platform => return,
                    _ => {
                        let Some(text) = key_sequence(key, this.grid.application_cursor) else {
                            return;
                        };
                        this.write(text);
                    }
                }
                cx.stop_propagation();
                window.prevent_default();
                cx.notify();
            });
        })
    }

    pub(super) fn copy(&self, cx: &mut App) {
        let first = self.grid.first_line();
        let (a, b) = self.selection.unwrap_or((
            (first, 0),
            (first + self.grid.size().1 - 1, self.grid.size().0 - 1),
        ));
        let text = self.grid.text(a, b);
        if !text.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    pub(super) fn paste_clipboard(&mut self, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            self.write(paste_text(&text, self.grid.bracketed_paste));
            cx.notify();
        }
    }

    fn write(&mut self, text: String) {
        if self.status != Status::Live || text.is_empty() {
            return;
        }
        self.grid.scroll(isize::MIN);
        self.selection = None;
        self.anchor = None;
        let _ = self.input.send(Command::Input(text));
    }
}

impl EntityInputHandler for Tab {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        _: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let utf16: Vec<_> = self.marked.encode_utf16().collect();
        Some(String::from_utf16_lossy(utf16.get(range)?))
    }
    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let end = self.marked.encode_utf16().count();
        Some(UTF16Selection {
            range: end..end,
            reversed: false,
        })
    }
    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        (!self.marked.is_empty()).then(|| 0..self.marked.encode_utf16().count())
    }
    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.marked.clear();
        cx.notify();
    }
    fn replace_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.marked.clear();
        self.write(text.to_owned());
        cx.notify();
    }
    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.marked = text.to_owned();
        cx.notify();
    }
    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        _: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        self.grid.cursor().map(|(y, x)| self.cell_bounds(y, x, 1))
    }
    fn character_index_for_point(
        &mut self,
        _: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shell_keys_and_bracketed_paste() {
        let mut key = Keystroke {
            key: "up".into(),
            ..Default::default()
        };
        assert_eq!(key_sequence(&key, true).as_deref(), Some("\x1bOA"));
        key.modifiers.control = true;
        assert_eq!(key_sequence(&key, false).as_deref(), Some("\x1b[1;5A"));
        key.key = "c".into();
        assert_eq!(key_sequence(&key, false).as_deref(), Some("\x03"));
        assert_eq!(paste_text("a\r\nb", true), "\x1b[200~a\rb\x1b[201~");
    }
}
