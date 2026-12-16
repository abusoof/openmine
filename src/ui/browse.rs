//! The Browse page: maps, add-ons and texture packs from CurseForge, installed with one button.

use crate::engine::api::{Reply, Request};
use crate::json::Json;
use crate::ui::ctx::Ui;
use crate::ui::draw::{Shape, TextStyle};
use crate::ui::edit::TextEdit;
use crate::ui::geom::Rect;
use crate::ui::theme::{Color, GOLD, MUTED, PROBLEM, TEXT};
use crate::ui::widgets::{ButtonKind, button, field, scroll};

const KINDS: [(&str, &str); 3] = [("maps", "Maps"), ("addons", "Add-ons"), ("textures", "Texture Packs")];
const ROW: f32 = 84.0;
const KEY_PAGE: &str = "https://console.curseforge.com/";

#[derive(Clone, Debug, PartialEq)]
struct Item {
    id: String,
    name: String,
    summary: String,
    downloads: String,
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
    kind: &'static str,
    query: TextEdit,
    /// The words of the search that is shown.
    searched: String,
    page: u32,
    key: TextEdit,
    shown: Shown,
    saving: bool,
    installing: Option<String>,
    said: Option<(String, bool)>,
}

impl Default for Browse {
    fn default() -> Browse {
        Browse { kind: "maps", query: TextEdit::default(), searched: String::new(), page: 0, key: TextEdit::default(), shown: Shown::Unasked, saving: false, installing: None, said: None }
    }
}

pub enum BrowseEffect {
    Send(Request),
    Open(String),
}

fn words(ui: &mut Ui, rect: Rect, text: &str, size: f32, color: Color) {
    ui.shape(Shape::Text { rect, text: text.to_string(), style: TextStyle::new(size, color) });
}

impl Browse {
    fn search(&mut self) -> Request {
        self.shown = Shown::Searching;
        Request::StoreSearch { kind: self.kind.to_string(), query: self.searched.clone(), page: self.page }
    }

    /// Takes the answers to this page's requests. A link to open comes back.
    pub fn reply(&mut self, asked: &Request, reply: &Reply) -> Option<String> {
        match asked {
            Request::StoreSearch { kind, query, page } => {
                // An answer to a search the person has already left is dropped.
                if *kind != self.kind || *query != self.searched || *page != self.page {
                    return None;
                }
                self.shown = if !reply.ok {
                    Shown::Failed(reply.message.clone())
                } else if reply.data.get("configured").and_then(Json::bool) == Some(false) {
                    Shown::NeedKey
                } else {
                    let text = |item: &Json, key: &str| item.get(key).and_then(Json::str).unwrap_or_default().to_string();
                    let items = match reply.data.get("items") {
                        Some(Json::Arr(items)) => items.iter().map(|i| Item { id: text(i, "id"), name: text(i, "name"), summary: text(i, "summary"), downloads: text(i, "downloads"), icon: i.get("icon").and_then(Json::str).map(String::from) }).collect(),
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

    pub fn page(&mut self, ui: &mut Ui, area: Rect) -> Vec<BrowseEffect> {
        let mut out = Vec::new();
        if matches!(self.shown, Shown::Unasked) {
            out.push(BrowseEffect::Send(self.search()));
        }
        let rows = match &self.shown {
            Shown::Items(items) => items.clone(),
            _ => Vec::new(),
        };
        let content_h = 44.0 + 56.0 + 56.0 + 40.0 + 320.0_f32.max(rows.len() as f32 * (ROW + 8.0) + 80.0);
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
            let tabs = area.take_top(56.0);
            let mut x = tabs.x;
            for (kind, label) in KINDS {
                let w = ui.measure.text(label, &ButtonKind::Stone.label()).w + 40.0;
                let look = if kind == self.kind { ButtonKind::Gold } else { ButtonKind::Stone };
                if button(ui, &format!("browse:kind:{kind}"), Rect::new(x, tabs.y + 6.0, w, 40.0), label, look, true) && kind != self.kind {
                    self.kind = kind;
                    self.page = 0;
                    out.push(BrowseEffect::Send(self.search()));
                }
                x += w + 8.0;
            }
            let bar = area.take_top(56.0);
            let wide = (bar.w - 290.0).clamp(160.0, 460.0);
            field(ui, "browse:query", Rect::new(bar.x, bar.y + 6.0, wide, 40.0), &mut self.query, "Search, for example: oneblock");
            if button(ui, "browse:search", Rect::new(bar.x + wide + 12.0, bar.y + 6.0, 120.0, 40.0), "Search", ButtonKind::Gold, true) {
                self.searched = self.query.text.trim().to_string();
                self.page = 0;
                self.said = None;
                out.push(BrowseEffect::Send(self.search()));
            }
            if button(ui, "browse:forget-key", Rect::new(bar.x + wide + 144.0, bar.y + 6.0, 140.0, 40.0), "Remove key", ButtonKind::Stone, true) {
                out.push(BrowseEffect::Send(Request::StoreKey(None)));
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
                words(ui, Rect::new(left, panel.y + 55.0, w, 22.0), &format!("{} downloads", item.downloads), 12.0, MUTED);
                let busy = self.installing.as_deref();
                let label = if busy == Some(item.id.as_str()) { "Installing…" } else { "Install" };
                if button(ui, &format!("browse:install:{}", item.id), Rect::new(panel.x + panel.w - 132.0, panel.y + 22.0, 120.0, 40.0), label, ButtonKind::Gold, busy.is_none()) {
                    self.installing = Some(item.id.clone());
                    self.said = None;
                    out.push(BrowseEffect::Send(Request::StoreInstall { kind: self.kind.to_string(), id: item.id.clone() }));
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
