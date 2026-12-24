//! The mod and map browser: CurseForge, searched through the engine.

use super::pictures::Spot;
use super::tasks::{sleep, spawn};
use super::words::{count, flag, list, number, plain, text};
use super::{Ui, change_row, fill, on, shown, view, words};
use oc24::engine::Request;
use oc24::json::Json;
use oc24::win::pick::PickKind;
use slint::{ComponentHandle, Image, VecModel};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

/// CurseForge's words for the orders in the list, which starts with Popular.
const SORTS: [&str; 4] = ["popular", "downloads", "updated", "newest"];
/// A page can hold less than this of one section; then the next pages are asked for too.
const ENOUGH: usize = 12;
const PAGES: u32 = 4;

/// A mod or map at CurseForge.
struct Item {
    id: String,
    name: String,
    tag: String,
    line: String,
    summary: String,
    icon: String,
}

impl Item {
    fn from_json(data: &Json) -> Item {
        let author = words::some_text(data, "author").unwrap_or_else(|| "unknown".to_string());
        Item {
            id: data.get("id").map(plain).unwrap_or_default(),
            name: text(data, "name"),
            tag: text(data, "tag"),
            line: format!("by {author} · {} downloads · updated {}", count(number(data, "downloads")), text(data, "updated")),
            summary: text(data, "summary"),
            icon: text(data, "icon"),
        }
    }
}

#[derive(Default)]
pub struct Browser {
    open: Cell<bool>,
    /// The world that gets the mods; `None` while it shows maps, which become worlds.
    world: RefCell<Option<String>>,
    /// What it shows: mod, texture, shader or map.
    kind: RefCell<String>,
    query: RefCell<String>,
    page: Cell<u32>,
    items: RefCell<Vec<Item>>,
    rows: Rc<VecModel<view::ResultView>>,
    /// Counts the searches. An older one's answer is not shown.
    searches: Cell<u32>,
    /// Counts the letters typed: it searches when the typing stops.
    typed: Cell<u32>,
}

impl Ui {
    pub fn connect_browser(&self) {
        let ui = self;
        let page = ui.window.global::<view::Browser>();
        page.set_results(shown(&ui.browser.rows));
        on!(ui, async page.on_typed() => ui.typed().await);
        on!(ui, page.on_pick_kind(kind) => if *ui.browser.kind.borrow() != kind.as_str() {
            ui.window.global::<view::Browser>().set_kind(kind.clone());
            *ui.browser.kind.borrow_mut() = kind.into();
            ui.search(false);
        });
        on!(ui, page.on_pick_sort(index) => {
            ui.window.global::<view::Browser>().set_sort(index);
            ui.search(false);
        });
        on!(ui, page.on_show_more() => {
            ui.browser.page.update(|page| page + 1);
            ui.search(true);
        });
        on!(ui, page.on_add(id, name) => {
            let world = ui.browser.world.borrow().clone();
            let kind = if world.is_some() { ui.browser.kind.borrow().clone() } else { "maps".to_string() };
            let world = world.unwrap_or_default();
            ui.queue_install(&world, &name, Request::StoreInstall { kind, id: id.into(), world: world.clone() });
        });
        on!(ui, async page.on_file() => {
            let Some(world) = ui.browser.world.borrow().clone() else { return };
            let Some(path) = ui.choose(PickKind::Pack, "Choose a mod file").await else { return };
            ui.add_mod_file(&world, &path);
            ui.say(&format!("Adding {}. You can keep looking.", words::stem(&path)));
        });
        on!(ui, async page.on_save_key() => {
            let key = ui.window.global::<view::Browser>().get_key().trim().to_string();
            if !key.is_empty() && ui.busy("save key", ui.call(Request::StoreKey(Some(key)))).await.is_some() {
                ui.window.global::<view::Browser>().set_key(Default::default());
                ui.search(false);
            }
        });
    }

    /// Opens the browser: mods for this world, or maps for `None`.
    pub fn open_browser(&self, world: Option<String>) {
        self.open_sheet(view::Sheet::Browser);
        let page = self.window.global::<view::Browser>();
        let heading = match &world {
            None => "Download a map".to_string(),
            Some(id) => format!("Add mods to {}", self.world(id).map_or_else(|| "the world".to_string(), |w| w.name)),
        };
        let kind = if world.is_some() { "mod" } else { "map" };
        page.set_heading(heading.into());
        page.set_maps(world.is_none());
        page.set_kind(kind.into());
        page.set_query(Default::default());
        page.set_sort(0);
        page.set_key(Default::default());
        page.set_configured(true);
        *self.browser.world.borrow_mut() = world;
        *self.browser.kind.borrow_mut() = kind.to_string();
        self.browser.query.borrow_mut().clear();
        self.browser.open.set(true);
        self.search(false);
    }

    /// The browser is no longer what the window shows: an answer on its way comes too late.
    pub fn browser_closed(&self) {
        if self.browser.open.replace(false) {
            self.browser.searches.update(|count| count.wrapping_add(1));
            self.browser.typed.update(|count| count.wrapping_add(1));
            self.browser.items.borrow_mut().clear();
            fill(&self.browser.rows, Vec::new());
            self.pictures.forget(Spot::Result);
        }
    }

    async fn typed(&self) {
        let typed = self.browser.typed.get().wrapping_add(1);
        self.browser.typed.set(typed);
        sleep(400).await;
        if self.browser.typed.get() == typed {
            *self.browser.query.borrow_mut() = self.window.global::<view::Browser>().get_query().trim().to_string();
            self.search(false);
        }
    }

    /// Asks for the first page, or for the page after the ones on the screen.
    fn search(&self, more: bool) {
        let search = self.browser.searches.get().wrapping_add(1);
        self.browser.searches.set(search);
        let page = self.window.global::<view::Browser>();
        page.set_loading(true);
        page.set_error(Default::default());
        if !more {
            self.browser.page.set(0);
            self.browser.items.borrow_mut().clear();
            page.set_visit(page.get_visit().wrapping_add(1));
        }
        self.show_results();
        let ui = self.clone();
        spawn(async move {
            let result = ui.look_for(search).await;
            if ui.browser.searches.get() != search {
                return;
            }
            let page = ui.window.global::<view::Browser>();
            if let Err(words) = result {
                page.set_error(words.into());
            }
            page.set_loading(false);
        });
    }

    /// Part of a page can belong to other sections, so this looks a few pages far, until there is
    /// enough to see.
    async fn look_for(&self, search: u32) -> Result<(), String> {
        let page = self.window.global::<view::Browser>();
        let before = self.browser.items.borrow().len();
        for _ in 0..PAGES {
            let request = Request::StoreSearch {
                section: self.browser.kind.borrow().clone(),
                query: self.browser.query.borrow().clone(),
                page: self.browser.page.get(),
                sort: SORTS.get(page.get_sort() as usize).unwrap_or(&SORTS[0]).to_string(),
            };
            let reply = self.call(request).await?;
            if self.browser.searches.get() != search {
                return Ok(());
            }
            page.set_configured(reply.data.get("configured").and_then(Json::bool).unwrap_or(true));
            page.set_more(flag(&reply.data, "more"));
            let found = {
                let mut items = self.browser.items.borrow_mut();
                for item in list(&reply.data, "items").iter().map(Item::from_json) {
                    if !items.iter().any(|known| known.id == item.id) {
                        items.push(item);
                    }
                }
                items.len() - before
            };
            self.show_results();
            if found >= ENOUGH || !page.get_more() {
                break;
            }
            self.browser.page.update(|page| page + 1);
        }
        Ok(())
    }

    fn show_results(&self) {
        let world = self.browser.world.borrow().clone().unwrap_or_default();
        let rows = self.browser.items.borrow().iter().map(|item| self.result_view(item, &world)).collect();
        fill(&self.browser.rows, rows);
        let query = self.browser.query.borrow();
        let nothing = if query.is_empty() { "Nothing found.".to_string() } else { format!("Nothing found for “{query}”.") };
        self.window.global::<view::Browser>().set_nothing(nothing.into());
    }

    fn result_view(&self, item: &Item, world: &str) -> view::ResultView {
        let picture = if item.icon.is_empty() {
            Image::default()
        } else {
            let id = item.id.clone();
            self.picture(&item.icon, 0, Spot::Result, move |ui, image| {
                change_row(&ui.browser.rows, |row| row.id == id.as_str(), |row| row.picture = image);
            })
        };
        view::ResultView {
            id: item.id.as_str().into(),
            name: item.name.as_str().into(),
            tag: item.tag.as_str().into(),
            line: item.line.as_str().into(),
            summary: item.summary.as_str().into(),
            picture,
            has_picture: !item.icon.is_empty(),
            state: self.installs.state_of(&item.id, world).into(),
        }
    }

    /// The buttons beside the results follow what is being added.
    pub fn show_result_states(&self) {
        if self.browser.open.get() {
            self.show_results();
        }
    }
}
