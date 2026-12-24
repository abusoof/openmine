//! The page of one world: its head, and which tab is open.

use super::pictures::Spot;
use super::{Page, Tab, Ui, on, view};
use oc24::engine::Request;
use slint::{ComponentHandle, Image};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;

/// The world whose page is open.
#[derive(Default)]
pub struct OpenWorld {
    /// Changes when a tab opens: what the tab before it keeps asking for is no longer needed.
    turn: Cell<u32>,
    /// Whether it was stopped when its head was last drawn.
    was_stopped: Cell<Option<bool>>,
    /// World id to a number that grows when its picture changes, so it is read again.
    pictures: RefCell<HashMap<String, u32>>,
}

impl OpenWorld {
    pub fn forget(&self) {
        self.was_stopped.set(None);
    }

    pub fn picture_version(&self, world: &str) -> u32 {
        self.pictures.borrow().get(world).copied().unwrap_or(0)
    }

    pub fn picture_changed(&self, world: &str) {
        *self.pictures.borrow_mut().entry(world.to_string()).or_default() += 1;
    }
}

impl Ui {
    pub fn connect_world(&self) {
        let ui = self;
        let world = ui.window.global::<view::World>();
        on!(ui, async world.on_open_tab(tab) => {
            let tab = match tab.as_str() {
                "players" => Tab::Players,
                "settings" => Tab::Settings,
                "backups" => Tab::Backups,
                "console" => Tab::Console,
                "chat" => Tab::Chat,
                _ => Tab::Mods,
            };
            let here = ui.state.borrow().tab;
            if tab != here && ui.leave_ok().await {
                ui.open_tab(tab, false);
            }
        });
        on!(ui, async world.on_restart() => ui.restart_world().await);
        on!(ui, async world.on_show() => {
            if let Some(world) = ui.current()
                && let Some(id) = world.account
            {
                ui.busy("show", ui.call(Request::AccountUse { id, world: world.id })).await;
            }
        });
    }

    pub fn show_head(&self) {
        let Some(world) = self.current() else { return };
        let page = self.window.global::<view::World>();
        let mut head = self.world_view(&world, Spot::Head);
        if !world.is_running() {
            head.players = Default::default();
        }
        page.set_head(head);
        let has_account = world.account.as_ref().is_some_and(|id| self.state.borrow().status.account(id).is_some());
        page.set_can_show(has_account && !world.shown);
        let problem = if world.problem.is_empty() { &world.slow } else { &world.problem };
        page.set_problem(problem.as_str().into());
        let pending: &[String] = if world.is_running() { &world.pending } else { &[] };
        let words = if pending.is_empty() {
            ""
        } else if pending.iter().all(|key| key == "mods") {
            "Mod changes load when the world restarts."
        } else {
            "Some changes wait for a restart."
        };
        page.set_pending(words.into());
        page.set_pending_tip(pending.join(", ").into());
        // Settings that need a stopped world turn on or off with it.
        let stopped = world.is_stopped();
        let before = self.open_world.was_stopped.replace(Some(stopped));
        let tab = self.state.borrow().tab;
        if before.is_some_and(|before| before != stopped) && matches!(tab, Tab::Settings | Tab::Players) {
            self.open_tab(tab, true);
        }
    }

    /// The number of the tab that opened last.
    pub fn turn(&self) -> u32 {
        self.open_world.turn.get()
    }

    /// True while the tab that opened as number `turn` still shows.
    pub fn same_turn(&self, turn: u32) -> bool {
        self.turn() == turn && self.state.borrow().page == Page::World
    }

    /// Shows this tab of this world as it is now, if it is what the window shows.
    pub fn reload(&self, world: &str, tab: Tab) {
        if self.still_on(world, tab) {
            self.open_tab(tab, true);
        }
    }

    /// The picture of the open world was read.
    pub fn put_world_picture(&self, id: &str, spot: Spot, image: Image) {
        if self.state.borrow().world != id {
            return;
        }
        if spot == Spot::Head {
            let page = self.window.global::<view::World>();
            let mut head = page.get_head();
            head.picture = image;
            page.set_head(head);
        } else {
            self.window.global::<view::WorldSettings>().set_picture(image);
        }
    }

    /// Shows one tab of the world page. `soft` keeps the old content until the new one is ready.
    pub fn open_tab(&self, tab: Tab, soft: bool) {
        self.open_world.turn.set(self.turn().wrapping_add(1));
        self.state.borrow_mut().tab = tab;
        let page = self.window.global::<view::World>();
        if !soft {
            self.clear_forms();
            page.set_error("".into());
            // These two fill themselves while they show.
            page.set_loading(!matches!(tab, Tab::Console | Tab::Chat));
        }
        let name = match tab {
            Tab::Mods => "mods",
            Tab::Players => "players",
            Tab::Settings => "settings",
            Tab::Backups => "backups",
            Tab::Console => "console",
            Tab::Chat => "chat",
        };
        page.set_tab(name.into());
        let ui = self.clone();
        super::spawn(async move {
            match tab {
                Tab::Mods => ui.load_mods().await,
                Tab::Players => ui.load_players().await,
                Tab::Settings => ui.load_world_settings(!soft).await,
                Tab::Backups => ui.load_backups(!soft).await,
                Tab::Console => ui.follow_log().await,
                Tab::Chat => ui.follow_chat().await,
            }
        });
    }

    /// What the open tab asked for did not come.
    pub fn tab_failed(&self, words: &str) {
        let page = self.window.global::<view::World>();
        page.set_error(words.into());
        page.set_loading(false);
    }

    pub fn tab_ready(&self) {
        let page = self.window.global::<view::World>();
        page.set_error("".into());
        page.set_loading(false);
    }
}
