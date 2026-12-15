//! The app's Settings page, an account's bot settings page, and the Add account dialog.

use crate::bot::core::BotSettings;
use crate::ui::ctx::Ui;
use crate::ui::draw::{Align, Shape, TextStyle};
use crate::ui::edit::TextEdit;
use crate::ui::geom::Rect;
use crate::ui::model::{Account, Status};
use crate::ui::theme::{GOLD, MUTED, PROBLEM, RUNNING, TEXT};
use crate::ui::widgets::{ButtonKind, button, dialog_with, field, scroll, switch};

const ROW: f32 = 48.0;
const TITLE: f32 = 32.0;
const GAP: f32 = 18.0;
/// Xbox allows no faster updates than this.
const FASTEST_UPDATE: u64 = 20;

/// What the person asked for on the Settings page.
#[derive(Clone, Debug, PartialEq)]
pub enum SettingsPageAction {
    AddAccount,
    OpenBot(String),
    Remove { id: String, gamertag: String },
    SeveralWorlds(bool),
    Autostart(bool),
    CheckVersions,
    Install(String),
    /// Choose the default backup folder.
    BackupFolder,
    /// Back to the app's own backups folder.
    BackupHome,
    CheckNetwork,
    Welcome,
    CheckUpdate,
    DownloadUpdate,
    ApplyUpdate,
}

/// What Settings shows about app updates.
#[derive(Clone, Debug, PartialEq, Default)]
pub enum UpdateState {
    #[default]
    NotAsked,
    Busy(&'static str),
    Newer { version: String, notes: String },
    Ready(String),
    Said(String),
}

/// What the Settings page knows about server versions.
pub struct VersionsView<'a> {
    pub installed: Option<&'a [String]>,
    pub online: Option<&'a Result<crate::ui::app::OnlineVersions, String>>,
    pub checking: bool,
    pub installing: Option<&'a str>,
    pub net: &'a crate::ui::welcome::NetState,
    pub update: &'a UpdateState,
}

fn title(ui: &mut Ui, area: &mut Rect, words: &str) {
    area.take_top(GAP);
    ui.shape(Shape::Text { rect: area.take_top(TITLE), text: words.to_string(), style: TextStyle::new(20.0, TEXT).bold().shadowed() });
}

fn line(ui: &mut Ui, area: &mut Rect, words: &str, size: f32, color: crate::ui::theme::Color) {
    ui.shape(Shape::Text { rect: area.take_top(size + 10.0), text: words.to_string(), style: TextStyle::new(size, color) });
}

/// A label with a switch at the row's right end. True when it was flipped.
fn switch_row(ui: &mut Ui, area: &mut Rect, key: &str, words: &str, on: &mut bool) -> bool {
    let row = area.take_top(ROW);
    ui.shape(Shape::Text { rect: Rect::new(row.x, row.y, row.w - 80.0, row.h), text: words.to_string(), style: TextStyle::new(16.0, TEXT) });
    switch(ui, key, Rect::new(row.right() - 60.0, row.y + 8.0, 56.0, 32.0), on)
}

pub fn bot_state(account: &Account) -> (&'static str, crate::ui::theme::Color) {
    if account.needs_login {
        ("Needs sign-in", PROBLEM)
    } else if account.bot_running {
        ("Bot online", RUNNING)
    } else {
        ("Bot stopped", MUTED)
    }
}

/// The app's Settings page.
pub fn settings_page(ui: &mut Ui, area: Rect, status: &Status, versions: &VersionsView) -> Vec<SettingsPageAction> {
    let mut actions = Vec::new();
    let content_h = 44.0 + (GAP + TITLE) * 5.0 + (status.accounts.len().max(1) as f32 + 1.0) * (ROW + 8.0) + ROW * 8.0 + 26.0 * 15.0 + 120.0 + 3.0 * (GAP + TITLE) + 140.0;
    scroll(ui, "page:settings", area, content_h, |ui, mut area| {
        ui.shape(Shape::Text { rect: area.take_top(44.0), text: "Settings".into(), style: TextStyle::new(32.0, TEXT).bold().shadowed() });
        title(ui, &mut area, "Xbox accounts");
        line(ui, &mut area, "Each account's bot shows one of its worlds in the Xbox friends list.", 14.0, MUTED);
        if status.accounts.is_empty() {
            line(ui, &mut area, "No accounts yet. Worlds are then for your network only.", 16.0, MUTED);
        }
        for account in &status.accounts {
            let slot = area.take_top(ROW + 8.0);
            let panel = Rect::new(slot.x, slot.y, slot.w, ROW);
            ui.shape(Shape::Panel { rect: panel });
            let mut inner = Rect::new(panel.x + 14.0, panel.y + 4.0, panel.w - 22.0, 40.0);
            let remove = inner.take_right(110.0);
            inner.take_right(8.0);
            let open = inner.take_right(140.0);
            inner.take_right(12.0);
            let (state, color) = bot_state(account);
            let state_at = inner.take_right(140.0_f32.min(inner.w * 0.4));
            ui.shape(Shape::Text { rect: inner, text: account.gamertag.clone(), style: TextStyle::new(17.0, TEXT).bold() });
            ui.shape(Shape::Text { rect: state_at, text: state.into(), style: TextStyle::new(14.0, color) });
            if button(ui, &format!("settings:bot:{}", account.id), open, "Bot settings", ButtonKind::Stone, true) {
                actions.push(SettingsPageAction::OpenBot(account.id.clone()));
            }
            if button(ui, &format!("settings:remove:{}", account.id), remove, "Remove…", ButtonKind::Danger, true) {
                actions.push(SettingsPageAction::Remove { id: account.id.clone(), gamertag: account.gamertag.clone() });
            }
        }
        let row = area.take_top(ROW);
        if button(ui, "settings:add-account", Rect::new(row.x, row.y + 4.0, 180.0, 40.0), "Add account", ButtonKind::Gold, true) {
            actions.push(SettingsPageAction::AddAccount);
        }
        versions_section(ui, &mut area, versions, &mut actions);
        title(ui, &mut area, "Network");
        if crate::ui::welcome::net_block(ui, &mut area, "settings:net", versions.net) {
            actions.push(SettingsPageAction::CheckNetwork);
        }
        line(ui, &mut area, "A world that friends cannot join: world menu > Fix join problems.", 14.0, MUTED);
        title(ui, &mut area, "Backups");
        let place = match (&status.backup_folder, &status.home) {
            (Some(dir), _) => dir.clone(),
            (None, Some(home)) => format!("{home}\\backups"),
            (None, None) => "the app's backups folder".into(),
        };
        line(ui, &mut area, &format!("Backups go to {place}, unless a world has its own folder."), 15.0, TEXT);
        let row = area.take_top(ROW);
        if button(ui, "settings:backups:choose", Rect::new(row.x, row.y + 4.0, 200.0, 40.0), "Choose folder…", ButtonKind::Stone, true) {
            actions.push(SettingsPageAction::BackupFolder);
        }
        if status.backup_folder.is_some() && button(ui, "settings:backups:home", Rect::new(row.x + 212.0, row.y + 4.0, 240.0, 40.0), "Use the app's folder", ButtonKind::Stone, true) {
            actions.push(SettingsPageAction::BackupHome);
        }
        line(ui, &mut area, "Another drive keeps the backups safe if this one fails.", 14.0, MUTED);
        title(ui, &mut area, "Worlds");
        let mut several = status.several_worlds;
        if switch_row(ui, &mut area, "settings:several", "Run more than one world at once", &mut several) {
            actions.push(SettingsPageAction::SeveralWorlds(several));
        }
        line(ui, &mut area, "Off on a weak PC: starting a world then stops the one that runs.", 14.0, MUTED);
        title(ui, &mut area, "Windows");
        let mut autostart = status.autostart;
        if switch_row(ui, &mut area, "settings:autostart", "Start with Windows", &mut autostart) {
            actions.push(SettingsPageAction::Autostart(autostart));
        }
        line(ui, &mut area, "The worlds come back after a restart. Windows asks for permission.", 14.0, MUTED);
        title(ui, &mut area, "Updates");
        line(ui, &mut area, &format!("This is version {}.", env!("CARGO_PKG_VERSION")), 15.0, TEXT);
        let row = area.take_top(ROW);
        match versions.update {
            UpdateState::Busy(words) => line(ui, &mut Rect::new(row.x, row.y + 12.0, row.w, 30.0), words, 15.0, GOLD),
            UpdateState::Newer { version, .. } => {
                if button(ui, "settings:update:get", Rect::new(row.x, row.y + 4.0, 260.0, 40.0), &format!("Download {version}"), ButtonKind::Gold, true) {
                    actions.push(SettingsPageAction::DownloadUpdate);
                }
            }
            UpdateState::Ready(_) => {
                if button(ui, "settings:update:apply", Rect::new(row.x, row.y + 4.0, 260.0, 40.0), "Restart to update", ButtonKind::Gold, true) {
                    actions.push(SettingsPageAction::ApplyUpdate);
                }
            }
            _ => {
                if button(ui, "settings:update:check", Rect::new(row.x, row.y + 4.0, 240.0, 40.0), "Check for updates", ButtonKind::Stone, true) {
                    actions.push(SettingsPageAction::CheckUpdate);
                }
            }
        }
        match versions.update {
            UpdateState::Newer { notes, .. } if !notes.is_empty() => line(ui, &mut area, notes.lines().next().unwrap_or_default(), 14.0, MUTED),
            UpdateState::Ready(words) | UpdateState::Said(words) => line(ui, &mut area, words, 14.0, MUTED),
            _ => {}
        }
        let row = area.take_top(ROW);
        if button(ui, "settings:welcome", Rect::new(row.x, row.y + 4.0, 240.0, 40.0), "Run first-time setup", ButtonKind::Stone, true) {
            actions.push(SettingsPageAction::Welcome);
        }
        title(ui, &mut area, "About");
        line(ui, &mut area, &format!("One Click 24, version {}", env!("CARGO_PKG_VERSION")), 16.0, TEXT);
        if let Some(home) = &status.home {
            line(ui, &mut area, &format!("Folder: {home}"), 14.0, MUTED);
        }
        line(ui, &mut area, "License: GPL-3.0. The bot is written with reference to MCXboxBroadcast (GPL-3.0).", 14.0, MUTED);
        line(ui, &mut area, "Not an official Minecraft product. Not approved by or associated with Mojang or Microsoft.", 14.0, MUTED);
    });
    actions
}

fn versions_section(ui: &mut Ui, area: &mut Rect, view: &VersionsView, actions: &mut Vec<SettingsPageAction>) {
    title(ui, area, "Server versions");
    let installed = view.installed.unwrap_or_default();
    let text = match view.installed {
        None => "Reading the installed versions…".to_string(),
        Some([]) => "None installed yet.".to_string(),
        Some(list) => format!("Installed: {}", list.join(", ")),
    };
    line(ui, area, &text, 16.0, TEXT);
    let row = area.take_top(ROW);
    let label = if view.checking { "Checking…" } else { "Check for new versions" };
    if button(ui, "settings:versions:check", Rect::new(row.x, row.y + 4.0, 240.0, 40.0), label, ButtonKind::Stone, !view.checking) {
        actions.push(SettingsPageAction::CheckVersions);
    }
    match view.online {
        Some(Ok(online)) => {
            let newest_here = installed.contains(&online.newest);
            let words = if newest_here { format!("The newest server is {}. You have it.", online.newest) } else { format!("The newest server is {}.", online.newest) };
            line(ui, area, &words, 16.0, if newest_here { RUNNING } else { GOLD });
            let row = area.take_top(ROW);
            let mut x = row.x;
            let missing = online.all.iter().filter(|v| !installed.contains(v)).take(6);
            for v in missing {
                let label = format!("Download {v}");
                let w = ui.measure.text(&label, &ButtonKind::Stone.label()).w + 32.0;
                if x + w > row.right() {
                    break;
                }
                let kind = if *v == online.newest { ButtonKind::Gold } else { ButtonKind::Stone };
                if button(ui, &format!("settings:versions:get:{v}"), Rect::new(x, row.y + 4.0, w, 40.0), &label, kind, view.installing.is_none()) {
                    actions.push(SettingsPageAction::Install(v.clone()));
                }
                x += w + 8.0;
            }
        }
        Some(Err(why)) => line(ui, area, &format!("Could not read the versions: {why}"), 14.0, PROBLEM),
        None => {}
    }
    if let Some(v) = view.installing {
        line(ui, area, &format!("Downloading server {v}… This takes a few minutes."), 14.0, GOLD);
    }
    line(ui, area, "Servers come from minecraft.net. Downloading one means you accept the Minecraft EULA and Privacy Policy.", 14.0, MUTED);
    line(ui, area, "Change a world's version from its menu: it is backed up first.", 14.0, MUTED);
}

/// The fields of the bot settings page, until saved.
#[derive(Clone, Debug)]
pub struct BotForm {
    pub id: String,
    pub host: TextEdit,
    pub world: TextEdit,
    pub seconds: TextEdit,
    pub accept_friends: bool,
    pub allow_ipv6: bool,
    pub hide_old_sessions: bool,
}

impl BotForm {
    pub fn of(account: &Account) -> BotForm {
        let s = &account.settings;
        BotForm {
            id: account.id.clone(),
            host: TextEdit::new(s.host_name.as_deref().unwrap_or("")),
            world: TextEdit::new(s.world_name.as_deref().unwrap_or("")),
            seconds: TextEdit::new(&s.update_seconds.to_string()),
            accept_friends: s.accept_friends,
            allow_ipv6: s.allow_ipv6,
            hide_old_sessions: s.hide_old_sessions,
        }
    }

    /// The settings the form holds, or why they cannot be saved.
    fn settings(&self) -> Result<BotSettings, &'static str> {
        let seconds = self.seconds.text.trim().parse::<u64>().ok().filter(|s| (FASTEST_UPDATE..=3600).contains(s)).ok_or("Update every 20 to 3600 seconds.")?;
        let text = |edit: &TextEdit| Some(edit.text.trim().to_string()).filter(|t| !t.is_empty());
        let (host, world) = (text(&self.host), text(&self.world));
        if host.iter().chain(world.iter()).any(|t| t.chars().count() > 64) {
            return Err("A name can have up to 64 letters.");
        }
        Ok(BotSettings { host_name: host, world_name: world, update_seconds: seconds, accept_friends: self.accept_friends, allow_ipv6: self.allow_ipv6, hide_old_sessions: self.hide_old_sessions })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum BotAction {
    Back,
    Save(BotSettings),
    SignInAgain,
    Remove,
}

/// One account's bot settings: Account, How it looks, Friends, Connection, Advanced.
pub fn bot_page(ui: &mut Ui, area: Rect, account: &Account, form: &mut BotForm) -> Vec<BotAction> {
    let mut actions = Vec::new();
    scroll(ui, "page:bot", area, 52.0 + 44.0 + 48.0 + (GAP + TITLE) * 5.0 + ROW * 9.0 + 26.0 * 6.0 + 40.0, |ui, mut area| {
        let row = area.take_top(52.0);
        if button(ui, "bot:back", Rect::new(row.x, row.y, 150.0, 40.0), "← Settings", ButtonKind::Stone, true) {
            actions.push(BotAction::Back);
        }
        ui.shape(Shape::Text { rect: area.take_top(44.0), text: format!("Bot of {}", account.gamertag), style: TextStyle::new(32.0, TEXT).bold().shadowed() });
        let saved = BotForm::of(account);
        let wanted = form.settings();
        let changed = wanted.as_ref().is_ok_and(|w| *w != account.settings) || (wanted.is_err() && saved.seconds.text != form.seconds.text);
        let mut bar = area.take_top(48.0);
        let save = bar.take_right(170.0);
        match &wanted {
            Err(why) => ui.shape(Shape::Text { rect: bar, text: (*why).into(), style: TextStyle::new(15.0, PROBLEM) }),
            Ok(_) if changed => ui.shape(Shape::Text { rect: bar, text: "Not saved yet.".into(), style: TextStyle::new(15.0, GOLD) }),
            Ok(_) => {}
        }
        if button(ui, "bot:save", Rect::new(save.x, save.y + 4.0, save.w, 40.0), "Save changes", ButtonKind::Gold, changed && wanted.is_ok())
            && let Ok(settings) = wanted
        {
            actions.push(BotAction::Save(settings));
        }

        title(ui, &mut area, "Account");
        let (state, color) = bot_state(account);
        ui.shape(Shape::Text { rect: area.take_top(26.0), text: format!("{} · xuid {}", account.gamertag, account.xuid), style: TextStyle::new(16.0, TEXT) });
        ui.shape(Shape::Text { rect: area.take_top(26.0), text: state.into(), style: TextStyle::new(15.0, color) });
        let row = area.take_top(ROW);
        if button(ui, "bot:signin", Rect::new(row.x, row.y + 4.0, 170.0, 40.0), "Sign in again", ButtonKind::Stone, true) {
            actions.push(BotAction::SignInAgain);
        }
        if button(ui, "bot:remove", Rect::new(row.x + 182.0, row.y + 4.0, 170.0, 40.0), "Remove account…", ButtonKind::Danger, true) {
            actions.push(BotAction::Remove);
        }

        title(ui, &mut area, "How it looks");
        for (key, words, edit) in [("bot:host", "Host name", &mut form.host), ("bot:world", "World name", &mut form.world)] {
            let row = area.take_top(ROW);
            let w = 320.0_f32.min(row.w * 0.55);
            ui.shape(Shape::Text { rect: Rect::new(row.x, row.y, row.w - w - 12.0, row.h), text: words.into(), style: TextStyle::new(16.0, TEXT) });
            field(ui, key, Rect::new(row.right() - w, row.y + 6.0, w, 36.0), edit, "From the server");
        }
        line(ui, &mut area, "Empty fields take the names the server gives.", 14.0, MUTED);

        title(ui, &mut area, "Friends");
        switch_row(ui, &mut area, "bot:accept", "Accept friend requests", &mut form.accept_friends);
        line(ui, &mut area, "Friends of this account see its world. A list with add and remove comes later.", 14.0, MUTED);

        title(ui, &mut area, "Connection");
        let row = area.take_top(ROW);
        ui.shape(Shape::Text { rect: Rect::new(row.x, row.y, row.w - 140.0, row.h), text: "Update the world every (seconds)".into(), style: TextStyle::new(16.0, TEXT) });
        field(ui, "bot:seconds", Rect::new(row.right() - 120.0, row.y + 6.0, 120.0, 36.0), &mut form.seconds, "60");
        switch_row(ui, &mut area, "bot:ipv6", "Allow IPv6", &mut form.allow_ipv6);

        title(ui, &mut area, "Advanced");
        switch_row(ui, &mut area, "bot:hide", "Hide old sessions", &mut form.hide_old_sessions);
    });
    actions
}

/// Where the Add account dialog is.
#[derive(Clone, Debug, PartialEq)]
pub enum SignIn {
    /// The engine is asking Microsoft for a code.
    Asking,
    Code { code: String, uri: String },
    Done(String),
    Failed(String),
}

#[derive(Clone, Debug, PartialEq)]
pub enum SignInAction {
    Open(String),
    Close,
}

/// The Add account dialog.
pub fn sign_in_dialog(ui: &mut Ui, state: &SignIn) -> Option<SignInAction> {
    let intro = "Sign in the bot's Xbox account. Not the one you play with.";
    match state {
        SignIn::Asking => {
            let answer = dialog_with(ui, "Add an Xbox account", intro, &[("Cancel", ButtonKind::Stone, true)], 40.0, |ui, r| {
                ui.shape(Shape::Text { rect: r, text: "Asking Microsoft for a code…".into(), style: TextStyle::new(16.0, MUTED) });
            });
            answer.map(|_| SignInAction::Close)
        }
        SignIn::Code { code, uri } => {
            let buttons = [("Open microsoft.com/link", ButtonKind::Gold, true), ("Copy code", ButtonKind::Stone, true), ("Cancel", ButtonKind::Stone, true)];
            let shown = code.clone();
            let answer = dialog_with(ui, "Add an Xbox account", intro, &buttons, 110.0, |ui, mut r| {
                ui.shape(Shape::Text { rect: r.take_top(64.0), text: shown, style: TextStyle::new(44.0, GOLD).bold().mono().aligned(Align::Center) });
                ui.shape(Shape::Text { rect: r.take_top(30.0), text: "Enter this code on that page. This window waits for you.".into(), style: TextStyle::new(15.0, MUTED).aligned(Align::Center) });
            });
            match answer {
                Some(0) => Some(SignInAction::Open(uri.clone())),
                Some(1) => {
                    ui.copy(code);
                    None
                }
                Some(_) => Some(SignInAction::Close),
                None => None,
            }
        }
        SignIn::Done(words) | SignIn::Failed(words) => {
            let color = if matches!(state, SignIn::Done(_)) { RUNNING } else { PROBLEM };
            let answer = dialog_with(ui, "Add an Xbox account", intro, &[("Done", ButtonKind::Gold, true)], 40.0, |ui, r| {
                ui.shape(Shape::Text { rect: r, text: words.clone(), style: TextStyle::new(16.0, color) });
            });
            answer.map(|_| SignInAction::Close)
        }
    }
}
