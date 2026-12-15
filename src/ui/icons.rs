//! Our own pixel art, as drawn for the approved mockups (boards 7 and 8). No Mojang art.

pub use crate::ui::draw::Art;
use crate::ui::theme::Color;

const BLOCK_ROWS: &[&str] = &["gggggggg", "gGggggGg", "bgbbgbbg", "bbbbbbbb", "bbBbbbbb", "bbbbbBbb", "bBbbbbbb", "bbbbbbbb"];
const BLOCK_COLORS: &[(char, Color)] = &[('g', Color(0x6dbb45)), ('G', Color(0x8fd65e)), ('b', Color(0x8a5a36)), ('B', Color(0x6b4428))];

pub static HOME: Art = Art {
    rows: &["...rr...", "..rrrr..", ".rrrrrr.", "rrrrrrrr", ".wwwwww.", ".wwddww.", ".wwddww.", ".wwddww."],
    colors: &[('r', Color(0xb5523b)), ('w', Color(0xd8c39a)), ('d', Color(0x6b4428))],
};
pub static WORLD_SETUP: Art = Art { rows: BLOCK_ROWS, colors: BLOCK_COLORS };
pub static MODS: Art = Art {
    rows: &["...ww...", "...ww...", "..wppw..", ".wppppw.", ".wpPppw.", ".wppppw.", "..wwww..", "........"],
    colors: &[('w', Color(0xcfd8dc)), ('p', Color(0x9b59d0)), ('P', Color(0xc99bf0))],
};
pub static RESOURCE_PACKS: Art = Art {
    rows: &["..tttt..", ".tRtttt.", "ttttGtt.", "tBttt...", "tttt..t.", ".tYtttt.", "..tttt..", "........"],
    colors: &[('t', Color(0xc9a26b)), ('R', Color(0xe53935)), ('G', Color(0x6dbb45)), ('B', Color(0x3d7be0)), ('Y', Color(0xf2d33a))],
};
pub static SHADERS: Art = Art {
    rows: &["...y....", ".y.y.y..", "..yyy...", "yyyYyyy.", "..yyy...", ".y.y.y..", "...y....", "........"],
    colors: &[('y', Color(0xf2c53a)), ('Y', Color(0xfff1a8))],
};
pub static MODPACKS: Art = Art {
    rows: &["cccccccc", "cCCCCCCc", "cccccccc", "cCCggCCc", "cCCggCCc", "cCCCCCCc", "cccccccc", "........"],
    colors: &[('c', Color(0x4a2f17)), ('C', Color(0x9c6b30)), ('g', Color(0xd9d9d9))],
};
pub static SETTINGS: Art = Art {
    rows: &["...gg...", ".gggggg.", ".gg..gg.", "ggg..ggg", "ggg..ggg", ".gg..gg.", ".gggggg.", "...gg..."],
    colors: &[('g', Color(0xa7a7a7))],
};
/// Survival.
pub static HEART: Art = Art {
    rows: &[".rr.rr.", "rwrrrrr", "rrrrrrr", ".rrrrr.", "..rrr..", "...r...", "......."],
    colors: &[('r', Color(0xe53935)), ('w', Color(0xff9e9e))],
};
/// Creative.
pub static GRASS: Art = Art { rows: BLOCK_ROWS, colors: BLOCK_COLORS };
/// Adventure.
pub static SWORD: Art = Art {
    rows: &["......ss", ".....sws", "....sws.", "...sws..", "h.sws...", ".hws....", ".gh.....", "g.h....."],
    colors: &[('s', Color(0xcfd8dc)), ('w', Color(0xffffff)), ('h', Color(0x6b4428)), ('g', Color(0xe0a43a))],
};
/// The app's mark in the sidebar.
pub static LOGO: Art = Art { rows: BLOCK_ROWS, colors: BLOCK_COLORS };

const LAND_ROWS: &[&str] = &["ssssssss", "sccsssss", "ssssscss", "ssssssss", "gggggggg", "gGgggGgg", "dddddddd", "ddDddddD"];

macro_rules! land {
    ($sky:expr, $cloud:expr) => {
        Art {
            rows: LAND_ROWS,
            colors: &[('s', Color($sky)), ('c', Color($cloud)), ('g', Color(0x5d9440)), ('G', Color(0x7cb655)), ('d', Color(0x7a5636)), ('D', Color(0x5b3d25))],
        }
    };
}

/// Pictures for worlds that have none of their own: six skies.
pub static LANDS: [Art; 6] = [
    land!(0x7fb2f0, 0xeef4ff),
    land!(0x9fd0ff, 0xffffff),
    land!(0xf0b27f, 0xfff0e0),
    land!(0x6c86d9, 0xdfe6ff),
    land!(0x556070, 0x8a94a3),
    land!(0xc58fd6, 0xf3e3ff),
];

/// The same sky every time for the same world.
pub fn landscape(seed: &str) -> &'static Art {
    let hash = seed.bytes().fold(0x811c_9dc5_u32, |h, b| (h ^ b as u32).wrapping_mul(0x0100_0193));
    &LANDS[hash as usize % LANDS.len()]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all() -> Vec<&'static Art> {
        let mut all = vec![&HOME, &WORLD_SETUP, &MODS, &RESOURCE_PACKS, &SHADERS, &MODPACKS, &SETTINGS, &HEART, &GRASS, &SWORD, &LOGO];
        all.extend(LANDS.iter());
        all
    }

    #[test]
    fn every_art_is_rectangular_and_uses_only_its_colours() {
        for art in all() {
            let w = art.width();
            assert!(w > 0 && w <= 16 && art.height() <= 16, "{art:?}");
            for row in art.rows {
                assert_eq!(row.chars().count(), w, "{art:?}");
                for c in row.chars().filter(|c| *c != '.') {
                    assert!(art.colors.iter().any(|(k, _)| *k == c), "{c} has no colour in {art:?}");
                }
            }
        }
    }

    #[test]
    fn landscape_is_stable_for_a_world() {
        assert_eq!(landscape("9a1b2c3d"), landscape("9a1b2c3d"));
        let skies: std::collections::HashSet<*const Art> = (0..40).map(|i| landscape(&format!("w{i}")) as *const Art).collect();
        assert!(skies.len() > 3, "worlds get different skies");
    }

    #[test]
    fn sword_heart_and_grass_differ() {
        assert_ne!(SWORD, HEART);
        assert_ne!(SWORD, GRASS);
        assert_ne!(HEART, GRASS);
    }
}
