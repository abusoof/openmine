//! The World Setup page (what new worlds start with) and the Modpacks page.

use crate::json::Json;
use crate::ui::ctx::Ui;
use crate::ui::draw::{Shape, TextStyle};
use crate::ui::edit::TextEdit;
use crate::ui::geom::Rect;
use crate::ui::theme::{MUTED, PROBLEM, TEXT};
use crate::ui::widgets::{ButtonKind, button, field, scroll};

const ROW: f32 = 56.0;

/// The World Setup values, once read, and the number fields being typed.
#[derive(Clone, Debug, Default)]
pub struct SetupForm {
    pub values: Vec<(String, String)>,
    pub fields: Vec<(String, TextEdit)>,
}

pub fn read_setup(data: &Json) -> Vec<(String, String)> {
    match data.get("settings") {
        Some(Json::Arr(items)) => items.iter().filter_map(|i| Some((i.get("key")?.str()?.to_string(), i.get("value")?.str()?.to_string()))).collect(),
        _ => Vec::new(),
    }
}

impl SetupForm {
    pub fn load(&mut self, values: Vec<(String, String)>) {
        self.fields = values.iter().filter(|(k, _)| choices(k).is_empty()).map(|(k, v)| (k.clone(), TextEdit::new(v))).collect();
        self.values = values;
    }
}

fn label(key: &str) -> &'static str {
    match key {
        "gamemode" => "Game mode",
        "difficulty" => "Difficulty",
        "allow-cheats" => "Cheats",
        "max-players" => "Most players at once (1 to 100)",
        "allow-list" => "Only invited players can join",
        "default-player-permission-level" => "Role of new players",
        "view-distance" => "View distance in chunks (5 to 32; 8 to 12 on a weak PC)",
        "tick-distance" => "Simulation distance (4 to 12; 4 on a weak PC)",
        _ => "Setting",
    }
}

fn choices(key: &str) -> &'static [(&'static str, &'static str)] {
    match key {
        "gamemode" => &[("survival", "Survival"), ("creative", "Creative"), ("adventure", "Adventure")],
        "difficulty" => &[("peaceful", "Peaceful"), ("easy", "Easy"), ("normal", "Normal"), ("hard", "Hard")],
        "allow-cheats" | "allow-list" => &[("true", "On"), ("false", "Off")],
        "default-player-permission-level" => &[("visitor", "Visitor"), ("member", "Member"), ("operator", "Operator")],
        _ => &[],
    }
}

/// Changes to save: `(key, value)`.
pub fn setup_page(ui: &mut Ui, area: Rect, form: &mut SetupForm) -> Option<Vec<(String, String)>> {
    let mut save = None;
    let content_h = 44.0 + 40.0 + form.values.len() as f32 * (ROW + 26.0) + 80.0;
    scroll(ui, "page:setup", area, content_h, |ui, mut area| {
        ui.shape(Shape::Text { rect: area.take_top(44.0), text: "World Setup".into(), style: TextStyle::new(32.0, TEXT).bold().shadowed() });
        ui.shape(Shape::Text { rect: area.take_top(40.0), text: "What every new world starts with. Each world can change its own settings later. Default packs are set on the Mods page.".into(), style: TextStyle::new(14.0, MUTED) });
        if form.values.is_empty() {
            ui.shape(Shape::Text { rect: area.take_top(32.0), text: "Reading…".into(), style: TextStyle::new(16.0, MUTED) });
            return;
        }
        for (key, value) in form.values.clone() {
            ui.shape(Shape::Text { rect: area.take_top(26.0), text: label(&key).into(), style: TextStyle::new(15.0, TEXT) });
            let row = area.take_top(ROW);
            let options = choices(&key);
            if options.is_empty() {
                if let Some((_, edit)) = form.fields.iter_mut().find(|(k, _)| *k == key) {
                    field(ui, &format!("setup:{key}"), Rect::new(row.x, row.y + 4.0, 160.0, 40.0), edit, "");
                    let typed = edit.text.trim().to_string();
                    if typed != value && button(ui, &format!("setup:save:{key}"), Rect::new(row.x + 172.0, row.y + 4.0, 100.0, 40.0), "Save", ButtonKind::Gold, !typed.is_empty()) {
                        save = Some(vec![(key.clone(), typed)]);
                    }
                }
                continue;
            }
            let mut x = row.x;
            for (word, shown) in options {
                let w = (ui.measure.text(shown, &ButtonKind::Stone.label()).w + 32.0).max(110.0);
                let kind = if value == *word { ButtonKind::Gold } else { ButtonKind::Stone };
                if button(ui, &format!("setup:{key}:{word}"), Rect::new(x, row.y + 4.0, w, 40.0), shown, kind, true) && value != *word {
                    save = Some(vec![(key.clone(), word.to_string())]);
                }
                x += w + 8.0;
            }
        }
    });
    save
}

#[derive(Clone, Debug, PartialEq)]
pub struct ModpackRow {
    pub name: String,
    pub packs: Vec<String>,
}

pub fn read_modpacks(data: &Json) -> Vec<ModpackRow> {
    match data.get("modpacks") {
        Some(Json::Arr(items)) => items
            .iter()
            .filter_map(|m| {
                let packs = match m.get("packs") {
                    Some(Json::Arr(p)) => p.iter().filter_map(Json::str).map(String::from).collect(),
                    _ => Vec::new(),
                };
                Some(ModpackRow { name: m.get("name")?.str()?.to_string(), packs })
            })
            .collect(),
        _ => Vec::new(),
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum ModpackAction {
    FromWorld,
    Import,
    AddToWorld(String),
    Export(String),
    Delete(String),
}

pub fn modpacks_page(ui: &mut Ui, area: Rect, list: Option<&Result<Vec<ModpackRow>, String>>) -> Vec<ModpackAction> {
    let mut actions = Vec::new();
    let rows: Vec<ModpackRow> = match list {
        Some(Ok(rows)) => rows.clone(),
        _ => Vec::new(),
    };
    let content_h = 44.0 + 40.0 + 56.0 + rows.len().max(1) as f32 * 80.0 + 40.0;
    scroll(ui, "page:modpacks", area, content_h, |ui, mut area| {
        ui.shape(Shape::Text { rect: area.take_top(44.0), text: "Modpacks".into(), style: TextStyle::new(32.0, TEXT).bold().shadowed() });
        ui.shape(Shape::Text { rect: area.take_top(40.0), text: "A named set of packs in order, added to a world at once.".into(), style: TextStyle::new(14.0, MUTED) });
        let bar = area.take_top(56.0);
        if button(ui, "modpacks:from", Rect::new(bar.x, bar.y + 6.0, 220.0, 40.0), "New from a world…", ButtonKind::Gold, true) {
            actions.push(ModpackAction::FromWorld);
        }
        if button(ui, "modpacks:import", Rect::new(bar.x + 232.0, bar.y + 6.0, 180.0, 40.0), "Import file…", ButtonKind::Stone, true) {
            actions.push(ModpackAction::Import);
        }
        match list {
            None => ui.shape(Shape::Text { rect: area.take_top(32.0), text: "Reading…".into(), style: TextStyle::new(16.0, MUTED) }),
            Some(Err(why)) => ui.shape(Shape::Text { rect: area.take_top(32.0), text: format!("Could not read the modpacks: {why}"), style: TextStyle::new(14.0, PROBLEM) }),
            Some(Ok(_)) if rows.is_empty() => ui.shape(Shape::Text { rect: area.take_top(32.0), text: "No modpacks yet. Make one from a world that has packs.".into(), style: TextStyle::new(16.0, MUTED) }),
            Some(Ok(_)) => {}
        }
        for row in rows {
            let slot = area.take_top(80.0);
            let panel = Rect::new(slot.x, slot.y, slot.w, 72.0);
            ui.shape(Shape::Panel { rect: panel });
            let mut inner = Rect::new(panel.x + 14.0, panel.y + 6.0, panel.w - 22.0, 60.0);
            let y = panel.y + 16.0;
            let delete = inner.take_right(100.0);
            inner.take_right(8.0);
            let export = inner.take_right(110.0);
            inner.take_right(8.0);
            let add = inner.take_right(150.0);
            inner.take_right(12.0);
            ui.shape(Shape::Text { rect: Rect::new(inner.x, inner.y, inner.w, 26.0), text: row.name.clone(), style: TextStyle::new(17.0, TEXT).bold() });
            ui.shape(Shape::Text { rect: Rect::new(inner.x, inner.y + 28.0, inner.w, 24.0), text: row.packs.join(", "), style: TextStyle::new(13.0, MUTED) });
            if button(ui, &format!("modpacks:add:{}", row.name), Rect::new(add.x, y, add.w, 40.0), "Add to world…", ButtonKind::Stone, true) {
                actions.push(ModpackAction::AddToWorld(row.name.clone()));
            }
            if button(ui, &format!("modpacks:export:{}", row.name), Rect::new(export.x, y, export.w, 40.0), "Export…", ButtonKind::Stone, true) {
                actions.push(ModpackAction::Export(row.name.clone()));
            }
            if button(ui, &format!("modpacks:delete:{}", row.name), Rect::new(delete.x, y, delete.w, 40.0), "Delete…", ButtonKind::Danger, true) {
                actions.push(ModpackAction::Delete(row.name.clone()));
            }
        }
    });
    actions
}
