//! The pictures of worlds, mods and players: read away from the window's thread, cut to the size
//! and the corners of their place, and kept for the next time.

use super::Ui;
use super::tasks::{Answer, later, spawn};
use oc24::win::{com, wic};
use slint::{ComponentHandle, Image, Rgba8Pixel, SharedPixelBuffer};
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Sender, channel};

/// Where a picture stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Spot {
    /// A world on the Worlds page.
    Card,
    /// The open world.
    Head,
    /// A world's settings.
    Small,
    Mod,
    /// A mod or map in the browser.
    Result,
    Player,
    /// Someone who plays now, beside the state of the world.
    Face,
    /// Someone who wrote in the chat.
    Chat,
}

impl Spot {
    /// The side of its square, and how far its corners are round.
    fn shape(self) -> (f32, f32) {
        match self {
            Spot::Card => (64.0, 9.0),
            Spot::Head => (84.0, 12.0),
            Spot::Small | Spot::Mod => (40.0, 9.0),
            Spot::Result => (56.0, 9.0),
            Spot::Player => (36.0, 18.0),
            Spot::Face => (20.0, 10.0),
            Spot::Chat => (28.0, 14.0),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Wanted {
    path: String,
    /// Grows when the file at this path changes.
    version: u32,
    spot: Spot,
    /// In pixels of the screen.
    side: u32,
}

type Pixels = SharedPixelBuffer<Rgba8Pixel>;
type Put = Box<dyn Fn(&Ui, Image)>;

pub struct Pictures {
    ready: RefCell<HashMap<Wanted, Image>>,
    /// What to do with the pictures that are being read.
    waiting: RefCell<HashMap<Wanted, Vec<Put>>>,
    reader: Sender<(Wanted, Answer<Pixels>)>,
}

impl Pictures {
    pub fn new(home: PathBuf) -> Pictures {
        let (reader, asked) = channel::<(Wanted, Answer<Pixels>)>();
        std::thread::spawn(move || {
            let _com = com::init();
            for (wanted, answer) in asked {
                if let Some(pixels) = read(&home, &wanted) {
                    answer.give(pixels);
                }
            }
        });
        Pictures { ready: RefCell::default(), waiting: RefCell::default(), reader }
    }

    /// Lets go of the pictures of one kind of place.
    pub fn forget(&self, spot: Spot) {
        self.ready.borrow_mut().retain(|wanted, _| wanted.spot != spot);
    }
}

/// One picture file inside the app's folder, ready to draw. `None` when it is not there.
fn read(home: &Path, wanted: &Wanted) -> Option<Pixels> {
    let path = Path::new(&wanted.path);
    let kind = path.extension()?.to_str()?.to_ascii_lowercase();
    if !["png", "jpg", "jpeg", "gif", "bmp", "webp"].contains(&kind.as_str()) {
        return None;
    }
    if !path.canonicalize().ok()?.starts_with(home.canonicalize().ok()?) {
        return None;
    }
    let side = wanted.side;
    let square = wic::square(path, side).ok()?;
    let (usual, corner) = wanted.spot.shape();
    let corner = corner * side as f32 / usual;
    let mut pixels = Pixels::new(side, side);
    for (at, (pixel, color)) in pixels.make_mut_slice().iter_mut().zip(square).enumerate() {
        let share = inside(at as u32 % side, at as u32 / side, side, corner);
        let part = |shift: u32| ((color >> shift & 0xFF) as f32 * share).round() as u8;
        *pixel = Rgba8Pixel { r: part(16), g: part(8), b: part(0), a: part(24) };
    }
    Some(pixels)
}

/// How much of a pixel lies inside a square with round corners: 0 to 1.
fn inside(x: u32, y: u32, side: u32, corner: f32) -> f32 {
    // How far the pixel's middle is past the corner's middle, toward the edge.
    let past = |at: u32| {
        let middle = at as f32 + 0.5;
        (corner - middle).max(middle - (side as f32 - corner)).max(0.0)
    };
    (corner - past(x).hypot(past(y)) + 0.5).clamp(0.0, 1.0)
}

impl Ui {
    /// The picture for this place. When it still has to be read, an empty one, and `put` gets the
    /// picture later.
    pub fn picture(&self, path: &str, version: u32, spot: Spot, put: impl Fn(&Ui, Image) + 'static) -> Image {
        let side = (spot.shape().0 * self.window.window().scale_factor()).round() as u32;
        let wanted = Wanted { path: path.to_string(), version, spot, side };
        if let Some(image) = self.pictures.ready.borrow().get(&wanted) {
            return image.clone();
        }
        let mut waiting = self.pictures.waiting.borrow_mut();
        if let Some(puts) = waiting.get_mut(&wanted) {
            puts.push(Box::new(put));
            return Image::default();
        }
        waiting.insert(wanted.clone(), vec![Box::new(put)]);
        let (answer, answered) = later();
        // Without its reader the answer is dropped, and the place stays empty.
        drop(self.pictures.reader.send((wanted.clone(), answer)));
        let ui = self.clone();
        spawn(async move {
            let pixels = answered.await;
            let puts = ui.pictures.waiting.borrow_mut().remove(&wanted);
            let Some(pixels) = pixels else { return };
            let image = Image::from_rgba8_premultiplied(pixels);
            ui.pictures.ready.borrow_mut().insert(wanted, image.clone());
            for put in puts.into_iter().flatten() {
                put(&ui, image.clone());
            }
        });
        Image::default()
    }
}
