//! The window, drawn with Slint from `window/ui`. Worlds, mods, players and settings all go through
//! the engine's pipe, as for oc24cli; each file here fills one page and answers its buttons. The
//! window asks for the status every second and changes only what is different, so nothing the person
//! is typing gets lost.

mod backups;
mod browser;
mod chat;
mod console;
mod forms;
mod frame;
mod home;
mod installs;
mod link;
mod mods;
mod pictures;
mod players;
mod settings;
mod sheets;
mod status;
mod tasks;
mod words;
mod world;
mod world_settings;

use oc24::engine::Request;
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};
use status::{Status, WorldInfo};
use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::future::Future;
use std::ops::Deref;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};
use tasks::{sleep, spawn};

/// What the `.slint` files became.
#[allow(clippy::all)]
mod view {
    slint::include_modules!();
}

/// The window's title. A second start finds the first window by it.
pub const TITLE: &str = "One Click 24";
/// How long the engine may take to answer after this window started it.
const STARTING: Duration = Duration::from_secs(30);

/// Answers a callback of the window. With `async`, the answer may wait: it runs as a task.
macro_rules! on {
    ($ui:ident, async $target:ident.$set:ident($($argument:ident),*) => $job:expr) => {{
        let $ui = $ui.clone();
        $target.$set(move |$($argument),*| {
            let $ui = $ui.clone();
            $crate::ui::tasks::spawn(async move { $job });
        });
    }};
    ($ui:ident, $target:ident.$set:ident($($argument:ident),*) => $job:expr) => {{
        let $ui = $ui.clone();
        $target.$set(move |$($argument),*| $job);
    }};
}
use on;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Page {
    #[default]
    Home,
    World,
    Settings,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Tab {
    #[default]
    Mods,
    Players,
    Settings,
    Backups,
    Console,
    Chat,
}

/// What the window knows of the engine, and what it shows.
#[derive(Default)]
struct State {
    status: Status,
    /// The engine answers.
    up: bool,
    /// It answered before. When it goes after that, the person may have quit it on purpose.
    ever_up: bool,
    /// When this window started the engine.
    started: Option<Instant>,
    /// The installed server versions, newest first.
    versions: Vec<String>,
    page: Page,
    /// The world that is open, or was.
    world: String,
    tab: Tab,
}

struct Inner {
    window: view::AppWindow,
    /// The app's folder. Pictures come only from inside it.
    home: PathBuf,
    state: RefCell<State>,
    /// The names of the buttons that work now.
    working: RefCell<HashSet<String>>,
    toasts: Rc<VecModel<view::ToastView>>,
    last_toast: Cell<i32>,
    question: RefCell<Option<sheets::Question>>,
    pictures: pictures::Pictures,
    worlds: Rc<VecModel<view::WorldView>>,
    faces: home::Faces,
    open_world: world::OpenWorld,
    mods: mods::Mods,
    installs: installs::Installs,
    browser: browser::Browser,
    players: players::Players,
    world_settings: world_settings::WorldSettings,
    backups: backups::Backups,
    chat: Rc<VecModel<view::MessageView>>,
    settings: settings::Settings,
}

/// The window and all it knows. A copy is the same window.
#[derive(Clone)]
struct Ui(Rc<Inner>);

impl Deref for Ui {
    type Target = Inner;

    fn deref(&self) -> &Inner {
        &self.0
    }
}

/// Shows the window until it closes. The engine and its worlds keep running after that.
pub fn run() -> Result<(), String> {
    let home = oc24::app::home().map_err(|e| e.to_string())?;
    frame::choose_look().map_err(|e| e.to_string())?;
    let window = view::AppWindow::new().map_err(|e| e.to_string())?;
    let ui = Ui(Rc::new(Inner {
        pictures: pictures::Pictures::new(home.clone()),
        state: RefCell::default(),
        working: RefCell::default(),
        toasts: Rc::default(),
        last_toast: Cell::default(),
        question: RefCell::default(),
        worlds: Rc::default(),
        faces: RefCell::default(),
        open_world: world::OpenWorld::default(),
        mods: mods::Mods::default(),
        installs: installs::Installs::default(),
        browser: browser::Browser::default(),
        players: players::Players::default(),
        world_settings: world_settings::WorldSettings::default(),
        backups: backups::Backups::default(),
        chat: Rc::default(),
        settings: settings::Settings::default(),
        home,
        window,
    }));
    ui.connect();
    let watching = ui.clone();
    spawn(async move { watching.watch().await });
    ui.window.run().map_err(|e| e.to_string())
}

/// A list the window draws, from a list that changes in place.
fn shown<T: Clone + 'static>(rows: &Rc<VecModel<T>>) -> ModelRc<T> {
    ModelRc::from(rows.clone())
}

/// A list of texts for the window.
fn texts(words: impl IntoIterator<Item = impl Into<SharedString>>) -> ModelRc<SharedString> {
    ModelRc::new(VecModel::from(words.into_iter().map(Into::into).collect::<Vec<_>>()))
}

/// Makes the list these rows. A row that stays the same is not drawn again.
fn fill<T: Clone + PartialEq + 'static>(list: &VecModel<T>, rows: Vec<T>) {
    let count = rows.len();
    for (at, row) in rows.into_iter().enumerate() {
        match list.row_data(at) {
            Some(old) if old == row => {}
            Some(_) => list.set_row_data(at, row),
            None => list.push(row),
        }
    }
    while list.row_count() > count {
        list.remove(list.row_count() - 1);
    }
}

/// Changes the first row that `is` finds.
fn change_row<T: Clone + 'static>(list: &VecModel<T>, is: impl Fn(&T) -> bool, change: impl FnOnce(&mut T)) {
    if let Some((at, mut row)) = list.iter().enumerate().find(|(_, row)| is(row)) {
        change(&mut row);
        list.set_row_data(at, row);
    }
}

impl Ui {
    /// Gives every list and every button of the window its other end.
    fn connect(&self) {
        let ui = self;
        let app = ui.window.global::<view::App>();
        app.set_toasts(shown(&ui.toasts));
        on!(ui, app.on_is_busy(key, _jobs) => ui.working.borrow().contains(key.as_str()));
        on!(ui, async app.on_go_home() => ui.leave_for(Page::Home, "").await);
        on!(ui, async app.on_go_settings() => ui.leave_for(Page::Settings, "").await);
        on!(ui, async app.on_open_world(id) => ui.leave_for(Page::World, &id).await);
        on!(ui, app.on_start_engine() => ui.start_engine());
        on!(ui, app.on_drop_toast(id) => ui.drop_toast(id));
        on!(ui, app.on_close_sheet() => ui.close_sheet());
        ui.connect_link();
        ui.connect_sheets();
        ui.connect_home();
        ui.connect_world();
        ui.connect_mods();
        ui.connect_installs();
        ui.connect_browser();
        ui.connect_players();
        ui.connect_world_settings();
        ui.connect_backups();
        ui.connect_console();
        ui.connect_chat();
        ui.connect_settings();
        ui.connect_frame();
    }

    // ---------- the engine ----------

    /// Asks for the status for as long as the window is open.
    async fn watch(&self) {
        loop {
            self.refresh().await;
            self.show_engine();
            let wait = if self.state.borrow().up { 1000 } else { 1500 };
            sleep(wait).await;
        }
    }

    /// Asks for the status now, and shows what changed.
    async fn refresh(&self) {
        if let Ok(reply) = self.call(Request::Status).await {
            self.got_status(Status::from_json(&reply.data));
        }
    }

    fn got_status(&self, status: Status) {
        let (first, changed) = {
            let mut state = self.state.borrow_mut();
            let first = !state.up;
            let changed = state.status != status;
            state.status = status;
            (state.up, state.ever_up, state.started) = (true, true, None);
            (first, changed)
        };
        if first {
            let ui = self.clone();
            spawn(async move { ui.load_versions().await });
            self.show_page();
        } else if changed {
            self.show_changes();
        }
    }

    /// Nothing listens on the engine's pipe.
    fn engine_gone(&self) {
        let (was_up, start) = {
            let mut state = self.state.borrow_mut();
            let was_up = std::mem::take(&mut state.up);
            // Started by itself only the first time.
            (was_up, !state.ever_up && state.started.is_none())
        };
        if start {
            self.start_engine();
        } else if was_up {
            self.show_page();
        }
    }

    fn start_engine(&self) {
        self.state.borrow_mut().started = Some(Instant::now());
        self.show_page();
        if let Err(words) = link::start_engine() {
            self.state.borrow_mut().started = None;
            self.fail(&format!("The engine did not start: {words}"));
            self.show_page();
        }
    }

    /// The word about the engine at the top right, and what is being added.
    fn show_engine(&self) {
        let state = self.state.borrow();
        let app = self.window.global::<view::App>();
        app.set_known(true);
        app.set_up(state.up);
        app.set_starting(state.started.is_some_and(|at| at.elapsed() < STARTING));
        app.set_standby(state.status.standby);
        app.set_adding(self.installs.unfinished());
    }

    async fn load_versions(&self) {
        let Ok(reply) = self.call(Request::Versions).await else { return };
        self.state.borrow_mut().versions = words::texts(&reply.data, "versions");
        self.show_home();
        self.show_versions();
    }

    // ---------- pages ----------

    /// Draws the page that is open anew.
    fn show_page(&self) {
        self.show_engine();
        let (up, page, tab, world) = {
            let state = self.state.borrow();
            (state.up, state.page, state.tab, state.world.clone())
        };
        if !up {
            return;
        }
        let page = if page == Page::World && self.world(&world).is_none() { Page::Home } else { page };
        self.state.borrow_mut().page = page;
        match page {
            Page::Home => self.show_home(),
            Page::World => {
                self.open_world.forget();
                self.show_head();
                self.open_tab(tab, false);
            }
            Page::Settings => self.show_settings(),
        }
        let name = match page {
            Page::Home => "home",
            Page::World => "world",
            Page::Settings => "settings",
        };
        self.window.global::<view::App>().set_page(name.into());
    }

    /// The status changed: the parts that show it change too.
    fn show_changes(&self) {
        let page = self.state.borrow().page;
        match page {
            Page::Home => self.show_home(),
            Page::World if self.current().is_none() => self.go(Page::Home, ""),
            Page::World => self.show_head(),
            Page::Settings => {
                self.show_accounts();
                self.show_pc();
            }
        }
    }

    /// Opens a page. `world` is the world of a world page.
    fn go(&self, page: Page, world: &str) {
        {
            let mut state = self.state.borrow_mut();
            if page == Page::World && state.world != world {
                state.tab = Tab::Mods;
                state.world = world.to_string();
            }
            state.page = page;
        }
        self.clear_forms();
        self.show_page();
        let app = self.window.global::<view::App>();
        app.set_visit(app.get_visit().wrapping_add(1));
    }

    async fn leave_for(&self, page: Page, world: &str) {
        if self.leave_ok().await {
            self.go(page, world);
        }
    }

    /// Asks before unsaved changes get lost.
    async fn leave_ok(&self) -> bool {
        if !self.world_settings.is_dirty() && !self.settings.is_dirty() {
            return true;
        }
        let question = sheets::Confirm {
            heading: "Leave without saving?",
            text: "You changed some settings and did not save them.",
            ok: "Leave",
            danger: true,
            ..Default::default()
        };
        let leave = self.confirm(question).await;
        if leave {
            self.clear_forms();
        }
        leave
    }

    fn clear_forms(&self) {
        self.world_settings.clear();
        self.settings.clear();
        self.window.global::<view::WorldSettings>().set_dirty(false);
        self.window.global::<view::Settings>().set_setup_dirty(false);
    }

    fn world(&self, id: &str) -> Option<WorldInfo> {
        self.state.borrow().status.world(id).cloned()
    }

    /// The world whose page is open.
    fn current(&self) -> Option<WorldInfo> {
        let state = self.state.borrow();
        state.status.world(&state.world).cloned()
    }

    /// True while this tab of this world is what the window shows.
    fn still_on(&self, world: &str, tab: Tab) -> bool {
        let state = self.state.borrow();
        state.page == Page::World && state.world == world && state.tab == tab
    }

    // ---------- buttons that work, and short messages ----------

    /// Runs `job` while the buttons named `key` spin, and says how it went. `None` when it failed.
    async fn busy(&self, key: &str, job: impl Future<Output = Result<link::Reply, String>>) -> Option<link::Reply> {
        let reply = self.quietly(key, job).await?;
        self.say(&reply.message);
        Some(reply)
    }

    /// As `busy`, and says something only when it failed.
    async fn quietly(&self, key: &str, job: impl Future<Output = Result<link::Reply, String>>) -> Option<link::Reply> {
        if !self.working.borrow_mut().insert(key.to_string()) {
            return None;
        }
        self.jobs_changed();
        let result = job.await;
        self.working.borrow_mut().remove(key);
        self.jobs_changed();
        result.map_err(|words| self.fail(&words)).ok()
    }

    fn jobs_changed(&self) {
        let app = self.window.global::<view::App>();
        app.set_jobs(app.get_jobs().wrapping_add(1));
    }

    fn say(&self, text: &str) {
        self.toast(text, "ok", 5000);
    }

    fn warn(&self, text: &str) {
        self.toast(text, "warn", 5000);
    }

    fn fail(&self, text: &str) {
        self.toast(text, "error", 10_000);
    }

    fn toast(&self, text: &str, kind: &str, ms: u64) {
        if text.is_empty() {
            return;
        }
        let id = self.last_toast.get().wrapping_add(1);
        self.last_toast.set(id);
        self.toasts.push(view::ToastView { id, kind: kind.into(), text: text.into() });
        let ui = self.clone();
        spawn(async move {
            sleep(ms).await;
            ui.drop_toast(id);
        });
    }

    fn drop_toast(&self, id: i32) {
        if let Some(at) = self.toasts.iter().position(|toast| toast.id == id) {
            self.toasts.remove(at);
        }
    }
}
