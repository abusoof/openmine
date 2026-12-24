//! The Settings page: the accounts, the server versions, what new worlds start with, this PC, and
//! updates of the app.

use super::forms::{Form, Setting};
use super::sheets::Confirm;
use super::status::AccountInfo;
use super::tasks::background;
use super::words::{flag, letter, list, plain, text, title};
use super::{Page, Ui, fill, on, shown, view};
use oc24::bot::core::BotSettings;
use oc24::engine::Request;
use oc24::json::Json;
use oc24::win::pick::PickKind;
use slint::{ComponentHandle, VecModel};
use std::cell::RefCell;
use std::rc::Rc;

/// What new worlds start with: the key, its words, its kind and what it can be.
const SETUP: [(&str, &str, &str, &[&str]); 8] = [
    ("gamemode", "Game mode", "choice", &["survival", "creative", "adventure"]),
    ("difficulty", "Difficulty", "choice", &["peaceful", "easy", "normal", "hard"]),
    ("allow-cheats", "Cheats", "bool", &[]),
    ("max-players", "Most players at once", "int", &[]),
    ("allow-list", "Only invited players can join", "bool", &[]),
    ("default-player-permission-level", "Role of new players", "choice", &["visitor", "member", "operator"]),
    ("view-distance", "View distance (chunks)", "int", &[]),
    ("tick-distance", "Simulation distance (chunks)", "int", &[]),
];
/// The bot asks Xbox no more often than this, in seconds.
const LEAST_EVERY: u64 = 20;

#[derive(Default)]
pub struct Settings {
    accounts: Rc<VecModel<view::AccountView>>,
    setup: Rc<VecModel<view::FieldView>>,
    form: RefCell<Form>,
    /// The account whose bot settings are open.
    bot: RefCell<String>,
}

impl Settings {
    pub fn is_dirty(&self) -> bool {
        self.form.borrow().is_dirty()
    }

    /// Forgets what the person changed and did not save.
    pub fn clear(&self) {
        self.form.borrow_mut().discard();
    }
}

impl Ui {
    pub fn connect_settings(&self) {
        let ui = self;
        let page = ui.window.global::<view::Settings>();
        page.set_accounts(shown(&ui.settings.accounts));
        page.set_setup(shown(&ui.settings.setup));
        page.set_version(env!("CARGO_PKG_VERSION").into());
        on!(ui, page.on_bot_settings(id) => ui.open_bot_settings(&id));
        on!(ui, async page.on_remove_account(id) => ui.remove_account(&id).await);
        on!(ui, page.on_setup_edited(key, value) => {
            ui.settings.form.borrow_mut().edit(&key, &value);
            ui.window.global::<view::Settings>().set_setup_dirty(ui.settings.is_dirty());
        });
        on!(ui, async page.on_setup_save() => {
            let changes = ui.settings.form.borrow().changes();
            if !changes.is_empty() && ui.busy("save setup", ui.call(Request::SetWorldSetup(changes.clone()))).await.is_some() {
                ui.settings.form.borrow_mut().done(&changes);
                ui.load_setup().await;
            }
        });
        on!(ui, async page.on_setup_discard() => {
            ui.settings.form.borrow_mut().discard();
            ui.load_setup().await;
        });
        on!(ui, async page.on_save_key() => {
            let page = ui.window.global::<view::Settings>();
            let key = page.get_key().trim().to_string();
            if key.is_empty() {
                ui.warn("Paste the key first.");
            } else if ui.busy("save key", ui.call(Request::StoreKey(Some(key)))).await.is_some() {
                page.set_key(Default::default());
            }
        });
        on!(ui, async page.on_remove_key() => {
            let question = Confirm {
                heading: "Remove the CurseForge key?",
                text: "Finding mods and maps stops until you add a key again.",
                ok: "Remove",
                danger: true,
                ..Default::default()
            };
            if ui.confirm(question).await {
                ui.busy("remove key", ui.call(Request::StoreKey(None))).await;
            }
        });
        on!(ui, async page.on_set_autostart(is_on) => ui.set_autostart(is_on).await);
        on!(ui, async page.on_set_several(is_on) => {
            ui.window.global::<view::Settings>().set_several(is_on);
            ui.change_pc("several", Request::SeveralWorlds(is_on)).await;
        });
        on!(ui, async page.on_pick_backup_folder() => {
            if let Some(dir) = ui.choose(PickKind::Folder, "Choose where backups go").await {
                ui.change_pc("backup folder", Request::BackupFolder(Some(dir))).await;
            }
        });
        on!(ui, async page.on_usual_backup_folder() => ui.change_pc("usual backup folder", Request::BackupFolder(None)).await);
        on!(ui, async page.on_check_network() => if let Some(reply) = ui.quietly("network", ui.call(Request::NetworkCheck)).await {
            ui.window.global::<view::Settings>().set_network(reply.message.into());
        });
        on!(ui, async page.on_check_update() => if let Some(reply) = ui.quietly("update", ui.call(Request::CheckUpdate)).await {
            let page = ui.window.global::<view::Settings>();
            page.set_update(if flag(&reply.data, "newer") { text(&reply.data, "version").into() } else { Default::default() });
            page.set_update_text(reply.message.into());
        });
        on!(ui, async page.on_download_update() => if ui.busy("update", ui.call(Request::DownloadUpdate)).await.is_some() {
            ui.window.global::<view::Settings>().set_update_ready(true);
        });
        on!(ui, async page.on_apply_update() => {
            let home = ui.home.clone();
            let update = async {
                let done = background(move || oc24::app::install::apply_update(&home).map_err(|e| e.to_string())).await;
                match done.unwrap_or_else(|| Err("Windows has no room for more work now.".into())) {
                    // The new programs started; this window ends so they take over.
                    Ok(()) => std::process::exit(0),
                    Err(words) => Err(words),
                }
            };
            ui.busy("update", update).await;
        });
        let form = ui.window.global::<view::BotForm>();
        on!(ui, async form.on_save() => ui.save_bot_settings().await);
    }

    pub fn show_settings(&self) {
        self.show_accounts();
        self.show_versions();
        self.show_pc();
        let ui = self.clone();
        super::spawn(async move { ui.load_setup().await });
    }

    // ---------- Xbox accounts ----------

    pub fn show_accounts(&self) {
        let state = self.state.borrow();
        let row = |account: &AccountInfo| {
            let (word, dot) = if account.needs_login {
                ("Needs to sign in again", "red")
            } else if account.bot == "running" {
                ("Bot online", "green")
            } else {
                ("Bot stopped", "")
            };
            let shows = state.status.world(&account.active_world).map_or(String::new(), |w| format!(" · shows {}", w.name));
            view::AccountView {
                id: account.id.as_str().into(),
                gamertag: account.gamertag.as_str().into(),
                letter: letter(&account.gamertag).into(),
                word: format!("{word}{shows}").into(),
                dot: dot.into(),
                needs_login: account.needs_login,
            }
        };
        fill(&self.settings.accounts, state.status.accounts.iter().map(row).collect());
    }

    /// Signs a bot account in: shows the code to type at Microsoft's page, and waits.
    pub async fn add_account(&self) {
        let Some(reply) = self.quietly("add account", self.call(Request::AccountAdd)).await else { return };
        let (login, code, uri) = (text(&reply.data, "login"), text(&reply.data, "code"), text(&reply.data, "uri"));
        let sheet = self.window.global::<view::SignIn>();
        sheet.set_uri(uri.into());
        sheet.set_code(code.as_str().into());
        sheet.set_error(Default::default());
        self.open_sheet(view::Sheet::SignIn);
        let done = self.call(Request::AccountWait { login }).await;
        let is_open = self.window.global::<view::App>().get_sheet() == view::Sheet::SignIn && sheet.get_code() == code.as_str();
        match done {
            Ok(reply) => {
                if is_open {
                    self.close_sheet();
                }
                self.say(if reply.message.is_empty() { "Signed in." } else { &reply.message });
            }
            Err(words) if is_open => sheet.set_error(words.into()),
            Err(words) => self.fail(&words),
        }
    }

    async fn remove_account(&self, id: &str) {
        let Some(account) = self.state.borrow().status.account(id).cloned() else { return };
        let heading = format!("Remove {}?", account.gamertag);
        let question = Confirm { heading: &heading, text: "Its bot signs out, and friends stop seeing its world.", ok: "Remove", danger: true, ..Default::default() };
        if self.confirm(question).await {
            self.busy("remove account", self.call(Request::AccountRemove { id: account.id })).await;
            self.refresh().await;
        }
    }

    fn open_bot_settings(&self, id: &str) {
        let Some(account) = self.state.borrow().status.account(id).cloned() else { return };
        let form = self.window.global::<view::BotForm>();
        let settings = account.settings;
        form.set_gamertag(account.gamertag.into());
        form.set_host_name(settings.host_name.unwrap_or_default().into());
        form.set_world_name(settings.world_name.unwrap_or_default().into());
        form.set_every(settings.update_seconds.to_string().into());
        form.set_accept_friends(settings.accept_friends);
        form.set_hide_old(settings.hide_old_sessions);
        form.set_ipv6(settings.allow_ipv6);
        *self.settings.bot.borrow_mut() = account.id;
        self.open_sheet(view::Sheet::BotSettings);
    }

    async fn save_bot_settings(&self) {
        let form = self.window.global::<view::BotForm>();
        let name = |typed: slint::SharedString| Some(typed.trim().to_string()).filter(|name| !name.is_empty());
        let settings = BotSettings {
            host_name: name(form.get_host_name()),
            world_name: name(form.get_world_name()),
            update_seconds: form.get_every().trim().parse::<u64>().unwrap_or(60).max(LEAST_EVERY),
            accept_friends: form.get_accept_friends(),
            allow_ipv6: form.get_ipv6(),
            hide_old_sessions: form.get_hide_old(),
        };
        let id = self.settings.bot.borrow().clone();
        if self.busy("bot settings", self.call(Request::BotSettings { id, settings })).await.is_some() {
            self.close_if(view::Sheet::BotSettings);
            self.refresh().await;
        }
    }

    // ---------- server versions ----------

    pub fn show_versions(&self) {
        let state = self.state.borrow();
        let words = if state.versions.is_empty() { "No server version yet. Worlds need one.".to_string() } else { format!("On this PC: {}", state.versions.join(", ")) };
        self.window.global::<view::Settings>().set_versions(words.into());
    }

    // ---------- what new worlds start with ----------

    async fn load_setup(&self) {
        let result = self.call(Request::WorldSetup).await;
        if self.state.borrow().page != Page::Settings {
            return;
        }
        let page = self.window.global::<view::Settings>();
        let settings: Vec<Setting> = match &result {
            Ok(reply) => list(&reply.data, "settings").iter().map(setup_setting).collect(),
            Err(words) => return page.set_setup_error(words.into()),
        };
        let mut form = self.settings.form.borrow_mut();
        form.start(&settings);
        page.set_setup_error(Default::default());
        page.set_setup_dirty(form.is_dirty());
        fill(&self.settings.setup, settings.iter().map(|s| form.row(s)).collect());
    }

    // ---------- this PC ----------

    pub fn show_pc(&self) {
        let state = self.state.borrow();
        let page = self.window.global::<view::Settings>();
        // A switch that is still being set keeps what the person chose.
        let working = self.working.borrow();
        if !working.contains("autostart") {
            page.set_autostart(state.status.autostart);
        }
        if !working.contains("several") {
            page.set_several(state.status.several_worlds);
        }
        page.set_backup_folder(state.status.backup_folder.clone().unwrap_or_default().into());
        page.set_home(state.status.home.as_str().into());
    }

    async fn change_pc(&self, key: &str, request: Request) {
        let job = async {
            let reply = self.call(request).await;
            self.refresh().await;
            reply
        };
        self.busy(key, job).await;
        self.show_pc();
    }

    async fn set_autostart(&self, is_on: bool) {
        self.window.global::<view::Settings>().set_autostart(is_on);
        let job = async {
            let done = self.start_with_windows(is_on).await;
            self.refresh().await;
            done.map_err(|words| format!("Start with Windows did not change: {words}"))
        };
        self.busy("autostart", job).await;
        self.show_pc();
    }
}

/// A setting of new worlds, with words for the ones the page knows.
fn setup_setting(data: &Json) -> Setting {
    let key = text(data, "key");
    let value = data.get("value").map(plain).unwrap_or_default();
    match SETUP.iter().find(|(known, ..)| *known == key) {
        Some((_, label, kind, choices)) => Setting {
            label: label.to_string(),
            kind: kind.to_string(),
            choices: choices.iter().map(|c| c.to_string()).collect(),
            key,
            value,
            ..Default::default()
        },
        None => Setting { label: title(&key), kind: "text".to_string(), key, value, ..Default::default() },
    }
}
