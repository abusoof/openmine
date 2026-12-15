//! Buttons, switches, scroll areas, menus and dialogs in the Deepslate look.

pub use crate::ui::ctx::{Id, Input, Key, Ui, UiMemory};
use crate::ui::ctx::Response;
use crate::ui::draw::{Align, Art, Bevel, Shape, TextStyle};
use crate::ui::edit::TextEdit;
use crate::ui::geom::{Rect, Size};
use crate::ui::theme::{Color, DANGER, EDGE, GOLD, HOVER_LIGHTEN, MUTED, ON_GOLD, PROBLEM, STONE, TEXT};

pub const LABEL_SIZE: f32 = 16.0;
const MENU_ROW: f32 = 34.0;
/// The least room a menu keeps from the window's edges.
const MENU_MARGIN: f32 = 8.0;
const WHEEL_STEP: f32 = 48.0;
const BAR: f32 = 10.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ButtonKind {
    Stone,
    Gold,
    Danger,
}

impl ButtonKind {
    fn face(self) -> Color {
        match self {
            ButtonKind::Stone => STONE,
            ButtonKind::Gold => GOLD,
            ButtonKind::Danger => DANGER,
        }
    }

    pub fn label(self) -> TextStyle {
        match self {
            ButtonKind::Gold => TextStyle::new(LABEL_SIZE, ON_GOLD),
            _ => TextStyle::new(LABEL_SIZE, TEXT).shadowed(),
        }
    }
}

/// The gold ring around the focused widget, once the keyboard moved focus.
pub fn focus_ring(ui: &mut Ui, rect: Rect, response: &Response) {
    if response.focused && ui.memory.focus_visible {
        ui.shape(Shape::Outline { rect: rect.inset(-3.0), color: GOLD, width: 2.0 });
    }
}

fn draw_button(ui: &mut Ui, rect: Rect, label: &str, art: Option<&'static Art>, kind: ButtonKind, enabled: bool, r: &Response) {
    let base = kind.face();
    let face = if r.hovered { base.lighten(HOVER_LIGHTEN) } else { base };
    let bevel = if r.held { Bevel::Pressed } else { Bevel::Raised };
    let alpha = if enabled { 1.0 } else { 0.5 };
    ui.shape(Shape::Button { rect, face, bevel, alpha });
    let dy = if r.held { 1.0 } else { 0.0 };
    let style = kind.label().faded(alpha);
    match art {
        Some(art) => {
            let side = 24.0_f32.min(rect.h - 8.0);
            let icon = Rect::new(rect.x + 12.0, rect.y + (rect.h - side) / 2.0 + dy, side, side);
            ui.shape(Shape::Pixels { rect: icon, art, alpha });
            let text = Rect::new(icon.right() + 10.0, rect.y + dy, rect.right() - icon.right() - 18.0, rect.h);
            ui.shape(Shape::Text { rect: text, text: label.to_string(), style });
        }
        None => {
            let text = Rect::new(rect.x + 8.0, rect.y + dy, rect.w - 16.0, rect.h);
            ui.shape(Shape::Text { rect: text, text: label.to_string(), style: style.aligned(Align::Center) });
        }
    }
    focus_ring(ui, rect, r);
}

/// A block button. True when clicked, or when Enter or Space is pressed while it has focus.
pub fn button(ui: &mut Ui, key: &str, rect: Rect, label: &str, kind: ButtonKind, enabled: bool) -> bool {
    let r = ui.interact(Id::of(key), rect, enabled, true);
    draw_button(ui, rect, label, None, kind, enabled, &r);
    r.clicked
}

/// A sidebar button: a pixel icon and a label. The selected one is gold.
pub fn icon_button(ui: &mut Ui, key: &str, rect: Rect, art: &'static Art, label: &str, kind: ButtonKind, selected: bool) -> bool {
    let kind = if selected { ButtonKind::Gold } else { kind };
    let r = ui.interact(Id::of(key), rect, true, true);
    draw_button(ui, rect, label, Some(art), kind, true, &r);
    r.clicked
}

/// An on/off switch. True when it changed.
pub fn switch(ui: &mut Ui, key: &str, rect: Rect, on: &mut bool) -> bool {
    let r = ui.interact(Id::of(key), rect, true, true);
    if r.clicked {
        *on = !*on;
    }
    let track = if *on { GOLD } else { STONE };
    ui.shape(Shape::Button { rect, face: track, bevel: Bevel::Pressed, alpha: 1.0 });
    let side = rect.h - 8.0;
    let x = if *on { rect.right() - 4.0 - side } else { rect.x + 4.0 };
    let face = if r.hovered { STONE.lighten(0.3 + HOVER_LIGHTEN) } else { STONE.lighten(0.3) };
    ui.shape(Shape::Button { rect: Rect::new(x, rect.y + 4.0, side, side), face, bevel: Bevel::Raised, alpha: 1.0 });
    focus_ring(ui, rect, &r);
    r.clicked
}

/// A scrolling area. `body` lays its content out in the rectangle it gets, which starts above
/// `view` by the scrolled amount and leaves room for the scrollbar. The wheel scrolls 48 DIP a
/// notch, Page Up and Page Down a whole view.
pub fn scroll(ui: &mut Ui, key: &str, view: Rect, content_h: f32, body: impl FnOnce(&mut Ui, Rect)) {
    let id = Id::of(key);
    let max = (content_h - view.h).max(0.0);
    let mut offset = ui.memory.scroll.get(&id).copied().unwrap_or(0.0).clamp(0.0, max);
    let bar = max > 0.0;
    let content = Rect::new(view.x, view.y - offset, view.w - if bar { BAR + 6.0 } else { 0.0 }, content_h);
    ui.push_clip(view);
    ui.enter_scroll(id, view);
    body(ui, content);
    let by = ui.leave_scroll();
    ui.pop_clip();

    let over = ui.hot(view);
    if over {
        offset -= ui.input.wheel * WHEEL_STEP;
    }
    if !ui.blocked() && (over || ui.memory.focus_scroll == Some(id)) {
        for key in ui.take_keys(|k| matches!(k, Key::PageUp | Key::PageDown)) {
            offset += if key == Key::PageUp { -view.h } else { view.h };
        }
    }
    if let Some(by) = by {
        offset += by;
        ui.animate();
    }
    if bar {
        let track = Rect::new(view.right() - BAR, view.y, BAR, view.h);
        let thumb_h = (view.h * view.h / content_h).max(24.0).min(view.h);
        let shown = offset.clamp(0.0, max);
        let thumb = Rect::new(track.x, view.y + (view.h - thumb_h) * shown / max, BAR, thumb_h);
        let bar_id = Id::of(&format!("{key}#bar"));
        let r = ui.interact(bar_id, thumb, true, false);
        if r.hovered && ui.input.pressed {
            ui.memory.drag = Some(crate::ui::ctx::Drag { id: bar_id, from: ui.input.mouse, moved: true, start: offset });
        }
        if let Some(drag) = ui.memory.drag.filter(|d| d.id == bar_id) {
            if r.held {
                offset = drag.start + (ui.input.mouse.y - drag.from.y) * max / (view.h - thumb_h).max(1.0);
            } else if !ui.input.down {
                ui.memory.drag = None;
            }
        }
        ui.shape(Shape::Fill { rect: track, color: EDGE, alpha: 0.6 });
        ui.shape(Shape::Button { rect: thumb, face: if r.hovered || r.held { STONE.lighten(HOVER_LIGHTEN) } else { STONE }, bevel: Bevel::Raised, alpha: 1.0 });
    }
    ui.memory.scroll.insert(id, offset.clamp(0.0, max));
}

/// A one-line text field: a dark well with the caret, selection, and copy and paste. True when
/// the text changed.
pub fn field(ui: &mut Ui, key: &str, rect: Rect, edit: &mut TextEdit, placeholder: &str) -> bool {
    let r = ui.interact(Id::of(key), rect, true, true);
    if r.hovered {
        ui.text_cursor();
    }
    let style = TextStyle::new(LABEL_SIZE, TEXT);
    let inner = Rect::new(rect.x + 10.0, rect.y, rect.w - 20.0, rect.h);
    let measure = ui.measure;
    // Caret places come from DirectWrite, so right-to-left text puts its caret where it shows.
    let width = |text: &str, n: usize| measure.caret_x(text, &style, n);
    let shift = (width(&edit.text, edit.caret) - inner.w + 2.0).max(0.0);
    let x = ui.input.mouse.x - inner.x + shift;
    if r.hovered && ui.input.pressed {
        edit.click(measure.hit_index(&edit.text, &style, x), ui.input.shift);
    } else if r.held {
        edit.click(measure.hit_index(&edit.text, &style, x), true);
    }
    let mut changed = false;
    if r.focused {
        let keys = ui.take_keys(|k| {
            matches!(k, Key::Char(_) | Key::Left | Key::Right | Key::Home | Key::End | Key::Backspace | Key::Delete | Key::Copy | Key::Cut | Key::Paste | Key::SelectAll | Key::Space)
        });
        let keys: Vec<Key> = keys.into_iter().filter(|k| *k != Key::Space).collect();
        changed = ui.edit(edit, &keys);
    }
    let shift = (width(&edit.text, edit.caret) - inner.w + 2.0).max(0.0);
    ui.shape(Shape::Button { rect, face: EDGE.lighten(0.06), bevel: Bevel::Pressed, alpha: 1.0 });
    ui.push_clip(inner);
    let sel = edit.selection();
    if r.focused && !sel.is_empty() {
        let (a, b) = (width(&edit.text, sel.start), width(&edit.text, sel.end));
        let (a, b) = (a.min(b), a.max(b));
        ui.shape(Shape::Fill { rect: Rect::new(inner.x - shift + a, rect.y + 8.0, b - a, rect.h - 16.0), color: GOLD, alpha: 0.35 });
    }
    if edit.is_empty() && !r.focused {
        ui.shape(Shape::Text { rect: inner, text: placeholder.to_string(), style: TextStyle::new(LABEL_SIZE, MUTED) });
    } else {
        let full = measure.text(&edit.text, &style).w + 4.0;
        ui.shape(Shape::Text { rect: Rect::new(inner.x - shift, rect.y, full, rect.h), text: edit.text.clone(), style });
    }
    if r.focused {
        let at = inner.x - shift + width(&edit.text, edit.caret);
        ui.shape(Shape::Fill { rect: Rect::new(at, rect.y + 9.0, 2.0, rect.h - 18.0), color: TEXT, alpha: 1.0 });
    }
    ui.pop_clip();
    focus_ring(ui, rect, &r);
    changed
}

/// Opens the menu named `key`; `menu` with the same key draws it from now on.
pub fn open_menu(ui: &mut Ui, key: &str) {
    ui.memory.menu = Some(Id::of(key));
    ui.memory.menu_index = None;
}

fn close_menu(ui: &mut Ui) {
    ui.memory.menu = None;
    ui.memory.menu_index = None;
}

/// A menu item that does harm (Delete) shows in red, under a line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ItemKind {
    Normal,
    Danger,
}

/// Where a menu of `w` x `h` goes: below `anchor`, else above it, else beside it, always inside
/// a window of `size` and never over the anchor when there is room for that.
fn menu_place(anchor: Rect, w: f32, h: f32, size: Size) -> Rect {
    let x = (anchor.right() - w).clamp(0.0, (size.w - w).max(0.0));
    let (below, above) = (anchor.bottom() + 4.0, anchor.y - 4.0 - h);
    if below + h <= size.h {
        return Rect::new(x, below, w, h);
    }
    if above >= 0.0 {
        return Rect::new(x, above, w, h);
    }
    let y = (anchor.y).clamp(MENU_MARGIN, (size.h - h - MENU_MARGIN).max(0.0));
    let left = anchor.x - 4.0 - w;
    let x = if left >= 0.0 { left } else { (anchor.right() + 4.0).min((size.w - w).max(0.0)) };
    Rect::new(x, y, w, h)
}

/// The open menu named `key`, below `anchor`, above it, or beside it when there is no room.
/// Returns the picked item. Up and Down move, Enter picks, Escape or a click outside closes it.
pub fn menu(ui: &mut Ui, key: &str, anchor: Rect, items: &[(&str, bool, ItemKind)]) -> Option<usize> {
    if ui.memory.menu != Some(Id::of(key)) {
        return None;
    }
    ui.menu_built();
    let style = TextStyle::new(LABEL_SIZE, TEXT).shadowed();
    let widest = items.iter().map(|(label, ..)| ui.measure.text(label, &style).w).fold(0.0, f32::max);
    let w = (widest + 40.0).max(200.0).min(ui.size.w);
    let h = items.len() as f32 * MENU_ROW + 8.0;
    let rect = menu_place(anchor, w, h, ui.size);
    let enabled: Vec<usize> = items.iter().enumerate().filter(|(_, (_, on, _))| *on).map(|(i, _)| i).collect();
    ui.top_layer(|ui| {
        let mut picked = None;
        let mut current = ui.memory.menu_index.or(enabled.first().copied());
        for key in ui.take_keys(|k| matches!(k, Key::Up | Key::Down | Key::Enter | Key::Escape)) {
            let at = current.and_then(|c| enabled.iter().position(|e| *e == c));
            match key {
                Key::Down if !enabled.is_empty() => current = Some(enabled[at.map_or(0, |a| (a + 1) % enabled.len())]),
                Key::Up if !enabled.is_empty() => current = Some(enabled[at.map_or(enabled.len() - 1, |a| (a + enabled.len() - 1) % enabled.len())]),
                Key::Enter => picked = current,
                Key::Escape => {
                    close_menu(ui);
                    return None;
                }
                _ => {}
            }
        }
        ui.shape(Shape::Panel { rect });
        for (i, (label, on, kind)) in items.iter().enumerate() {
            let row = Rect::new(rect.x + 4.0, rect.y + 4.0 + i as f32 * MENU_ROW, rect.w - 8.0, MENU_ROW);
            let danger = *kind == ItemKind::Danger;
            if danger && items[..i].iter().all(|(.., k)| *k != ItemKind::Danger) {
                ui.shape(Shape::Fill { rect: Rect::new(row.x + 8.0, row.y, row.w - 16.0, 1.0), color: EDGE, alpha: 1.0 });
            }
            let r = ui.interact(Id::of(&format!("{key}#{i}")), row, *on, false);
            if r.hovered {
                current = Some(i);
            }
            if *on && current == Some(i) {
                ui.shape(Shape::Fill { rect: row, color: TEXT, alpha: 0.12 });
            }
            let item_style = match (*on, danger) {
                (true, true) => TextStyle { color: PROBLEM, ..style },
                (true, false) => style,
                (false, _) => TextStyle::new(LABEL_SIZE, MUTED).faded(0.5),
            };
            ui.shape(Shape::Text { rect: Rect::new(row.x + 12.0, row.y, row.w - 24.0, row.h), text: label.to_string(), style: item_style });
            if r.clicked {
                picked = Some(i);
            }
        }
        ui.memory.menu_index = current;
        if picked.is_some() || (ui.input.pressed && !rect.contains(ui.input.mouse)) {
            close_menu(ui);
        }
        picked
    })
}

/// A dialog in the middle of the window over a dark backdrop. Returns the button pressed.
/// Escape is the last button. Only the dialog takes input while it is open.
pub fn dialog(ui: &mut Ui, title: &str, body: &str, buttons: &[(&str, ButtonKind)]) -> Option<usize> {
    let buttons: Vec<(&str, ButtonKind, bool)> = buttons.iter().map(|(label, kind)| (*label, *kind, true)).collect();
    dialog_with(ui, title, body, &buttons, 0.0, |_, _| {})
}

/// A dialog with room of `height` under its text for `extra` (fields, choices). The first field
/// there has focus when the dialog opens; Enter, unless a button has focus, presses the first
/// button, when it is enabled and not a Danger one (Delete, Restore, End it need a real press).
pub fn dialog_with(ui: &mut Ui, title: &str, body: &str, buttons: &[(&str, ButtonKind, bool)], height: f32, extra: impl FnOnce(&mut Ui, Rect)) -> Option<usize> {
    ui.set_modal();
    let id = Id::of(&format!("dialog:{title}"));
    let opening = ui.memory.dialog != Some(id);
    ui.dialog_built(id);
    ui.top_layer(|ui| {
        let mut answer = None;
        if ui.take_key(Key::Escape) && !buttons.is_empty() {
            answer = Some(buttons.len() - 1);
        }
        let button_ids: Vec<Id> = (0..buttons.len()).map(|i| Id::of(&format!("dialog:{title}#{i}"))).collect();
        let on_button = ui.memory.focus.is_some_and(|f| button_ids.contains(&f));
        let enter_presses = buttons.first().is_some_and(|(_, kind, on)| *on && *kind != ButtonKind::Danger);
        if !on_button && enter_presses && ui.take_key(Key::Enter) {
            answer = Some(0);
        }
        let whole = Rect::new(0.0, 0.0, ui.size.w, ui.size.h);
        ui.shape(Shape::Fill { rect: whole, color: EDGE, alpha: 0.5 });
        let w = 480.0_f32.min(ui.size.w - 32.0);
        let body_style = TextStyle::new(LABEL_SIZE, MUTED);
        let body_h = ui.measure.wrapped_height(body, &body_style, w - 48.0);
        let room = if height > 0.0 { height + 12.0 } else { 0.0 };
        let h = 24.0 + 30.0 + 12.0 + body_h + room + 24.0 + 40.0 + 24.0;
        let rect = Rect::centered(ui.size, Size { w, h });
        ui.shape(Shape::Panel { rect });
        let title_style = TextStyle::new(22.0, TEXT).bold().shadowed();
        ui.shape(Shape::Text { rect: Rect::new(rect.x + 24.0, rect.y + 24.0, w - 48.0, 30.0), text: title.to_string(), style: title_style });
        ui.shape(Shape::Paragraph { rect: Rect::new(rect.x + 24.0, rect.y + 66.0, w - 48.0, body_h), text: body.to_string(), style: body_style });
        let before = ui.focus_order_len();
        if height > 0.0 {
            extra(ui, Rect::new(rect.x + 24.0, rect.y + 66.0 + body_h + 12.0, w - 48.0, height));
        }
        if opening && let Some(first) = ui.focus_order_from(before).first().copied() {
            ui.memory.focus = Some(first);
        }
        let widths: Vec<f32> = buttons.iter().map(|(label, kind, _)| (ui.measure.text(label, &kind.label()).w + 40.0).max(120.0)).collect();
        let mut x = rect.right() - 24.0 - widths.iter().sum::<f32>() - 10.0 * (buttons.len().saturating_sub(1)) as f32;
        let y = rect.bottom() - 24.0 - 40.0;
        for (i, ((label, kind, on), bw)) in buttons.iter().zip(&widths).enumerate() {
            if button(ui, &format!("dialog:{title}#{i}"), Rect::new(x, y, *bw, 40.0), label, *kind, *on) {
                answer = Some(i);
            }
            x += bw + 10.0;
        }
        answer
    })
}


#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::ctx::tests::{at, frame, keys, press, release};
    use crate::ui::draw::{Frame, Shape};
    use crate::ui::geom::Point;

    fn ok_button(ui: &mut Ui, enabled: bool) -> bool {
        button(ui, "ok", Rect::new(10.0, 10.0, 100.0, 40.0), "OK", ButtonKind::Stone, enabled)
    }

    fn clicks(m: &mut UiMemory, input: Input, enabled: bool) -> bool {
        let mut clicked = false;
        frame(m, input, |ui| clicked = ok_button(ui, enabled));
        clicked
    }

    #[test]
    fn click_is_press_and_release_on_the_same_button() {
        let mut m = UiMemory::default();
        assert!(!clicks(&mut m, press(20.0, 20.0), true));
        assert!(clicks(&mut m, release(25.0, 22.0), true));
        assert!(!clicks(&mut m, at(25.0, 22.0), true), "one click, once");
    }

    #[test]
    fn release_outside_is_not_a_click() {
        let mut m = UiMemory::default();
        clicks(&mut m, press(20.0, 20.0), true);
        assert!(!clicks(&mut m, release(300.0, 300.0), true));
        assert!(!clicks(&mut m, press(300.0, 300.0), true));
        assert!(!clicks(&mut m, release(20.0, 20.0), true), "pressed elsewhere, released here");
    }

    #[test]
    fn enter_on_the_focused_button_clicks_it() {
        let mut m = UiMemory::default();
        clicks(&mut m, keys(&[Key::Tab]), true);
        assert!(clicks(&mut m, keys(&[Key::Enter]), true));
        assert!(clicks(&mut m, keys(&[Key::Space]), true));
        assert!(!clicks(&mut m, keys(&[Key::Down]), true));
    }

    #[test]
    fn disabled_button_never_clicks() {
        let mut m = UiMemory::default();
        clicks(&mut m, press(20.0, 20.0), false);
        assert!(!clicks(&mut m, release(20.0, 20.0), false));
        assert!(!clicks(&mut m, keys(&[Key::Tab]), false));
        assert_eq!(m.focus, None, "a disabled button takes no focus");
        let f = frame(&mut m, at(20.0, 20.0), |ui| { let _ = ok_button(ui, false); });
        assert!(f.shapes.iter().any(|s| matches!(s, Shape::Button { alpha, .. } if *alpha == 0.5)));
    }

    fn face_and_bevel(f: &Frame) -> (crate::ui::theme::Color, Bevel) {
        f.shapes.iter().find_map(|s| if let Shape::Button { face, bevel, .. } = s { Some((*face, *bevel)) } else { None }).unwrap()
    }

    #[test]
    fn hover_and_pressed_change_the_shapes() {
        let mut m = UiMemory::default();
        let idle = frame(&mut m, at(500.0, 500.0), |ui| { let _ = ok_button(ui, true); });
        let hover = frame(&mut m, at(20.0, 20.0), |ui| { let _ = ok_button(ui, true); });
        let held = frame(&mut m, press(20.0, 20.0), |ui| { let _ = ok_button(ui, true); });
        assert_eq!(face_and_bevel(&idle), (STONE, Bevel::Raised));
        assert_eq!(face_and_bevel(&hover), (STONE.lighten(HOVER_LIGHTEN), Bevel::Raised));
        assert_eq!(face_and_bevel(&held).1, Bevel::Pressed);
        let label_y = |f: &Frame| f.shapes.iter().find_map(|s| if let Shape::Text { rect, .. } = s { Some(rect.y) } else { None }).unwrap();
        assert_eq!(label_y(&held), label_y(&idle) + 1.0);
        let focused = frame(&mut m, keys(&[Key::Tab]), |ui| { let _ = ok_button(ui, true); });
        assert!(!focused.shapes.iter().any(|s| matches!(s, Shape::Outline { .. })), "the ring shows from the next frame");
        let ring = frame(&mut m, at(500.0, 500.0), |ui| { let _ = ok_button(ui, true); });
        assert!(ring.shapes.iter().any(|s| matches!(s, Shape::Outline { color, .. } if *color == GOLD)));
    }

    #[test]
    fn wheel_scrolls_and_stops_at_the_end() {
        let mut m = UiMemory::default();
        let view = Rect::new(0.0, 0.0, 300.0, 200.0);
        let mut seen = Rect::default();
        let mut run = |m: &mut UiMemory, input: Input| {
            frame(m, input, |ui| scroll(ui, "list", view, 500.0, |_, content| seen = content));
            seen
        };
        assert_eq!(run(&mut m, at(50.0, 50.0)).y, 0.0);
        assert_eq!(run(&mut m, Input { wheel: -1.0, ..at(50.0, 50.0) }).y, 0.0, "the wheel counts from the next frame");
        assert_eq!(run(&mut m, at(50.0, 50.0)).y, -48.0);
        run(&mut m, Input { wheel: -20.0, ..at(50.0, 50.0) });
        assert_eq!(run(&mut m, at(50.0, 50.0)).y, -300.0, "stops at the end");
        run(&mut m, Input { wheel: 50.0, ..at(400.0, 50.0) });
        assert_eq!(run(&mut m, at(50.0, 50.0)).y, -300.0, "the wheel outside the view does nothing");
        run(&mut m, Input { wheel: 50.0, ..at(50.0, 50.0) });
        assert_eq!(run(&mut m, at(50.0, 50.0)).y, 0.0);
        assert!(seen.w < 300.0, "room is left for the scrollbar");
        let f = frame(&mut m, at(50.0, 250.0), |ui| scroll(ui, "list", view, 500.0, |ui, content| { let _ = button(ui, "far", Rect::new(0.0, content.y + 400.0, 100.0, 40.0), "Far", ButtonKind::Stone, true); }));
        assert!(matches!(f.shapes.first(), Some(Shape::Clip { .. })));
        assert!(f.shapes.contains(&Shape::Unclip));
        let mut hit = false;
        frame(&mut m, press(50.0, 410.0), |ui| scroll(ui, "list", view, 500.0, |ui, content| hit = button(ui, "far", Rect::new(0.0, content.y + 400.0, 100.0, 40.0), "Far", ButtonKind::Stone, true)));
        frame(&mut m, release(50.0, 410.0), |ui| scroll(ui, "list", view, 500.0, |ui, content| hit = button(ui, "far", Rect::new(0.0, content.y + 400.0, 100.0, 40.0), "Far", ButtonKind::Stone, true)));
        assert!(!hit, "a button scrolled out of view cannot be clicked");
    }

    fn menu_frame(m: &mut UiMemory, input: Input, anchor: Rect) -> (Frame, Option<usize>) {
        let mut picked = None;
        let f = frame(m, input, |ui| picked = menu(ui, "more", anchor, &[("World settings", true, ItemKind::Normal), ("Export (soon)", false, ItemKind::Normal), ("Move to…", true, ItemKind::Normal)]));
        (f, picked)
    }

    fn menu_rect(f: &Frame) -> Rect {
        f.shapes.iter().find_map(|s| if let Shape::Panel { rect } = s { Some(*rect) } else { None }).unwrap()
    }

    #[test]
    fn menu_flips_up_near_the_bottom() {
        let mut m = UiMemory::default();
        let high = Rect::new(600.0, 100.0, 40.0, 38.0);
        assert!(menu_frame(&mut m, at(0.0, 0.0), high).0.shapes.is_empty(), "closed until opened");
        m.menu = Some(Id::of("more"));
        let below = menu_rect(&menu_frame(&mut m, at(0.0, 0.0), high).0);
        assert!(below.y >= high.bottom() && below.right() <= 800.0);
        let low = Rect::new(600.0, 540.0, 40.0, 38.0);
        let above = menu_rect(&menu_frame(&mut m, at(0.0, 0.0), low).0);
        assert!(above.bottom() <= low.y, "{above:?}");
        assert_eq!(menu_frame(&mut m, keys(&[Key::Down, Key::Enter]), low).1, Some(2), "Down skips the disabled item");
        assert_eq!(m.menu, None, "picking closes it");
        m.menu = Some(Id::of("more"));
        menu_frame(&mut m, keys(&[Key::Escape]), low);
        assert_eq!(m.menu, None);
        m.menu = Some(Id::of("more"));
        menu_frame(&mut m, press(10.0, 10.0), low);
        assert_eq!(m.menu, None, "a click outside closes it");
        m.menu = Some(Id::of("more"));
        let open = menu_rect(&menu_frame(&mut m, at(0.0, 0.0), high).0);
        let second = Point { x: open.x + 20.0, y: open.y + 4.0 + 34.0 * 1.5 };
        menu_frame(&mut m, press(second.x, second.y), high);
        assert_eq!(menu_frame(&mut m, release(second.x, second.y), high).1, None, "a disabled item does nothing");
        let first = Point { x: open.x + 20.0, y: open.y + 4.0 + 17.0 };
        menu_frame(&mut m, press(first.x, first.y), high);
        assert_eq!(menu_frame(&mut m, release(first.x, first.y), high).1, Some(0));
        m.menu = Some(Id::of("more"));
        frame(&mut m, at(0.0, 0.0), |_| {});
        assert_eq!(m.menu, None, "a menu nobody draws any more is closed");
    }

    #[test]
    fn escape_closes_a_dialog_with_its_last_button() {
        let mut m = UiMemory::default();
        let mut answer = None;
        frame(&mut m, keys(&[Key::Escape]), |ui| answer = dialog(ui, "Stop Mountainvalley and start Skyblock?", "Only one world runs at a time.", &[("Stop and start", ButtonKind::Gold), ("Cancel", ButtonKind::Stone)]));
        assert_eq!(answer, Some(1));
    }

    #[test]
    fn clicks_behind_a_dialog_do_nothing() {
        let mut m = UiMemory::default();
        let mut behind = false;
        let mut answer = None;
        let build = |ui: &mut Ui, behind: &mut bool, answer: &mut Option<usize>| {
            ui.set_modal();
            *behind = ok_button(ui, true);
            *answer = dialog(ui, "End Mountainvalley?", "Changes since its last save may be lost.", &[("End it", ButtonKind::Danger), ("Cancel", ButtonKind::Stone)]);
        };
        frame(&mut m, press(20.0, 20.0), |ui| build(ui, &mut behind, &mut answer));
        frame(&mut m, release(20.0, 20.0), |ui| build(ui, &mut behind, &mut answer));
        assert!(!behind && answer.is_none());
        frame(&mut m, keys(&[Key::Tab]), |ui| build(ui, &mut behind, &mut answer));
        assert_ne!(m.focus, Some(Id::of("ok")), "Tab stays inside the dialog");
        frame(&mut m, keys(&[Key::Enter]), |ui| build(ui, &mut behind, &mut answer));
        assert_eq!((behind, answer), (false, Some(0)));
    }

    #[test]
    fn field_types_only_when_focused() {
        let mut m = UiMemory::default();
        let mut edit = TextEdit::default();
        let r = Rect::new(0.0, 0.0, 300.0, 40.0);
        let run = |m: &mut UiMemory, input: Input, edit: &mut TextEdit| {
            let mut changed = false;
            let f = frame(m, input, |ui| changed = field(ui, "name", r, edit, "World name"));
            (f, changed)
        };
        let (f, changed) = run(&mut m, keys(&[Key::Char('a')]), &mut edit);
        assert!(!changed && edit.is_empty());
        assert!(f.texts().contains(&"World name"), "the placeholder shows while empty");
        run(&mut m, keys(&[Key::Tab]), &mut edit);
        let (_, changed) = run(&mut m, keys(&[Key::Char('S'), Key::Space, Key::Char(' '), Key::Char('k'), Key::Char('y')]), &mut edit);
        assert!(changed);
        assert_eq!(edit.text, "S ky");
        let (f, _) = run(&mut m, at(10.0, 10.0), &mut edit);
        assert!(f.cursor_text, "the I-beam over a field");
        run(&mut m, press(10.0 + 8.0, 20.0), &mut edit);
        assert_eq!(edit.caret, 1, "a click puts the caret between letters");
    }

    #[test]
    fn switch_flips_on_click() {
        let mut m = UiMemory::default();
        let mut on = false;
        let r = Rect::new(0.0, 0.0, 60.0, 30.0);
        frame(&mut m, press(10.0, 10.0), |ui| { let _ = switch(ui, "s", r, &mut on); });
        let mut changed = false;
        frame(&mut m, release(10.0, 10.0), |ui| changed = switch(ui, "s", r, &mut on));
        assert!(changed && on);
    }

    fn sized(m: &mut UiMemory, input: Input, size: crate::ui::geom::Size, build: impl FnOnce(&mut Ui)) -> Frame {
        let mut ui = Ui::new(m, &input, &crate::ui::draw::FakeMeasure, size);
        build(&mut ui);
        ui.finish()
    }

    #[test]
    fn a_long_menu_fits_a_small_window() {
        let size = crate::ui::geom::Size { w: 960.0, h: 640.0 };
        let labels: Vec<String> = (0..12).map(|i| format!("Item {i}")).collect();
        let items: Vec<(&str, bool, ItemKind)> = labels.iter().map(|l| (l.as_str(), true, ItemKind::Normal)).collect();
        for anchor in [Rect::new(880.0, 300.0, 40.0, 38.0), Rect::new(40.0, 300.0, 40.0, 38.0), Rect::new(880.0, 20.0, 40.0, 38.0), Rect::new(880.0, 590.0, 40.0, 38.0)] {
            let mut m = UiMemory { menu: Some(Id::of("more")), ..UiMemory::default() };
            let f = sized(&mut m, at(0.0, 0.0), size, |ui| {
                menu(ui, "more", anchor, &items);
            });
            let rect = menu_rect(&f);
            assert!(rect.x >= 0.0 && rect.y >= 0.0 && rect.right() <= 960.0 && rect.bottom() <= 640.0, "{rect:?} for {anchor:?}");
            assert!(!rect.intersects(&anchor), "{rect:?} covers {anchor:?}");
        }
    }

    #[test]
    fn danger_items_are_marked() {
        let mut m = UiMemory { menu: Some(Id::of("more")), ..UiMemory::default() };
        let anchor = Rect::new(600.0, 100.0, 40.0, 38.0);
        let f = frame(&mut m, at(0.0, 0.0), |ui| {
            menu(ui, "more", anchor, &[("Clone…", true, ItemKind::Normal), ("Delete…", true, ItemKind::Danger)]);
        });
        let color = |wanted: &str| f.shapes.iter().find_map(|s| if let Shape::Text { text, style, .. } = s { (text == wanted).then_some(style.color) } else { None }).unwrap();
        assert_eq!(color("Delete…"), crate::ui::theme::PROBLEM);
        assert_eq!(color("Clone…"), crate::ui::theme::TEXT);
        let lines = f.shapes.iter().filter(|s| matches!(s, Shape::Fill { rect, color, .. } if rect.h == 1.0 && *color == crate::ui::theme::EDGE)).count();
        assert_eq!(lines, 1, "a line above the danger item");
    }

    #[test]
    fn dialog_field_has_focus_and_enter_confirms() {
        let mut m = UiMemory::default();
        let mut name = crate::ui::edit::TextEdit::new("Mountainvalley");
        let show = |m: &mut UiMemory, input: Input, name: &mut crate::ui::edit::TextEdit, enabled: bool| {
            let mut answer = None;
            frame(m, input, |ui| {
                answer = dialog_with(ui, "Rename Mountainvalley", "", &[("Rename", ButtonKind::Gold, enabled), ("Cancel", ButtonKind::Stone, true)], 44.0, |ui, area| {
                    field(ui, "rename:name", Rect::new(area.x, area.y, area.w, 44.0), name, "Name");
                });
            });
            answer
        };
        assert_eq!(show(&mut m, at(0.0, 0.0), &mut name, true), None);
        assert_eq!(m.focus, Some(Id::of("rename:name")), "the field has focus once the dialog opens");
        assert_eq!(show(&mut m, keys(&[Key::End, Key::Char('2')]), &mut name, true), None);
        assert_eq!(name.text, "Mountainvalley2");
        assert_eq!(show(&mut m, keys(&[Key::Enter]), &mut name, false), None, "a disabled first button is not pressed");
        assert_eq!(show(&mut m, keys(&[Key::Enter]), &mut name, true), Some(0));
        assert_eq!(show(&mut m, keys(&[Key::Escape]), &mut name, true), Some(1));
    }
}
