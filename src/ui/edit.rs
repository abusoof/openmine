//! The text inside a field: caret, selection and editing. Positions count characters, never
//! bytes, so a letter is never split.

use crate::ui::ctx::Key;
use std::ops::Range;

/// A field holds at most this many characters.
pub const MAX_CHARS: usize = 256;

pub trait Clipboard {
    fn get(&mut self) -> Option<String>;
    fn set(&mut self, text: &str);
}

/// A clipboard that holds nothing, for places with no clipboard.
pub struct NoClipboard;

impl Clipboard for NoClipboard {
    fn get(&mut self) -> Option<String> {
        None
    }
    fn set(&mut self, _: &str) {}
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TextEdit {
    pub text: String,
    /// Where typing goes, in characters.
    pub caret: usize,
    /// The other end of the selection; equal to `caret` when nothing is selected.
    pub anchor: usize,
}

impl TextEdit {
    /// `text` with the caret at its end.
    pub fn new(text: &str) -> TextEdit {
        let end = text.chars().count();
        TextEdit { text: text.to_string(), caret: end, anchor: end }
    }

    pub fn len(&self) -> usize {
        self.text.chars().count()
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    pub fn selection(&self) -> Range<usize> {
        self.caret.min(self.anchor)..self.caret.max(self.anchor)
    }

    fn byte(&self, at: usize) -> usize {
        self.text.char_indices().nth(at).map_or(self.text.len(), |(b, _)| b)
    }

    fn selected(&self) -> &str {
        let r = self.selection();
        &self.text[self.byte(r.start)..self.byte(r.end)]
    }

    /// Removes the selection. True if there was one.
    fn delete_selection(&mut self) -> bool {
        let r = self.selection();
        if r.is_empty() {
            return false;
        }
        let (a, b) = (self.byte(r.start), self.byte(r.end));
        self.text.replace_range(a..b, "");
        self.caret = r.start;
        self.anchor = r.start;
        true
    }

    /// Puts `text` in place of the selection, cut so the field holds at most `MAX_CHARS`.
    fn insert(&mut self, text: &str) -> bool {
        let removed = self.delete_selection();
        let room = MAX_CHARS.saturating_sub(self.len());
        let text: String = text.chars().take(room).collect();
        if text.is_empty() {
            return removed;
        }
        let at = self.byte(self.caret);
        self.text.insert_str(at, &text);
        self.caret += text.chars().count();
        self.anchor = self.caret;
        true
    }

    fn move_to(&mut self, at: usize, shift: bool) {
        self.caret = at.min(self.len());
        if !shift {
            self.anchor = self.caret;
        }
    }

    /// Moves the caret to `at`, as a click does; with `shift` the selection grows to it.
    pub fn click(&mut self, at: usize, shift: bool) {
        self.move_to(at, shift);
    }

    /// One key. True when the text changed.
    pub fn apply(&mut self, key: &Key, shift: bool, clipboard: &mut dyn Clipboard) -> bool {
        let sel = self.selection();
        match key {
            Key::Char(c) if c.is_control() => false,
            Key::Char(c) => self.insert(&c.to_string()),
            Key::Backspace => {
                if self.delete_selection() {
                    return true;
                }
                if self.caret == 0 {
                    return false;
                }
                self.anchor = self.caret - 1;
                self.delete_selection()
            }
            Key::Delete => {
                if self.delete_selection() {
                    return true;
                }
                if self.caret >= self.len() {
                    return false;
                }
                self.anchor = self.caret + 1;
                self.delete_selection()
            }
            Key::Left if !shift && !sel.is_empty() => {
                self.move_to(sel.start, false);
                false
            }
            Key::Right if !shift && !sel.is_empty() => {
                self.move_to(sel.end, false);
                false
            }
            Key::Left => {
                self.move_to(self.caret.saturating_sub(1), shift);
                false
            }
            Key::Right => {
                self.move_to(self.caret + 1, shift);
                false
            }
            Key::Home => {
                self.move_to(0, shift);
                false
            }
            Key::End => {
                self.move_to(self.len(), shift);
                false
            }
            Key::SelectAll => {
                self.anchor = 0;
                self.caret = self.len();
                false
            }
            Key::Copy => {
                if !sel.is_empty() {
                    clipboard.set(self.selected());
                }
                false
            }
            Key::Cut => {
                if sel.is_empty() {
                    return false;
                }
                clipboard.set(self.selected());
                self.delete_selection()
            }
            Key::Paste => {
                let Some(text) = clipboard.get() else { return false };
                let one_line: String = text.replace("\r\n", " ").chars().filter_map(|c| match c {
                    '\r' | '\n' | '\t' => Some(' '),
                    c if c.is_control() => None,
                    c => Some(c),
                }).collect();
                self.insert(&one_line)
            }
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::ctx::Key;

    #[derive(Default)]
    struct Notes(Option<String>);

    impl Clipboard for Notes {
        fn get(&mut self) -> Option<String> {
            self.0.clone()
        }
        fn set(&mut self, text: &str) {
            self.0 = Some(text.to_string());
        }
    }

    fn typed(edit: &mut TextEdit, text: &str) {
        for c in text.chars() {
            edit.apply(&Key::Char(c), false, &mut Notes::default());
        }
    }

    #[test]
    fn typing_inserts_at_the_caret() {
        let mut e = TextEdit::default();
        typed(&mut e, "Wrld");
        e.apply(&Key::Left, false, &mut Notes::default());
        e.apply(&Key::Left, false, &mut Notes::default());
        e.apply(&Key::Left, false, &mut Notes::default());
        assert!(e.apply(&Key::Char('o'), false, &mut Notes::default()));
        assert_eq!((e.text.as_str(), e.caret), ("World", 2));
        assert!(!e.apply(&Key::Char('\u{7}'), false, &mut Notes::default()), "control characters are not typed");
        e.apply(&Key::End, false, &mut Notes::default());
        assert_eq!(e.caret, 5);
        e.apply(&Key::Home, false, &mut Notes::default());
        assert_eq!(e.caret, 0);
    }

    #[test]
    fn backspace_and_delete_respect_the_selection() {
        let mut e = TextEdit::new("Mountainvalley");
        e.apply(&Key::Backspace, false, &mut Notes::default());
        assert_eq!(e.text, "Mountainvalle");
        e.apply(&Key::Home, false, &mut Notes::default());
        e.apply(&Key::Delete, false, &mut Notes::default());
        assert_eq!(e.text, "ountainvalle");
        e.apply(&Key::SelectAll, false, &mut Notes::default());
        assert_eq!(e.selection(), 0..12);
        assert!(e.apply(&Key::Delete, false, &mut Notes::default()));
        assert_eq!((e.text.as_str(), e.caret), ("", 0));
        assert!(!e.apply(&Key::Backspace, false, &mut Notes::default()), "nothing to delete");
    }

    #[test]
    fn shift_arrows_select_and_typing_replaces() {
        let mut e = TextEdit::new("Skyblock");
        e.apply(&Key::Home, false, &mut Notes::default());
        e.apply(&Key::Right, true, &mut Notes::default());
        e.apply(&Key::Right, true, &mut Notes::default());
        e.apply(&Key::Right, true, &mut Notes::default());
        assert_eq!(e.selection(), 0..3);
        typed(&mut e, "Sea");
        assert_eq!(e.text, "Seablock");
        e.apply(&Key::Left, true, &mut Notes::default());
        e.apply(&Key::Left, false, &mut Notes::default());
        assert_eq!((e.selection(), e.caret), (2..2, 2), "Left without Shift goes to the start of the selection");
    }

    #[test]
    fn arabic_letters_are_never_split() {
        let mut e = TextEdit::new("عالم");
        e.apply(&Key::Backspace, false, &mut Notes::default());
        assert_eq!(e.text, "عال");
        e.apply(&Key::Left, false, &mut Notes::default());
        typed(&mut e, "ب");
        assert_eq!(e.text, "عابل");
    }

    #[test]
    fn paste_turns_line_breaks_into_spaces_and_stops_at_256() {
        let mut e = TextEdit::default();
        let mut clip = Notes(Some("one\r\ntwo\nthree\tfour".into()));
        assert!(e.apply(&Key::Paste, false, &mut clip));
        assert_eq!(e.text, "one two three four");
        let mut long = Notes(Some("x".repeat(400)));
        e.apply(&Key::Paste, false, &mut long);
        assert_eq!(e.text.chars().count(), MAX_CHARS);
        assert!(!e.apply(&Key::Char('y'), false, &mut Notes::default()), "full");
    }

    #[test]
    fn copy_and_cut_use_the_clipboard() {
        let mut e = TextEdit::new("Steve Miner");
        let mut clip = Notes::default();
        e.apply(&Key::SelectAll, false, &mut clip);
        assert!(!e.apply(&Key::Copy, false, &mut clip));
        assert_eq!(clip.0.as_deref(), Some("Steve Miner"));
        e.apply(&Key::End, false, &mut clip);
        for _ in 0..4 {
            e.apply(&Key::Left, true, &mut clip);
        }
        assert!(e.apply(&Key::Cut, false, &mut clip));
        assert_eq!((e.text.as_str(), clip.0.as_deref()), ("Abu ", Some("Soof")));
        e.apply(&Key::Copy, false, &mut clip);
        assert_eq!(clip.0.as_deref(), Some("Soof"), "copying nothing keeps the clipboard");
    }
}
