//! What a frame is made of: shapes in drawing order. The renderer in `win::d2d` draws them.

use crate::ui::geom::{Rect, Size};
use crate::ui::theme::Color;
use std::path::PathBuf;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Weight {
    Regular,
    SemiBold,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Align {
    Start,
    Center,
    End,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct TextStyle {
    pub size: f32,
    pub weight: Weight,
    pub color: Color,
    pub shadow: bool,
    pub align: Align,
    /// 1 is opaque; disabled widgets use 0.5.
    pub alpha: f32,
    /// The fixed-width font of log lines, instead of the pixel font.
    pub mono: bool,
}

impl TextStyle {
    pub fn new(size: f32, color: Color) -> TextStyle {
        TextStyle { size, weight: Weight::Regular, color, shadow: false, align: Align::Start, alpha: 1.0, mono: false }
    }

    pub fn mono(self) -> TextStyle {
        TextStyle { mono: true, ..self }
    }

    pub fn bold(self) -> TextStyle {
        TextStyle { weight: Weight::SemiBold, ..self }
    }

    pub fn shadowed(self) -> TextStyle {
        TextStyle { shadow: true, ..self }
    }

    pub fn aligned(self, align: Align) -> TextStyle {
        TextStyle { align, ..self }
    }

    pub fn faded(self, alpha: f32) -> TextStyle {
        TextStyle { alpha, ..self }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Bevel {
    Raised,
    Pressed,
}

/// Pixel art: each row is a string, each character a pixel; '.' is empty.
#[derive(Debug, PartialEq)]
pub struct Art {
    pub rows: &'static [&'static str],
    pub colors: &'static [(char, Color)],
}

impl Art {
    pub fn width(&self) -> usize {
        self.rows.first().map_or(0, |r| r.chars().count())
    }

    pub fn height(&self) -> usize {
        self.rows.len()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Shape {
    Fill { rect: Rect, color: Color, alpha: f32 },
    /// Stone tile, a 3 DIP dark edge, and light and dark inner lines.
    Panel { rect: Rect },
    /// A block button: 2 DIP edge, light top-left and dark bottom-right (swapped when pressed).
    Button { rect: Rect, face: Color, bevel: Bevel, alpha: f32 },
    Outline { rect: Rect, color: Color, width: f32 },
    /// One line, cut with "…" to the width of `rect`, centred in its height.
    Text { rect: Rect, text: String, style: TextStyle },
    /// Several lines, wrapped at the width of `rect`, from its top.
    Paragraph { rect: Rect, text: String, style: TextStyle },
    /// Crisp squares that fill `rect`.
    Pixels { rect: Rect, art: &'static Art, alpha: f32 },
    /// A picture file, scaled with nearest neighbour. Skipped if it cannot be read.
    Image { rect: Rect, path: PathBuf },
    /// Everything until the matching `Unclip` is cut to `rect`.
    Clip { rect: Rect },
    Unclip,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Frame {
    pub shapes: Vec<Shape>,
    /// The mouse is over a text field: show the I-beam.
    pub cursor_text: bool,
    /// Something animates (a starting world's dot): draw again soon.
    pub animating: bool,
}

impl Frame {
    /// Every text the frame shows, in drawing order. For tests and checks.
    pub fn texts(&self) -> Vec<&str> {
        self.shapes
            .iter()
            .filter_map(|s| match s {
                Shape::Text { text, .. } | Shape::Paragraph { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect()
    }
}

/// Text sizes, from DirectWrite in the window and from a simple rule in tests.
pub trait Measure {
    /// The size of one line.
    fn text(&self, text: &str, style: &TextStyle) -> Size;
    /// The height of `text` wrapped at `width`.
    fn wrapped_height(&self, text: &str, style: &TextStyle, width: f32) -> f32;
    /// Where the caret before character `index` stands, from the left of one line of `text`.
    /// Right-to-left text puts its first characters on the right.
    fn caret_x(&self, text: &str, style: &TextStyle, index: usize) -> f32;
    /// The caret position (a character index) nearest to `x` on one line of `text`.
    fn hit_index(&self, text: &str, style: &TextStyle, x: f32) -> usize;
}

/// A stand-in for DirectWrite: each character is half the font size wide, a line is 1.25 sizes high.
#[cfg(test)]
pub struct FakeMeasure;

#[cfg(test)]
impl Measure for FakeMeasure {
    fn text(&self, text: &str, style: &TextStyle) -> Size {
        Size { w: text.chars().count() as f32 * style.size * 0.5, h: style.size * 1.25 }
    }

    fn wrapped_height(&self, text: &str, style: &TextStyle, width: f32) -> f32 {
        let lines = (self.text(text, style).w / width.max(1.0)).ceil().max(1.0);
        lines * style.size * 1.25
    }

    fn caret_x(&self, text: &str, style: &TextStyle, index: usize) -> f32 {
        index.min(text.chars().count()) as f32 * style.size * 0.5
    }

    fn hit_index(&self, text: &str, style: &TextStyle, x: f32) -> usize {
        ((x / (style.size * 0.5)).round().max(0.0) as usize).min(text.chars().count())
    }
}
