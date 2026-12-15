//! Bar charts for the Overview: memory and CPU over the last hour.

use crate::ui::ctx::Ui;
use crate::ui::draw::{Shape, TextStyle};
use crate::ui::geom::Rect;
use crate::ui::theme::{Color, EDGE, MUTED, TEXT};

/// Bars for the last hour: one slot per sample taken every 10 s.
pub const SLOTS: usize = 360;
const LABEL_H: f32 = 22.0;

/// "812" or "12.5".
pub fn value_text(value: f32) -> String {
    if value.fract() == 0.0 { format!("{value:.0}") } else { format!("{value:.1}") }
}

/// A chart in `rect`: the label and the newest value on top, then one bar per sample, the
/// newest at the right. A value above `max` is cut at the top.
pub fn bars(ui: &mut Ui, rect: Rect, values: &[f32], max: f32, color: Color, label: &str) {
    let top = Rect::new(rect.x, rect.y, rect.w, LABEL_H);
    ui.shape(Shape::Text { rect: top, text: label.to_string(), style: TextStyle::new(15.0, MUTED) });
    let newest = values.last().map_or_else(|| "—".to_string(), |v| value_text(*v));
    ui.shape(Shape::Text { rect: top, text: newest, style: TextStyle::new(15.0, TEXT).aligned(crate::ui::draw::Align::End) });
    let well = Rect::new(rect.x, rect.y + LABEL_H, rect.w, (rect.h - LABEL_H).max(0.0));
    ui.shape(Shape::Fill { rect: well, color: EDGE, alpha: 0.6 });
    let slot = well.w / SLOTS.max(values.len()) as f32;
    let shown = &values[values.len().saturating_sub(SLOTS)..];
    for (i, value) in shown.iter().enumerate() {
        let h = (value / max.max(f32::MIN_POSITIVE)).clamp(0.0, 1.0) * well.h;
        let x = well.right() - (shown.len() - i) as f32 * slot;
        ui.shape(Shape::Fill { rect: Rect::new(x, well.bottom() - h, slot, h), color, alpha: 1.0 });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::ctx::{Input, UiMemory};
    use crate::ui::draw::FakeMeasure;
    use crate::ui::geom::Size;
    use crate::ui::theme::GOLD;

    #[test]
    fn bars_scale_to_their_max() {
        let mut memory = UiMemory::default();
        let input = Input::default();
        let mut ui = Ui::new(&mut memory, &input, &FakeMeasure, Size { w: 800.0, h: 600.0 });
        let rect = Rect::new(10.0, 10.0, 360.0, 122.0);
        bars(&mut ui, rect, &[50.0, 100.0, 250.0], 100.0, GOLD, "Memory (MB)");
        let frame = ui.finish();
        let found: Vec<Rect> = frame.shapes.iter().filter_map(|s| match s {
            Shape::Fill { rect, color, .. } if *color == GOLD => Some(*rect),
            _ => None,
        }).collect();
        assert_eq!(found.len(), 3);
        let [a, b, c] = [found[0], found[1], found[2]];
        assert!((b.h - 2.0 * a.h).abs() < 0.01, "{a:?} {b:?}");
        assert!((c.h - b.h).abs() < 0.01, "a value above the max is cut at the top: {c:?}");
        assert!((c.right() - rect.right()).abs() < 0.01 && a.x < b.x && b.x < c.x, "the newest is at the right");
        assert!((b.bottom() - rect.bottom()).abs() < 0.01 && b.y >= rect.y + 20.0, "bars stand under the label: {b:?}");
        assert!(frame.texts().contains(&"Memory (MB)") && frame.texts().contains(&"250"), "{:?}", frame.texts());
    }
}
