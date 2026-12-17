//! The Browse page: every Bedrock section of CurseForge, best first, installed with one button.

use crate::engine::api::{Reply, Request};
use crate::json::Json;
use crate::ui::ctx::Ui;
use crate::ui::draw::{Shape, TextStyle};
use crate::ui::edit::TextEdit;
use crate::ui::geom::Rect;
use crate::ui::theme::{Color, GOLD, MUTED, PROBLEM, TEXT};
use crate::ui::widgets::{ButtonKind, button, field, scroll};

const SORTS: [(&str, &str); 6] = [("popular", "Popular"), ("downloads", "Most downloaded"), ("rating", "Most liked"), ("updated", "Updated"), ("newest", "Newest"), ("name", "A-Z")];
const CHIP_H: f32 = 36.0;
const CHIP_GAP: f32 = 8.0;
const ROW: f32 = 84.0;
const KEY_PAGE: &str = "https://console.curseforge.com/";

#[derive(Clone, Debug, PartialEq)]
struct Item {
    id: String,
    name: String,
    summary: String,
    downloads: String,
    likes: String,
    author: String,
    updated: String,
    icon: Option<String>,
}

#[derive(Debug, Default)]
enum Shown {
    /// Nothing asked yet: the next frame asks.
    #[default]
    Unasked,
    Searching,
    NeedKey,
    Items(Vec<Item>),
    Failed(String),
}

#[derive(Debug)]
pub struct Browse {
    /// The CurseForge class id that is shown; empty until the first answer names one.
    kind: String,
    /// Every section CurseForge has for Bedrock: (id, name).
    classes: Vec<(String, String)>,
    /// The categories of the shown section; the chosen one is `category`, empty for all.
    categories: Vec<(String, String)>,
    category: String,
    sort: &'static str,
    query: TextEdit,
    /// The words of the search that is shown.
    searched: String,
    page: u32,
    key: TextEdit,
    shown: Shown,
    saving: bool,
    installing: Option<String>,
    said: Option<(String, bool)>,
    /// The world that gets what is installed; maps become worlds of their own.
    target: String,
}

impl Default for Browse {
    fn default() -> Browse {
        Browse { kind: String::new(), classes: Vec::new(), categories: Vec::new(), category: String::new(), sort: "popular", query: TextEdit::default(), searched: String::new(), page: 0, key: TextEdit::default(), shown: Shown::Unasked, saving: false, installing: None, said: None, target: String::new() }
    }
}

pub enum BrowseEffect {
    Send(Request),
    Open(String),
}

/// 1234567 as 1.2M, so big numbers read at a glance.
fn short(number: &str) -> String {
    let Ok(n) = number.parse::<f64>() else { return number.to_string() };
    if n >= 1e6 {
        format!("{:.1}M", n / 1e6)
    } else if n >= 1e3 {
        format!("{:.1}K", n / 1e3)
    } else {
        format!("{n}")
    }
}

/// Lays buttons in rows that wrap at `width`; gives each one's rect, and the height used.
fn chips(ui: &Ui, x: f32, y: f32, width: f32, labels: &[&str]) -> (Vec<Rect>, f32) {
    let (mut cx, mut cy, mut rects) = (x, y, Vec::new());
    for label in labels {
        let w = ui.measure.text(label, &ButtonKind::Stone.label()).w + 32.0;
        if cx > x && cx + w > x + width {
            cx = x;
            cy += CHIP_H + CHIP_GAP;
        }
        rects.push(Rect::new(cx, cy, w, CHIP_H));
        cx += w + CHIP_GAP;
    }
    let used = if labels.is_empty() { 0.0 } else { cy - y + CHIP_H + CHIP_GAP };
    (rects, used)
}

/// The sections shown: what a server can use. Script mods are mods, so they are found in Mods;
/// shaders and skins only work on a player's own game.
fn shown_section(friendly: &str) -> bool {
    matches!(friendly, "Mods" | "Maps" | "Texture Packs")
}

/// CurseForge's section names, said the way a player knows them.
fn friendly(name: &str) -> String {
    let plain = name.to_ascii_lowercase().replace(['-', ' '], "");
    if plain.contains("addon") {
        "Mods".into()
    } else if plain.contains("map") || plain.contains("world") {
        "Maps".into()
    } else if plain.contains("texture") || plain.contains("resource") {
        "Texture Packs".into()
    } else if plain.contains("script") {
        "Script Mods".into()
    } else if plain.contains("shader") {
        "Shaders".into()
    } else {
        name.to_string()
    }
}

fn words(ui: &mut Ui, rect: Rect, text: &str, size: f32, color: Color) {
    ui.shape(Shape::Text { rect, text: text.to_string(), style: TextStyle::new(size, color) });
}

impl Browse {
    /// Opens Browse to add things to world `id`.
    pub fn set_world(&mut self, id: &str) {
        self.target = id.to_string();
        self.said = None;
    }

    fn search(&mut self) -> Request {
        self.shown = Shown::Searching;
        Request::StoreSearch { kind: self.kind.clone(), query: self.searched.clone(), page: self.page, sort: self.sort.to_string(), category: self.category.clone() }
    }

    /// Maps become worlds; everything else goes to the library as packs.
    fn install_kind(&self) -> &'static str {
        let name = self.classes.iter().find(|(id, _)| *id == self.kind).map(|(_, name)| name.to_ascii_lowercase()).unwrap_or_default();
        if name.contains("map") || name.contains("world") { "maps" } else { "packs" }
    }

    /// Takes the answers to this page's requests. A link to open comes back.
    pub fn reply(&mut self, asked: &Request, reply: &Reply) -> Option<String> {
        match asked {
            Request::StoreSearch { kind, query, page, sort, category } => {
                // An answer to a search the person has already left is dropped.
                if *kind != self.kind || *query != self.searched || *page != self.page || sort != self.sort || *category != self.category {
                    return None;
                }
                let pairs = |key: &str| match reply.data.get(key) {
                    Some(Json::Arr(list)) => list.iter().map(|p| (p.get("id").and_then(Json::str).unwrap_or_default().to_string(), p.get("name").and_then(Json::str).unwrap_or_default().to_string())).collect(),
                    _ => Vec::new(),
                };
                if reply.ok && reply.data.get("configured").and_then(Json::bool) == Some(true) {
                    self.classes = pairs("classes");
                    self.classes.retain(|(_, name)| shown_section(&friendly(name)));
                    self.categories = pairs("categories");
                    if let Some(class) = reply.data.get("class").and_then(Json::str) {
                        self.kind = class.to_string();
                    }
                }
                self.shown = if !reply.ok {
                    Shown::Failed(reply.message.clone())
                } else if reply.data.get("configured").and_then(Json::bool) == Some(false) {
                    Shown::NeedKey
                } else {
                    let text = |item: &Json, key: &str| item.get(key).and_then(Json::str).unwrap_or_default().to_string();
                    let items = match reply.data.get("items") {
                        Some(Json::Arr(items)) => items
                            .iter()
                            .map(|i| Item {
                                id: text(i, "id"),
                                name: text(i, "name"),
                                summary: text(i, "summary"),
                                downloads: text(i, "downloads"),
                                likes: text(i, "likes"),
                                author: text(i, "author"),
                                updated: text(i, "updated"),
                                icon: i.get("icon").and_then(Json::str).map(String::from),
                            })
                            .collect(),
                        _ => Vec::new(),
                    };
                    Shown::Items(items)
                };
            }
            Request::StoreKey(_) => {
                self.saving = false;
                self.said = Some((reply.message.clone(), reply.ok));
                if reply.ok {
                    self.key = TextEdit::default();
                    self.shown = Shown::Unasked;
                }
            }
            Request::StoreInstall { .. } => {
                self.installing = None;
                self.said = Some((reply.message.clone(), reply.ok));
                if reply.ok {
                    return reply.data.get("open").and_then(Json::str).map(String::from);
                }
            }
            _ => {}
        }
        None
    }

    /// `worlds` are (id, name) of every world, for the "Add to" choice.
    pub fn page(&mut self, ui: &mut Ui, area: Rect, worlds: &[(String, String)]) -> Vec<BrowseEffect> {
        let mut out = Vec::new();
        if !worlds.iter().any(|(id, _)| *id == self.target) {
            self.target = worlds.first().map(|(id, _)| id.clone()).unwrap_or_default();
        }
        let maps = self.install_kind() == "maps";
        let world_names: Vec<&str> = worlds.iter().map(|(_, name)| name.as_str()).collect();
        if matches!(self.shown, Shown::Unasked) {
            out.push(BrowseEffect::Send(self.search()));
        }
        let rows = match &self.shown {
            Shown::Items(items) => items.clone(),
            _ => Vec::new(),
        };
        let wide = area.w - 24.0;
        let class_names: Vec<String> = self.classes.iter().map(|(_, name)| friendly(name)).collect();
        let class_labels: Vec<&str> = class_names.iter().map(String::as_str).collect();
        let sort_labels: Vec<&str> = SORTS.iter().map(|(_, label)| *label).collect();
        let category_names: Vec<String> = std::iter::once("All".to_string()).chain(self.categories.iter().map(|(_, name)| name.clone())).collect();
        let category_labels: Vec<&str> = category_names.iter().map(String::as_str).collect();
        let filters_h = chips(ui, 0.0, 0.0, wide, &class_labels).1 + 12.0 + chips(ui, 0.0, 0.0, wide, &sort_labels).1 + chips(ui, 0.0, 0.0, wide, &category_labels).1;
        let target_h = if maps { 30.0 } else { 30.0 + chips(ui, 0.0, 0.0, wide, &world_names).1 };
        let content_h = 44.0 + 40.0 + target_h + filters_h + 56.0 + 40.0 + 320.0_f32.max(rows.len() as f32 * (ROW + 8.0) + 80.0);
        scroll(ui, "page:browse", area, content_h, |ui, mut area| {
            ui.shape(Shape::Text { rect: area.take_top(44.0), text: "Browse".into(), style: TextStyle::new(32.0, TEXT).bold().shadowed() });
            if let Some((message, ok)) = &self.said {
                words(ui, area.take_top(40.0), message, 14.0, if *ok { GOLD } else { PROBLEM });
            }
            if matches!(self.shown, Shown::NeedKey) {
                words(ui, area.take_top(32.0), "Downloads come from CurseForge. It needs a free key, once:", 16.0, TEXT);
                words(ui, area.take_top(26.0), "1. Press Get a key and sign in on their site.", 15.0, MUTED);
                words(ui, area.take_top(26.0), "2. Ask for an API key there. When they give it to you, copy it.", 15.0, MUTED);
                words(ui, area.take_top(26.0), "3. Paste it below and press Save.", 15.0, MUTED);
                area.take_top(10.0);
                let row = area.take_top(56.0);
                if button(ui, "browse:get-key", Rect::new(row.x, row.y, 160.0, 40.0), "Get a key", ButtonKind::Stone, true) {
                    out.push(BrowseEffect::Open(KEY_PAGE.into()));
                }
                let row = area.take_top(56.0);
                field(ui, "browse:key", Rect::new(row.x, row.y, (row.w - 132.0).min(520.0), 40.0), &mut self.key, "Paste the key here");
                let key = self.key.text.trim().to_string();
                let label = if self.saving { "Checking…" } else { "Save" };
                if button(ui, "browse:save-key", Rect::new(row.x + (row.w - 132.0).min(520.0) + 12.0, row.y, 120.0, 40.0), label, ButtonKind::Gold, !self.saving && !key.is_empty()) {
                    self.saving = true;
                    self.said = None;
                    out.push(BrowseEffect::Send(Request::StoreKey(Some(key))));
                }
                return;
            }
            // Sections, then the order, then the categories of the section: like a launcher's filters.
            let (rects, used) = chips(ui, area.x, area.y, wide, &class_labels);
            area.take_top(used + 12.0);
            let classes: Vec<(String, String)> = self.classes.iter().map(|(id, _)| id.clone()).zip(class_names.iter().cloned()).collect();
            for ((id, name), rect) in classes.iter().zip(rects) {
                let look = if *id == self.kind { ButtonKind::Gold } else { ButtonKind::Stone };
                if button(ui, &format!("browse:kind:{id}"), rect, name, look, true) && *id != self.kind {
                    self.kind = id.clone();
                    self.category.clear();
                    self.page = 0;
                    out.push(BrowseEffect::Send(self.search()));
                }
            }
            // The search looks inside the section that is open.
            let section = classes.iter().find(|(id, _)| *id == self.kind).map_or("this section", |(_, name)| name.as_str());
            let bar = area.take_top(56.0);
            let box_w = (bar.w - 290.0).clamp(160.0, 460.0);
            field(ui, "browse:query", Rect::new(bar.x, bar.y + 6.0, box_w, 40.0), &mut self.query, &format!("Search in {section}"));
            if button(ui, "browse:search", Rect::new(bar.x + box_w + 12.0, bar.y + 6.0, 120.0, 40.0), "Search", ButtonKind::Gold, true) {
                self.searched = self.query.text.trim().to_string();
                self.page = 0;
                self.said = None;
                out.push(BrowseEffect::Send(self.search()));
            }
            if button(ui, "browse:forget-key", Rect::new(bar.x + box_w + 144.0, bar.y + 6.0, 140.0, 40.0), "Remove key", ButtonKind::Stone, true) {
                out.push(BrowseEffect::Send(Request::StoreKey(None)));
            }
            let (rects, used) = chips(ui, area.x, area.y, wide, &sort_labels);
            area.take_top(used);
            for ((sort, label), rect) in SORTS.iter().zip(rects) {
                let look = if *sort == self.sort { ButtonKind::Gold } else { ButtonKind::Stone };
                if button(ui, &format!("browse:sort:{sort}"), rect, label, look, true) && *sort != self.sort {
                    self.sort = sort;
                    self.page = 0;
                    out.push(BrowseEffect::Send(self.search()));
                }
            }
            let (rects, used) = chips(ui, area.x, area.y, wide, &category_labels);
            area.take_top(used);
            let mut choices = vec![(String::new(), "All".to_string())];
            choices.extend(self.categories.iter().cloned());
            for ((id, name), rect) in choices.iter().zip(rects) {
                let look = if *id == self.category { ButtonKind::Gold } else { ButtonKind::Stone };
                if button(ui, &format!("browse:cat:{id}"), rect, name, look, true) && *id != self.category {
                    self.category = id.clone();
                    self.page = 0;
                    out.push(BrowseEffect::Send(self.search()));
                }
            }
            // Where it goes: maps make a world of their own; the rest go into the chosen world.
            if maps {
                words(ui, area.take_top(30.0), "A map becomes a new world of its own.", 14.0, MUTED);
            } else if worlds.is_empty() {
                words(ui, area.take_top(30.0), "Make a world first, then add mods to it.", 14.0, PROBLEM);
            } else {
                words(ui, area.take_top(30.0), "Add to world:", 14.0, MUTED);
                let (rects, used) = chips(ui, area.x, area.y, wide, &world_names);
                area.take_top(used);
                for ((id, name), rect) in worlds.iter().zip(rects) {
                    let look = if *id == self.target { ButtonKind::Gold } else { ButtonKind::Stone };
                    if button(ui, &format!("browse:world:{id}"), rect, name, look, self.installing.is_none()) {
                        self.target = id.clone();
                    }
                }
            }
            area.take_top(8.0);
            match &self.shown {
                Shown::Unasked | Shown::Searching => words(ui, area.take_top(32.0), "Searching…", 16.0, MUTED),
                Shown::Failed(why) => words(ui, area.take_top(40.0), why, 14.0, PROBLEM),
                Shown::Items(items) if items.is_empty() => words(ui, area.take_top(32.0), "Nothing found. Try other words.", 16.0, MUTED),
                _ => {}
            }
            for item in &rows {
                let slot = area.take_top(ROW + 8.0);
                let panel = Rect::new(slot.x, slot.y, slot.w, ROW);
                ui.shape(Shape::Panel { rect: panel });
                if let Some(path) = &item.icon {
                    ui.shape(Shape::Image { rect: Rect::new(panel.x + 10.0, panel.y + 10.0, 64.0, 64.0), path: path.into() });
                }
                let left = panel.x + 88.0;
                let w = (panel.w - 88.0 - 142.0).max(60.0);
                ui.shape(Shape::Text { rect: Rect::new(left, panel.y + 6.0, w, 26.0), text: item.name.clone(), style: TextStyle::new(17.0, TEXT).bold() });
                words(ui, Rect::new(left, panel.y + 32.0, w, 22.0), &item.summary, 13.0, MUTED);
                let mut facts = format!("{} downloads  ·  {} likes", short(&item.downloads), short(&item.likes));
                if !item.author.is_empty() {
                    facts.push_str(&format!("  ·  by {}", item.author));
                }
                if !item.updated.is_empty() {
                    facts.push_str(&format!("  ·  updated {}", item.updated));
                }
                words(ui, Rect::new(left, panel.y + 55.0, w, 22.0), &facts, 12.0, MUTED);
                let busy = self.installing.as_deref();
                let label = match (busy == Some(item.id.as_str()), maps) {
                    (true, _) => "Checking…",
                    (false, true) => "Add as world",
                    (false, false) => "Add",
                };
                let ready = busy.is_none() && (maps || !self.target.is_empty());
                if button(ui, &format!("browse:install:{}", item.id), Rect::new(panel.x + panel.w - 132.0, panel.y + 22.0, 120.0, 40.0), label, ButtonKind::Gold, ready) {
                    self.installing = Some(item.id.clone());
                    self.said = Some(("Downloading, checking and test-loading it on a hidden copy of the world. This takes about a minute…".into(), true));
                    let world = if maps { String::new() } else { self.target.clone() };
                    out.push(BrowseEffect::Send(Request::StoreInstall { kind: self.install_kind().to_string(), id: item.id.clone(), world }));
                }
            }
            let pager = area.take_top(56.0);
            if self.page > 0 && button(ui, "browse:prev", Rect::new(pager.x, pager.y + 6.0, 130.0, 40.0), "Previous", ButtonKind::Stone, true) {
                self.page -= 1;
                out.push(BrowseEffect::Send(self.search()));
            }
            if rows.len() >= 20 && button(ui, "browse:next", Rect::new(pager.x + 142.0, pager.y + 6.0, 130.0, 40.0), "Next", ButtonKind::Stone, true) {
                self.page += 1;
                out.push(BrowseEffect::Send(self.search()));
            }
        });
        out
    }
}
