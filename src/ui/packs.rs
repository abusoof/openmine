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
            Shelf::ResourcePacks => "Resource Packs",
            Shelf::Shaders => "Shaders",
        }
    }

    pub fn of_label(label: &str) -> Option<Shelf> {
        [Shelf::Mods, Shelf::ResourcePacks, Shelf::Shaders].into_iter().find(|s| s.title() == label)
    }

    fn holds(self, pack: &PackRow) -> bool {
        match self {
            Shelf::Mods => pack.kind == "behavior",
            Shelf::ResourcePacks => pack.kind == "resource" && !pack.shader,
            Shelf::Shaders => pack.kind == "resource" && pack.shader,
        }
    }

    fn about(self) -> &'static str {
        match self {
            Shelf::Mods => "Behavior packs and add-ons. A mod's own resource pack is added with it.",
            Shelf::ResourcePacks => "Textures, sounds and models. Players download them when they join.",
            Shelf::Shaders => "Resource packs made for Vibrant Visuals or ray tracing. Each player turns them on from their own device.",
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
}

fn pack_row(json: &Json) -> Option<PackRow> {
    let text = |key: &str| json.get(key).and_then(Json::str).unwrap_or_default().to_string();
    let flag = |key: &str| json.get(key).and_then(Json::bool).unwrap_or(false);
    let worlds = match json.get("worlds") {
        Some(Json::Arr(items)) => items.iter().filter_map(Json::str).map(String::from).collect(),
        _ => Vec::new(),
    };
    let row = PackRow { kind: text("kind"), uuid: text("uuid"), version: text("version"), name: text("name"), description: text("description"), shader: flag("shader"), beta: flag("beta"), worlds, default: flag("default"), on: flag("on") };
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
        text(ui, Rect::new(bar.x + 176.0, bar.y + 6.0, bar.w - 176.0, 40.0), ".mcpack, .mcaddon or .zip", 14.0, MUTED);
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
            let used = if pack.worlds.is_empty() { "In no world".to_string() } else { format!("In {}", pack.worlds.iter().map(|w| world_name(w)).collect::<Vec<_>>().join(", ")) };
            text(ui, Rect::new(inner.x, inner.y + 26.0, inner.w, 24.0), &used, 13.0, MUTED);
            let (y, h) = (panel.y + (ROW - 40.0) / 2.0, 40.0);
            let default_kind = if pack.default { ButtonKind::Gold } else { ButtonKind::Stone };
            let default_label = if pack.default { "Default ✓" } else { "Default" };
            if button(ui, &format!("library:default:{key}"), Rect::new(default.x, y, default.w, h), default_label, default_kind, true) {
                actions.push(LibraryAction::Default(pack.clone(), !pack.default));
            }
            if button(ui, &format!("library:world:{key}"), Rect::new(add.x, y, add.w, h), "Add to world…", ButtonKind::Stone, true) {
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
