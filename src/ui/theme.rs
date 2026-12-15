//! Colours, sizes and the stone pattern of the approved Deepslate look. The only place colours live.

/// An opaque colour, `0xRRGGBB`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Color(pub u32);

impl Color {
    pub fn rgb(self) -> (u8, u8, u8) {
        ((self.0 >> 16) as u8, (self.0 >> 8) as u8, self.0 as u8)
    }

    /// Moves each channel `amount` (0 to 1) of the way to white.
    pub fn lighten(self, amount: f32) -> Color {
        let (r, g, b) = self.rgb();
        let up = |c: u8| (c as f32 + (255.0 - c as f32) * amount).round().clamp(0.0, 255.0) as u32;
        Color(up(r) << 16 | up(g) << 8 | up(b))
    }
}

pub const BG: Color = Color(0x1b1a18);
pub const PANEL: Color = Color(0x2a2824);
pub const EDGE: Color = Color(0x0c0b0a);
pub const TEXT: Color = Color(0xf4efe6);
pub const MUTED: Color = Color(0xbdb4a5);
pub const GOLD: Color = Color(0xe0a43a);
/// Text on a gold button.
pub const ON_GOLD: Color = Color(0x1b1408);
pub const STONE: Color = Color(0x4d4840);
pub const DANGER: Color = Color(0x6b2a22);
pub const RUNNING: Color = Color(0x86c86a);
pub const STARTING: Color = Color(0xe0a43a);
pub const STOPPED: Color = Color(0xa39b8e);
pub const PROBLEM: Color = Color(0xf07a66);

/// Text shadow: this alpha, 2 DIP down and right.
pub const SHADOW_ALPHA: f32 = 0.6;
/// How much lighter a face gets under the mouse.
pub const HOVER_LIGHTEN: f32 = 0.08;
/// Light lines in the stone pattern are the panel colour this much lighter.
pub const TILE_LIGHTEN: f32 = 0.04;

/// Our own 8x8 stone pattern: 0 is `PANEL`, 1 is `PANEL` lightened by `TILE_LIGHTEN`.
pub const STONE_TILE: [[u8; 8]; 8] = [
    [0, 0, 1, 0, 0, 0, 0, 0],
    [0, 1, 1, 0, 0, 0, 1, 0],
    [0, 0, 0, 0, 0, 1, 1, 0],
    [1, 0, 0, 0, 0, 0, 0, 0],
    [1, 1, 0, 0, 1, 0, 0, 0],
    [0, 0, 0, 1, 1, 0, 0, 1],
    [0, 0, 0, 0, 0, 0, 0, 1],
    [0, 1, 0, 0, 0, 1, 0, 0],
];

/// The smallest window, in DIP.
pub const MIN_WINDOW: (f32, f32) = (960.0, 640.0);
/// The first size of the window, in DIP.
pub const FIRST_WINDOW: (f32, f32) = (1280.0, 800.0);

/// Pixelify Sans (SIL Open Font License 1.1), embedded so every PC shows the same letters.
pub const FONT: &[u8] = include_bytes!("../../assets/fonts/PixelifySans.ttf");
pub const FONT_FAMILY: &str = "Pixelify Sans";
pub const FONT_LICENCE: &str = include_str!("../../assets/fonts/OFL.txt");

pub const DISCLAIMER: &str = "NOT AN OFFICIAL MINECRAFT PRODUCT. NOT APPROVED BY OR ASSOCIATED WITH MOJANG OR MICROSOFT.";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_match_the_design() {
        assert_eq!([BG.0, PANEL.0, EDGE.0, TEXT.0, MUTED.0, GOLD.0, ON_GOLD.0], [0x1b1a18, 0x2a2824, 0x0c0b0a, 0xf4efe6, 0xbdb4a5, 0xe0a43a, 0x1b1408]);
        assert_eq!([STONE.0, DANGER.0, RUNNING.0, STARTING.0, STOPPED.0, PROBLEM.0], [0x4d4840, 0x6b2a22, 0x86c86a, 0xe0a43a, 0xa39b8e, 0xf07a66]);
        assert_eq!(MIN_WINDOW, (960.0, 640.0));
        assert_eq!(DISCLAIMER, "NOT AN OFFICIAL MINECRAFT PRODUCT. NOT APPROVED BY OR ASSOCIATED WITH MOJANG OR MICROSOFT.");
    }

    #[test]
    fn lighten_moves_each_channel_towards_white() {
        assert_eq!(Color(0x000000).lighten(0.5), Color(0x808080));
        assert_eq!(Color(0x4d4840).lighten(0.0), Color(0x4d4840));
        assert_eq!(Color(0xffffff).lighten(0.08), Color(0xffffff));
        assert_eq!(Color(0x1b1a18).rgb(), (0x1b, 0x1a, 0x18));
    }

    #[test]
    fn font_is_a_truetype_file() {
        assert_eq!(FONT[..4], [0, 1, 0, 0]);
        assert!(FONT_LICENCE.contains("SIL OPEN FONT LICENSE"));
        assert_eq!(FONT_FAMILY, "Pixelify Sans");
    }

    #[test]
    fn stone_tile_uses_both_shades() {
        let flat: Vec<u8> = STONE_TILE.iter().flatten().copied().collect();
        assert!(flat.contains(&0) && flat.contains(&1) && flat.iter().all(|v| *v <= 1));
    }
}
