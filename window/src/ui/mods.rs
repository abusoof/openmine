//! The Mods tab: what stands in the world, which of it wins, and the settings of one mod.

use super::pictures::Spot;
use super::sheets::Confirm;
use super::tasks::{sleep, spawn};
use super::words::{decimal, flag, list, number, plain, text, texts as words_of, word_list};
use super::{Tab, Ui, change_row, fill, on, shown, texts, view};
use oc24::engine::WorldAction;
use oc24::json::Json;
use slint::{ComponentHandle, Image, Model, ModelRc, VecModel};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

/// The sections of the tab: the engine's word, the name, and what they hold.
const SECTIONS: [(&str, &str, &str); 3] = [
    ("mod", "Mods", "Change the game itself: blocks, items, mobs and rules."),
    ("texture", "Textures", "Change only how things look."),
    ("shader", "Shaders", "Change only the light, sky, fog and water."),
];
/// The heights in a row of the list: its smallest content, the title, one more line, and what is
/// around them.
const ROW: (f32, f32, f32, f32) = (40.0, 20.3, 18.1, 22.0);
/// Between two rows.
const GAP: f32 = 8.0;

/// One mod of the open world: everything one install brought.
struct Mod {
    id: String,
    title: String,
    section: String,
    /// What is special about it in its section: "", light or texture.
    tag: String,
    /// Where it belongs in its section, from the top.
    rank: i64,
    on: bool,
    /// Its packs, with their versions.
    parts: Vec<String>,
    notes: Vec<String>,
    changes: Vec<String>,
    /// How many blocks of its own it brings.
    blocks: i64,
    looks: Vec<String>,
    settings: bool,
    covered: Vec<Cover>,
    /// Nothing of it shows any more.
    gone: bool,
    icon: String,
}

/// What a mod above hides of another one.
struct Cover {
    title: String,
    names: Vec<String>,
    /// People do not expect it.
    odd: bool,
}

impl Mod {
    fn from_json(data: &Json) -> Mod {
        let cover = |data: &Json| Cover { title: text(data, "title"), names: words_of(data, "names"), odd: flag(data, "odd") };
        Mod {
            id: text(data, "id"),
            title: text(data, "title"),
            section: text(data, "section"),
            tag: text(data, "tag"),
            rank: number(data, "rank"),
            on: flag(data, "on"),
            parts: words_of(data, "parts"),
            notes: words_of(data, "notes"),
            changes: words_of(data, "changes"),
            blocks: number(data, "blocks"),
            looks: words_of(data, "looks"),
            settings: flag(data, "settings"),
            covered: list(data, "covered").iter().map(cover).collect(),
            gone: flag(data, "gone"),
            icon: text(data, "icon"),
        }
    }

    /// `Turned off · Changes blocks and items · Look: Borderless Glass`.
    fn about(&self) -> String {
        let mut about = Vec::new();
        if !self.on {
            about.push("Turned off".to_string());
        }
        if !self.changes.is_empty() {
            about.push(format!("Changes {}", word_list(&self.changes)));
        }
        if !self.looks.is_empty() {
            about.push(format!("Look: {}", self.looks.join(", ")));
        }
        about.join(" · ")
    }

    /// What the mods above hide of this one, when that is worth knowing.
    fn cover_words(&self) -> String {
        let mut titles: Vec<String> = self.covered.iter().filter(|c| self.gone || c.odd).map(|c| c.title.clone()).collect();
        if titles.is_empty() {
            return String::new();
        }
        if titles.len() > 3 {
            let more = titles.len() - 2;
            titles.truncate(2);
            titles.push(format!("{more} more"));
        }
        format!("{} covered by {}", if self.gone { "Completely" } else { "Partly" }, word_list(&titles))
    }

    /// Its packs, and everything that hides something of it.
    fn tip(&self) -> String {
        let covers = self.covered.iter().map(|c| format!("{} covers: {}", c.title, c.names.join(", ")));
        self.parts.iter().cloned().chain(covers).collect::<Vec<_>>().join("\n")
    }
}

/// One section of the tab.
struct Section {
    /// Its place in `SECTIONS`.
    kind: usize,
    /// In the order of `rows`. That order stays while the mods move, so the window keeps each row
    /// and lets it glide to its new place.
    mods: Vec<Mod>,
    rows: Rc<VecModel<view::ModView>>,
    /// The places of `mods`, from the top down.
    order: Vec<usize>,
}

impl Section {
    /// Writes each row's place, and tells how high they stand together.
    fn place(&self, rows: &mut [view::ModView]) -> f32 {
        let mut y = 0.0;
        for (at, &row) in self.order.iter().enumerate() {
            let last = at + 1 == self.order.len();
            let row = &mut rows[row];
            (row.y, row.number, row.last) = (y, at as i32 + 1, last);
            y += row.height + if last { 0.0 } else { GAP };
        }
        y
    }

    /// Moves the rows to the places that `order` gives them.
    fn moved(&self) {
        let mut rows: Vec<_> = self.rows.iter().collect();
        self.place(&mut rows);
        fill(&self.rows, rows);
    }

    /// One mod stands above another that belongs higher, and hides something of it.
    fn is_mixed(&self) -> bool {
        self.order.windows(2).any(|pair| self.mods[pair[1]].rank < self.mods[pair[0]].rank)
            && self.mods.iter().any(|m| m.covered.iter().any(|c| c.odd))
    }

    fn view(&self, height: f32) -> view::SectionView {
        let (word, name, about) = SECTIONS[self.kind];
        let many = self.mods.len() > 1;
        view::SectionView {
            word: word.into(),
            name: name.into(),
            about: format!("{about}{}", if many { " The higher one wins." } else { "" }).into(),
            many,
            mixed: self.is_mixed(),
            height,
            mods: shown(&self.rows),
        }
    }
}

/// A mod that follows the pointer.
struct Drag {
    kind: usize,
    row: usize,
    /// The order before it was picked up.
    before: Vec<usize>,
}

/// The mod whose settings are open.
struct Opened {
    world: String,
    card: String,
    data: Json,
}

#[derive(Default)]
pub struct Mods {
    sections: RefCell<Vec<Section>>,
    views: Rc<VecModel<view::SectionView>>,
    dragged: RefCell<Option<Drag>>,
    /// News came while a mod was dragged.
    missed: Cell<bool>,
    /// The newest order that is not saved yet, and its world.
    next_order: RefCell<Option<(String, Vec<String>)>>,
    saving: Cell<bool>,
    /// Counts the changes of the order.
    orders: Cell<u32>,
    opened: RefCell<Option<Opened>>,
    looks: Rc<VecModel<view::LookView>>,
    items: Rc<VecModel<view::SetView>>,
}

impl Mods {
    /// The place in `sections` of the one with this word.
    fn section(&self, kind: &str) -> Option<usize> {
        self.sections.borrow().iter().position(|s| SECTIONS[s.kind].0 == kind)
    }

    /// The title of a mod, and how many blocks it brought.
    fn known(&self, card: &str) -> Option<(String, i64)> {
        let sections = self.sections.borrow();
        let found = sections.iter().flat_map(|s| &s.mods).find(|m| m.id == card);
        found.map(|m| (m.title.clone(), m.blocks))
    }

    /// Changes the row of one mod.
    fn change(&self, card: &str, change: impl Fn(&mut view::ModView)) {
        for section in self.sections.borrow().iter() {
            change_row(&section.rows, |row| row.id == card, &change);
        }
    }
}

impl Ui {
    pub fn connect_mods(&self) {
        let ui = self;
        let page = ui.window.global::<view::Mods>();
        page.set_sections(shown(&ui.mods.views));
        on!(ui, page.on_add() => {
            let world = ui.state.borrow().world.clone();
            ui.open_browser(Some(world));
        });
        on!(ui, page.on_move(kind, id, by) => ui.move_mod(&kind, &id, by));
        on!(ui, page.on_best_order(kind) => ui.best_order(&kind));
        on!(ui, page.on_drag_start(kind, id) => ui.drag_start(&kind, &id));
        on!(ui, page.on_drag_move(y) => ui.drag_move(y));
        on!(ui, page.on_drag_end() => ui.drag_end());
        on!(ui, async page.on_check(id) => ui.check_mod(&id).await);
        on!(ui, async page.on_switch(id, is_on) => ui.switch_mod(&id, is_on).await);
        on!(ui, async page.on_remove(id) => ui.remove_mod(&id).await);
        on!(ui, async page.on_open_settings(id) => ui.open_mod_settings(&id).await);
        let sheet = ui.window.global::<view::ModSettings>();
        sheet.set_looks(shown(&ui.mods.looks));
        sheet.set_items(shown(&ui.mods.items));
        on!(ui, async sheet.on_save() => ui.save_mod_settings().await);
    }

    pub async fn load_mods(&self) {
        let world = self.state.borrow().world.clone();
        let result = self.act(&world, WorldAction::Mods).await;
        if !self.still_on(&world, Tab::Mods) {
            return;
        }
        if self.mods.dragged.borrow().is_some() {
            self.mods.missed.set(true);
            return;
        }
        match result {
            Ok(reply) => {
                self.show_mods(&reply.data);
                self.tab_ready();
            }
            Err(words) => self.tab_failed(&words),
        }
    }

    fn show_mods(&self, data: &Json) {
        let mut mods: Vec<Mod> = list(data, "mods").iter().map(Mod::from_json).collect();
        let page = self.window.global::<view::Mods>();
        page.set_count(mods.len() as i32);
        page.set_problems(texts(words_of(data, "problems")));
        let mut before = self.mods.sections.take();
        let mut sections = Vec::new();
        let mut views = Vec::new();
        for (kind, (word, ..)) in SECTIONS.iter().enumerate() {
            let of_kind: Vec<Mod> = mods.extract_if(.., |m| m.section == *word).collect();
            if of_kind.is_empty() {
                continue;
            }
            // The same mods as before keep their rows.
            let known = before.iter().position(|s| s.kind == kind).map(|at| before.swap_remove(at));
            let known = known.filter(|s| s.mods.len() == of_kind.len() && of_kind.iter().all(|m| s.mods.iter().any(|k| k.id == m.id)));
            let (rows, order) = match &known {
                Some(old) => (old.rows.clone(), of_kind.iter().filter_map(|m| old.mods.iter().position(|k| k.id == m.id)).collect()),
                None => (Rc::default(), (0..of_kind.len()).collect::<Vec<_>>()),
            };
            let mut placed: Vec<(usize, Mod)> = order.iter().copied().zip(of_kind).collect();
            placed.sort_by_key(|(row, _)| *row);
            let section = Section { kind, mods: placed.into_iter().map(|(_, m)| m).collect(), rows, order };
            let mut mod_views: Vec<_> = section.mods.iter().map(|m| self.mod_view(m)).collect();
            let height = section.place(&mut mod_views);
            fill(&section.rows, mod_views);
            views.push(section.view(height));
            sections.push(section);
        }
        *self.mods.sections.borrow_mut() = sections;
        fill(&self.mods.views, views);
        self.show_installs();
    }

    fn mod_view(&self, m: &Mod) -> view::ModView {
        let (about, covered) = (m.about(), m.cover_words());
        let lines = usize::from(!about.is_empty()) + usize::from(!covered.is_empty()) + m.notes.len();
        let (least, title, line, around) = ROW;
        let picture = if m.icon.is_empty() {
            Image::default()
        } else {
            let id = m.id.clone();
            self.picture(&m.icon, 0, Spot::Mod, move |ui, image| ui.mods.change(&id, |row| row.picture = image.clone()))
        };
        view::ModView {
            id: m.id.as_str().into(),
            title: m.title.as_str().into(),
            kind: m.section.as_str().into(),
            picture,
            has_picture: !m.icon.is_empty(),
            on: m.on,
            tag: m.tag.as_str().into(),
            about: about.into(),
            covered: covered.into(),
            notes: texts(&m.notes),
            tip: m.tip().into(),
            has_settings: m.settings,
            height: least.max(title + line * lines as f32) + around,
            ..Default::default()
        }
    }

    // ---------- turning on and off, checking and removing ----------

    async fn switch_mod(&self, card: &str, is_on: bool) {
        let world = self.state.borrow().world.clone();
        self.mods.change(card, |row| row.on = is_on);
        let action = WorldAction::SetMod { card: card.to_string(), on: is_on };
        if self.busy(&format!("mod on {card}"), self.act(&world, action)).await.is_none() {
            self.mods.change(card, |row| row.on = !is_on);
        }
        self.reload(&world, Tab::Mods);
    }

    async fn remove_mod(&self, card: &str) {
        let Some(world) = self.current() else { return };
        let Some((title, blocks)) = self.mods.known(card) else { return };
        let when = if world.is_running() { " when the world restarts" } else { "" };
        let brought = |what: &str| format!(" It brought {what} of its own: where they stand in the world, “?” blocks stay behind.");
        let stay = match blocks {
            0 => String::new(),
            1 => brought("a block"),
            count => brought(&format!("{count} blocks")),
        };
        let text = format!("It leaves {}{when}.{stay} The world is backed up first.", world.name);
        if self.confirm(Confirm { heading: &format!("Remove {title}?"), text: &text, ok: "Remove", danger: true, ..Default::default() }).await {
            self.undo_mod(&world.id, card).await;
        }
    }

    async fn undo_mod(&self, world: &str, card: &str) {
        if self.busy(&format!("remove {card}"), self.act(world, WorldAction::UndoMod(card.to_string()))).await.is_some() {
            self.reload(world, Tab::Mods);
        }
    }

    async fn check_mod(&self, card: &str) {
        let world = self.state.borrow().world.clone();
        let Some((title, _)) = self.mods.known(card) else { return };
        let Some(reply) = self.quietly(&format!("check {card}"), self.act(&world, WorldAction::CheckMod(card.to_string()))).await else { return };
        let errors = words_of(&reply.data, "errors");
        let Some(first) = errors.first() else {
            self.say(&reply.message);
            return;
        };
        let question = Confirm {
            heading: &format!("{title} has problems"),
            text: &format!("{} The first: {first}", reply.message),
            ok: "Remove it",
            cancel: "Keep it",
            danger: true,
        };
        if self.confirm(question).await {
            self.undo_mod(&world, card).await;
        }
    }

    // ---------- which one wins: the order inside each section ----------

    fn move_mod(&self, kind: &str, card: &str, by: i32) {
        let Some(at) = self.mods.section(kind) else { return };
        {
            let mut sections = self.mods.sections.borrow_mut();
            let section = &mut sections[at];
            let Some(from) = section.order.iter().position(|&row| section.mods[row].id == card) else { return };
            let Some(to) = from.checked_add_signed(by as isize).filter(|&to| to < section.order.len()) else { return };
            section.order.swap(from, to);
            section.moved();
        }
        self.order_changed();
    }

    fn best_order(&self, kind: &str) {
        let Some(at) = self.mods.section(kind) else { return };
        {
            let mut sections = self.mods.sections.borrow_mut();
            let Section { mods, order, .. } = &mut sections[at];
            order.sort_by_key(|&row| mods[row].rank);
            sections[at].moved();
        }
        change_row(&self.mods.views, |view| view.word == kind, |view| view.mixed = false);
        self.order_changed();
    }

    fn drag_start(&self, kind: &str, card: &str) {
        let Some(at) = self.mods.section(kind) else { return };
        let sections = self.mods.sections.borrow();
        let section = &sections[at];
        let Some(row) = section.mods.iter().position(|m| m.id == card) else { return };
        *self.mods.dragged.borrow_mut() = Some(Drag { kind: at, row, before: section.order.clone() });
        change_row(&section.rows, |view| view.id == card, |view| view.moving = true);
    }

    /// The dragged mod takes the place at this height of its section.
    fn drag_move(&self, y: f32) {
        let dragged = self.mods.dragged.borrow();
        let Some(Drag { kind, row, .. }) = &*dragged else { return };
        let mut sections = self.mods.sections.borrow_mut();
        let Some(section) = sections.get_mut(*kind) else { return };
        let mut order = section.order.clone();
        order.retain(|other| other != row);
        let below = |other: &usize| section.rows.row_data(*other).is_some_and(|view| y < view.y + view.height / 2.0);
        let slot = order.iter().position(below).unwrap_or(order.len());
        order.insert(slot, *row);
        if order != section.order {
            section.order = order;
            section.moved();
        }
    }

    fn drag_end(&self) {
        let Some(Drag { kind, before, .. }) = self.mods.dragged.take() else { return };
        let changed = {
            let sections = self.mods.sections.borrow();
            let Some(section) = sections.get(kind) else { return };
            change_row(&section.rows, |view| view.moving, |view| view.moving = false);
            section.order != before
        };
        let missed = self.mods.missed.take();
        if changed {
            self.order_changed();
        } else if missed {
            let world = self.state.borrow().world.clone();
            self.reload(&world, Tab::Mods);
        }
    }

    /// Saves the order on the page: one save at a time, the newest last.
    fn order_changed(&self) {
        let world = self.state.borrow().world.clone();
        let cards = {
            let sections = self.mods.sections.borrow();
            sections.iter().flat_map(|s| s.order.iter().map(|&row| s.mods[row].id.clone())).collect()
        };
        *self.mods.next_order.borrow_mut() = Some((world, cards));
        self.mods.orders.update(|count| count.wrapping_add(1));
        if self.mods.saving.replace(true) {
            return;
        }
        let ui = self.clone();
        spawn(async move {
            let mut saved = String::new();
            loop {
                let Some((world, cards)) = ui.mods.next_order.take() else { break };
                if let Err(words) = ui.act(&world, WorldAction::SetPackOrder(cards)).await {
                    ui.mods.next_order.take();
                    ui.fail(&words);
                }
                saved = world;
            }
            ui.mods.saving.set(false);
            // What covers what follows the order: it is told anew once the moving stops.
            let orders = ui.mods.orders.get();
            sleep(600).await;
            if ui.mods.orders.get() == orders {
                ui.reload(&saved, Tab::Mods);
            }
        });
    }

    // ---------- the settings of one mod: its looks, its values, and what is inside the game ----------

    async fn open_mod_settings(&self, card: &str) {
        let world = self.state.borrow().world.clone();
        let action = WorldAction::ModSettings(card.to_string());
        let Some(reply) = self.quietly(&format!("mod settings {card}"), self.act(&world, action)).await else { return };
        if !self.still_on(&world, Tab::Mods) {
            return;
        }
        let data = reply.data;
        let looks: Vec<_> = list(&data, "looks").iter().map(|look| look_view(look, list(&data, "looks").len() > 1)).collect();
        let packs = list(&data, "settings").iter();
        let items: Vec<_> = packs.flat_map(|pack| list(pack, "items").iter().map(|item| set_view(&text(pack, "uuid"), item))).collect();
        let sheet = self.window.global::<view::ModSettings>();
        sheet.set_title(text(&data, "title").into());
        sheet.set_saves(!looks.is_empty() || items.iter().any(|item| item.kind != "words"));
        self.mods.looks.set_vec(looks);
        self.mods.items.set_vec(items);
        self.show_inside_the_game(&data);
        *self.mods.opened.borrow_mut() = Some(Opened { world, card: card.to_string(), data });
        self.open_sheet(view::Sheet::ModSettings);
    }

    /// What the mod itself offers while playing. The app cannot change these, so it says where they
    /// are.
    fn show_inside_the_game(&self, data: &Json) {
        let command = |c: &Json| view::CommandView { name: text(c, "name").into(), text: text(c, "text").into() };
        let (sets, rest): (Vec<_>, Vec<_>) = list(data, "commands").iter().partition(|c| flag(c, "sets"));
        let (sets, rest): (Vec<_>, Vec<_>) = (sets.into_iter().map(command).collect(), rest.into_iter().map(command).collect());
        let (lead, commands, others) = if !sets.is_empty() {
            let its = if list(data, "looks").is_empty() { "its settings" } else { "its other settings" };
            (format!("This mod keeps {its} inside the game. While you play, type in the chat:"), sets, rest)
        } else if !rest.is_empty() {
            ("While you play, type in the chat:".to_string(), rest, sets)
        } else if flag(data, "menu") {
            ("This mod also has a menu inside the game. The mod’s own page tells how to use it.".to_string(), sets, rest)
        } else if flag(data, "listens") {
            ("This mod also has commands inside the game. The mod’s own page tells how to use them.".to_string(), sets, rest)
        } else {
            (String::new(), sets, rest)
        };
        let kept = match words_of(data, "players") {
            names if names.is_empty() => String::new(),
            names => format!("Minecraft keeps these in each player’s own game: {}.", word_list(&names)),
        };
        let sheet = self.window.global::<view::ModSettings>();
        sheet.set_in_game(!lead.is_empty() || !kept.is_empty());
        sheet.set_lead(lead.into());
        sheet.set_commands(ModelRc::new(VecModel::from(commands)));
        sheet.set_others(ModelRc::new(VecModel::from(others)));
        sheet.set_kept(kept.into());
    }

    async fn save_mod_settings(&self) {
        let (world, action) = {
            let opened = self.mods.opened.borrow();
            let Some(Opened { world, card, data }) = &*opened else { return };
            let looks: Vec<_> = self.mods.looks.iter().filter(|look| look.picked != look.was).map(|look| (look.pack.into(), look.picked.into())).collect();
            let packs = list(data, "settings").iter();
            let items = packs.flat_map(|pack| list(pack, "items"));
            let values: Vec<_> = items.zip(self.mods.items.iter()).filter_map(|(item, now)| Some((now.pack.clone().into(), now.name.clone().into(), changed_value(item, &now)?))).collect();
            let action = (!looks.is_empty() || !values.is_empty()).then(|| WorldAction::SetModSettings { card: card.clone(), looks, values });
            (world.clone(), action)
        };
        if let Some(action) = action {
            if self.busy("save mod settings", self.act(&world, action)).await.is_none() {
                return;
            }
            self.reload(&world, Tab::Mods);
        }
        self.close_if(view::Sheet::ModSettings);
    }
}

/// One pack's looks, all of them, with the one players get marked.
fn look_view(look: &Json, several: bool) -> view::LookView {
    let option = |o: &Json| view::LookOption {
        folder: text(o, "folder").into(),
        name: text(o, "name").into(),
        note: text(o, "note").into(),
        usual: flag(o, "default"),
    };
    view::LookView {
        pack: text(look, "uuid").into(),
        legend: if several { format!("Look of {}", text(look, "name")).into() } else { "Look".into() },
        was: text(look, "picked").into(),
        picked: text(look, "picked").into(),
        options: ModelRc::new(VecModel::from(list(look, "options").iter().map(option).collect::<Vec<_>>())),
    }
}

/// One declared setting: a switch, a slider, a list to pick from, or only words.
fn set_view(pack: &str, item: &Json) -> view::SetView {
    let picked = words_of(item, "value");
    let value = item.get("value").map(plain).unwrap_or_default();
    let options = list(item, "options");
    let option = |o: &Json| view::PickOption { name: text(o, "name").into(), text: text(o, "text").into(), on: picked.contains(&text(o, "name")) };
    view::SetView {
        pack: pack.into(),
        name: text(item, "name").into(),
        kind: text(item, "type").into(),
        text: text(item, "text").into(),
        on: flag(item, "value"),
        value: decimal(item.get("value")) as f32,
        min: decimal(item.get("min")) as f32,
        max: decimal(item.get("max")) as f32,
        step: decimal(item.get("step")) as f32,
        index: options.iter().position(|o| text(o, "name") == value).map_or(-1, |at| at as i32),
        words: texts(options.iter().map(|o| text(o, "text"))),
        options: ModelRc::new(VecModel::from(options.iter().map(option).collect::<Vec<_>>())),
    }
}

/// What the person set, when it is not what it was.
fn changed_value(item: &Json, now: &view::SetView) -> Option<Json> {
    match now.kind.as_str() {
        "switch" => (now.on != flag(item, "value")).then_some(Json::Bool(now.on)),
        "slider" => (now.value != decimal(item.get("value")) as f32).then(|| Json::Num(slider_words(item, now.value))),
        "choice" => {
            let picked = list(item, "options").get(usize::try_from(now.index).ok()?)?;
            let name = text(picked, "name");
            (name != text(item, "value")).then_some(Json::Str(name))
        }
        "choices" => {
            let picked: Vec<String> = now.options.iter().filter(|o| o.on).map(|o| o.name.into()).collect();
            let was = words_of(item, "value");
            let same = was.len() == picked.len() && was.iter().all(|name| picked.contains(name));
            (!same).then(|| Json::Arr(picked.into_iter().map(Json::Str).collect()))
        }
        _ => None,
    }
}

/// A slider's value with as many digits as its steps have.
fn slider_words(item: &Json, value: f32) -> String {
    let digits = |key: &str| item.get(key).map(plain).and_then(|t| t.split_once('.').map(|(_, digits)| digits.len())).unwrap_or(0);
    let words = format!("{value:.*}", digits("step").max(digits("min")));
    if words.contains('.') { words.trim_end_matches('0').trim_end_matches('.').to_string() } else { words }
}
