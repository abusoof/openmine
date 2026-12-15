//! One frame of the interface: input, hover, focus, Tab order, layers and hit testing.

use crate::ui::draw::{Frame, Measure, Shape};
use crate::ui::edit::{Clipboard, NoClipboard, TextEdit};
use crate::ui::geom::{Point, Rect, Size};
use std::collections::HashMap;
use std::hash::{Hash, Hasher};

/// A widget's name, from a key string that stays the same from frame to frame.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Id(pub u64);

impl Id {
    pub fn of(key: &str) -> Id {
        // The default hasher has fixed keys, so the same key gives the same id in every frame.
        let mut hasher = std::hash::DefaultHasher::new();
        key.hash(&mut hasher);
        Id(hasher.finish())
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Key {
    Tab,
    ShiftTab,
    Enter,
    Space,
    Escape,
    Up,
    Down,
    PageUp,
    PageDown,
    Home,
    End,
    Left,
    Right,
    Backspace,
    Delete,
    Char(char),
    Copy,
    Cut,
    Paste,
    SelectAll,
}

/// What happened since the last frame.
#[derive(Clone, Debug, Default)]
pub struct Input {
    pub mouse: Point,
    /// The left button is down now.
    pub down: bool,
    /// It went down since the last frame.
    pub pressed: bool,
    /// It went up since the last frame.
    pub released: bool,
    /// Wheel notches; positive means away from the user (scroll up).
    pub wheel: f32,
    pub keys: Vec<Key>,
    pub shift: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Drag {
    pub id: Id,
    pub from: Point,
    /// The pointer went more than 6 DIP from `from`.
    pub moved: bool,
    /// A scrollbar's offset when the drag began.
    pub start: f32,
}

/// What the interface remembers between frames.
#[derive(Debug, Default)]
pub struct UiMemory {
    pub focus: Option<Id>,
    /// Show the focus ring: the keyboard moved focus last.
    pub focus_visible: bool,
    pub hover: Option<Id>,
    /// The widget the mouse went down on.
    pub active: Option<Id>,
    pub scroll: HashMap<Id, f32>,
    pub menu: Option<Id>,
    pub menu_index: Option<usize>,
    pub drag: Option<Drag>,
    /// The scroll area the focused widget is in.
    pub focus_scroll: Option<Id>,
    /// Focus moved by Tab in the last frame: scroll it into view.
    pub focus_moved: bool,
    /// The dialog shown in the last frame.
    pub dialog: Option<Id>,
}

/// What the mouse and keys did to one widget in this frame.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Response {
    pub hovered: bool,
    pub held: bool,
    pub clicked: bool,
    pub focused: bool,
}

pub struct Ui<'a> {
    pub memory: &'a mut UiMemory,
    pub input: &'a Input,
    pub measure: &'a dyn Measure,
    pub size: Size,
    shapes: Vec<Shape>,
    overlay: Vec<Shape>,
    order: Vec<Id>,
    keys: Vec<Key>,
    /// Building a dialog or a menu, which take input over everything else.
    top: bool,
    modal: bool,
    menu_open: bool,
    menu_built: bool,
    dialog_shown: Option<Id>,
    clips: Vec<Rect>,
    scrolls: Vec<(Id, Rect)>,
    scroll_by: Vec<(Id, f32)>,
    cursor_text: bool,
    animating: bool,
    clipboard: Option<&'a mut dyn Clipboard>,
}

impl<'a> Ui<'a> {
    pub fn new(memory: &'a mut UiMemory, input: &'a Input, measure: &'a dyn Measure, size: Size) -> Ui<'a> {
        if input.pressed {
            memory.focus_visible = false;
        }
        let menu_open = memory.menu.is_some();
        Ui {
            memory,
            input,
            measure,
            size,
            shapes: Vec::new(),
            overlay: Vec::new(),
            order: Vec::new(),
            keys: input.keys.clone(),
            top: false,
            modal: false,
            menu_open,
            menu_built: false,
            dialog_shown: None,
            clips: Vec::new(),
            scrolls: Vec::new(),
            scroll_by: Vec::new(),
            cursor_text: false,
            animating: false,
            clipboard: None,
        }
    }

    /// Text fields copy and paste through this clipboard; without one they cannot.
    pub fn with_clipboard(mut self, clipboard: &'a mut dyn Clipboard) -> Ui<'a> {
        self.clipboard = Some(clipboard);
        self
    }

    /// Applies keys to a text field's text, with this frame's clipboard. True when the text changed.
    pub(crate) fn edit(&mut self, edit: &mut TextEdit, keys: &[Key]) -> bool {
        let shift = self.input.shift;
        let mut none = NoClipboard;
        let clipboard: &mut dyn Clipboard = match self.clipboard.as_deref_mut() {
            Some(c) => c,
            None => &mut none,
        };
        keys.iter().fold(false, |changed, key| edit.apply(key, shift, clipboard) | changed)
    }

    pub fn shape(&mut self, shape: Shape) {
        if self.top { self.overlay.push(shape) } else { self.shapes.push(shape) }
    }

    /// A dialog is open in this frame: call before building anything behind it.
    pub fn set_modal(&mut self) {
        self.modal = true;
    }

    pub fn modal(&self) -> bool {
        self.modal
    }

    /// Widgets built now get no input: a dialog or menu is over them.
    pub fn blocked(&self) -> bool {
        !self.top && (self.modal || self.menu_open)
    }

    /// Puts `text` on the clipboard, if this frame has one.
    pub fn copy(&mut self, text: &str) {
        if let Some(clipboard) = self.clipboard.as_deref_mut() {
            clipboard.set(text);
        }
    }

    /// Builds a dialog or menu: drawn last, and the only part that takes input.
    pub fn top_layer<R>(&mut self, build: impl FnOnce(&mut Ui<'a>) -> R) -> R {
        let was = std::mem::replace(&mut self.top, true);
        let clips = std::mem::take(&mut self.clips);
        let result = build(self);
        self.clips = clips;
        self.top = was;
        result
    }

    pub(crate) fn menu_built(&mut self) {
        self.menu_built = true;
    }

    pub fn animate(&mut self) {
        self.animating = true;
    }

    pub fn text_cursor(&mut self) {
        self.cursor_text = true;
    }

    /// The mouse is over `rect`, inside every clip, and nothing is over the widget.
    pub fn hot(&self, rect: Rect) -> bool {
        let mouse = self.input.mouse;
        !self.blocked() && rect.contains(mouse) && self.clips.iter().all(|c| c.contains(mouse))
    }

    /// Takes a key that nobody has taken yet in this frame.
    pub fn take_key(&mut self, key: Key) -> bool {
        match self.keys.iter().position(|k| *k == key) {
            Some(i) => {
                self.keys.remove(i);
                true
            }
            None => false,
        }
    }

    /// Takes every key a text field wants, in order.
    pub fn take_keys(&mut self, wanted: impl Fn(&Key) -> bool) -> Vec<Key> {
        let (taken, left) = self.keys.drain(..).partition(|k| wanted(k));
        self.keys = left;
        taken
    }

    pub fn push_clip(&mut self, rect: Rect) {
        self.clips.push(rect);
        self.shape(Shape::Clip { rect });
    }

    pub fn pop_clip(&mut self) {
        self.clips.pop();
        self.shape(Shape::Unclip);
    }

    pub(crate) fn enter_scroll(&mut self, id: Id, view: Rect) {
        self.scrolls.push((id, view));
    }

    pub(crate) fn leave_scroll(&mut self) -> Option<f32> {
        let (id, _) = self.scrolls.pop()?;
        let i = self.scroll_by.iter().position(|(s, _)| *s == id)?;
        Some(self.scroll_by.remove(i).1)
    }

    /// Mouse and keys for one widget. Disabled widgets take nothing and no focus.
    pub fn interact(&mut self, id: Id, rect: Rect, enabled: bool, focusable: bool) -> Response {
        if !enabled {
            return Response::default();
        }
        let blocked = self.blocked();
        if focusable && !blocked {
            self.order.push(id);
        }
        let hovered = self.hot(rect);
        if hovered {
            self.memory.hover = Some(id);
            if self.input.pressed {
                self.memory.active = Some(id);
                if focusable {
                    self.memory.focus = Some(id);
                }
            }
        }
        let mine = self.memory.active == Some(id);
        let held = mine && self.input.down && !blocked;
        let mut clicked = mine && self.input.released && hovered;
        let focused = focusable && !blocked && self.memory.focus == Some(id);
        if focused {
            if let Some(&(scroll, view)) = self.scrolls.last() {
                self.memory.focus_scroll = Some(scroll);
                if self.memory.focus_moved {
                    let by = if rect.y < view.y { rect.y - view.y - 8.0 } else if rect.bottom() > view.bottom() { rect.bottom() - view.bottom() + 8.0 } else { 0.0 };
                    if by != 0.0 {
                        self.scroll_by.push((scroll, by));
                    }
                }
            }
            if self.take_key(Key::Enter) || self.take_key(Key::Space) {
                clicked = true;
            }
        }
        Response { hovered, held, clicked, focused }
    }

    /// Ends the frame: Tab moves focus for the next one, and the shapes come out in drawing order.
    /// Marks the dialog `id` as shown in this frame.
    pub fn dialog_built(&mut self, id: Id) {
        self.dialog_shown = Some(id);
    }

    /// How many widgets have taken a place in the Tab order so far.
    pub fn focus_order_len(&self) -> usize {
        self.order.len()
    }

    /// The widgets that took a place in the Tab order from `start` on.
    pub fn focus_order_from(&self, start: usize) -> &[Id] {
        &self.order[start.min(self.order.len())..]
    }

    pub fn finish(mut self) -> Frame {
        self.memory.dialog = self.dialog_shown;
        if self.input.released {
            self.memory.active = None;
        }
        if self.memory.menu.is_some() && !self.menu_built {
            self.memory.menu = None;
        }
        self.memory.focus_moved = false;
        if self.memory.focus.is_some_and(|f| !self.order.contains(&f)) && !self.blocked_focus() {
            self.memory.focus = None;
        }
        for key in std::mem::take(&mut self.keys) {
            let step: isize = match key {
                Key::Tab => 1,
                Key::ShiftTab => -1,
                _ => continue,
            };
            if self.order.is_empty() {
                continue;
            }
            let len = self.order.len() as isize;
            let next = match self.memory.focus.and_then(|f| self.order.iter().position(|o| *o == f)) {
                Some(i) => (i as isize + step).rem_euclid(len),
                None if step > 0 => 0,
                None => len - 1,
            };
            self.memory.focus = Some(self.order[next as usize]);
            self.memory.focus_visible = true;
            self.memory.focus_moved = true;
        }
        let mut shapes = self.shapes;
        shapes.extend(self.overlay);
        Frame { shapes, cursor_text: self.cursor_text, animating: self.animating }
    }

    /// Focus on a widget behind a dialog stays, so it comes back when the dialog closes.
    fn blocked_focus(&self) -> bool {
        self.modal || self.menu_open
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::ui::draw::FakeMeasure;
    use crate::ui::geom::Point;

    pub fn frame(memory: &mut UiMemory, input: Input, build: impl FnOnce(&mut Ui)) -> Frame {
        let mut ui = Ui::new(memory, &input, &FakeMeasure, Size { w: 800.0, h: 600.0 });
        build(&mut ui);
        ui.finish()
    }

    pub fn at(x: f32, y: f32) -> Input {
        Input { mouse: Point { x, y }, ..Input::default() }
    }

    pub fn press(x: f32, y: f32) -> Input {
        Input { down: true, pressed: true, ..at(x, y) }
    }

    pub fn release(x: f32, y: f32) -> Input {
        Input { released: true, ..at(x, y) }
    }

    pub fn keys(keys: &[Key]) -> Input {
        Input { keys: keys.to_vec(), ..at(-1.0, -1.0) }
    }

    fn three(ui: &mut Ui) -> Vec<bool> {
        ["a", "b", "c"].iter().enumerate().map(|(i, k)| ui.interact(Id::of(k), Rect::new(0.0, i as f32 * 50.0, 100.0, 40.0), true, true).clicked).collect()
    }

    #[test]
    fn tab_moves_focus_in_build_order_and_wraps() {
        let mut m = UiMemory::default();
        frame(&mut m, keys(&[Key::Tab]), |ui| { let _ = three(ui); });
        assert_eq!(m.focus, Some(Id::of("a")));
        assert!(m.focus_visible);
        frame(&mut m, keys(&[Key::Tab, Key::Tab]), |ui| { let _ = three(ui); });
        assert_eq!(m.focus, Some(Id::of("c")));
        frame(&mut m, keys(&[Key::Tab]), |ui| { let _ = three(ui); });
        assert_eq!(m.focus, Some(Id::of("a")), "wraps");
        frame(&mut m, keys(&[Key::ShiftTab]), |ui| { let _ = three(ui); });
        assert_eq!(m.focus, Some(Id::of("c")), "wraps back");
        frame(&mut m, press(5.0, 5.0), |ui| { let _ = three(ui); });
        assert!(!m.focus_visible, "the mouse hides the focus ring");
    }

    #[test]
    fn focus_on_a_widget_that_is_gone_is_dropped() {
        let mut m = UiMemory { focus: Some(Id::of("gone")), ..UiMemory::default() };
        frame(&mut m, at(-1.0, -1.0), |ui| { let _ = three(ui); });
        assert_eq!(m.focus, None);
    }
}
