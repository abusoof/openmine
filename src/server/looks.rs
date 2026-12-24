//! What a resource pack changes for the players, read from the files in it: how things look, or
//! only the light. The world page puts it in its section by that, and says where a higher pack
//! covers a lower one. A pack with several looks is judged by the one players get: "Lighting
//! only" makes a shader of a pack that is a texture pack otherwise.

use crate::json::{Json, s};
use crate::server::packs::{Pack, strip_comments};
use crate::server::seen::{Listed, recall};
use std::collections::BTreeSet;
use std::fs::DirEntry;
use std::path::Path;

/// The two sorts of resource packs. Neither changes the game itself: a pack that does brings a
/// behavior pack, and that makes it a mod.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sort {
    /// Changes how things look: their pictures, their shape, or both. It may change the light too.
    Texture,
    /// Changes only the light, and with it the sky, the fog and the water.
    Shader,
}

impl Sort {
    pub fn word(self) -> &'static str {
        match self {
            Sort::Texture => "texture",
            Sort::Shader => "shader",
        }
    }
}

/// What a resource pack is, with the look players get.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Nature {
    pub sort: Sort,
    /// A texture pack that changes the light too.
    pub lights: bool,
    /// How high it stands best among the others, 1 the highest. A shader only brings light, so it
    /// goes above every texture pack, and its light shows. A new shape needs its own pictures, so
    /// it goes above packs that only bring pictures. A pack that brings both pictures and light
    /// goes below everything: it is a whole new look, the base for the rest.
    pub rank: u8,
}

/// The folders of Vibrant Visuals settings: light, air and water.
const LIGHT: [&str; 9] = ["atmospherics", "color_grading", "cubemaps", "lighting", "local_lighting", "pbr", "point_lights", "shadows", "water"];
/// Files Minecraft joins from every pack, so having one does not clash with another pack's.
const JOINED: [&str; 11] = [
    "biomes_client.json",
    "blocks.json",
    "sounds.json",
    "sounds/music_definitions.json",
    "sounds/sound_definitions.json",
    "textures/flipbook_textures.json",
    "textures/item_texture.json",
    "textures/terrain_texture.json",
    "textures/textures_list.json",
    "ui/_global_variables.json",
    "ui/_ui_defs.json",
];
/// Things to hold, wear or place whose pictures Minecraft keeps among the mobs'.
const THINGS: [&str; 10] = ["shield", "trident", "elytra", "banner", "bed", "chest", "sign", "boat", "minecart", "armor_stand"];
/// With this many pictures of its own, a pack that also has a few shapes is about its pictures.
const MANY_PICTURES: usize = 400;

/// The files of one resource pack that change something, by the look they belong to.
#[derive(Default)]
pub struct Contents {
    /// `(look, path)`: the look is empty for what every look shares; the path is lower case, with `/`.
    files: Vec<(String, String)>,
    /// `(look, key)`: what the joined files define, like `terrain/grass_side`.
    defined: Vec<(String, String)>,
    /// The looks that give the game's own blocks another shape.
    shaped: Vec<String>,
}

fn walk(dir: &Path, above: &str, depth: u32, found: &mut dyn FnMut(&DirEntry, String)) {
    for entry in crate::server::layout::read_dir(dir).unwrap_or_default() {
        let name = entry.file_name().to_string_lossy().to_lowercase();
        let path = if above.is_empty() { name } else { format!("{above}/{name}") };
        if entry.file_type().is_ok_and(|t| t.is_dir()) {
            // Each look is read on its own.
            if depth > 0 && path != "subpacks" {
                walk(&entry.path(), &path, depth - 1, found);
            }
        } else {
            found(&entry, path);
        }
    }
}

/// A file the game reads, not one that only describes the pack.
fn matters(path: &str) -> bool {
    const ENDINGS: [&str; 12] = ["json", "png", "tga", "jpg", "jpeg", "hdr", "ogg", "wav", "fsb", "material", "ttf", "brarchive"];
    let ending = path.rsplit_once('.').map_or("", |(_, e)| e);
    ENDINGS.contains(&ending) && !path.starts_with("texts/") && !path.starts_with("pack_icon.") && !["manifest.json", "contents.json", "signatures.json"].contains(&path)
}

/// The path without its ending, for a picture; two packs may save the same one as .png and .tga.
fn picture(path: &str) -> Option<&str> {
    let (stem, ending) = path.rsplit_once('.')?;
    ["png", "tga", "jpg", "jpeg"].contains(&ending).then_some(stem)
}

fn is_water(stem: &str) -> bool {
    stem.rsplit('/').next().is_some_and(|name| ["water_", "flowing_water", "still_water", "cauldron_water"].iter().any(|w| name.starts_with(w)))
}

/// Whether the picture `stem` shows colors. The maps a shader reads next to it do not.
fn shows_colors(stem: &str) -> bool {
    !["_mer", "_mers", "_normal", "_heightmap"].iter().any(|t| stem.ends_with(t))
}

/// The joined files that say how blocks and items look.
const DEFINING: [&str; 3] = ["blocks.json", "textures/terrain_texture.json", "textures/item_texture.json"];
/// Among the keys of [`defines`]: the file gives the game's own blocks another shape.
const SHAPED: &str = "shaped";

/// What a joined file defines, as keys, and whether it could be read.
fn defines(file: &Listed) -> (Json, bool) {
    let read = std::fs::read(&file.path);
    let whole = read.is_ok();
    let text = String::from_utf8_lossy(&read.unwrap_or_default()).into_owned();
    let json = Json::parse(&strip_comments(&text)).unwrap_or(Json::Null);
    let mut keys = Vec::new();
    if file.name != "blocks.json" {
        if let Some(Json::Obj(names)) = json.get("texture_data") {
            let list = if file.name.contains("terrain") { "terrain" } else { "item" };
            keys.extend(names.iter().map(|(name, _)| s(format!("{list}/{name}"))));
        }
        return (Json::Arr(keys), whole);
    }
    // Read as text, so a file the parser does not like still counts.
    if text.contains("\"blockshape\"") || text.contains("\"geometry\"") {
        keys.push(s(SHAPED));
    }
    if let Json::Obj(blocks) = json {
        for (block, says) in blocks {
            let Json::Obj(fields) = says else { continue };
            for (field, _) in fields.iter().filter(|(field, _)| field != "sound") {
                // Two ways to give a block another shape; two packs that use them clash.
                let field = if ["blockshape", "geometry"].contains(&field.as_str()) { "shape" } else { field };
                keys.push(s(format!("block/{block}.{field}")));
            }
        }
    }
    (Json::Arr(keys), whole)
}

impl Contents {
    pub fn read(pack: &Pack) -> Contents {
        let mut all = Contents::default();
        all.add(&pack.key(), &pack.folder, "");
        for look in crate::server::layout::read_dir(&pack.folder.join("subpacks")).unwrap_or_default() {
            if look.path().is_dir() {
                all.add(&pack.key(), &look.path(), &look.file_name().to_string_lossy());
            }
        }
        all
    }

    fn add(&mut self, pack: &str, dir: &Path, look: &str) {
        let mut joined = Vec::new();
        walk(dir, "", 12, &mut |file, path| {
            if !matters(&path) {
                return;
            }
            if DEFINING.contains(&path.as_str()) {
                joined.extend(Listed::new(path.clone(), file));
            }
            self.files.push((look.to_string(), path));
        });
        for file in joined {
            let Json::Arr(keys) = recall("defines", &format!("{pack} {look}"), std::slice::from_ref(&file), || defines(&file)) else { continue };
            for key in keys.iter().filter_map(Json::str) {
                if key == SHAPED {
                    self.shaped.push(look.to_string());
                } else {
                    self.defined.push((look.to_string(), key.to_string()));
                }
            }
        }
    }

    /// The files of one look: its own and the shared ones. `None`: the files of every look.
    fn of<'a>(&'a self, look: Option<&'a str>) -> impl Iterator<Item = &'a str> {
        self.files.iter().filter(move |(l, _)| l.is_empty() || look.is_none_or(|look| l.eq_ignore_ascii_case(look))).map(|(_, path)| path.as_str())
    }

    fn defined_by<'a>(&'a self, look: Option<&'a str>) -> impl Iterator<Item = &'a str> {
        self.defined.iter().filter(move |(l, _)| l.is_empty() || look.is_none_or(|look| l.eq_ignore_ascii_case(look))).map(|(_, key)| key.as_str())
    }

    fn has(&self, look: Option<&str>, folders: &[&str]) -> bool {
        self.of(look).any(|path| folders.iter().any(|f| path.starts_with(f)))
    }

    fn light(&self, look: Option<&str>) -> bool {
        self.of(look).any(|path| path.split_once('/').is_some_and(|(top, _)| LIGHT.contains(&top)))
    }

    fn shapes(&self, look: Option<&str>) -> bool {
        self.shaped.iter().any(|l| l.is_empty() || look.is_none_or(|look| l.eq_ignore_ascii_case(look))) || self.has(look, &["models/", "attachables/"])
    }

    /// How many pictures of blocks, items and mobs the look brings.
    fn pictures(&self, look: Option<&str>) -> usize {
        let things = ["textures/blocks/", "textures/items/", "textures/entity/", "textures/models/"];
        let own: BTreeSet<&str> = self.of(look).filter(|path| things.iter().any(|t| path.starts_with(t))).filter_map(picture).filter(|stem| shows_colors(stem) && !is_water(stem)).collect();
        own.len()
    }

    /// What the pack is with this look.
    pub fn nature(&self, look: Option<&str>) -> Nature {
        let pictures = self.pictures(look);
        // Other pictures for blocks and items by name, without a picture file of its own.
        let renamed = self.defined_by(look).any(|key| match key.split_once('/') {
            Some(("block", key)) => key.ends_with("textures"),
            Some((_, name)) => !is_water(name),
            None => false,
        });
        let shapes = self.shapes(look);
        let drawn = pictures > 0 || renamed || shapes;
        let light = self.light(look);
        // The maps next to a picture only say how it takes the light.
        let maps = self.of(look).any(|path| path.ends_with(".texture_set.json"));
        let lit = light || maps || self.has(look, &["fogs/", "biomes/", "biomes_client.json", "textures/environment/"]) || self.of(look).filter_map(picture).any(is_water);
        let sort = if lit && !drawn { Sort::Shader } else { Sort::Texture };
        let moves = self.has(look, &["animations/", "animation_controllers/"]);
        let rank = match (light, drawn) {
            (true, true) => 4,
            _ if sort == Sort::Shader => 1,
            _ if (shapes || moves) && pictures < MANY_PICTURES => 2,
            _ => 3,
        };
        Nature { sort, lights: drawn && (light || self.has(look, &["fogs/"])), rank }
    }

    /// What players see changed with this look, in a few words.
    pub fn changes(&self, look: Option<&str>) -> Vec<&'static str> {
        let colors = |folder: &str, water: bool| self.of(look).filter(|path| path.starts_with(folder)).filter_map(picture).any(|stem| shows_colors(stem) && is_water(stem) == water);
        let thing = |stem: &str| stem.strip_prefix("textures/entity/").is_some_and(|rest| THINGS.iter().any(|t| rest.starts_with(t)));
        let on_mobs = |things: bool| self.of(look).filter(|path| path.starts_with("textures/entity/")).filter_map(picture).any(|stem| shows_colors(stem) && thing(stem) == things);
        let painted = |list: &str| self.defined_by(look).any(|key| key.starts_with(list));
        let mut words = Vec::new();
        let mut note = |there: bool, word: &'static str| {
            if there {
                words.push(word);
            }
        };
        note(self.light(look), "light");
        note(self.has(look, &["fogs/", "biomes/", "biomes_client.json"]), "fog");
        note(self.has(look, &["textures/environment/"]), "sky");
        note(self.has(look, &["water/"]) || colors("textures/blocks/", true), "water");
        note(self.shapes(look), "shapes");
        note(self.has(look, &["animations/", "animation_controllers/"]), "movement");
        note(colors("textures/blocks/", false) || painted("terrain/") || self.defined_by(look).any(|key| key.ends_with("textures")), "blocks");
        note(colors("textures/items/", false) || painted("item/") || on_mobs(true), "items");
        note(on_mobs(false) || colors("textures/models/", false), "mobs");
        note(self.has(look, &["particles/", "textures/particle/"]), "particles");
        note(self.has(look, &["ui/", "textures/ui/", "textures/gui/", "font/"]), "menus");
        note(self.has(look, &["sounds/", "sounds.json"]), "sounds");
        words
    }

    /// Everything this look decides, as keys: two packs with the same key change the same thing.
    pub fn parts(&self, look: Option<&str>) -> BTreeSet<String> {
        let files = self.of(look).filter(|path| !JOINED.contains(path)).map(|path| match path.split_once('/') {
            // The settings of one kind belong together, whatever their files are called.
            Some((top, _)) if LIGHT.contains(&top) => format!("light/{top}"),
            _ => path.strip_suffix(".texture_set.json").or_else(|| path.rsplit_once('.').map(|(stem, _)| stem)).unwrap_or(path).to_string(),
        });
        files.chain(self.defined_by(look).map(String::from)).collect()
    }
}

/// What a behavior pack decides in the game, as keys like `entities/player`: of two mods with
/// the same key only the higher one's counts. Scripts of all mods run, so they are left out.
pub fn rules(pack: &Pack) -> BTreeSet<String> {
    const KINDS: [&str; 11] = ["biomes", "blocks", "entities", "feature_rules", "features", "functions", "items", "loot_tables", "recipes", "spawn_rules", "trading"];
    let mut keys = BTreeSet::new();
    walk(&pack.folder, "", 12, &mut |_, path| {
        if path != "functions/tick.json" && path.split_once('/').is_some_and(|(top, _)| KINDS.contains(&top)) {
            keys.insert(path.rsplit_once('.').map_or(path.as_str(), |(stem, _)| stem).to_string());
        }
    });
    keys
}

/// A key of [`Contents::parts`] or [`rules`] as a short name: `leaves oak`.
pub fn part_name(key: &str) -> String {
    let last = key.rsplit('/').next().unwrap_or(key);
    last.split('.').next().unwrap_or(last).replace('_', " ")
}
