//! The Mods, Resource Packs and Shaders pages (the library) and a world's Packs tab.

use crate::json::Json;
use crate::ui::ctx::Ui;
use crate::ui::draw::{Shape, TextStyle};
use crate::ui::geom::Rect;
use crate::ui::theme::{GOLD, MUTED, PROBLEM, RUNNING, TEXT};
use crate::ui::widgets::{ButtonKind, button, scroll, switch};

const ROW: f32 = 64.0;

/// Which library page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shelf {
    Mods,
    ResourcePacks,
    Shaders,
}

impl Shelf {
    pub fn title(self) -> &'static str {
        match self {
            Shelf::Mods => "Mods",
            Shelf::ResourcePacks => "Texture Packs",
            Shelf::Shaders => "Vibrant Visuals",
        }
    }

    pub fn of_label(label: &str) -> Option<Shelf> {
        [Shelf::Mods, Shelf::ResourcePacks, Shelf::Shaders].into_iter().find(|s| s.title() == label)
    }

    fn holds(self, pack: &PackRow) -> bool {
        match self {
            // The page comes from what the files are, not from the file's name or where it came from.
            Shelf::Mods => matches!(pack.class.as_str(), "mod" | "script" | "script-beta") || (pack.class == "refused" && pack.kind == "behavior"),
            Shelf::ResourcePacks => pack.class == "texture" || (pack.class == "refused" && pack.kind == "resource"),
            Shelf::Shaders => pack.class == "vibrant",
        }
    }

    fn about(self) -> &'static str {
        match self {
            Shelf::Mods => "Add-ons that change the game: new blocks, items, mobs and rules. A mod's own textures come with it.",
            Shelf::ResourcePacks => "Textures, sounds and models. Players download them when they join.",
            Shelf::Shaders => "Texture packs made for Vibrant Visuals: real lighting, shadows and reflections on devices that support it.",
        }
    }
}

/// A pack from the engine: in the library, or in one world.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct PackRow {
    pub kind: String,
    pub uuid: String,
    pub version: String,
    pub name: String,
    pub description: String,
    pub shader: bool,
    pub beta: bool,
    /// Library: the worlds that hold it.
    pub worlds: Vec<String>,
    /// Library: new worlds get it.
    pub default: bool,
    /// World: on.
    pub on: bool,
    /// Library: what the files are: mod, script, script-beta, texture, vibrant or refused.
    pub class: String,
    /// Library: why a refused pack cannot go into a world.
    pub why: String,
}

impl PackRow {
    /// What the pack is, in a player's words.
    pub fn class_words(&self) -> &'static str {
        match self.class.as_str() {
            "mod" => "Mod",
            "script" => "Script mod",
            "script-beta" => "Script mod · beta scripts, a server update may break it",
            "texture" => "Texture pack",
            "vibrant" => "Vibrant Visuals",
            _ => "Cannot be used on a server",
        }
    }
}

fn pack_row(json: &Json) -> Option<PackRow> {
    let text = |key: &str| json.get(key).and_then(Json::str).unwrap_or_default().to_string();
    let flag = |key: &str| json.get(key).and_then(Json::bool).unwrap_or(false);
    let worlds = match json.get("worlds") {
        Some(Json::Arr(items)) => items.iter().filter_map(Json::str).map(String::from).collect(),
        _ => Vec::new(),
    };
    let row = PackRow { kind: text("kind"), uuid: text("uuid"), version: text("version"), name: text("name"), description: text("description"), shader: flag("shader"), beta: flag("beta"), worlds, default: flag("default"), on: flag("on"), class: text("class"), why: text("why") };
    (!row.uuid.is_empty()).then_some(row)
}

pub fn read_library(data: &Json) -> Vec<PackRow> {
    match data.get("packs") {
        Some(Json::Arr(items)) => items.iter().filter_map(pack_row).collect(),
        _ => Vec::new(),
    }
}

/// A world's packs, what is wrong with them, and whether Beta APIs is on.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct WorldPacks {
    pub packs: Vec<PackRow>,
    pub problems: Vec<String>,
    pub beta_apis: bool,
}

pub fn read_world_packs(data: &Json) -> WorldPacks {
    let problems = match data.get("problems") {
        Some(Json::Arr(items)) => items.iter().filter_map(Json::str).map(String::from).collect(),
        _ => Vec::new(),
    };
    WorldPacks { packs: read_library(data), problems, beta_apis: data.get("beta_apis").and_then(Json::bool).unwrap_or(false) }
}

#[derive(Clone, Debug, PartialEq)]
pub enum LibraryAction {
    AddFile,
    Default(PackRow, bool),
    AddToWorld(PackRow),
    Remove(PackRow),
}

fn text(ui: &mut Ui, rect: Rect, words: &str, size: f32, color: crate::ui::theme::Color) {
    ui.shape(Shape::Text { rect, text: words.to_string(), style: TextStyle::new(size, color) });
}

/// A library page. `world_name` turns a world id into its name.
pub fn library_page(ui: &mut Ui, area: Rect, shelf: Shelf, library: Option<&Result<Vec<PackRow>, String>>, adding: bool, world_name: &dyn Fn(&str) -> String) -> Vec<LibraryAction> {
    let mut actions = Vec::new();
    let rows: Vec<PackRow> = match library {
        Some(Ok(all)) => all.iter().filter(|p| shelf.holds(p)).cloned().collect(),
        _ => Vec::new(),
    };
    let content_h = 44.0 + 30.0 + 56.0 + 40.0 + rows.len().max(1) as f32 * (ROW + 8.0) + 40.0;
    scroll(ui, &format!("page:library:{}", shelf.title()), area, content_h, |ui, mut area| {
        ui.shape(Shape::Text { rect: area.take_top(44.0), text: shelf.title().into(), style: TextStyle::new(32.0, TEXT).bold().shadowed() });
        text(ui, area.take_top(30.0), shelf.about(), 14.0, MUTED);
        let bar = area.take_top(56.0);
        let label = if adding { "Adding…" } else { "Add file" };
        if button(ui, &format!("library:add:{}", shelf.title()), Rect::new(bar.x, bar.y + 6.0, 160.0, 40.0), label, ButtonKind::Gold, !adding) {
            actions.push(LibraryAction::AddFile);
        }
        text(ui, Rect::new(bar.x + 176.0, bar.y + 6.0, bar.w - 176.0, 40.0), "Each file is sorted into Mods, Texture Packs or Vibrant Visuals by what is inside it.", 14.0, MUTED);
        area.take_top(8.0);
        match library {
            None => text(ui, area.take_top(32.0), "Reading the library…", 16.0, MUTED),
            Some(Err(why)) => text(ui, area.take_top(32.0), &format!("Could not read the library: {why}"), 14.0, PROBLEM),
            Some(Ok(_)) if rows.is_empty() => text(ui, area.take_top(32.0), "Nothing here yet. Add a file to start.", 16.0, MUTED),
            Some(Ok(_)) => {}
        }
        for pack in rows {
            let slot = area.take_top(ROW + 8.0);
            let panel = Rect::new(slot.x, slot.y, slot.w, ROW);
            ui.shape(Shape::Panel { rect: panel });
            let mut inner = Rect::new(panel.x + 14.0, panel.y + 6.0, panel.w - 22.0, ROW - 12.0);
            let key = format!("{}:{}", pack.uuid, pack.version);
            let remove = inner.take_right(110.0);
            inner.take_right(8.0);
            let add = inner.take_right(150.0);
            inner.take_right(8.0);
            let default = inner.take_right(120.0);
            inner.take_right(12.0);
            ui.shape(Shape::Text { rect: Rect::new(inner.x, inner.y, inner.w, 26.0), text: format!("{}  {}", pack.name, pack.version), style: TextStyle::new(17.0, TEXT).bold() });
            let refused = pack.class == "refused";
            if refused {
                text(ui, Rect::new(inner.x, inner.y + 26.0, inner.w, 24.0), &format!("⚠ {}", pack.why), 12.0, PROBLEM);
            } else {
                let used = if pack.worlds.is_empty() { "in no world".to_string() } else { format!("in {}", pack.worlds.iter().map(|w| world_name(w)).collect::<Vec<_>>().join(", ")) };
                text(ui, Rect::new(inner.x, inner.y + 26.0, inner.w, 24.0), &format!("{}  ·  {used}", pack.class_words()), 13.0, MUTED);
            }
            let (y, h) = (panel.y + (ROW - 40.0) / 2.0, 40.0);
            let default_kind = if pack.default { ButtonKind::Gold } else { ButtonKind::Stone };
            let default_label = if pack.default { "Default ✓" } else { "Default" };
            if button(ui, &format!("library:default:{key}"), Rect::new(default.x, y, default.w, h), default_label, default_kind, !refused) {
                actions.push(LibraryAction::Default(pack.clone(), !pack.default));
            }
            if button(ui, &format!("library:world:{key}"), Rect::new(add.x, y, add.w, h), "Add to world…", ButtonKind::Stone, !refused) {
                actions.push(LibraryAction::AddToWorld(pack.clone()));
            }
            if button(ui, &format!("library:remove:{key}"), Rect::new(remove.x, y, remove.w, h), "Remove…", ButtonKind::Danger, true) {
                actions.push(LibraryAction::Remove(pack.clone()));
            }
        }
        text(ui, area.take_top(32.0), "Default: new worlds get it. Some packs do not allow sharing them with others.", 13.0, MUTED);
    });
    actions
}

#[derive(Clone, Debug, PartialEq)]
pub enum PackAction {
    Add,
    Set(PackRow, bool),
    Move(PackRow, bool),
    Remove(PackRow),
    BetaApis,
}

/// A world's Packs tab.
pub fn packs_tab(ui: &mut Ui, area: Rect, data: Option<&WorldPacks>, stopped: bool) -> Vec<PackAction> {
    let mut actions = Vec::new();
    let Some(data) = data else {
        text(ui, Rect::new(area.x, area.y, area.w, 32.0), "Reading the packs…", 16.0, MUTED);
        return actions;
    };
    let needs_beta = data.packs.iter().any(|p| p.on && p.beta) && !data.beta_apis;
    let content_h = 56.0 + data.problems.len() as f32 * 26.0 + if needs_beta { 52.0 } else { 0.0 } + data.packs.len().max(1) as f32 * (ROW + 8.0) + 2.0 * 40.0 + 40.0;
    scroll(ui, "tab:packs", area, content_h, |ui, mut area| {
        let bar = area.take_top(56.0);
        if button(ui, "packs:add", Rect::new(bar.x, bar.y + 6.0, 200.0, 40.0), "Add from library…", ButtonKind::Gold, true) {
            actions.push(PackAction::Add);
        }
        for problem in &data.problems {
            ui.shape(Shape::Text { rect: area.take_top(26.0), text: format!("⚠ {problem}"), style: TextStyle::new(14.0, PROBLEM) });
        }
        if needs_beta {
            let row = area.take_top(52.0);
            let label = if stopped { "Turn on Beta APIs" } else { "Turn on Beta APIs (stop the world first)" };
            let w = ui.measure.text(label, &ButtonKind::Stone.label()).w + 40.0;
            if button(ui, "packs:beta", Rect::new(row.x, row.y + 6.0, w, 40.0), label, ButtonKind::Stone, stopped) {
                actions.push(PackAction::BetaApis);
            }
        }
        if data.packs.is_empty() {
            text(ui, area.take_top(32.0), "No packs in this world. Add some from the library.", 16.0, MUTED);
        }
        for (heading, kind) in [("Mods", "behavior"), ("Resource packs and shaders", "resource")] {
            let list: Vec<&PackRow> = data.packs.iter().filter(|p| p.kind == kind).collect();
            if list.is_empty() {
                continue;
            }
            ui.shape(Shape::Text { rect: area.take_top(40.0), text: heading.into(), style: TextStyle::new(20.0, TEXT).bold().shadowed() });
            let on_count = list.iter().filter(|p| p.on).count();
            for (i, pack) in list.iter().enumerate() {
                let slot = area.take_top(ROW + 8.0);
                let panel = Rect::new(slot.x, slot.y, slot.w, ROW);
                ui.shape(Shape::Panel { rect: panel });
                let key = format!("{}:{}", pack.kind, pack.uuid);
                let y = panel.y + (ROW - 40.0) / 2.0;
                let mut inner = Rect::new(panel.x + 14.0, panel.y + 6.0, panel.w - 22.0, ROW - 12.0);
                let mut on = pack.on;
                let toggle = inner.take_left(64.0);
                if switch(ui, &format!("packs:on:{key}"), Rect::new(toggle.x, panel.y + (ROW - 32.0) / 2.0, 56.0, 32.0), &mut on) {
                    actions.push(PackAction::Set((*pack).clone(), on));
                }
                inner.take_left(8.0);
                let remove = inner.take_right(110.0);
                inner.take_right(8.0);
                let down = inner.take_right(48.0);
                inner.take_right(6.0);
                let up = inner.take_right(48.0);
                inner.take_right(12.0);
                let color = if pack.on { TEXT } else { MUTED };
                ui.shape(Shape::Text { rect: Rect::new(inner.x, inner.y, inner.w, 26.0), text: format!("{}  {}", pack.name, pack.version), style: TextStyle::new(17.0, color).bold() });
                let state = if pack.on { ("On", RUNNING) } else { ("Off", MUTED) };
                let note = if pack.shader { format!("{} · shader", state.0) } else { state.0.to_string() };
                text(ui, Rect::new(inner.x, inner.y + 26.0, inner.w, 24.0), &note, 13.0, if pack.on { state.1 } else { GOLD });
                if button(ui, &format!("packs:up:{key}"), Rect::new(up.x, y, up.w, 40.0), "↑", ButtonKind::Stone, pack.on && i > 0) {
                    actions.push(PackAction::Move((*pack).clone(), true));
                }
                if button(ui, &format!("packs:down:{key}"), Rect::new(down.x, y, down.w, 40.0), "↓", ButtonKind::Stone, pack.on && i + 1 < on_count) {
                    actions.push(PackAction::Move((*pack).clone(), false));
                }
                if button(ui, &format!("packs:remove:{key}"), Rect::new(remove.x, y, remove.w, 40.0), "Remove", ButtonKind::Danger, true) {
                    actions.push(PackAction::Remove((*pack).clone()));
                }
            }
        }
        text(ui, area.take_top(32.0), "The top pack wins when two change the same thing. Changes apply when the world restarts.", 13.0, MUTED);
    });
    actions
}

/// One card of a world's Mods tab: everything one install added.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct ModCard {
    pub id: String,
    pub title: String,
    /// `mod`, `texture` or `vibrant`.
    pub kind: String,
    pub on: bool,
    pub parts: Vec<String>,
    pub notes: Vec<String>,
}

/// A world's mods and what is wrong with them.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct WorldMods {
    pub cards: Vec<ModCard>,
    pub problems: Vec<String>,
}

pub fn read_world_mods(data: &Json) -> WorldMods {
    let list = |json: &Json, key: &str| match json.get(key) {
        Some(Json::Arr(items)) => items.iter().filter_map(Json::str).map(String::from).collect(),
        _ => Vec::new(),
    };
    let cards = match data.get("mods") {
        Some(Json::Arr(items)) => items
            .iter()
            .map(|c| {
                let text = |key: &str| c.get(key).and_then(Json::str).unwrap_or_default().to_string();
                ModCard { id: text("id"), title: text("title"), kind: text("kind"), on: c.get("on").and_then(Json::bool).unwrap_or(false), parts: list(c, "parts"), notes: list(c, "notes") }
            })
            .filter(|c| !c.id.is_empty())
            .collect(),
        _ => Vec::new(),
    };
    WorldMods { cards, problems: list(data, "problems") }
}

#[derive(Clone, Debug, PartialEq)]
pub enum ModAction {
    /// Open Browse to add mods to this world.
    Browse,
    /// Pick a file to add.
    AddFile,
    Set(String, bool),
    Undo(ModCard),
}

fn kind_label(kind: &str) -> &'static str {
    match kind {
        "texture" => "Texture Pack",
        "vibrant" => "Vibrant Visuals",
        _ => "Mod",
    }
}

const CARD: f32 = 76.0;

/// A world's Mods tab: one card per install. `busy` says what is running, like "Adding…".
pub fn mods_tab(ui: &mut Ui, area: Rect, data: Option<&WorldMods>, busy: Option<&str>) -> Vec<ModAction> {
    let mut actions = Vec::new();
    let Some(data) = data else {
        text(ui, Rect::new(area.x, area.y, area.w, 32.0), "Reading the mods…", 16.0, MUTED);
        return actions;
    };
    let notes: usize = data.cards.iter().map(|c| c.notes.len()).sum();
    let content_h = 56.0 + 30.0 + if busy.is_some() { 32.0 } else { 0.0 } + data.problems.len() as f32 * 26.0 + data.cards.len().max(1) as f32 * (CARD + 8.0) + notes as f32 * 20.0 + 80.0;
    scroll(ui, "tab:mods", area, content_h, |ui, mut area| {
        let bar = area.take_top(56.0);
        let free = busy.is_none();
        if button(ui, "mods:browse", Rect::new(bar.x, bar.y + 6.0, 180.0, 40.0), "Browse mods", ButtonKind::Gold, free) {
            actions.push(ModAction::Browse);
        }
        if button(ui, "mods:file", Rect::new(bar.x + 192.0, bar.y + 6.0, 150.0, 40.0), "Add file…", ButtonKind::Stone, free) {
            actions.push(ModAction::AddFile);
        }
        text(ui, Rect::new(bar.x + 356.0, bar.y + 6.0, (bar.w - 356.0).max(0.0), 40.0), ".mcpack, .mcaddon, .mcworld or .zip", 14.0, MUTED);
        text(ui, area.take_top(30.0), "Each mod is checked and test-loaded on a hidden copy of the world before the world gets it.", 13.0, MUTED);
        if let Some(busy) = busy {
            text(ui, area.take_top(32.0), busy, 16.0, GOLD);
        }
        for problem in &data.problems {
            ui.shape(Shape::Text { rect: area.take_top(26.0), text: format!("⚠ {problem}"), style: TextStyle::new(14.0, PROBLEM) });
        }
        if data.cards.is_empty() {
            text(ui, area.take_top(32.0), "No mods yet. Press Browse mods to find some.", 16.0, MUTED);
        }
        for card in &data.cards {
            let h = CARD + card.notes.len() as f32 * 20.0;
            let slot = area.take_top(h + 8.0);
            let panel = Rect::new(slot.x, slot.y, slot.w, h);
            ui.shape(Shape::Panel { rect: panel });
            let mut inner = Rect::new(panel.x + 14.0, panel.y + 8.0, panel.w - 22.0, h - 16.0);
            let mut on = card.on;
            let toggle = inner.take_left(64.0);
            if switch(ui, &format!("mods:on:{}", card.id), Rect::new(toggle.x, panel.y + (CARD - 32.0) / 2.0, 56.0, 32.0), &mut on) && free {
                actions.push(ModAction::Set(card.id.clone(), on));
            }
            inner.take_left(8.0);
            let undo = inner.take_right(110.0);
            inner.take_right(12.0);
            let color = if card.on { TEXT } else { MUTED };
            ui.shape(Shape::Text { rect: Rect::new(inner.x, inner.y, inner.w, 26.0), text: card.title.clone(), style: TextStyle::new(17.0, color).bold() });
            let state = if card.on { "On" } else { "Off" };
            text(ui, Rect::new(inner.x, inner.y + 26.0, inner.w, 20.0), &format!("{}  ·  {state}", kind_label(&card.kind)), 13.0, if card.on { RUNNING } else { GOLD });
            text(ui, Rect::new(inner.x, inner.y + 44.0, inner.w, 18.0), &card.parts.join(", "), 12.0, MUTED);
            for (i, note) in card.notes.iter().enumerate() {
                text(ui, Rect::new(inner.x, inner.y + 62.0 + i as f32 * 20.0, inner.w, 20.0), &format!("⚠ {note}"), 12.0, PROBLEM);
            }
            if button(ui, &format!("mods:undo:{}", card.id), Rect::new(undo.x, panel.y + (CARD - 40.0) / 2.0, undo.w, 40.0), "Undo…", ButtonKind::Danger, free) {
                actions.push(ModAction::Undo(card.clone()));
            }
        }
        text(ui, area.take_top(32.0), "Undo takes a mod out of the world (the world is backed up first). Changes load when the world restarts; an empty world restarts by itself.", 13.0, MUTED);
    });
    actions
}
