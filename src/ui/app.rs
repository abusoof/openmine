//! The whole window's interface: sidebar, pages, dialogs and the banner. `frame` turns the
//! engine's state and the input into shapes and into effects for the window to carry out.

use crate::engine::{Reply, Request, WorldAction};
use crate::json::Json;
use crate::ui::ctx::{Input, Key, Ui, UiMemory};
use crate::ui::draw::{Frame, Measure, Shape, TextStyle};
use crate::ui::edit::Clipboard;
use crate::ui::geom::{Rect, Size};
use crate::ui::home::{HomeAction, PAD_SIDE, PAD_TOP, home};
use crate::ui::edit::TextEdit;
use crate::ui::accounts::{BotAction, BotForm, SettingsPageAction, SignIn, SignInAction, UpdateState, VersionsView, bot_page, settings_page, sign_in_dialog};
use crate::ui::settings::{SettingsAction, SettingsData, SettingsForm, read_extras, read_rules, read_settings, settings_tab};
use crate::ui::players::{PlayerAction, PlayerList, players_tab, read_players};
use crate::ui::packs::{LibraryAction, ModAction, PackRow, Shelf, WorldMods, WorldPacks, library_page, mods_tab, read_library, read_world_mods, read_world_packs};
use crate::ui::setup::{ModpackAction, ModpackRow, SetupForm, modpacks_page, read_modpacks, read_setup, setup_page};
use crate::ui::welcome::{Finding, NetState, WelcomeAction, findings_dialog, read_findings, read_net, welcome_page};
use crate::ui::world::{BackupAction, BackupForm, BackupList, ConsoleState, HeaderAction, MenuChoice, Series, Tab, backup_date, backups_tab, console, header, overview, read_backups};
use crate::win::pick::PickKind;
use std::path::PathBuf;
use crate::ui::icons::{HOME, LOGO, MODPACKS, MODS, RESOURCE_PACKS, SETTINGS, SHADERS, WORLD_SETUP};
use crate::ui::link::LinkState;
use crate::ui::model::{State, Status};
use crate::ui::theme::{MUTED, PROBLEM, TEXT};
use crate::ui::widgets::{ButtonKind, button, dialog, dialog_with, field, icon_button};
use std::collections::HashMap;
use std::time::{Duration, Instant};

pub const SIDEBAR: f32 = 210.0;
const BANNER_H: f32 = 52.0;
/// How long "Starting the engine…" shows before the window offers to start it again.
const ENGINE_WAIT: Duration = Duration::from_secs(20);
/// How often an open Overview asks for metrics: as often as the engine samples.
const METRICS_EVERY: Duration = Duration::from_secs(10);
/// The Players tab asks again this often, to follow who is online.
const PLAYERS_EVERY: Duration = Duration::from_secs(10);
/// How long players are warned before a restart that applies settings.
const RESTART_WARNING: Duration = Duration::from_secs(10);

#[derive(Clone, Debug, PartialEq)]
pub enum Page {
    Home,
    World { id: String, tab: Tab },
    /// The app's settings.
    Settings,
    /// One account's bot settings.
    Account(String),
    /// The Mods, Resource Packs or Shaders page.
    Library(Shelf),
    /// First-time setup.
    Welcome,
    /// What new worlds start with.
    Setup,
    Modpacks,
    /// Maps and packs to download from CurseForge.
    Browse,
    /// Comes in the next update (Stage 3b or 3c).
    Soon(&'static str),
    /// Comes in a later version (Stage 4 and after).
    Later(&'static str),
}

/// What the window must do for the interface.
#[derive(Clone, Debug, PartialEq)]
pub enum Effect {
    Send(Request),
    /// Start `oc24.exe --engine`.
    StartEngine,
    Redraw,
    /// Follow this world's log for the Console, or stop following.
    FollowLog(Option<String>),
    /// Open the Windows picker; the answer comes back through `App::picked`.
    Pick { kind: PickKind, purpose: Purpose },
    /// Run the elevated helper (Windows asks first) in the engine's `home`; the answer comes
    /// back through `App::admin_done`.
    Admin { task: AdminTask, home: PathBuf },
    /// Open an https address in the browser.
    OpenUrl(String),
}

/// What the elevated helper is asked to do.
#[derive(Clone, Debug, PartialEq)]
pub enum AdminTask {
    /// Let this world's server through the firewall.
    Firewall(String),
    /// Make or remove the logon task.
    Autostart(bool),
    /// Put the downloaded update in place and restart (not elevated).
    Update,
}

/// An open dialog and what each of its buttons does.
#[derive(Clone, Debug, PartialEq)]
struct Dialog {
    title: String,
    body: String,
    buttons: Vec<(String, ButtonKind, Option<Request>)>,
}

pub struct App {
    pub page: Page,
    dialog: Option<Dialog>,
    pub banner: Option<String>,
    pub memory: UiMemory,
    /// The last status the engine gave.
    status: Option<Status>,
    /// When the window last started the engine; `None` once it answers.
    pub(crate) engine_start: Option<Instant>,
    asked_engine: bool,
    /// The world of the last Start sent, for a "busy" answer.
    last_start: Option<String>,
    born: Instant,
    /// Requests sent and not answered yet, by ticket.
    pub(crate) sent: HashMap<u64, Request>,
    next_ticket: u64,
    /// Added to the clock, so tests can move time on.
    pub(crate) skew: Duration,
    /// The Overview's message for everyone.
    pub(crate) say: TextEdit,
    /// The last metrics, and the world they belong to.
    series: Option<(String, Series)>,
    /// When the open Overview last asked for metrics; `None` when it is not open.
    metrics_asked: Option<(String, Instant)>,
    /// The world whose log the window follows, for the open Console.
    following: Option<String>,
    /// The followed log's lines; the window fills them in.
    pub console: Vec<String>,
    pub(crate) console_search: TextEdit,
    pub(crate) console_command: TextEdit,
    console_stick: bool,
    /// The open Backups tab's list, and the world it belongs to.
    backup_list: Option<(String, BackupList)>,
    pub(crate) backup_form: BackupForm,
    /// The world the open Backups tab asked about; `None` asks again.
    backups_asked: Option<String>,
    /// An open dialog with fields.
    form: Option<Form>,
    /// The installed versions, once the engine said.
    versions: Option<Vec<String>>,
    /// The section a world is being added to: its account and title.
    adding: Option<(Option<String>, String)>,
    /// Add requests whose new world goes to an account once made.
    give_to: Vec<(Request, String)>,
    /// Requests to send with the next frame.
    queued: Vec<Request>,
    /// The Players tab's list, and of which world.
    players: Option<(String, PlayerList)>,
    /// When the open Players tab last asked, and for which world.
    players_asked: Option<(String, Instant)>,
    add_player: TextEdit,
    /// The world a `FindPlayer` is for: its answer is allowed there.
    find_for: Option<String>,
    /// The Settings tab's reads, and of which world.
    settings: Option<(String, SettingsData)>,
    settings_form: SettingsForm,
    /// The world whose open Settings tab has asked.
    settings_asked: Option<String>,
    /// When a world warned of a restart to apply settings, it restarts at this time.
    restart_at: Option<(String, Instant)>,
    /// The Add account dialog.
    signin: Option<SignIn>,
    /// The bot settings page's fields.
    bot_form: Option<BotForm>,
    /// A new world whose firewall rule the dialog offers.
    firewall_ask: Option<String>,
    /// Effects decided outside `frame`, sent with the next frame.
    later: Vec<Effect>,
    /// The world whose Change version dialog waits for the installed list.
    change_for: Option<String>,
    /// What the internet has, once asked on the Settings page.
    online: Option<std::result::Result<OnlineVersions, String>>,
    checking: bool,
    /// The version being downloaded.
    installing: Option<String>,
    library: Option<std::result::Result<Vec<PackRow>, String>>,
    library_asked: bool,
    library_adding: bool,
    /// The packs of one world, and which world was last asked.
    world_packs: Option<(String, WorldPacks)>,
    world_mods: Option<(String, WorldMods)>,
    packs_asked: Option<String>,
    /// A dialog that offers a list to choose from.
    chooser: Option<Chooser>,
    setup: SetupForm,
    setup_asked: bool,
    modpacks: Option<std::result::Result<Vec<ModpackRow>, String>>,
    modpacks_asked: bool,
    net: NetState,
    /// Fix join problems: the world and what was found.
    join_report: Option<(String, Vec<Finding>)>,
    /// First-time setup was shown (or not needed) this run.
    welcomed: bool,
    /// Download the newest server once the online list arrives.
    install_newest: bool,
    update: UpdateState,
    browse: crate::ui::browse::Browse,
}

#[derive(Clone, Debug)]
struct Chooser {
    title: String,
    body: String,
    items: Vec<(String, Request)>,
}

/// The server versions on the internet.
#[derive(Clone, Debug, PartialEq)]
pub struct OnlineVersions {
    pub newest: String,
    pub all: Vec<String>,
}

/// A dialog with fields.
#[derive(Clone, Debug, PartialEq)]
enum Form {
    Rename { id: String, old: String, name: TextEdit },
    Clone { id: String, old: String, name: TextEdit },
    Add(AddStep),
}

#[derive(Clone, Debug, PartialEq)]
enum AddStep {
    Choose,
    New { name: TextEdit, version: Option<String> },
    World { source: String, name: TextEdit, version: Option<String> },
}

/// What a picker was opened for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Purpose {
    Picture(String),
    BackupFolder(String),
    ImportServer,
    ImportWorld,
    /// A `.mcworld` file to import.
    ImportFile,
    /// A pack file for the library.
    AddPack,
    /// A mod, texture pack or world file for this world's Mods tab.
    InstallMod(String),
    ImportModpack,
    /// The folder to export this modpack to.
    ExportModpack(String),
    DefaultBackupFolder,
    /// The folder to export this world to.
    ExportTo(String),
}

impl Purpose {
    pub fn title(&self) -> &'static str {
        match self {
            Purpose::Picture(_) => "Choose a picture",
            Purpose::BackupFolder(_) => "Choose a folder for the backups",
            Purpose::ImportServer => "Choose a server folder",
            Purpose::ImportWorld => "Choose a world folder",
            Purpose::ImportFile => "Choose a .mcworld file",
            Purpose::AddPack => "Choose a .mcpack, .mcaddon or .zip file",
            Purpose::InstallMod(_) => "Choose a mod, texture pack or world file",
            Purpose::ImportModpack => "Choose a modpack file",
            Purpose::ExportModpack(_) => "Choose where to save the modpack",
            Purpose::DefaultBackupFolder => "Choose a folder for the backups",
            Purpose::ExportTo(_) => "Choose where to save the .mcworld file",
        }
    }
}

impl Default for App {
    fn default() -> App {
        App::new()
    }
}

/// The library is sorted into pages by what each pack really is; Browse finds new ones.
const SIDE_PAGES: [(&str, &crate::ui::draw::Art); 6] = [("Browse", &MODPACKS), ("Mods", &MODS), ("Texture Packs", &RESOURCE_PACKS), ("Vibrant Visuals", &SHADERS), ("World Setup", &WORLD_SETUP), ("Modpacks", &MODPACKS)];

impl App {
    pub fn new() -> App {
        App {
            page: Page::Home,
            dialog: None,
            banner: None,
            memory: UiMemory::default(),
            status: None,
            engine_start: None,
            asked_engine: false,
            last_start: None,
            born: Instant::now(),
            sent: HashMap::new(),
            next_ticket: 1,
            skew: Duration::ZERO,
            say: TextEdit::default(),
            series: None,
            metrics_asked: None,
            following: None,
            console: Vec::new(),
            console_search: TextEdit::default(),
            console_command: TextEdit::default(),
            console_stick: true,
            backup_list: None,
            backup_form: BackupForm::default(),
            backups_asked: None,
            form: None,
            versions: None,
            adding: None,
            give_to: Vec::new(),
            queued: Vec::new(),
            players: None,
            players_asked: None,
            add_player: TextEdit::default(),
            find_for: None,
            settings: None,
            settings_form: SettingsForm::default(),
            settings_asked: None,
            restart_at: None,
            signin: None,
            bot_form: None,
            firewall_ask: None,
            later: Vec::new(),
            change_for: None,
            online: None,
            checking: false,
            installing: None,
            library: None,
            library_asked: false,
            library_adding: false,
            world_packs: None,
            world_mods: None,
            packs_asked: None,
            chooser: None,
            setup: SetupForm::default(),
            setup_asked: false,
            modpacks: None,
            modpacks_asked: false,
            net: NetState::NotAsked,
            join_report: None,
            welcomed: false,
            install_newest: false,
            browse: Default::default(),
            update: UpdateState::NotAsked,
        }
    }

    fn now(&self) -> Instant {
        Instant::now() + self.skew
    }

    /// Notes a request the window is sending, and gives it the ticket its reply will carry.
    pub fn track(&mut self, request: &Request) -> u64 {
        let ticket = self.next_ticket;
        self.next_ticket += 1;
        self.sent.insert(ticket, request.clone());
        ticket
    }

    /// An answer from the engine. A "busy" refusal asks whether to stop the other world.
    pub fn reply(&mut self, ticket: u64, reply: Reply) {
        let asked = self.sent.remove(&ticket);
        if let Some(asked) = &asked
            && let Some(at) = self.give_to.iter().position(|(r, _)| r == asked)
        {
            let (_, account) = self.give_to.remove(at);
            if reply.ok
                && let Some(id) = reply.data.get("id").and_then(Json::str)
            {
                self.queued.push(Request::World { id: id.to_string(), action: WorldAction::SetAccount(Some(account)) });
            }
        }
        if matches!(asked, Some(Request::AccountAdd)) && self.signin.is_some() {
            if reply.ok
                && let (Some(login), Some(code), Some(uri)) = (reply.data.get("login").and_then(Json::str), reply.data.get("code").and_then(Json::str), reply.data.get("uri").and_then(Json::str))
            {
                self.signin = Some(SignIn::Code { code: code.into(), uri: uri.into() });
                self.queued.push(Request::AccountWait { login: login.into() });
            } else {
                self.signin = Some(SignIn::Failed(reply.message));
            }
            return;
        }
        if matches!(asked, Some(Request::AccountWait { .. })) && self.signin.is_some() {
            self.signin = Some(if reply.ok { SignIn::Done(reply.message) } else { SignIn::Failed(reply.message) });
            return;
        }
        if reply.ok
            && let (Some(id), Some(Json::Arr(admin))) = (reply.data.get("id").and_then(Json::str), reply.data.get("admin"))
            && !admin.is_empty()
        {
            // A new world: friends outside reach it only through the firewall.
            self.firewall_ask = Some(id.to_string());
        }
        if asked == Some(Request::Versions) && reply.ok {
            // A failed read keeps "none read yet" and shows why in the banner, not "none installed".
            let versions = match reply.data.get("versions") {
                Some(Json::Arr(items)) => items.iter().filter_map(Json::str).map(String::from).collect(),
                _ => Vec::new(),
            };
            self.versions = Some(versions);
            if let Some(id) = self.change_for.take() {
                self.ask_version(&id);
            }
            return;
        }
        if asked == Some(Request::CheckUpdate) {
            self.update = if !reply.ok {
                UpdateState::Said(reply.message)
            } else if reply.data.get("newer").and_then(Json::bool) == Some(true) {
                UpdateState::Newer { version: reply.data.get("version").and_then(Json::str).unwrap_or_default().to_string(), notes: reply.data.get("notes").and_then(Json::str).unwrap_or_default().to_string() }
            } else {
                UpdateState::Said(reply.message)
            };
            return;
        }
        if asked == Some(Request::DownloadUpdate) {
            if !reply.ok {
                self.banner = Some(format!("The update was not downloaded: {}", reply.message));
            }
            self.update = if reply.ok && reply.message.contains("Restart") { UpdateState::Ready(reply.message) } else { UpdateState::Said(reply.message) };
            return;
        }
        if asked == Some(Request::NetworkCheck) {
            self.net = if reply.ok { NetState::Done(read_net(&reply.data)) } else { NetState::Failed(reply.message) };
            return;
        }
        if let Some(Request::Diagnose { world }) = &asked
            && reply.ok
        {
            self.join_report = Some((self.name(world), read_findings(&reply.data)));
            return;
        }
        if matches!(asked, Some(Request::OpenPorts { .. })) && reply.ok {
            self.banner = Some(reply.message);
            return;
        }
        if asked == Some(Request::WorldSetup) {
            if reply.ok {
                self.setup.load(read_setup(&reply.data));
            }
            return;
        }
        if matches!(asked, Some(Request::SetWorldSetup(_))) {
            self.setup_asked = false;
        }
        if asked == Some(Request::Modpacks) {
            self.modpacks = Some(if reply.ok { Ok(read_modpacks(&reply.data)) } else { Err(reply.message) });
            return;
        }
        if matches!(asked, Some(Request::ModpackFromWorld { .. } | Request::ModpackDelete { .. } | Request::ModpackImport { .. })) && reply.ok {
            self.modpacks_asked = false;
            self.library_asked = false;
        }
        if matches!(asked, Some(Request::ModpackExport { .. } | Request::ModpackApply { .. } | Request::BackupFolder(_))) && reply.ok {
            self.packs_asked = None;
            self.banner = Some(reply.message);
            return;
        }
        if let Some(request @ (Request::StoreKey(_) | Request::StoreSearch { .. } | Request::StoreInstall { .. })) = &asked {
            if matches!(request, Request::StoreInstall { .. }) {
                self.packs_asked = None;
                self.library_asked = false;
            }
            if let Some(url) = self.browse.reply(request, &reply) {
                self.later.push(Effect::OpenUrl(url));
            }
            if matches!(request, Request::StoreInstall { .. }) && reply.ok {
                self.library_asked = false;
                if let Some(id) = reply.data.get("id").and_then(Json::str)
                    && matches!(reply.data.get("admin"), Some(Json::Arr(admin)) if !admin.is_empty())
                {
                    self.firewall_ask = Some(id.to_string());
                }
            }
            return;
        }
        if asked == Some(Request::Library) {
            self.library = Some(if reply.ok { Ok(read_library(&reply.data)) } else { Err(reply.message) });
            return;
        }
        if matches!(asked, Some(Request::LibraryAdd { .. })) {
            self.library_adding = false;
        }
        if matches!(asked, Some(Request::LibraryAdd { .. } | Request::LibraryRemove { .. } | Request::LibraryDefault { .. })) && reply.ok {
            self.library_asked = false;
        }
        if let Some(Request::World { id, action: WorldAction::Mods }) = &asked {
            if reply.ok {
                self.world_mods = Some((id.clone(), read_world_mods(&reply.data)));
            }
            return;
        }
        if let Some(Request::World { action: WorldAction::InstallMod(_) | WorldAction::InstallLibrary { .. } | WorldAction::SetMod { .. } | WorldAction::UndoMod(_), .. }) = &asked {
            self.packs_asked = None;
            self.library_asked = false;
            self.banner = Some(reply.message);
            return;
        }
        if let Some(Request::World { id, action: WorldAction::Packs }) = &asked {
            if reply.ok {
                self.world_packs = Some((id.clone(), read_world_packs(&reply.data)));
            }
            return;
        }
        if let Some(Request::World { action: WorldAction::AddPack { .. } | WorldAction::SetPack { .. } | WorldAction::MovePack { .. } | WorldAction::RemovePack { .. } | WorldAction::BetaApis, .. }) = &asked {
            self.packs_asked = None;
            self.library_asked = false;
        }
        if asked == Some(Request::OnlineVersions) {
            self.checking = false;
            self.online = Some(if reply.ok {
                let list = |key: &str| match reply.data.get(key) {
                    Some(Json::Arr(items)) => items.iter().filter_map(Json::str).map(String::from).collect(),
                    _ => Vec::new(),
                };
                Ok(OnlineVersions { newest: reply.data.get("newest").and_then(Json::str).unwrap_or_default().to_string(), all: list("versions") })
            } else {
                Err(reply.message)
            });
            if std::mem::take(&mut self.install_newest) {
                self.installing = None;
                match &self.online {
                    Some(Ok(online)) if !online.newest.is_empty() => {
                        self.installing = Some(online.newest.clone());
                        self.queued.push(Request::InstallVersion { version: online.newest.clone() });
                    }
                    Some(Err(why)) => self.banner = Some(format!("Could not read the newest version: {why}")),
                    _ => {}
                }
            }
            return;
        }
        if matches!(asked, Some(Request::InstallVersion { .. })) {
            self.installing = None;
        }
        if matches!(asked, Some(Request::InstallVersion { .. })) && reply.ok {
            // The installed list changed.
            self.queued.push(Request::Versions);
        }
        if matches!(asked, Some(Request::World { action: WorldAction::Export(_), .. })) && reply.ok {
            self.banner = Some(reply.message);
            return;
        }
        if let Some(Request::World { id, action: WorldAction::Metrics }) = asked {
            // Asked every 10 s: a failure would only repeat in the banner.
            if reply.ok {
                self.series = Some((id, Series::from_json(&reply.data)));
            }
            return;
        }
        if let Some(Request::World { id, action: WorldAction::Backups }) = &asked
            && reply.ok
        {
            let (list, form) = read_backups(&reply.data);
            self.backup_list = Some((id.clone(), list));
            self.backup_form = form;
            return;
        }
        if let Some(Request::World { id, action: WorldAction::Players }) = &asked
            && reply.ok
        {
            self.players = Some((id.clone(), read_players(&reply.data)));
            return;
        }
        if let Some(Request::World { action: WorldAction::SetPlayer { .. } | WorldAction::RemovePlayer(_) | WorldAction::Command(_), .. }) = &asked {
            // Who is allowed, their roles or who is online changed: the open tab asks again.
            self.players_asked = None;
        }
        if let Some(Request::FindPlayer { .. }) = &asked
            && reply.ok
            && let (Some(id), Some(xuid), Some(name)) = (self.find_for.take(), reply.data.get("xuid").and_then(Json::str), reply.data.get("name").and_then(Json::str))
        {
            self.add_player = TextEdit::default();
            let action = WorldAction::SetPlayer { xuid: xuid.into(), name: name.into(), allowed: true, ignores_limit: false, role: Some("member".into()) };
            self.queued.push(Request::World { id, action });
            return;
        }
        if let Some(Request::World { id, action: action @ (WorldAction::Settings | WorldAction::GameRules | WorldAction::Extras) }) = &asked {
            self.take_settings(id, action, &reply);
            return;
        }
        if let Some(Request::World { id, action }) = &asked
            && self.settings.as_ref().is_some_and(|(of, _)| of == id)
        {
            let again = match action {
                WorldAction::SetSettings(_) => Some(WorldAction::Settings),
                WorldAction::SetGameRule { .. } | WorldAction::SetDefaultRole(_) => Some(WorldAction::GameRules),
                WorldAction::SetLimits(_) | WorldAction::SetWords(_) | WorldAction::SetModules(_) => Some(WorldAction::Extras),
                _ => None,
            };
            if let Some(again) = again {
                self.queued.push(Request::World { id: id.clone(), action: again });
            }
            if matches!(action, WorldAction::SetWords(_)) && reply.ok {
                self.settings_form.word = TextEdit::default();
            }
        }
        if let Some(Request::World { action: WorldAction::Backup | WorldAction::Restore(_) | WorldAction::SetBackup { .. }, .. }) = &asked {
            // The list and the settings changed: the open tab asks again.
            self.backups_asked = None;
        }
        if reply.ok {
            if !reply.warnings.is_empty() {
                self.banner = Some(reply.warnings.join(" "));
            }
            return;
        }
        if let (Some(busy), Some(id)) = (reply.data.get("busy").and_then(Json::str), self.last_start.clone()) {
            self.ask_start_alone(&id, busy);
            return;
        }
        self.banner = Some(reply.message);
    }

    /// The elevated helper's answer.
    pub fn admin_done(&mut self, task: AdminTask, result: std::result::Result<(), String>) {
        match (task, result) {
            (AdminTask::Firewall(id), Ok(())) => self.banner = Some(format!("The firewall now lets friends reach {}.", self.name(&id))),
            (AdminTask::Firewall(id), Err(e)) => {
                self.banner = Some(format!("The firewall rule was not added ({e}). Players on your network can join; friends outside cannot until you add it from the world menu of {}.", self.name(&id)));
            }
            (AdminTask::Autostart(on), Ok(())) => self.queued.push(Request::Autostart(on)),
            (AdminTask::Autostart(_), Err(e)) => self.banner = Some(format!("Start with Windows was not changed: {e}")),
            (AdminTask::Update, Ok(())) => {}
            (AdminTask::Update, Err(e)) => {
                self.banner = Some(format!("The update was not put in place: {e}"));
                self.update = UpdateState::NotAsked;
            }
        }
    }

    fn chooser(&mut self, ui: &mut Ui, effects: &mut Vec<Effect>) {
        let Some(open) = self.chooser.clone() else { return };
        let shown = open.items.len().min(7);
        let height = if shown == 0 { 0.0 } else { shown as f32 * 48.0 - 8.0 };
        let body = if open.items.is_empty() && !open.body.is_empty() { format!("{} Nothing to add.", open.body) } else { open.body.clone() };
        let mut chosen = None;
        let answer = dialog_with(ui, &open.title, &body, &[("Cancel", ButtonKind::Stone, true)], height, |ui, r| {
            for (i, (label, _)) in open.items.iter().take(shown).enumerate() {
                if button(ui, &format!("chooser:{i}"), Rect::new(r.x, r.y + i as f32 * 48.0, r.w, 40.0), label, ButtonKind::Stone, true) {
                    chosen = Some(i);
                }
            }
        });
        if let Some(i) = chosen {
            self.chooser = None;
            effects.push(Effect::Send(open.items[i].1.clone()));
        } else if answer.is_some() {
            self.chooser = None;
        }
    }

    /// The Change version dialog: the installed versions newer than the world's.
    fn ask_version(&mut self, id: &str) {
        let Some(world) = self.status.as_ref().and_then(|s| s.world(id)).cloned() else { return };
        let number = |v: &str| v.split('.').map(|p| p.parse::<u32>().unwrap_or(0)).collect::<Vec<_>>();
        let newer: Vec<String> = self.versions.iter().flatten().filter(|v| number(v) > number(&world.version)).cloned().collect();
        let mut buttons: Vec<(String, ButtonKind, Option<Request>)> =
            newer.iter().take(4).map(|v| (v.clone(), ButtonKind::Gold, Some(Request::World { id: id.to_string(), action: WorldAction::SetVersion(v.clone()) }))).collect();
        buttons.push(("Cancel".into(), ButtonKind::Stone, None));
        let body = if newer.is_empty() {
            format!("{} uses {}. No newer version is installed: download one in Settings > Server versions.", world.name, world.version)
        } else {
            format!("{} uses {}. It is backed up first, and cannot go back to an older version afterwards.", world.name, world.version)
        };
        self.dialog = Some(Dialog { title: format!("Change the version of {}", world.name), body, buttons });
    }

    fn start_sign_in(&mut self, effects: &mut Vec<Effect>) {
        self.signin = Some(SignIn::Asking);
        effects.push(Effect::Send(Request::AccountAdd));
    }

    fn ask_remove_account(&mut self, id: String, gamertag: &str) {
        self.dialog = Some(Dialog {
            title: format!("Remove {gamertag}?"),
            body: "Its saved sign-in is deleted and its worlds become Local only. The worlds stay on this PC.".into(),
            buttons: vec![("Remove".into(), ButtonKind::Danger, Some(Request::AccountRemove { id })), ("Cancel".into(), ButtonKind::Stone, None)],
        });
    }

    fn admin(&self, task: AdminTask) -> Option<Effect> {
        let home = self.status.as_ref()?.home.clone()?;
        Some(Effect::Admin { task, home: PathBuf::from(home) })
    }

    /// The picker's answer; `None` when it was cancelled, which changes nothing.
    pub fn picked(&mut self, purpose: Purpose, path: Option<PathBuf>) {
        let Some(path) = path else { return };
        let path = path.to_string_lossy().into_owned();
        match purpose {
            Purpose::BackupFolder(id) => {
                if self.backups_asked.as_ref() == Some(&id) {
                    self.backup_form.dir = Some(path);
                }
            }
            Purpose::Picture(id) => self.queued.push(Request::World { id, action: WorldAction::SetPicture(path) }),
            Purpose::ImportServer => {
                let request = Request::Import { source: path, name: None, tunnel: None };
                self.give_new(&request);
                self.queued.push(request);
            }
            Purpose::ImportModpack => self.queued.push(Request::ModpackImport { path }),
            Purpose::ExportModpack(name) => {
                let file: String = name.chars().map(|c| if "<>:\"/\\|?*".contains(c) || c.is_control() { '_' } else { c }).collect();
                let target = PathBuf::from(path).join(format!("{}.ocmodpack", file.trim()));
                self.queued.push(Request::ModpackExport { name, path: target.to_string_lossy().into_owned() });
            }
            Purpose::DefaultBackupFolder => self.queued.push(Request::BackupFolder(Some(path))),
            Purpose::InstallMod(id) => self.queued.push(Request::World { id, action: WorldAction::InstallMod(path) }),
            Purpose::AddPack => {
                self.library_adding = true;
                self.queued.push(Request::LibraryAdd { path });
            }
            Purpose::ImportWorld | Purpose::ImportFile => self.form = Some(Form::Add(AddStep::World { source: path, name: TextEdit::default(), version: None })),
            Purpose::ExportTo(id) => {
                let file: String = self.name(&id).chars().map(|c| if "<>:\"/\\|?*".contains(c) || c.is_control() { '_' } else { c }).collect();
                let target = PathBuf::from(path).join(format!("{}.mcworld", file.trim()));
                self.queued.push(Request::World { id, action: WorldAction::Export(target.to_string_lossy().into_owned()) });
            }
        }
    }

    /// Notes that the world `request` adds goes to the account of the section it was added to.
    fn give_new(&mut self, request: &Request) {
        if let Some((Some(account), _)) = &self.adding {
            self.give_to.push((request.clone(), account.clone()));
        }
    }

    /// "Importing…", "Cloning…" or "Deleting…" while such a request waits for its answer.
    fn long_words(&self) -> Option<&'static str> {
        self.sent.values().find_map(|r| match r {
            Request::Import { .. } | Request::ImportWorld { .. } => Some("Importing…"),
            Request::World { action: WorldAction::Clone(_), .. } => Some("Cloning…"),
            Request::World { action: WorldAction::Delete, .. } => Some("Deleting…"),
            Request::InstallVersion { .. } => Some("Downloading a server version… (about 100 MB)"),
            Request::World { action: WorldAction::Export(_), .. } => Some("Exporting…"),
            Request::World { action: WorldAction::SetVersion(_), .. } => Some("Changing the version…"),
            _ => None,
        })
    }

    /// A Settings, GameRules or Extras answer for the Settings tab of `id`.
    fn take_settings(&mut self, id: &str, action: &WorldAction, reply: &Reply) {
        if self.settings.as_ref().is_none_or(|(of, _)| of != id) {
            self.settings = Some((id.to_string(), SettingsData::default()));
            self.settings_form = SettingsForm::default();
        }
        let Some((_, data)) = &mut self.settings else { return };
        let form = &mut self.settings_form;
        match action {
            WorldAction::Settings if reply.ok => {
                let new = read_settings(&reply.data);
                let old = match &data.settings {
                    Some(Ok(rows)) => Some(rows.as_slice()),
                    _ => None,
                };
                form.load_settings(old, &new);
                data.settings = Some(Ok(new));
            }
            WorldAction::GameRules if reply.ok => {
                let new = read_rules(&reply.data);
                form.load_rules(data.rules.as_ref().and_then(|r| r.as_ref().ok()), &new);
                data.rules = Some(Ok(new));
            }
            WorldAction::Extras if reply.ok => {
                let new = read_extras(&reply.data);
                form.load_extras(&new);
                data.extras = Some(Ok(new));
            }
            WorldAction::Settings => data.settings = Some(Err(reply.message.clone())),
            WorldAction::GameRules => data.rules = Some(Err(reply.message.clone())),
            _ => data.extras = Some(Err(reply.message.clone())),
        }
    }

    /// The gamertag being looked up on Xbox.
    fn finding(&self) -> Option<&str> {
        self.sent.values().find_map(|r| match r {
            Request::FindPlayer { gamertag, .. } => Some(gamertag.as_str()),
            _ => None,
        })
    }

    /// "Backing up…" or "Restoring…" while such a request on world `id` waits for its answer.
    fn backup_busy(&self, id: &str) -> Option<&'static str> {
        self.sent.values().find_map(|r| match r {
            Request::World { id: of, action: WorldAction::Backup } if of == id => Some("Backing up…"),
            Request::World { id: of, action: WorldAction::Restore(_) } if of == id => Some("Restoring…"),
            _ => None,
        })
    }

    fn name(&self, id: &str) -> String {
        self.status.as_ref().and_then(|s| s.world(id)).map_or_else(|| id.to_string(), |w| w.name.clone())
    }

    fn ask_start_alone(&mut self, id: &str, busy: &str) {
        let outside = self.status.as_ref().and_then(|s| s.world(busy)).is_some_and(|w| w.state == crate::ui::model::State::Outside);
        if outside {
            // The engine cannot stop a server it does not run: only End can.
            self.banner = Some(format!("{} is running outside One Click 24. End it first.", self.name(busy)));
            return;
        }
        self.dialog = Some(Dialog {
            title: format!("Stop {} and start {}?", self.name(busy), self.name(id)),
            body: "Only one world runs at a time. Settings can let several run at once.".into(),
            buttons: vec![
                ("Stop and start".into(), ButtonKind::Gold, Some(Request::World { id: id.to_string(), action: WorldAction::StartAlone })),
                ("Cancel".into(), ButtonKind::Stone, None),
            ],
        });
    }

    /// Turns a Home action into a request, or into a question first.
    fn act(&mut self, action: HomeAction, effects: &mut Vec<Effect>) {
        let send = |effects: &mut Vec<Effect>, id: &str, action| effects.push(Effect::Send(Request::World { id: id.to_string(), action }));
        match action {
            HomeAction::Start(id) => {
                let busy = self.status.as_ref().filter(|s| !s.several_worlds).and_then(|s| s.worlds.iter().find(|w| w.id != id && w.state.busy())).map(|w| w.id.clone());
                match busy {
                    Some(busy) => self.ask_start_alone(&id, &busy),
                    None => {
                        self.last_start = Some(id.clone());
                        send(effects, &id, WorldAction::Start);
                    }
                }
            }
            HomeAction::Stop(id) => send(effects, &id, WorldAction::Stop),
            HomeAction::End(id) => {
                self.dialog = Some(Dialog {
                    title: format!("End {}?", self.name(&id)),
                    body: "Its server was left running by an earlier engine. Changes since its last save may be lost.".into(),
                    buttons: vec![("End it".into(), ButtonKind::Danger, Some(Request::World { id, action: WorldAction::End })), ("Cancel".into(), ButtonKind::Stone, None)],
                });
            }
            HomeAction::Open(id) => self.page = Page::World { id, tab: Tab::Overview },
            HomeAction::Menu { world, choice } => self.choose(&world, choice, effects),
            HomeAction::MoveTo { world, account } => send(effects, &world, WorldAction::SetAccount(account)),
            HomeAction::AddAccount => self.start_sign_in(effects),
            HomeAction::AddWorld { account, section } => {
                self.adding = Some((account, section));
                self.versions = None;
                self.form = Some(Form::Add(AddStep::Choose));
                effects.push(Effect::Send(Request::Versions));
            }
        }
    }

    /// An item of the world menu, from Home or from the world page.
    fn choose(&mut self, id: &str, choice: MenuChoice, effects: &mut Vec<Effect>) {
        let id = id.to_string();
        match choice {
            MenuChoice::Tab(tab) => self.page = Page::World { id, tab },
            MenuChoice::Show => {
                let account = self.status.as_ref().and_then(|s| s.world(&id)).and_then(|w| w.account.clone());
                if let Some(account) = account {
                    effects.push(Effect::Send(Request::AccountUse { id: account, world: id }));
                }
            }
            MenuChoice::Move => {
                let Some(status) = &self.status else { return };
                let owner = status.world(&id).and_then(|w| w.account.clone());
                let mut buttons: Vec<(String, ButtonKind, Option<Request>)> = status
                    .accounts
                    .iter()
                    .filter(|a| Some(&a.id) != owner.as_ref())
                    .map(|a| (a.gamertag.clone(), ButtonKind::Stone, Some(Request::World { id: id.clone(), action: WorldAction::SetAccount(Some(a.id.clone())) })))
                    .collect();
                if owner.is_some() {
                    buttons.push(("Local only".into(), ButtonKind::Stone, Some(Request::World { id: id.clone(), action: WorldAction::SetAccount(None) })));
                }
                buttons.push(("Cancel".into(), ButtonKind::Stone, None));
                self.dialog = Some(Dialog {
                    title: format!("Move {} to…", self.name(&id)),
                    body: "The world stays on this PC. Only the account that shows it to friends changes.".into(),
                    buttons,
                });
            }
            MenuChoice::Rename => {
                let old = self.name(&id);
                self.form = Some(Form::Rename { name: TextEdit::new(&old), old, id });
            }
            MenuChoice::Clone => {
                let old = self.name(&id);
                self.form = Some(Form::Clone { name: TextEdit::new(&format!("{old} copy")), old, id });
            }
            MenuChoice::Firewall => self.firewall_ask = Some(id),
            MenuChoice::FixJoin => effects.push(Effect::Send(Request::Diagnose { world: id })),
            MenuChoice::OpenPort => effects.push(Effect::Send(Request::OpenPorts { world: id })),
            MenuChoice::Export => effects.push(Effect::Pick { kind: PickKind::Folder, purpose: Purpose::ExportTo(id) }),
            MenuChoice::ChangeVersion => {
                self.change_for = Some(id);
                effects.push(Effect::Send(Request::Versions));
            }
            MenuChoice::Picture => effects.push(Effect::Pick { kind: PickKind::Picture, purpose: Purpose::Picture(id) }),
            MenuChoice::Delete => {
                self.dialog = Some(Dialog {
                    title: format!("Delete {}?", self.name(&id)),
                    body: "A backup is made first. Then the world's folder is removed. Its backups are kept.".into(),
                    buttons: vec![("Delete".into(), ButtonKind::Danger, Some(Request::World { id, action: WorldAction::Delete })), ("Cancel".into(), ButtonKind::Stone, None)],
                });
            }
        }
    }

    /// One frame: the shapes to draw, and what the window must do.
    pub fn frame(&mut self, link: &LinkState, input: &Input, measure: &dyn Measure, clipboard: &mut dyn Clipboard, size: Size) -> (Frame, Vec<Effect>) {
        let mut effects = Vec::new();
        match link {
            LinkState::Up(status) => {
                self.status = Some(status.clone());
                self.engine_start = None;
                self.asked_engine = true;
            }
            LinkState::NoEngine if !self.asked_engine => {
                self.asked_engine = true;
                self.engine_start = Some(Instant::now());
                effects.push(Effect::StartEngine);
            }
            _ => {}
        }
        if let (Page::World { id, .. }, Some(status)) = (&self.page, &self.status)
            && status.world(id).is_none()
        {
            self.page = Page::Home;
        }
        if !matches!(self.page, Page::World { tab: Tab::Overview, .. }) {
            self.metrics_asked = None;
        }
        if !matches!(self.page, Page::World { tab: Tab::Backups, .. }) {
            self.backups_asked = None;
        }
        if !matches!(self.page, Page::World { tab: Tab::Players, .. }) {
            self.players_asked = None;
        }
        if !matches!(self.page, Page::World { tab: Tab::Settings, .. }) {
            self.settings_asked = None;
        }
        if let Some((id, at)) = self.restart_at.clone()
            && self.now() >= at
        {
            self.restart_at = None;
            // Stopped meanwhile: a restart would start it again.
            if self.status.as_ref().and_then(|s| s.world(&id)).is_some_and(|w| w.state == State::Running) {
                self.queued.push(Request::World { id, action: WorldAction::Restart });
            }
        }
        effects.extend(self.queued.drain(..).map(Effect::Send));
        effects.append(&mut self.later);
        let follow = match &self.page {
            Page::World { id, tab: Tab::Console } => Some(id.clone()),
            _ => None,
        };
        if follow != self.following {
            self.following = follow.clone();
            self.console.clear();
            self.console_stick = true;
            effects.push(Effect::FollowLog(follow));
        }
        let mut memory = std::mem::take(&mut self.memory);
        let frame = {
            let mut ui = Ui::new(&mut memory, input, measure, size).with_clipboard(clipboard);
            // From the frame's start, so the page drawn before the dialog takes no keys.
            if self.dialog.is_some() || self.form.is_some() || self.signin.is_some() || self.firewall_ask.is_some() {
                ui.set_modal();
            }
            self.sidebar(&mut ui, size);
            let mut main = Rect::new(SIDEBAR, 0.0, (size.w - SIDEBAR).max(0.0), size.h);
            if self.banner(&mut ui, main) {
                main = Rect::new(main.x, main.y + BANNER_H + 12.0, main.w, (main.h - BANNER_H - 12.0).max(0.0));
            }
            if let Some(words) = self.long_words() {
                ui.shape(Shape::Text { rect: Rect::new(main.x + PAD_SIDE, main.y + 12.0, main.w - 2.0 * PAD_SIDE, 24.0), text: words.into(), style: TextStyle::new(16.0, TEXT) });
                main = Rect::new(main.x, main.y + 28.0, main.w, (main.h - 28.0).max(0.0));
            }
            match link {
                LinkState::Up(status) => self.page(&mut ui, main, status, &mut effects),
                LinkState::NoEngine => self.no_engine(&mut ui, main, &mut effects),
                LinkState::Connecting => notice(&mut ui, main, "Connecting to the engine…"),
            }
            self.dialogs(&mut ui, &mut effects);
            self.forms(&mut ui, &mut effects);
            self.account_dialogs(&mut ui, &mut effects);
            self.chooser(&mut ui, &mut effects);
            if let Some((world, findings)) = &self.join_report
                && findings_dialog(&mut ui, world, findings)
            {
                self.join_report = None;
            }
            if !ui.blocked() && ui.take_key(Key::Escape) && self.page != Page::Home {
                self.page = Page::Home;
            }
            if matches!(link, LinkState::Up(s) if s.worlds.iter().any(|w| w.state.moving())) || self.engine_start.is_some() {
                ui.animate();
            }
            ui.finish()
        };
        self.memory = memory;
        (frame, effects)
    }

    fn sidebar(&mut self, ui: &mut Ui, size: Size) {
        let x = 16.0;
        let w = SIDEBAR - 32.0;
        ui.shape(Shape::Pixels { rect: Rect::new(x + 4.0, 24.0, 26.0, 26.0), art: &LOGO, alpha: 1.0 });
        ui.shape(Shape::Text { rect: Rect::new(x + 40.0, 20.0, w - 40.0, 34.0), text: "One Click 24".into(), style: TextStyle::new(20.0, TEXT).bold().shadowed() });
        let mut y = 72.0;
        let home_page = matches!(self.page, Page::Home | Page::World { .. });
        if icon_button(ui, "side:home", Rect::new(x, y, w, 40.0), &HOME, "Home", ButtonKind::Stone, home_page) {
            self.page = Page::Home;
        }
        for (label, art) in SIDE_PAGES {
            y += 48.0;
            let target = match label {
                "Browse" => Page::Browse,
                "World Setup" => Page::Setup,
                "Modpacks" => Page::Modpacks,
                _ => Shelf::of_label(label).map_or(Page::Later(label), Page::Library),
            };
            if target == Page::Setup && self.page != Page::Setup {
                self.setup_asked = false;
            }
            if target == Page::Modpacks && self.page != Page::Modpacks {
                self.modpacks_asked = false;
            }
            if icon_button(ui, &format!("side:{label}"), Rect::new(x, y, w, 40.0), art, label, ButtonKind::Stone, self.page == target) {
                if matches!(target, Page::Library(_)) {
                    self.library_asked = false;
                }
                self.page = target;
            }
        }
        let bottom = (size.h - 20.0 - 40.0).max(y + 48.0);
        if icon_button(ui, "side:settings", Rect::new(x, bottom, w, 40.0), &SETTINGS, "Settings", ButtonKind::Stone, matches!(self.page, Page::Settings | Page::Account(_))) {
            self.page = Page::Settings;
        }
    }

    fn page(&mut self, ui: &mut Ui, main: Rect, status: &Status, effects: &mut Vec<Effect>) {
        let blink = (self.born.elapsed().as_millis() / 500) % 2 == 1;
        if !self.welcomed {
            self.welcomed = true;
            if status.worlds.is_empty() && status.accounts.is_empty() && self.page == Page::Home {
                self.page = Page::Welcome;
                effects.push(Effect::Send(Request::Versions));
            }
        }
        match self.page.clone() {
            Page::Welcome => {
                for action in welcome_page(ui, main, status, self.versions.as_deref(), self.installing.as_deref(), &self.net) {
                    match action {
                        WelcomeAction::ImportServer => effects.push(Effect::Pick { kind: PickKind::Folder, purpose: Purpose::ImportServer }),
                        WelcomeAction::Download => {
                            self.install_newest = true;
                            self.installing = Some("the newest".into());
                            effects.push(Effect::Send(Request::OnlineVersions));
                        }
                        WelcomeAction::OpenEula => effects.push(Effect::OpenUrl("https://www.minecraft.net/eula".into())),
                        WelcomeAction::CheckNetwork => {
                            self.net = NetState::Checking;
                            effects.push(Effect::Send(Request::NetworkCheck));
                        }
                        WelcomeAction::AddAccount => self.start_sign_in(effects),
                        WelcomeAction::AddWorld => {
                            let first = status.accounts.first();
                            self.adding = Some((first.map(|a| a.id.clone()), first.map_or_else(|| "Local only".to_string(), |a| a.gamertag.clone())));
                            self.versions = None;
                            self.form = Some(Form::Add(AddStep::Choose));
                            effects.push(Effect::Send(Request::Versions));
                        }
                        WelcomeAction::Done => self.page = Page::Home,
                    }
                }
            }
            Page::Home => {
                for action in home(ui, main, status, blink) {
                    self.act(action, effects);
                }
            }
            Page::World { id, tab } => {
                let Some(world) = status.world(&id) else { return };
                let mut area = Rect::new(main.x + PAD_SIDE, main.y + PAD_TOP, main.w - 2.0 * PAD_SIDE, main.h - 2.0 * PAD_TOP);
                for action in header(ui, &mut area, world, status, tab, blink) {
                    match action {
                        HeaderAction::Back => self.page = Page::Home,
                        HeaderAction::Main(action) => self.act(action, effects),
                        HeaderAction::Restart => effects.push(Effect::Send(Request::World { id: id.clone(), action: WorldAction::Restart })),
                        HeaderAction::Menu(choice) => self.choose(&id, choice, effects),
                        HeaderAction::Tab(tab) => self.page = Page::World { id: id.clone(), tab },
                    }
                }
                match tab {
                    Tab::Overview => {
                        let now = self.now();
                        let due = self.metrics_asked.as_ref().is_none_or(|(asked, at)| *asked != id || now.duration_since(*at) >= METRICS_EVERY);
                        if due {
                            self.metrics_asked = Some((id.clone(), now));
                            effects.push(Effect::Send(Request::World { id: id.clone(), action: WorldAction::Metrics }));
                        }
                        let series = self.series.as_ref().filter(|(of, _)| *of == id).map(|(_, s)| s);
                        for text in overview(ui, area, world, &mut self.say, series) {
                            effects.push(Effect::Send(Request::World { id: id.clone(), action: WorldAction::Command(text) }));
                        }
                    }
                    Tab::Console => {
                        let state = ConsoleState { search: &mut self.console_search, command: &mut self.console_command, stick: &mut self.console_stick };
                        if let Some(text) = console(ui, area, world, &self.console, state) {
                            effects.push(Effect::Send(Request::World { id: id.clone(), action: WorldAction::Command(text) }));
                        }
                    }
                    Tab::Backups => {
                        if self.backups_asked.as_ref() != Some(&id) {
                            if self.backup_list.as_ref().is_some_and(|(of, _)| *of != id) {
                                self.backup_list = None;
                            }
                            self.backups_asked = Some(id.clone());
                            effects.push(Effect::Send(Request::World { id: id.clone(), action: WorldAction::Backups }));
                        }
                        let busy = self.backup_busy(&id);
                        let list = self.backup_list.as_ref().filter(|(of, _)| *of == id).map(|(_, l)| l);
                        let send = |effects: &mut Vec<Effect>, action| effects.push(Effect::Send(Request::World { id: id.clone(), action }));
                        for action in backups_tab(ui, area, list, &mut self.backup_form, busy) {
                            match action {
                                BackupAction::BackUp => send(effects, WorldAction::Backup),
                                BackupAction::Save(action) => send(effects, action),
                                BackupAction::ChooseFolder => effects.push(Effect::Pick { kind: PickKind::Folder, purpose: Purpose::BackupFolder(id.clone()) }),
                                BackupAction::Restore(name) => {
                                    self.dialog = Some(Dialog {
                                        title: format!("Restore {} to {}?", world.name, backup_date(&name)),
                                        body: "The world as it is now is backed up first. Players are disconnected while it restores.".into(),
                                        buttons: vec![("Restore".into(), ButtonKind::Danger, Some(Request::World { id: id.clone(), action: WorldAction::Restore(name) })), ("Cancel".into(), ButtonKind::Stone, None)],
                                    });
                                }
                            }
                        }
                    }
                    Tab::Packs => {
                        if self.packs_asked.as_ref() != Some(&id) {
                            if self.world_mods.as_ref().is_some_and(|(of, _)| *of != id) {
                                self.world_mods = None;
                            }
                            self.packs_asked = Some(id.clone());
                            effects.push(Effect::Send(Request::World { id: id.clone(), action: WorldAction::Mods }));
                        }
                        let busy = self.sent.values().find_map(|r| match r {
                            Request::World { id: of, action: WorldAction::InstallMod(_) | WorldAction::InstallLibrary { .. } } if *of == id => Some("Checking the mod and test-loading it on a hidden copy of the world… (about a minute)"),
                            Request::StoreInstall { world: of, .. } if *of == id => Some("Downloading the mod, then checking and test-loading it… (about a minute)"),
                            Request::World { id: of, action: WorldAction::UndoMod(_) } if *of == id => Some("Backing up the world and taking the mod out…"),
                            _ => None,
                        });
                        let data = self.world_mods.as_ref().filter(|(of, _)| *of == id).map(|(_, d)| d.clone());
                        for action in mods_tab(ui, area, data.as_ref(), busy) {
                            match action {
                                ModAction::Browse => {
                                    self.browse.set_world(&id);
                                    self.page = Page::Browse;
                                }
                                ModAction::AddFile => effects.push(Effect::Pick { kind: PickKind::Pack, purpose: Purpose::InstallMod(id.clone()) }),
                                ModAction::Set(card, on) => effects.push(Effect::Send(Request::World { id: id.clone(), action: WorldAction::SetMod { card, on } })),
                                ModAction::Undo(card) => {
                                    self.dialog = Some(Dialog {
                                        title: format!("Take {} out of {}?", card.title, world.name),
                                        body: "The world is backed up first, so this can be undone from Backups. Things the mod added that are in the world (blocks, items) may disappear.".into(),
                                        buttons: vec![("Take it out".into(), ButtonKind::Danger, Some(Request::World { id: id.clone(), action: WorldAction::UndoMod(card.id) })), ("Cancel".into(), ButtonKind::Stone, None)],
                                    });
                                }
                            }
                        }
                    }
                    Tab::Players => {
                        let now = self.now();
                        let due = self.players_asked.as_ref().is_none_or(|(asked, at)| *asked != id || now.duration_since(*at) >= PLAYERS_EVERY);
                        if due {
                            if self.players_asked.as_ref().is_some_and(|(asked, _)| *asked != id) || self.players.as_ref().is_some_and(|(of, _)| *of != id) {
                                self.players = None;
                            }
                            self.players_asked = Some((id.clone(), now));
                            effects.push(Effect::Send(Request::World { id: id.clone(), action: WorldAction::Players }));
                        }
                        let finding = self.finding().map(String::from);
                        let list = self.players.as_ref().filter(|(of, _)| *of == id).map(|(_, l)| l);
                        for action in players_tab(ui, area, list, &mut self.add_player, finding.as_deref()) {
                            match action {
                                PlayerAction::Set(action) => effects.push(Effect::Send(Request::World { id: id.clone(), action })),
                                PlayerAction::Command(text) => effects.push(Effect::Send(Request::World { id: id.clone(), action: WorldAction::Command(text) })),
                                PlayerAction::Find(gamertag) => {
                                    self.find_for = Some(id.clone());
                                    effects.push(Effect::Send(Request::FindPlayer { gamertag, account: world.account.clone() }));
                                }
                                PlayerAction::Remove { xuid, name } => {
                                    self.dialog = Some(Dialog {
                                        title: format!("Remove {name} from this world?"),
                                        body: "They leave the allow list and lose their role here. Their things in the world stay.".into(),
                                        buttons: vec![("Remove".into(), ButtonKind::Danger, Some(Request::World { id: id.clone(), action: WorldAction::RemovePlayer(xuid) })), ("Cancel".into(), ButtonKind::Stone, None)],
                                    });
                                }
                            }
                        }
                    }
                    Tab::Settings => {
                        if self.settings_asked.as_ref() != Some(&id) {
                            self.settings_asked = Some(id.clone());
                            for action in [WorldAction::Settings, WorldAction::GameRules, WorldAction::Extras] {
                                effects.push(Effect::Send(Request::World { id: id.clone(), action }));
                            }
                        }
                        let now = self.now();
                        let restarting = self.restart_at.as_ref().filter(|(of, _)| *of == id).map(|(_, at)| at.saturating_duration_since(now).as_secs_f64().ceil() as u64);
                        let empty = SettingsData::default();
                        let data = self.settings.as_ref().filter(|(of, _)| *of == id).map_or(&empty, |(_, d)| d);
                        if self.settings.as_ref().is_some_and(|(of, _)| *of != id) {
                            self.settings_form = SettingsForm::default();
                        }
                        let actions = settings_tab(ui, area, data, &mut self.settings_form, world, restarting);
                        for action in actions {
                            let action = match action {
                                SettingsAction::Save(changes) => WorldAction::SetSettings(changes),
                                SettingsAction::Rule { name, value } => WorldAction::SetGameRule { name, value },
                                SettingsAction::DefaultRole(role) => WorldAction::SetDefaultRole(role),
                                SettingsAction::Limits(limits) => WorldAction::SetLimits(limits),
                                SettingsAction::Words(words) => WorldAction::SetWords(words),
                                SettingsAction::Modules(modules) => WorldAction::SetModules(modules),
                                SettingsAction::Restart => {
                                    self.restart_at = Some((id.clone(), now + RESTART_WARNING));
                                    WorldAction::Command(format!("say The world restarts in {} seconds to apply new settings.", RESTART_WARNING.as_secs()))
                                }
                            };
                            effects.push(Effect::Send(Request::World { id: id.clone(), action }));
                        }
                    }
                }
            }
            Page::Settings => {
                let area = Rect::new(main.x + PAD_SIDE, main.y + PAD_TOP, main.w - 2.0 * PAD_SIDE, main.h - 2.0 * PAD_TOP);
                let view = VersionsView { installed: self.versions.as_deref(), online: self.online.as_ref(), checking: self.checking, installing: self.installing.as_deref(), net: &self.net, update: &self.update };
                for action in settings_page(ui, area, status, &view) {
                    match action {
                        SettingsPageAction::AddAccount => self.start_sign_in(effects),
                        SettingsPageAction::OpenBot(id) => {
                            self.bot_form = None;
                            self.page = Page::Account(id);
                        }
                        SettingsPageAction::Remove { id, gamertag } => self.ask_remove_account(id, &gamertag),
                        SettingsPageAction::SeveralWorlds(on) => effects.push(Effect::Send(Request::SeveralWorlds(on))),
                        SettingsPageAction::Autostart(on) => effects.extend(self.admin(AdminTask::Autostart(on))),
                        SettingsPageAction::BackupFolder => effects.push(Effect::Pick { kind: PickKind::Folder, purpose: Purpose::DefaultBackupFolder }),
                        SettingsPageAction::CheckUpdate => {
                            self.update = UpdateState::Busy("Checking…");
                            effects.push(Effect::Send(Request::CheckUpdate));
                        }
                        SettingsPageAction::DownloadUpdate => {
                            self.update = UpdateState::Busy("Downloading the update…");
                            effects.push(Effect::Send(Request::DownloadUpdate));
                        }
                        SettingsPageAction::ApplyUpdate => {
                            self.update = UpdateState::Busy("Stopping the worlds, then restarting…");
                            effects.extend(self.admin(AdminTask::Update));
                        }
                        SettingsPageAction::CheckNetwork => {
                            self.net = NetState::Checking;
                            effects.push(Effect::Send(Request::NetworkCheck));
                        }
                        SettingsPageAction::Welcome => {
                            self.page = Page::Welcome;
                            effects.push(Effect::Send(Request::Versions));
                        }
                        SettingsPageAction::BackupHome => effects.push(Effect::Send(Request::BackupFolder(None))),
                        SettingsPageAction::CheckVersions => {
                            self.checking = true;
                            effects.push(Effect::Send(Request::OnlineVersions));
                        }
                        SettingsPageAction::Install(version) => {
                            self.installing = Some(version.clone());
                            effects.push(Effect::Send(Request::InstallVersion { version }));
                        }
                    }
                }
            }
            Page::Account(id) => {
                let Some(account) = status.accounts.iter().find(|a| a.id == id) else {
                    self.page = Page::Settings;
                    return;
                };
                if self.bot_form.as_ref().is_none_or(|f| f.id != id) {
                    self.bot_form = Some(BotForm::of(account));
                }
                let area = Rect::new(main.x + PAD_SIDE, main.y + PAD_TOP, main.w - 2.0 * PAD_SIDE, main.h - 2.0 * PAD_TOP);
                let Some(form) = self.bot_form.as_mut() else { return };
                for action in bot_page(ui, area, account, form) {
                    match action {
                        BotAction::Back => self.page = Page::Settings,
                        BotAction::Save(settings) => effects.push(Effect::Send(Request::BotSettings { id: id.clone(), settings })),
                        BotAction::SignInAgain => self.start_sign_in(effects),
                        BotAction::Remove => self.ask_remove_account(id.clone(), &account.gamertag),
                    }
                }
            }
            Page::Setup => {
                if !self.setup_asked {
                    self.setup_asked = true;
                    effects.push(Effect::Send(Request::WorldSetup));
                }
                if let Some(changes) = setup_page(ui, main, &mut self.setup) {
                    effects.push(Effect::Send(Request::SetWorldSetup(changes)));
                }
            }
            Page::Modpacks => {
                if !self.modpacks_asked {
                    self.modpacks_asked = true;
                    effects.push(Effect::Send(Request::Modpacks));
                }
                for action in modpacks_page(ui, main, self.modpacks.as_ref()) {
                    match action {
                        ModpackAction::FromWorld => {
                            let items = status.worlds.iter().map(|w| (w.name.clone(), Request::ModpackFromWorld { name: format!("{} packs", w.name), world: w.id.clone() })).collect();
                            self.chooser = Some(Chooser { title: "New modpack from a world".into(), body: "Its turned-on packs, in their order, become the modpack.".into(), items });
                        }
                        ModpackAction::Import => effects.push(Effect::Pick { kind: PickKind::Modpack, purpose: Purpose::ImportModpack }),
                        ModpackAction::AddToWorld(name) => {
                            let items = status.worlds.iter().map(|w| (w.name.clone(), Request::ModpackApply { name: name.clone(), world: w.id.clone() })).collect();
                            self.chooser = Some(Chooser { title: format!("Add {name} to a world"), body: "Its packs are turned on there. They take effect when the world restarts.".into(), items });
                        }
                        ModpackAction::Export(name) => effects.push(Effect::Pick { kind: PickKind::Folder, purpose: Purpose::ExportModpack(name) }),
                        ModpackAction::Delete(name) => {
                            self.dialog = Some(Dialog {
                                title: format!("Delete the modpack {name}?"),
                                body: "Its packs stay in the library and in the worlds that have them.".into(),
                                buttons: vec![("Delete".into(), ButtonKind::Danger, Some(Request::ModpackDelete { name })), ("Cancel".into(), ButtonKind::Stone, None)],
                            });
                        }
                    }
                }
            }
            Page::Library(shelf) => {
                if !self.library_asked {
                    self.library_asked = true;
                    effects.push(Effect::Send(Request::Library));
                }
                let names: Vec<(String, String)> = status.worlds.iter().map(|w| (w.id.clone(), w.name.clone())).collect();
                let world_name = |id: &str| names.iter().find(|(i, _)| i == id).map_or_else(|| id.to_string(), |(_, n)| n.clone());
                for action in library_page(ui, main, shelf, self.library.as_ref(), self.library_adding, &world_name) {
                    match action {
                        LibraryAction::AddFile => effects.push(Effect::Pick { kind: PickKind::Pack, purpose: Purpose::AddPack }),
                        LibraryAction::Default(pack, on) => effects.push(Effect::Send(Request::LibraryDefault { kind: pack.kind, uuid: pack.uuid, version: pack.version, on })),
                        LibraryAction::AddToWorld(pack) => {
                            let items = status
                                .worlds
                                .iter()
                                .filter(|w| !pack.worlds.contains(&w.id))
                                .map(|w| (w.name.clone(), Request::World { id: w.id.clone(), action: WorldAction::InstallLibrary { kind: pack.kind.clone(), uuid: pack.uuid.clone(), version: pack.version.clone() } }))
                                .collect();
                            self.chooser = Some(Chooser { title: format!("Add {} to a world", pack.name), body: "It is checked and test-loaded on a hidden copy of the world first (about a minute).".into(), items });
                        }
                        LibraryAction::Remove(pack) => {
                            let used = if pack.worlds.is_empty() { "No world has it.".to_string() } else { format!("{} keep their own copy.", pack.worlds.iter().map(|w| world_name(w)).collect::<Vec<_>>().join(", ")) };
                            self.dialog = Some(Dialog {
                                title: format!("Remove {} from the library?", pack.name),
                                body: used,
                                buttons: vec![("Remove".into(), ButtonKind::Danger, Some(Request::LibraryRemove { kind: pack.kind, uuid: pack.uuid, version: pack.version })), ("Cancel".into(), ButtonKind::Stone, None)],
                            });
                        }
                    }
                }
            }
            Page::Browse => {
                let worlds: Vec<(String, String)> = self.status.as_ref().map(|s| s.worlds.iter().map(|w| (w.id.clone(), w.name.clone())).collect()).unwrap_or_default();
                for effect in self.browse.page(ui, main, &worlds) {
                    effects.push(match effect {
                        crate::ui::browse::BrowseEffect::Send(request) => Effect::Send(request),
                        crate::ui::browse::BrowseEffect::Open(url) => Effect::OpenUrl(url),
                    });
                }
            }
            Page::Soon(title) => self.later_page(ui, main, title, "Coming in the next update."),
            Page::Later(title) => self.later_page(ui, main, title, "Coming in a later version."),
        }
    }

    fn later_page(&mut self, ui: &mut Ui, main: Rect, title: &str, words: &str) {
        let mut area = Rect::new(main.x + PAD_SIDE, main.y + PAD_TOP, main.w - 2.0 * PAD_SIDE, main.h - 2.0 * PAD_TOP);
        if back(ui, &mut area) {
            self.page = Page::Home;
        }
        ui.shape(Shape::Text { rect: area.take_top(44.0), text: title.to_string(), style: TextStyle::new(32.0, TEXT).bold().shadowed() });
        ui.shape(Shape::Text { rect: area.take_top(30.0), text: words.to_string(), style: TextStyle::new(16.0, MUTED) });
    }

    fn no_engine(&mut self, ui: &mut Ui, main: Rect, effects: &mut Vec<Effect>) {
        if self.engine_start.is_some_and(|at| at.elapsed() < ENGINE_WAIT) {
            return notice(ui, main, "Starting the engine…");
        }
        let panel = Rect::new(main.x + (main.w - 440.0) / 2.0, main.y + (main.h - 170.0) / 2.0, 440.0, 170.0);
        ui.shape(Shape::Panel { rect: panel });
        ui.shape(Shape::Text { rect: Rect::new(panel.x + 24.0, panel.y + 24.0, panel.w - 48.0, 30.0), text: "The engine is not running.".into(), style: TextStyle::new(22.0, TEXT).bold().shadowed() });
        ui.shape(Shape::Text { rect: Rect::new(panel.x + 24.0, panel.y + 58.0, panel.w - 48.0, 26.0), text: "Worlds run only while it runs.".into(), style: TextStyle::new(16.0, MUTED) });
        if button(ui, "engine:start", Rect::new(panel.x + 24.0, panel.bottom() - 24.0 - 40.0, 200.0, 40.0), "Start the engine", ButtonKind::Gold, true) {
            self.engine_start = Some(Instant::now());
            effects.push(Effect::StartEngine);
        }
    }

    /// The error bar at the top of the page, until closed. True when it is shown.
    fn banner(&mut self, ui: &mut Ui, main: Rect) -> bool {
        let Some(text) = self.banner.clone() else { return false };
        let rect = Rect::new(main.x + PAD_SIDE, main.y + PAD_TOP, main.w - 2.0 * PAD_SIDE, BANNER_H);
        ui.shape(Shape::Panel { rect });
        // The bar takes its own clicks.
        ui.interact(crate::ui::ctx::Id::of("banner"), rect, true, false);
        ui.shape(Shape::Text { rect: Rect::new(rect.x + 16.0, rect.y, rect.w - 16.0 - 90.0, rect.h), text, style: TextStyle::new(16.0, PROBLEM) });
        if button(ui, "banner:ok", Rect::new(rect.right() - 80.0, rect.y + 8.0, 70.0, 36.0), "OK", ButtonKind::Stone, true) {
            self.banner = None;
        }
        true
    }

    /// The open dialog with fields, if any.
    fn forms(&mut self, ui: &mut Ui, effects: &mut Vec<Effect>) {
        let Some(mut form) = self.form.take() else { return };
        let section = self.adding.as_ref().map_or_else(|| "Local only".to_string(), |(_, title)| title.clone());
        let versions = self.versions.clone();
        let mut keep = true;
        let send = |effects: &mut Vec<Effect>, id: &str, action| effects.push(Effect::Send(Request::World { id: id.to_string(), action }));
        match &mut form {
            Form::Rename { id, old, name } => {
                let new = name.text.trim().to_string();
                let ok = !new.is_empty() && new != *old;
                let buttons = [("Rename", ButtonKind::Gold, ok), ("Cancel", ButtonKind::Stone, true)];
                match dialog_with(ui, &format!("Rename {old}"), "Its folder takes the new name too.", &buttons, 40.0, |ui, r| {
                    field(ui, "form:name", r, name, "A name for the world");
                }) {
                    Some(0) => {
                        send(effects, id, WorldAction::Rename(new));
                        keep = false;
                    }
                    Some(_) => keep = false,
                    None => {}
                }
            }
            Form::Clone { id, old, name } => {
                let new = name.text.trim().to_string();
                let buttons = [("Clone", ButtonKind::Gold, !new.is_empty()), ("Cancel", ButtonKind::Stone, true)];
                match dialog_with(ui, &format!("Clone {old}"), "The copy starts stopped and is not shown to friends.", &buttons, 40.0, |ui, r| {
                    field(ui, "form:name", r, name, "A name for the copy");
                }) {
                    Some(0) => {
                        send(effects, id, WorldAction::Clone(new));
                        keep = false;
                    }
                    Some(_) => keep = false,
                    None => {}
                }
            }
            Form::Add(step) => {
                let (next, close) = add_dialog(ui, &section, step, versions.as_deref());
                match next {
                    Some(AddNext::Pick(purpose)) => {
                        let kind = if purpose == Purpose::ImportFile { PickKind::World } else { PickKind::Folder };
                        effects.push(Effect::Pick { kind, purpose });
                    }
                    Some(AddNext::New) => *step = AddStep::New { name: TextEdit::default(), version: None },
                    Some(AddNext::Send(request)) => {
                        self.give_new(&request);
                        effects.push(Effect::Send(request));
                    }
                    None => {}
                }
                keep = !close;
            }
        }
        if keep {
            self.form = Some(form);
        }
    }

    /// The Add account dialog and the firewall offer for a new world.
    fn account_dialogs(&mut self, ui: &mut Ui, effects: &mut Vec<Effect>) {
        if let Some(state) = self.signin.clone() {
            match sign_in_dialog(ui, &state) {
                Some(SignInAction::Open(uri)) => effects.push(Effect::OpenUrl(uri)),
                Some(SignInAction::Close) => self.signin = None,
                None => {}
            }
            return;
        }
        if let Some(id) = self.firewall_ask.clone() {
            let title = format!("Let friends reach {}?", self.name(&id));
            let body = "Windows will ask for permission to let this world's server through the firewall. Without it only players on your network can join.";
            if let Some(i) = dialog(ui, &title, body, &[("Allow", ButtonKind::Gold), ("Not now", ButtonKind::Stone)]) {
                self.firewall_ask = None;
                if i == 0 {
                    effects.extend(self.admin(AdminTask::Firewall(id)));
                }
            }
        }
    }

    fn dialogs(&mut self, ui: &mut Ui, effects: &mut Vec<Effect>) {
        let Some(open) = self.dialog.clone() else { return };
        let buttons: Vec<(&str, ButtonKind)> = open.buttons.iter().map(|(label, kind, _)| (label.as_str(), *kind)).collect();
        if let Some(i) = dialog(ui, &open.title, &open.body, &buttons) {
            self.dialog = None;
            if let Some(request) = open.buttons[i].2.clone() {
                if let Request::World { id, action: WorldAction::StartAlone } = &request {
                    self.last_start = Some(id.clone());
                }
                if let Request::World { action: WorldAction::Delete, .. } = &request {
                    self.page = Page::Home;
                }
                if let Request::AccountRemove { .. } = &request {
                    self.page = Page::Settings;
                }
                effects.push(Effect::Send(request));
            }
        }
    }
}

/// What the Add world dialog asked for.
enum AddNext {
    Pick(Purpose),
    New,
    Send(Request),
}

/// The Add world dialog at its `step`. Gives what to do next, and true when it closes.
fn add_dialog(ui: &mut Ui, section: &str, step: &mut AddStep, versions: Option<&[String]>) -> (Option<AddNext>, bool) {
    match step {
        AddStep::Choose => {
            let mut chosen = None;
            let answer = dialog_with(ui, &format!("Add a world to {section}"), "Bring a server or a world from a folder, or make a new one.", &[("Cancel", ButtonKind::Stone, true)], 184.0, |ui, r| {
                for (i, label) in ["Import a server folder", "Import a world folder", "Import a .mcworld file", "New world"].iter().enumerate() {
                    if button(ui, &format!("form:add:{i}"), Rect::new(r.x, r.y + i as f32 * 48.0, r.w, 40.0), label, ButtonKind::Gold, true) {
                        chosen = Some(i);
                    }
                }
            });
            match (chosen, answer) {
                (Some(0), _) => (Some(AddNext::Pick(Purpose::ImportServer)), true),
                (Some(1), _) => (Some(AddNext::Pick(Purpose::ImportWorld)), true),
                (Some(2), _) => (Some(AddNext::Pick(Purpose::ImportFile)), true),
                (Some(_), _) => (Some(AddNext::New), false),
                (None, Some(_)) => (None, true),
                (None, None) => (None, false),
            }
        }
        AddStep::New { name, version } => {
            let title = format!("New world in {section}");
            let ready = !name.text.trim().is_empty() && version.is_some();
            match name_and_version(ui, &title, "Name it and choose the version it runs.", ("Create", ready), name, version, versions, "A name for the world") {
                Some(0) => match version.clone() {
                    Some(version) => (Some(AddNext::Send(Request::NewWorld { name: name.text.trim().to_string(), version })), true),
                    None => (None, false),
                },
                Some(_) => (None, true),
                None => (None, false),
            }
        }
        AddStep::World { source, name, version } => {
            let title = format!("Import a world to {section}");
            let body = "Choose the version that runs it. Leave the name empty to keep the world's own.";
            match name_and_version(ui, &title, body, ("Import", version.is_some()), name, version, versions, "The world's own name") {
                Some(0) => match version.clone() {
                    Some(version) => {
                        let wanted = name.text.trim();
                        let name = (!wanted.is_empty()).then(|| wanted.to_string());
                        (Some(AddNext::Send(Request::ImportWorld { source: source.clone(), name, version })), true)
                    }
                    None => (None, false),
                },
                Some(_) => (None, true),
                None => (None, false),
            }
        }
    }
}

/// A dialog with a name field and a row of versions to choose from. The newest is chosen
/// until another is.
#[allow(clippy::too_many_arguments)]
fn name_and_version(ui: &mut Ui, title: &str, body: &str, (label, ready): (&str, bool), name: &mut TextEdit, version: &mut Option<String>, versions: Option<&[String]>, hint: &str) -> Option<usize> {
    if version.is_none() {
        *version = versions.and_then(|v| v.first().cloned());
    }
    let buttons = [(label, ButtonKind::Gold, ready), ("Cancel", ButtonKind::Stone, true)];
    dialog_with(ui, title, body, &buttons, 40.0 + 12.0 + 40.0, |ui, r| {
        field(ui, "form:name", Rect::new(r.x, r.y, r.w, 40.0), name, hint);
        let row = Rect::new(r.x, r.y + 52.0, r.w, 40.0);
        match versions {
            None => ui.shape(Shape::Text { rect: row, text: "Reading the versions…".into(), style: TextStyle::new(15.0, MUTED) }),
            Some([]) => ui.shape(Shape::Paragraph { rect: row, text: "No server version yet: download one in Settings > Server versions, or import a server folder.".into(), style: TextStyle::new(15.0, MUTED) }),
            Some(list) => {
                let mut x = row.x;
                for v in list {
                    let w = (ui.measure.text(v, &ButtonKind::Stone.label()).w + 32.0).max(110.0);
                    if x + w > row.right() {
                        break;
                    }
                    let kind = if version.as_ref() == Some(v) { ButtonKind::Gold } else { ButtonKind::Stone };
                    if button(ui, &format!("form:version:{v}"), Rect::new(x, row.y, w, 40.0), v, kind, true) {
                        *version = Some(v.clone());
                    }
                    x += w + 8.0;
                }
            }
        }
    })
}

/// "← Worlds" at the top of a page. True when pressed.
fn back(ui: &mut Ui, area: &mut Rect) -> bool {
    let row = area.take_top(52.0);
    button(ui, "page:back", Rect::new(row.x, row.y, 130.0, 40.0), "← Worlds", ButtonKind::Stone, true)
}

fn notice(ui: &mut Ui, main: Rect, text: &str) {
    ui.shape(Shape::Text { rect: Rect::new(main.x + PAD_SIDE, main.y + main.h / 2.0 - 20.0, main.w - 2.0 * PAD_SIDE, 40.0), text: text.to_string(), style: TextStyle::new(22.0, MUTED).aligned(crate::ui::draw::Align::Center) });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::json::{obj, s};
    use crate::ui::draw::FakeMeasure;
    use crate::ui::geom::Point;
    use crate::ui::model::{Account, Mode, State, World};
    use std::time::{Duration, Instant};

    const BIG: Size = Size { w: 1280.0, h: 800.0 };
    const SMALL: Size = Size { w: 960.0, h: 640.0 };

    fn world(id: &str, name: &str, owner: Option<&str>, state: State, mode: Mode) -> World {
        World { id: id.into(), name: name.into(), version: "1.26.70.3".into(), state, players: vec![], account: owner.map(String::from), shown: false, mode, picture: None, problem: None, pid: None, port: 19132, tunnel: None, tunnel_ip: None, pending: vec![] }
    }

    /// The status of the approved mockup.
    fn mockup() -> Status {
        let mut battle = world("a1", "Mountainvalley", Some("c3"), State::Running, Mode::Survival);
        battle.players = vec!["Steve Miner".into()];
        battle.shown = true;
        Status {
            worlds: vec![battle, world("b2", "Skyblock", Some("c3"), State::Stopped, Mode::Creative), world("d4", "Old survival", None, State::Stopped, Mode::Adventure)],
            accounts: vec![
                Account { id: "c3".into(), gamertag: "ServerBot01".into(), active_world: Some("a1".into()), bot_running: true, needs_login: false, ..Account::default() },
                Account { id: "e5".into(), gamertag: "Account 2".into(), active_world: None, bot_running: false, needs_login: false, ..Account::default() },
            ],
            several_worlds: false,
            autostart: false,
            home: Some(r"C:\MinecraftServer".into()),
            backup_folder: None,
            awake: true,
            standby_warning: false,
            next_backup: Some("04:00".into()),
        }
    }

    fn up(status: &Status) -> LinkState {
        LinkState::Up(status.clone())
    }

    fn run(app: &mut App, link: &LinkState, input: Input, size: Size) -> (Frame, Vec<Effect>) {
        app.frame(link, &input, &FakeMeasure, &mut crate::ui::edit::NoClipboard, size)
    }

    fn idle(app: &mut App, link: &LinkState) -> Frame {
        run(app, link, Input::default(), BIG).0
    }

    /// Press and release at `p`; the effects of both frames.
    fn click(app: &mut App, link: &LinkState, p: Point) -> Vec<Effect> {
        let mut effects = run(app, link, Input { mouse: p, down: true, pressed: true, ..Input::default() }, BIG).1;
        effects.extend(run(app, link, Input { mouse: p, released: true, ..Input::default() }, BIG).1);
        effects
    }

    fn center(r: &Rect) -> Point {
        Point { x: r.x + r.w / 2.0, y: r.y + r.h / 2.0 }
    }

    fn text_rect(f: &Frame, wanted: &str) -> Option<Rect> {
        f.shapes.iter().find_map(|s| match s {
            Shape::Text { rect, text, .. } if text == wanted => Some(*rect),
            _ => None,
        })
    }

    fn text_style(f: &Frame, wanted: &str) -> TextStyle {
        f.shapes.iter().find_map(|s| match s {
            Shape::Text { text, style, .. } if text == wanted => Some(*style),
            _ => None,
        }).unwrap()
    }

    /// The button whose label is `label`, inside the row panel that shows `row` if given, else
    /// the topmost one. A menu item has no button: its label is clicked.
    fn button(f: &Frame, row: Option<&str>, label: &str) -> Point {
        let panel = row.map(|row| {
            let name = text_rect(f, row).unwrap_or_else(|| panic!("no {row} in {:?}", f.texts()));
            f.shapes.iter().find_map(|s| match s {
                Shape::Panel { rect } if rect.contains(center(&name)) => Some(*rect),
                _ => None,
            }).unwrap()
        });
        let labels: Vec<(usize, Rect)> = f.shapes.iter().enumerate().filter_map(|(i, s)| match s {
            Shape::Text { rect, text, .. } if text == label && panel.is_none_or(|p| p.contains(center(rect))) => Some((i, *rect)),
            _ => None,
        }).collect();
        let (at, label_rect) = *(if panel.is_some() { labels.first() } else { labels.last() }).unwrap_or_else(|| panic!("no {label} in {:?}", f.texts()));
        let inside = center(&label_rect);
        f.shapes[at.saturating_sub(3)..at].iter().rev().find_map(|s| match s {
            Shape::Button { rect, .. } if rect.contains(inside) => Some(center(rect)),
            _ => None,
        }).unwrap_or(inside)
    }

    fn sent(effects: &[Effect]) -> Vec<Request> {
        effects.iter().filter_map(|e| if let Effect::Send(r) = e { Some(r.clone()) } else { None }).collect()
    }

    /// Every button's visible part, cut by the clips around it.
    fn visible_buttons(f: &Frame) -> Vec<Rect> {
        let mut clips: Vec<Rect> = Vec::new();
        let mut found = Vec::new();
        for shape in &f.shapes {
            match shape {
                Shape::Clip { rect } => clips.push(*rect),
                Shape::Unclip => drop(clips.pop()),
                Shape::Button { rect, .. } => {
                    let seen = clips.iter().fold(*rect, |r, c| r.intersection(c));
                    if seen.w > 0.0 && seen.h > 0.0 {
                        found.push(seen);
                    }
                }
                _ => {}
            }
        }
        found
    }

    #[test]
    fn home_shows_sections_rows_and_words() {
        let mut app = App::new();
        let f = idle(&mut app, &up(&mockup()));
        let texts = f.texts();
        let order = [
            "One Click 24", "Home", "Settings", "Worlds", "+ Add account", "ServerBot01", "Bot online · shows Mountainvalley", "Mountainvalley",
            "Survival · 1.26.70 · 1 player", "Running", "Stop", "Skyblock", "Creative · 1.26.70 · No players", "Stopped", "Start", "Account 2",
            "Bot shows no world", "No worlds yet. Add one with + World.", "Local only", "Old survival", "Adventure · 1.26.70 · No players",
        ];
        let mut at = 0;
        for wanted in order {
            let found = texts[at..].iter().position(|t| *t == wanted).unwrap_or_else(|| panic!("{wanted} missing after {:?}", &texts[..at]));
            at += found + 1;
        }
        assert!(texts.contains(&"Engine running · Keeping this PC awake · Next backup 04:00"), "{texts:?}");
        let mut standby = mockup();
        standby.standby_warning = true;
        standby.awake = false;
        assert!(idle(&mut app, &up(&standby)).texts().contains(&"Engine running · Next backup 04:00 · This PC can freeze in standby"));
    }

    #[test]
    fn rows_fit_the_smallest_window() {
        for size in [SMALL, BIG, Size { w: 1920.0, h: 1080.0 }] {
            let mut app = App::new();
            let mut status = mockup();
            for i in 0..6 {
                status.worlds.push(world(&format!("x{i}"), &format!("Extra {i}"), Some("e5"), State::Stopped, Mode::Survival));
            }
            let f = run(&mut app, &up(&status), Input::default(), size).0;
            let buttons = visible_buttons(&f);
            assert!(buttons.len() > 10);
            for (i, a) in buttons.iter().enumerate() {
                assert!(a.x >= 0.0 && a.y >= 0.0 && a.right() <= size.w + 0.01 && a.bottom() <= size.h + 0.01, "{a:?} leaves {size:?}");
                for b in &buttons[i + 1..] {
                    assert!(!a.intersects(b), "{a:?} overlaps {b:?} at {size:?}");
                }
            }
        }
    }

    #[test]
    fn long_names_are_cut_not_overlapping() {
        let mut status = mockup();
        let long = "A very long world name that goes on and on ".repeat(3);
        status.worlds[1].name = long.clone();
        let mut app = App::new();
        let f = run(&mut app, &up(&status), Input::default(), SMALL).0;
        let name = text_rect(&f, &long).unwrap();
        let start = button(&f, Some(&long), "Start");
        let state = text_rect(&f, "Stopped").unwrap();
        assert!(name.right() <= state.x && state.right() < start.x, "{name:?} {state:?} {start:?}");
    }

    #[test]
    fn start_with_another_running_asks_first() {
        let mut app = App::new();
        let link = up(&mockup());
        let f = idle(&mut app, &link);
        assert!(sent(&click(&mut app, &link, button(&f, Some("Skyblock"), "Start"))).is_empty());
        let f = idle(&mut app, &link);
        assert!(f.texts().contains(&"Stop Mountainvalley and start Skyblock?"), "{:?}", f.texts());
        let effects = click(&mut app, &link, button(&f, None, "Stop and start"));
        assert_eq!(sent(&effects), [Request::World { id: "b2".into(), action: WorldAction::StartAlone }]);
        assert!(!idle(&mut app, &link).texts().contains(&"Stop Mountainvalley and start Skyblock?"));
        let mut several = mockup();
        several.several_worlds = true;
        let link = up(&several);
        let f = idle(&mut app, &link);
        assert_eq!(sent(&click(&mut app, &link, button(&f, Some("Skyblock"), "Start"))), [Request::World { id: "b2".into(), action: WorldAction::Start }]);
    }

    #[test]
    fn start_with_another_world_outside_says_end_it_first() {
        let mut app = App::new();
        let mut status = mockup();
        status.worlds[0].state = State::Outside;
        let link = up(&status);
        let f = idle(&mut app, &link);
        assert!(sent(&click(&mut app, &link, button(&f, Some("Skyblock"), "Start"))).is_empty());
        let f = idle(&mut app, &link);
        assert!(!f.texts().contains(&"Stop Mountainvalley and start Skyblock?"), "no promise to stop a server the engine does not run");
        assert!(f.texts().contains(&"Mountainvalley is running outside One Click 24. End it first."), "{:?}", f.texts());
    }

    #[test]
    fn the_banner_is_on_top_and_takes_its_clicks() {
        let mut app = App::new();
        let mut status = mockup();
        for i in 0..8 {
            let mut more = status.worlds[1].clone();
            more.id = format!("x{i}");
            more.name = format!("Extra {i}");
            status.worlds.push(more);
        }
        let link = up(&status);
        app.banner = Some("Something went wrong.".into());
        let f = idle(&mut app, &link);
        let banner = text_rect(&f, "Something went wrong.").unwrap();
        let first_row = text_rect(&f, "Mountainvalley").unwrap();
        assert!(banner.bottom() <= first_row.y, "the banner is above the rows: {banner:?} {first_row:?}");
        let rows: Vec<Rect> = f.shapes.iter().filter_map(|s| match s { Shape::Panel { rect } if rect.h > 60.0 => Some(*rect), _ => None }).collect();
        assert!(rows.iter().all(|r| !r.intersects(&banner)), "no row is drawn under the banner");
        click(&mut app, &link, Point { x: banner.x + 20.0, y: banner.y + banner.h / 2.0 });
        assert_eq!(app.page, Page::Home);
    }

    #[test]
    fn second_start_click_while_dialog_open_sends_nothing() {
        let mut app = App::new();
        let link = up(&mockup());
        let f = idle(&mut app, &link);
        let other = button(&f, Some("Old survival"), "Start");
        click(&mut app, &link, button(&f, Some("Skyblock"), "Start"));
        assert!(sent(&click(&mut app, &link, other)).is_empty());
        assert!(sent(&click(&mut app, &link, button(&f, Some("Skyblock"), "Start"))).is_empty());
        assert!(idle(&mut app, &link).texts().contains(&"Stop Mountainvalley and start Skyblock?"));
        run(&mut app, &link, Input { keys: vec![Key::Escape], ..Input::default() }, BIG);
        assert!(!idle(&mut app, &link).texts().contains(&"Stop Mountainvalley and start Skyblock?"), "Escape cancels");
    }

    #[test]
    fn busy_reply_opens_the_dialog() {
        let mut status = mockup();
        status.worlds[0].state = State::Stopped;
        let link = up(&status);
        let mut app = App::new();
        let f = idle(&mut app, &link);
        assert_eq!(sent(&click(&mut app, &link, button(&f, Some("Skyblock"), "Start"))).len(), 1);
        app.reply(0, Reply::failed("Mountainvalley is running. Only one world runs at a time.").with(obj(vec![("busy", s("a1"))])));
        let f = idle(&mut app, &link);
        assert!(f.texts().contains(&"Stop Mountainvalley and start Skyblock?"), "{:?}", f.texts());
        app.reply(0, Reply::failed("The disk is full."));
        assert!(idle(&mut app, &link).texts().contains(&"The disk is full."), "other failures show in the banner");
    }

    #[test]
    fn first_no_engine_starts_the_engine_once() {
        let mut app = App::new();
        let (f, effects) = run(&mut app, &LinkState::Connecting, Input::default(), BIG);
        assert!(effects.is_empty());
        assert!(f.texts().contains(&"Connecting to the engine…"));
        let (_, first) = run(&mut app, &LinkState::NoEngine, Input::default(), BIG);
        let (f, second) = run(&mut app, &LinkState::NoEngine, Input::default(), BIG);
        assert_eq!((first, second.len()), (vec![Effect::StartEngine], 0));
        assert!(f.texts().contains(&"Starting the engine…"));
    }

    #[test]
    fn world_buttons_are_disabled_without_an_engine() {
        let mut app = App::new();
        idle(&mut app, &up(&mockup()));
        run(&mut app, &LinkState::NoEngine, Input::default(), BIG);
        app.engine_start = Some(Instant::now() - Duration::from_secs(21));
        let f = idle(&mut app, &LinkState::NoEngine);
        assert!(!f.texts().contains(&"Mountainvalley") && !f.texts().contains(&"Start"), "{:?}", f.texts());
        assert!(f.texts().contains(&"The engine is not running."));
        let effects = click(&mut app, &LinkState::NoEngine, button(&f, None, "Start the engine"));
        assert_eq!(effects, [Effect::StartEngine]);
    }

    #[test]
    fn move_to_is_only_for_stopped_worlds() {
        let mut app = App::new();
        let link = up(&mockup());
        let f = idle(&mut app, &link);
        click(&mut app, &link, button(&f, Some("Mountainvalley"), "···"));
        let menu = idle(&mut app, &link);
        assert_eq!(text_style(&menu, "Move to…").alpha, 0.5, "a running world cannot move");
        assert_eq!(menu.texts().iter().position(|t| *t == "World settings (soon)"), menu.texts().iter().position(|t| t.ends_with("(soon)")), "World settings comes first");
        assert!(sent(&click(&mut app, &link, button(&menu, None, "Move to…"))).is_empty());
        run(&mut app, &link, Input { keys: vec![Key::Escape], ..Input::default() }, BIG);
        let f = idle(&mut app, &link);
        click(&mut app, &link, button(&f, Some("Skyblock"), "···"));
        let menu = idle(&mut app, &link);
        assert_eq!(text_style(&menu, "Show to friends").alpha, 1.0);
        click(&mut app, &link, button(&menu, None, "Move to…"));
        let dialog = idle(&mut app, &link);
        assert!(dialog.texts().contains(&"Move Skyblock to…"));
        let effects = click(&mut app, &link, button(&dialog, None, "Account 2"));
        assert_eq!(sent(&effects), [Request::World { id: "b2".into(), action: WorldAction::SetAccount(Some("e5".into())) }]);
    }

    #[test]
    fn show_to_friends_shows_an_owned_world() {
        let mut app = App::new();
        let link = up(&mockup());
        let f = idle(&mut app, &link);
        click(&mut app, &link, button(&f, Some("Skyblock"), "···"));
        let menu = idle(&mut app, &link);
        let effects = click(&mut app, &link, button(&menu, None, "Show to friends"));
        assert_eq!(sent(&effects), [Request::AccountUse { id: "c3".into(), world: "b2".into() }]);
    }

    #[test]
    fn sidebar_pages_lead_to_soon_and_later() {
        let mut app = App::new();
        let link = up(&mockup());
        for (label, words) in [("Mods", "Coming in a later version."), ("Shaders", "Coming in a later version.")] {
            let f = idle(&mut app, &link);
            click(&mut app, &link, button(&f, None, label));
            let page = idle(&mut app, &link);
            assert!(page.texts().contains(&words), "{label}: {:?}", page.texts());
            click(&mut app, &link, button(&page, None, "← Worlds"));
            assert_eq!(app.page, Page::Home);
        }
    }

    #[test]
    fn row_opens_its_world_page_and_escape_comes_back() {
        let mut app = App::new();
        let link = up(&mockup());
        let f = idle(&mut app, &link);
        click(&mut app, &link, center(&text_rect(&f, "Skyblock").unwrap()));
        assert_eq!(app.page, Page::World { id: "b2".into(), tab: Tab::Overview });
        let page = idle(&mut app, &link);
        assert!(page.texts().contains(&"Overview") && page.texts().contains(&"Skyblock"));
        let effects = click(&mut app, &link, button(&page, None, "Start"));
        assert_eq!(sent(&effects).len(), 0, "the one-world question comes here too");
        run(&mut app, &link, Input { keys: vec![Key::Escape], ..Input::default() }, BIG);
        run(&mut app, &link, Input { keys: vec![Key::Escape], ..Input::default() }, BIG);
        assert_eq!(app.page, Page::Home);
    }

    #[test]
    fn outside_world_offers_end_it_with_a_warning() {
        let mut status = mockup();
        status.worlds[0].state = State::Outside;
        status.worlds[0].pid = Some(4242);
        let link = up(&status);
        let mut app = App::new();
        let f = idle(&mut app, &link);
        assert!(f.texts().contains(&"Running outside One Click 24"));
        assert!(sent(&click(&mut app, &link, button(&f, Some("Mountainvalley"), "End it"))).is_empty());
        let dialog = idle(&mut app, &link);
        assert!(dialog.texts().contains(&"End Mountainvalley?"));
        assert!(dialog.texts().iter().any(|t| t.contains("Changes since its last save may be lost.")));
        let effects = click(&mut app, &link, button(&dialog, None, "End it"));
        assert_eq!(sent(&effects), [Request::World { id: "a1".into(), action: WorldAction::End }]);
    }

    #[test]
    fn dragging_a_stopped_row_onto_an_account_moves_it() {
        let mut app = App::new();
        let link = up(&mockup());
        let f = idle(&mut app, &link);
        let from = center(&text_rect(&f, "Old survival").unwrap());
        let to = center(&text_rect(&f, "Account 2").unwrap());
        run(&mut app, &link, Input { mouse: from, down: true, pressed: true, ..Input::default() }, BIG);
        let mid = run(&mut app, &link, Input { mouse: Point { x: from.x, y: from.y - 40.0 }, down: true, ..Input::default() }, BIG).0;
        assert!(mid.texts().iter().filter(|t| **t == "Old survival").count() >= 2, "the row follows the pointer");
        run(&mut app, &link, Input { mouse: to, down: true, ..Input::default() }, BIG);
        let effects = run(&mut app, &link, Input { mouse: to, released: true, ..Input::default() }, BIG).1;
        assert_eq!(sent(&effects), [Request::World { id: "d4".into(), action: WorldAction::SetAccount(Some("e5".into())) }]);
        assert_eq!(app.page, Page::Home, "a drag is not a click");
    }

    /// Draws Home with the real renderer into OC24_PREVIEW (a PNG path), for a person to look at.
    /// `cargo test --lib -- --ignored preview_home`
    #[test]
    #[ignore]
    fn preview_home() {
        let Ok(path) = std::env::var("OC24_PREVIEW") else { return };
        let _com = crate::win::com::init();
        let mut renderer = crate::win::d2d::Renderer::for_bitmap(BIG.w as u32, BIG.h as u32).unwrap();
        let mut app = App::new();
        let link = up(&mockup());
        let frame = app.frame(&link, &Input::default(), renderer.measure(), &mut crate::ui::edit::NoClipboard, BIG).0;
        renderer.draw(&frame, crate::ui::theme::BG).unwrap();
        let px = renderer.pixels().unwrap();
        crate::win::wic::save(std::path::Path::new(&path), BIG.w as u32, BIG.h as u32, &px, crate::win::wic::Format::Png).unwrap();
    }

    fn on_world(id: &str, tab: Tab) -> App {
        App { page: Page::World { id: id.into(), tab }, ..App::new() }
    }

    #[test]
    fn world_page_has_header_and_tabs() {
        let status = mockup();
        let mut app = on_world("a1", Tab::Overview);
        let f = idle(&mut app, &up(&status));
        let texts = f.texts();
        for wanted in ["Mountainvalley", "Survival · 1.26.70 · ServerBot01", "Running", "Stop", "Restart", "···", "Overview", "Players", "Settings", "Backups", "Console"] {
            assert!(texts.contains(&wanted), "{wanted} missing from {texts:?}");
        }
        assert_eq!(text_style(&f, "Overview").color, crate::ui::theme::ON_GOLD, "the open tab is gold");
        assert_eq!(text_style(&f, "Console").color, TEXT);
        click(&mut app, &up(&status), button(&f, None, "Console"));
        assert_eq!(app.page, Page::World { id: "a1".into(), tab: Tab::Console });
        let mut local = on_world("d4", Tab::Players);
        let f = idle(&mut local, &up(&status));
        assert!(f.texts().contains(&"Adventure · 1.26.70 · Local only"), "{:?}", f.texts());
    }

    #[test]
    fn menu_choice_opens_the_tab() {
        let status = mockup();
        let mut app = App::new();
        let f = idle(&mut app, &up(&status));
        click(&mut app, &up(&status), button(&f, Some("Mountainvalley"), "···"));
        let f = idle(&mut app, &up(&status));
        for item in ["World settings", "Players", "Backups", "Console", "Show to friends", "Move to…", "Rename…", "Change picture…", "Clone…", "Export (later)", "Change version (later)", "Delete…"] {
            assert!(f.texts().contains(&item), "{item} missing from {:?}", f.texts());
        }
        let backups = f.shapes.iter().rev().find_map(|s| match s {
            Shape::Text { rect, text, .. } if text == "Backups" => Some(*rect),
            _ => None,
        }).unwrap();
        click(&mut app, &up(&status), center(&backups));
        assert_eq!(app.page, Page::World { id: "a1".into(), tab: Tab::Backups });
    }

    #[test]
    fn delete_is_disabled_while_running() {
        let status = mockup();
        for (id, enabled) in [("a1", false), ("b2", true)] {
            let mut app = on_world(id, Tab::Overview);
            let f = idle(&mut app, &up(&status));
            click(&mut app, &up(&status), button(&f, None, "···"));
            let f = idle(&mut app, &up(&status));
            let style = text_style(&f, "Delete…");
            assert_eq!(style.color == crate::ui::theme::PROBLEM, enabled, "{id}: {style:?}");
        }
    }

    #[test]
    fn restart_sends_restart() {
        let status = mockup();
        let mut app = on_world("a1", Tab::Overview);
        let f = idle(&mut app, &up(&status));
        let effects = click(&mut app, &up(&status), button(&f, None, "Restart"));
        assert_eq!(sent(&effects), [Request::World { id: "a1".into(), action: WorldAction::Restart }]);
        let mut stopped = on_world("b2", Tab::Overview);
        let f = idle(&mut stopped, &up(&status));
        assert!(sent(&click(&mut stopped, &up(&status), button(&f, None, "Restart"))).is_empty(), "Restart works only while running");
    }

    #[test]
    fn header_fits_the_smallest_window() {
        let mut status = mockup();
        status.worlds[0].name = "W".repeat(40);
        let mut app = on_world("a1", Tab::Overview);
        let f = run(&mut app, &up(&status), Input::default(), SMALL).0;
        let buttons = visible_buttons(&f);
        for (i, a) in buttons.iter().enumerate() {
            assert!(a.right() <= SMALL.w && a.bottom() <= SMALL.h, "{a:?} is outside the window");
            for b in &buttons[i + 1..] {
                assert!(!a.intersects(b), "{a:?} overlaps {b:?}");
            }
        }
    }

    fn command(id: &str, text: &str) -> Request {
        Request::World { id: id.into(), action: WorldAction::Command(text.into()) }
    }

    #[test]
    fn overview_lists_players_with_kick() {
        let status = mockup();
        let mut app = on_world("a1", Tab::Overview);
        let f = idle(&mut app, &up(&status));
        assert!(f.texts().contains(&"Online now"), "{:?}", f.texts());
        assert!(f.texts().contains(&"Steve Miner"), "{:?}", f.texts());
        let effects = click(&mut app, &up(&status), button(&f, None, "Kick"));
        assert_eq!(sent(&effects), [command("a1", "kick \"Steve Miner\"")]);
        let mut empty = on_world("b2", Tab::Overview);
        let f = idle(&mut empty, &up(&status));
        assert!(f.texts().contains(&"Nobody is online."), "{:?}", f.texts());
        assert!(f.texts().contains(&"Server 1.26.70.3"), "{:?}", f.texts());
        assert!(f.texts().contains(&"No tunnel. Friends on other networks may not reach this world."), "{:?}", f.texts());
        let mut tunnelled = status.clone();
        tunnelled.worlds[0].tunnel = Some("ab-example.tun.ply.gg:40123".into());
        tunnelled.worlds[0].tunnel_ip = Some("203.0.113.10".into());
        let f = idle(&mut app, &up(&tunnelled));
        assert!(f.texts().contains(&"Tunnel: ab-example.tun.ply.gg:40123 → 203.0.113.10"), "{:?}", f.texts());
    }

    #[test]
    fn quick_buttons_send_commands() {
        let status = mockup();
        let mut app = on_world("a1", Tab::Overview);
        let f = idle(&mut app, &up(&status));
        for (label, text) in [("Day", "time set day"), ("Night", "time set night"), ("Clear weather", "weather clear")] {
            let effects = click(&mut app, &up(&status), button(&f, None, label));
            assert_eq!(sent(&effects), [command("a1", text)], "{label}");
        }
        app.say.text = "Restart in 5 minutes".into();
        let f = idle(&mut app, &up(&status));
        let effects = click(&mut app, &up(&status), button(&f, None, "Send to everyone"));
        assert_eq!(sent(&effects), [command("a1", "say Restart in 5 minutes")]);
        assert!(app.say.text.is_empty(), "the message is cleared once sent");
    }

    #[test]
    fn quick_buttons_are_disabled_when_stopped() {
        let status = mockup();
        let mut app = on_world("b2", Tab::Overview);
        app.say.text = "hello".into();
        let f = idle(&mut app, &up(&status));
        for label in ["Day", "Night", "Clear weather", "Send to everyone"] {
            assert!(sent(&click(&mut app, &up(&status), button(&f, None, label))).iter().all(|r| !matches!(r, Request::World { action: WorldAction::Command(_), .. })), "{label} works while stopped");
        }
    }

    #[test]
    fn metrics_are_asked_every_ten_seconds() {
        let status = mockup();
        let mut app = on_world("a1", Tab::Overview);
        let metrics = Request::World { id: "a1".into(), action: WorldAction::Metrics };
        let asked = |effects: &[Effect]| sent(effects).iter().filter(|r| **r == metrics).count();
        assert_eq!(asked(&run(&mut app, &up(&status), Input::default(), BIG).1), 1, "asked when the tab opens");
        assert_eq!(asked(&run(&mut app, &up(&status), Input::default(), BIG).1), 0);
        app.skew += Duration::from_secs(10);
        assert_eq!(asked(&run(&mut app, &up(&status), Input::default(), BIG).1), 1, "and again 10 s later");
        let ticket = app.track(&metrics);
        app.reply(ticket, Reply::done("Metrics").with(obj(vec![("every", crate::json::n(10)), ("memory_mb", Json::Arr(vec![crate::json::n(800), crate::json::n(812)])), ("cpu", Json::Arr(vec![crate::json::n("12.5")]))])));
        assert_eq!(app.banner, None);
        let f = idle(&mut app, &up(&status));
        assert!(f.texts().contains(&"812"), "the newest memory value shows: {:?}", f.texts());
        assert!(f.texts().contains(&"12.5"), "{:?}", f.texts());
        app.page = Page::World { id: "a1".into(), tab: Tab::Console };
        run(&mut app, &up(&status), Input::default(), BIG);
        app.page = Page::World { id: "a1".into(), tab: Tab::Overview };
        assert_eq!(asked(&run(&mut app, &up(&status), Input::default(), BIG).1), 1, "asked again when the tab opens again");
    }

    fn follows(effects: &[Effect]) -> Vec<Option<String>> {
        effects.iter().filter_map(|e| if let Effect::FollowLog(w) = e { Some(w.clone()) } else { None }).collect()
    }

    #[test]
    fn console_follows_on_enter_and_stops_on_leave() {
        let status = mockup();
        let mut app = on_world("a1", Tab::Overview);
        assert!(follows(&run(&mut app, &up(&status), Input::default(), BIG).1).is_empty());
        app.page = Page::World { id: "a1".into(), tab: Tab::Console };
        assert_eq!(follows(&run(&mut app, &up(&status), Input::default(), BIG).1), [Some("a1".to_string())]);
        assert!(follows(&run(&mut app, &up(&status), Input::default(), BIG).1).is_empty(), "asked once");
        app.console = vec!["old".into()];
        app.page = Page::World { id: "b2".into(), tab: Tab::Console };
        assert_eq!(follows(&run(&mut app, &up(&status), Input::default(), BIG).1), [Some("b2".to_string())], "another world switches the follower");
        assert!(app.console.is_empty(), "the old world's lines go");
        app.page = Page::Home;
        assert_eq!(follows(&run(&mut app, &up(&status), Input::default(), BIG).1), [None]);
    }

    #[test]
    fn search_filters_lines() {
        let status = mockup();
        let mut app = on_world("a1", Tab::Console);
        // The first frame starts the follower and clears any old lines.
        idle(&mut app, &up(&status));
        app.console = vec!["Server started.".into(), "Player connected: Steve Miner".into(), "player disconnected".into()];
        let f = idle(&mut app, &up(&status));
        assert!(f.texts().contains(&"3 lines"), "{:?}", f.texts());
        app.console_search.text = "PLAYER".into();
        let f = idle(&mut app, &up(&status));
        let texts = f.texts();
        assert!(texts.contains(&"Player connected: Steve Miner") && texts.contains(&"player disconnected"), "{texts:?}");
        assert!(!texts.contains(&"Server started."), "{texts:?}");
        assert!(texts.contains(&"2 of 3 lines"), "{texts:?}");
        assert!(text_style(&f, "player disconnected").mono, "log lines use the fixed-width font");
    }

    #[test]
    fn command_is_sent_and_cleared() {
        let status = mockup();
        let mut app = on_world("a1", Tab::Console);
        app.console_command.text = "list".into();
        let f = idle(&mut app, &up(&status));
        let effects = click(&mut app, &up(&status), button(&f, None, "Send"));
        assert_eq!(sent(&effects), [command("a1", "list")]);
        assert!(app.console_command.text.is_empty());
        app.console_command = crate::ui::edit::TextEdit::new("weather rain");
        app.memory.focus = Some(crate::ui::ctx::Id::of("world:console:command"));
        let effects = run(&mut app, &up(&status), Input { keys: vec![Key::Enter], ..Input::default() }, BIG).1;
        assert_eq!(sent(&effects), [command("a1", "weather rain")], "Enter sends too");
        let mut stopped = on_world("b2", Tab::Console);
        stopped.console_command.text = "list".into();
        let f = idle(&mut stopped, &up(&status));
        assert!(sent(&click(&mut stopped, &up(&status), button(&f, None, "Send"))).is_empty(), "a stopped world takes no commands");
    }

    #[test]
    fn long_lines_are_cut_not_wrapped() {
        let status = mockup();
        let mut app = on_world("a1", Tab::Console);
        idle(&mut app, &up(&status));
        let long = "x".repeat(400);
        app.console = vec![long.clone(), "after".into()];
        let f = idle(&mut app, &up(&status));
        let (a, b) = (text_rect(&f, &long).unwrap(), text_rect(&f, "after").unwrap());
        assert!((b.y - a.y - a.h).abs() < 0.01, "the next line starts right under it: {a:?} {b:?}");
        assert!(a.h < 30.0, "one row: {a:?}");
    }

    fn backups_reply(app: &mut App, id: &str) {
        let ticket = app.track(&Request::World { id: id.into(), action: WorldAction::Backups });
        let backups = Json::Arr(vec![
            obj(vec![("name", s("2026-12-15_0400")), ("bytes", crate::json::n(340u64 * 1024 * 1024))]),
            obj(vec![("name", s("2026-12-14_0400")), ("bytes", crate::json::n(1288490189u64))]),
        ]);
        let settings = obj(vec![("enabled", Json::Bool(true)), ("hour", crate::json::n(4)), ("minute", crate::json::n(0)), ("keep", crate::json::n(7)), ("dir", Json::Null)]);
        app.reply(ticket, Reply::done("Backups").with(obj(vec![("dir", s(r"C:\MinecraftServer\backups\a1")), ("backups", backups), ("warning", Json::Null), ("settings", settings)])));
    }

    #[test]
    fn backups_are_listed_with_sizes() {
        let status = mockup();
        let mut app = on_world("a1", Tab::Backups);
        let asked = sent(&run(&mut app, &up(&status), Input::default(), BIG).1);
        assert_eq!(asked, [Request::World { id: "a1".into(), action: WorldAction::Backups }], "asked when the tab opens");
        backups_reply(&mut app, "a1");
        let f = idle(&mut app, &up(&status));
        for wanted in ["Back up now", "2026-12-15 04:00", "340 MB", "2026-12-14 04:00", "1.2 GB", "Daily backup", "Save"] {
            assert!(f.texts().contains(&wanted), "{wanted} missing from {:?}", f.texts());
        }
        assert_eq!(app.backup_form.time.text, "04:00");
        assert_eq!(app.backup_form.keep.text, "7");
        let effects = click(&mut app, &up(&status), button(&f, None, "Back up now"));
        assert_eq!(sent(&effects), [Request::World { id: "a1".into(), action: WorldAction::Backup }]);
    }

    #[test]
    fn restore_asks_then_sends() {
        let status = mockup();
        let mut app = on_world("a1", Tab::Backups);
        idle(&mut app, &up(&status));
        backups_reply(&mut app, "a1");
        let f = idle(&mut app, &up(&status));
        assert!(sent(&click(&mut app, &up(&status), button(&f, Some("2026-12-15 04:00"), "Restore"))).is_empty(), "it asks first");
        let f = idle(&mut app, &up(&status));
        assert!(f.texts().contains(&"Restore Mountainvalley to 2026-12-15 04:00?"), "{:?}", f.texts());
        assert!(f.texts().contains(&"The world as it is now is backed up first. Players are disconnected while it restores."));
        let effects = click(&mut app, &up(&status), button(&f, None, "Restore"));
        assert_eq!(sent(&effects), [Request::World { id: "a1".into(), action: WorldAction::Restore("2026-12-15_0400".into()) }]);
    }

    #[test]
    fn bad_time_disables_save() {
        let status = mockup();
        let mut app = on_world("a1", Tab::Backups);
        idle(&mut app, &up(&status));
        backups_reply(&mut app, "a1");
        app.backup_form.time.text = "25:00".into();
        let f = idle(&mut app, &up(&status));
        assert!(f.texts().contains(&"Use a time like 04:00."), "{:?}", f.texts());
        assert!(sent(&click(&mut app, &up(&status), button(&f, None, "Save"))).is_empty());
        app.backup_form.time.text = "4:30".into();
        app.backup_form.keep.text = "0".into();
        let f = idle(&mut app, &up(&status));
        assert!(f.texts().contains(&"Keep 1 to 100 backups."), "{:?}", f.texts());
        assert!(sent(&click(&mut app, &up(&status), button(&f, None, "Save"))).is_empty());
        app.backup_form.keep.text = "10".into();
        let f = idle(&mut app, &up(&status));
        let effects = click(&mut app, &up(&status), button(&f, None, "Save"));
        assert_eq!(sent(&effects), [Request::World { id: "a1".into(), action: WorldAction::SetBackup { enabled: true, hour: 4, minute: 30, keep: 10, dir: None } }]);
    }

    #[test]
    fn long_job_shows_progress_and_disables_buttons() {
        let status = mockup();
        let mut app = on_world("a1", Tab::Backups);
        idle(&mut app, &up(&status));
        backups_reply(&mut app, "a1");
        app.track(&Request::World { id: "a1".into(), action: WorldAction::Backup });
        let f = idle(&mut app, &up(&status));
        assert!(f.texts().contains(&"Backing up…"), "{:?}", f.texts());
        assert!(sent(&click(&mut app, &up(&status), button(&f, None, "Back up now"))).is_empty());
        click(&mut app, &up(&status), button(&f, Some("2026-12-15 04:00"), "Restore"));
        assert!(!idle(&mut app, &up(&status)).texts().contains(&"Restore Mountainvalley to 2026-12-15 04:00?"), "no restore while backing up");
        let mut restoring = on_world("a1", Tab::Backups);
        idle(&mut restoring, &up(&status));
        backups_reply(&mut restoring, "a1");
        restoring.track(&Request::World { id: "a1".into(), action: WorldAction::Restore("2026-12-14_0400".into()) });
        assert!(idle(&mut restoring, &up(&status)).texts().contains(&"Restoring…"));
    }

    fn players_reply(app: &mut App, id: &str, tried: bool) {
        let ticket = app.track(&Request::World { id: id.into(), action: WorldAction::Players });
        let player = |xuid: &str, name: &str, allowed: bool, role: Option<&str>, online: bool, seen: Option<&str>| {
            obj(vec![
                ("xuid", s(xuid)),
                ("name", s(name)),
                ("allowed", Json::Bool(allowed)),
                ("ignores_limit", Json::Bool(false)),
                ("role", role.map_or(Json::Null, s)),
                ("online", Json::Bool(online)),
                ("seen", seen.map_or(Json::Null, s)),
                ("picture", Json::Null),
            ])
        };
        let players = Json::Arr(vec![
            player("1", "Steve Miner", true, Some("operator"), true, Some("2026-12-15 10:51")),
            player("2", "Alex Crafter", true, Some("member"), false, Some("2026-12-14 09:30")),
            player("3", "Guest", false, None, false, None),
        ]);
        let tried = if tried { Json::Arr(vec![obj(vec![("name", s("Stranger")), ("xuid", s("5")), ("at", s("2026-12-15 10:40"))])]) } else { Json::Arr(Vec::new()) };
        app.reply(ticket, Reply::done("Players").with(obj(vec![("players", players), ("tried", tried), ("allow_list", Json::Bool(true))])));
    }

    fn set_player(xuid: &str, name: &str, allowed: bool, role: Option<&str>) -> Request {
        Request::World { id: "a1".into(), action: WorldAction::SetPlayer { xuid: xuid.into(), name: name.into(), allowed, ignores_limit: false, role: role.map(String::from) } }
    }

    /// The face colour of the button under `p`.
    fn button_face(f: &Frame, p: Point) -> crate::ui::theme::Color {
        f.shapes.iter().rev().find_map(|s| match s {
            Shape::Button { rect, face, .. } if rect.contains(p) => Some(*face),
            _ => None,
        }).unwrap()
    }

    #[test]
    fn players_are_listed_with_roles() {
        let status = mockup();
        let mut app = on_world("a1", Tab::Players);
        let asked = sent(&run(&mut app, &up(&status), Input::default(), BIG).1);
        assert_eq!(asked, [Request::World { id: "a1".into(), action: WorldAction::Players }], "asked when the tab opens");
        assert!(sent(&idle_effects(&mut app, &status)).is_empty(), "not again at once");
        players_reply(&mut app, "a1", false);
        let f = idle(&mut app, &up(&status));
        for wanted in ["Steve Miner", "Online", "Alex Crafter", "Last seen 2026-12-14 09:30", "Guest", "Never joined", "Allowed", "Ignore player limit", "Add player", "Tried to join", "Nobody was turned away."] {
            assert!(f.texts().contains(&wanted), "{wanted} missing from {:?}", f.texts());
        }
        let gold = button_face(&f, button(&f, Some("Steve Miner"), "Operator"));
        assert_eq!(gold, crate::ui::theme::GOLD, "the chosen role is gold");
        assert_ne!(button_face(&f, button(&f, Some("Steve Miner"), "Member")), gold);
        app.skew += Duration::from_secs(11);
        assert_eq!(sent(&idle_effects(&mut app, &status)), [Request::World { id: "a1".into(), action: WorldAction::Players }], "again every 10 s");
    }

    fn idle_effects(app: &mut App, status: &Status) -> Vec<Effect> {
        run(app, &up(status), Input::default(), BIG).1
    }

    #[test]
    fn role_buttons_send_set_player() {
        let status = mockup();
        let mut app = on_world("a1", Tab::Players);
        idle(&mut app, &up(&status));
        players_reply(&mut app, "a1", false);
        let f = idle(&mut app, &up(&status));
        let effects = click(&mut app, &up(&status), button(&f, Some("Steve Miner"), "Member"));
        assert_eq!(sent(&effects), [set_player("1", "Steve Miner", true, Some("member"))]);
        let ticket = app.track(&set_player("1", "Steve Miner", true, Some("member")));
        app.reply(ticket, Reply::done("Saved."));
        assert_eq!(sent(&idle_effects(&mut app, &status)), [Request::World { id: "a1".into(), action: WorldAction::Players }], "asked again after a change");
    }

    #[test]
    fn add_player_finds_then_allows() {
        let status = mockup();
        let mut app = on_world("a1", Tab::Players);
        idle(&mut app, &up(&status));
        players_reply(&mut app, "a1", false);
        let f = idle(&mut app, &up(&status));
        assert!(sent(&click(&mut app, &up(&status), button(&f, None, "Add"))).is_empty(), "nothing to add yet");
        click(&mut app, &up(&status), center(&text_rect(&f, "Gamertag").unwrap()));
        run(&mut app, &up(&status), typed("steve miner"), BIG);
        let f = idle(&mut app, &up(&status));
        let find = Request::FindPlayer { gamertag: "steve miner".into(), account: Some("c3".into()) };
        let effects = click(&mut app, &up(&status), button(&f, None, "Add"));
        assert_eq!(sent(&effects), std::slice::from_ref(&find));
        let ticket = app.track(&find);
        assert!(idle(&mut app, &up(&status)).texts().contains(&"Finding steve miner…"));
        app.reply(ticket, Reply::done("Found Steve Miner.").with(obj(vec![("xuid", s("1")), ("name", s("Steve Miner")), ("picture", Json::Null)])));
        let effects = idle_effects(&mut app, &status);
        assert!(sent(&effects).contains(&set_player("1", "Steve Miner", true, Some("member"))), "{:?}", sent(&effects));
        assert_eq!(app.add_player.text, "", "the field is emptied");
    }

    #[test]
    fn remove_asks_first() {
        let status = mockup();
        let mut app = on_world("a1", Tab::Players);
        idle(&mut app, &up(&status));
        players_reply(&mut app, "a1", false);
        let f = idle(&mut app, &up(&status));
        click(&mut app, &up(&status), button(&f, Some("Guest"), "···"));
        let f = idle(&mut app, &up(&status));
        assert!(!f.texts().contains(&"Kick"), "an offline player cannot be kicked");
        assert!(sent(&click(&mut app, &up(&status), button(&f, None, "Remove…"))).is_empty());
        let f = idle(&mut app, &up(&status));
        assert!(f.texts().contains(&"Remove Guest from this world?"), "{:?}", f.texts());
        let effects = click(&mut app, &up(&status), button(&f, None, "Remove"));
        assert_eq!(sent(&effects), [Request::World { id: "a1".into(), action: WorldAction::RemovePlayer("3".into()) }]);
    }

    #[test]
    fn tried_to_join_allows() {
        let status = mockup();
        let mut app = on_world("a1", Tab::Players);
        idle(&mut app, &up(&status));
        players_reply(&mut app, "a1", true);
        idle(&mut app, &up(&status));
        run(&mut app, &up(&status), Input { mouse: Point { x: 700.0, y: 500.0 }, wheel: -20.0, ..Input::default() }, BIG);
        let f = idle(&mut app, &up(&status));
        assert!(f.texts().contains(&"Stranger") && f.texts().contains(&"2026-12-15 10:40"), "{:?}", f.texts());
        let effects = click(&mut app, &up(&status), button(&f, Some("Stranger"), "Allow"));
        assert_eq!(sent(&effects), [set_player("5", "Stranger", true, Some("member"))]);
    }

    #[test]
    fn online_players_get_kick_and_game_mode() {
        let status = mockup();
        let mut app = on_world("a1", Tab::Players);
        idle(&mut app, &up(&status));
        players_reply(&mut app, "a1", false);
        let f = idle(&mut app, &up(&status));
        click(&mut app, &up(&status), button(&f, Some("Steve Miner"), "···"));
        let f = idle(&mut app, &up(&status));
        for wanted in ["Kick", "Game mode: Survival", "Game mode: Creative", "Game mode: Adventure", "Remove…"] {
            assert!(f.texts().contains(&wanted), "{wanted} missing from {:?}", f.texts());
        }
        let effects = click(&mut app, &up(&status), button(&f, None, "Game mode: Creative"));
        assert_eq!(sent(&effects), [command("a1", "gamemode creative \"Steve Miner\"")]);
        let f = idle(&mut app, &up(&status));
        click(&mut app, &up(&status), button(&f, Some("Steve Miner"), "···"));
        let f = idle(&mut app, &up(&status));
        assert_eq!(sent(&click(&mut app, &up(&status), button(&f, None, "Kick"))), [command("a1", "kick \"Steve Miner\"")]);
    }

    #[test]
    fn players_tab_fits_the_smallest_window() {
        let status = mockup();
        let mut app = on_world("a1", Tab::Players);
        run(&mut app, &up(&status), Input::default(), SMALL);
        players_reply(&mut app, "a1", true);
        let f = run(&mut app, &up(&status), Input::default(), SMALL).0;
        let all = visible_buttons(&f);
        // A switch's knob is a button inside its track.
        let inside = |r: &Rect, o: &Rect| r != o && o.contains(Point { x: r.x, y: r.y }) && o.contains(Point { x: r.right() - 0.5, y: r.bottom() - 0.5 });
        let buttons: Vec<Rect> = all.iter().filter(|r| !all.iter().any(|o| inside(r, o))).copied().collect();
        for (i, a) in buttons.iter().enumerate() {
            assert!(a.right() <= SMALL.w && a.bottom() <= SMALL.h, "{a:?} is outside the window");
            for b in &buttons[i + 1..] {
                assert!(!a.intersects(b), "{a:?} overlaps {b:?}");
            }
        }
        assert!(f.texts().contains(&"Operator") && f.texts().contains(&"Ignore player limit"));
    }

    fn settings_replies(app: &mut App, id: &str) {
        let arr = |items: &[&str]| Json::Arr(items.iter().map(|i| s(*i)).collect());
        let setting = |key: &str, label: &str, section: &str, kind: &str, value: &str, live: bool, extra: Vec<(&str, Json)>| {
            let mut fields = vec![("key", s(key)), ("value", s(value)), ("section", s(section)), ("label", s(label)), ("kind", s(kind)), ("live", Json::Bool(live))];
            fields.extend(extra);
            obj(fields)
        };
        let bounds = |min: u64, max: u64| vec![("min", crate::json::n(min)), ("max", crate::json::n(max))];
        let settings = Json::Arr(vec![
            setting("server-name", "Server name", "who_can_join", "text", "Dedicated Server", false, vec![]),
            setting("gamemode", "Game mode", "game", "choice", "survival", false, vec![("choices", arr(&["survival", "creative", "adventure"]))]),
            setting("difficulty", "Difficulty", "game", "choice", "easy", true, vec![("choices", arr(&["peaceful", "easy", "normal", "hard"]))]),
            setting("allow-list", "Only allowed players", "who_can_join", "bool", "false", false, vec![]),
            setting("server-port", "Port (IPv4)", "advanced", "port", "19132", false, bounds(1, 65535)),
            setting("server-portv6", "Port (IPv6)", "advanced", "port", "19133", false, bounds(1, 65535)),
            setting("server-public-ip", "Public address", "advanced", "text", "203.0.113.10", false, vec![("managed", s("is set by the tunnel."))]),
            setting("view-distance", "View distance (chunks)", "performance", "int", "12", false, bounds(5, 96)),
            setting("texturepack-required", "Players must use the world's packs", "chat", "bool", "false", false, vec![]),
        ]);
        let ticket = app.track(&Request::World { id: id.into(), action: WorldAction::Settings });
        app.reply(ticket, Reply::done("Settings").with(obj(vec![("settings", settings), ("pending", Json::Arr(Vec::new()))])));
        let rules = Json::Arr(vec![
            obj(vec![("name", s("pvp")), ("kind", s("bool")), ("value", Json::Bool(true))]),
            obj(vec![("name", s("spawnradius")), ("kind", s("int")), ("value", crate::json::n(5))]),
        ]);
        let ticket = app.track(&Request::World { id: id.into(), action: WorldAction::GameRules });
        app.reply(ticket, Reply::done("Game rules").with(obj(vec![("rules", rules), ("default_role", s("visitor"))])));
        let limits = Json::Arr(vec![obj(vec![("name", s("Group 1")), ("drain", s("0.0013")), ("bucket", crate::json::n(200))])]);
        let modules = Json::Arr(vec![obj(vec![("name", s("@minecraft/server")), ("on", Json::Bool(true))]), obj(vec![("name", s("@minecraft/server-ui")), ("on", Json::Bool(false))])]);
        let ticket = app.track(&Request::World { id: id.into(), action: WorldAction::Extras });
        app.reply(ticket, Reply::done("Extras").with(obj(vec![("limits", limits), ("words", arr(&["badword", "worse"])), ("modules", modules)])));
    }

    fn settings_ready(status: &Status) -> App {
        let mut app = on_world("a1", Tab::Settings);
        idle(&mut app, &up(status));
        settings_replies(&mut app, "a1");
        app
    }

    /// Scrolls the open tab down until `text` is well inside the window.
    fn scroll_to(app: &mut App, status: &Status, text: &str) -> Frame {
        let mut last = None;
        for _ in 0..60 {
            let f = idle(app, &up(status));
            let at = text_rect(&f, text);
            if let Some(r) = at
                && r.y > 300.0
                && (r.bottom() < 700.0 || last == at && r.bottom() <= BIG.h - 28.0)
            {
                return f;
            }
            last = at;
            run(app, &up(status), Input { mouse: Point { x: 700.0, y: 600.0 }, wheel: -1.0, ..Input::default() }, BIG);
        }
        panic!("{text} never came into view");
    }

    /// The buttons (switches too) on the line of `row`, left to right.
    fn on_line(f: &Frame, row: &str) -> Vec<Point> {
        let line = text_rect(f, row).unwrap_or_else(|| panic!("no {row} in {:?}", f.texts()));
        let mid = line.y + line.h / 2.0;
        let mut found: Vec<Rect> = f.shapes.iter().filter_map(|s| match s {
            Shape::Button { rect, .. } if rect.y <= mid && mid <= rect.bottom() && rect.w > 30.0 => Some(*rect),
            _ => None,
        }).collect();
        found.sort_by(|a, b| a.x.total_cmp(&b.x));
        found.iter().map(center).collect()
    }

    /// Whether `text` is shown on the line of `row`.
    fn beside(f: &Frame, row: &str, text: &str) -> bool {
        let line = text_rect(f, row).unwrap();
        let mid = line.y + line.h / 2.0;
        f.shapes.iter().any(|s| matches!(s, Shape::Text { rect, text: t, .. } if t == text && rect.y <= mid && mid <= rect.bottom()))
    }

    fn set_settings(changes: &[(&str, &str)]) -> Request {
        Request::World { id: "a1".into(), action: WorldAction::SetSettings(changes.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()) }
    }

    #[test]
    fn settings_show_sections_and_kinds() {
        let status = mockup();
        let mut app = on_world("a1", Tab::Settings);
        let asked = sent(&idle_effects(&mut app, &status));
        let read = |action| Request::World { id: "a1".into(), action };
        assert_eq!(asked, [read(WorldAction::Settings), read(WorldAction::GameRules), read(WorldAction::Extras)], "asked when the tab opens");
        assert!(sent(&idle_effects(&mut app, &status)).is_empty(), "once");
        settings_replies(&mut app, "a1");
        let f = idle(&mut app, &up(&status));
        for wanted in ["Game", "Who can join", "Performance", "Chat", "Game rules", "Advanced", "Network limits", "Blocked words", "Script modules", "Save changes"] {
            assert!(f.texts().contains(&wanted), "{wanted} missing from {:?}", f.texts());
        }
        assert!(beside(&f, "Game mode", "Needs restart"));
        assert!(!beside(&f, "Difficulty", "Needs restart"), "difficulty is applied at once");
        let choices = on_line(&f, "Difficulty");
        assert_eq!(choices.len(), 4, "one button a choice");
        assert_eq!(button_face(&f, choices[1]), crate::ui::theme::GOLD, "the value is gold");
        assert!(f.texts().contains(&"Peaceful") && f.texts().contains(&"Hard"));
        assert_eq!(on_line(&f, "Only allowed players").len(), 1, "a switch");
        assert!(app.settings_form.fields.contains_key("view-distance") && app.settings_form.fields.contains_key("server-name"), "fields for numbers and text");
    }

    #[test]
    fn save_sends_only_changes() {
        let status = mockup();
        let mut app = settings_ready(&status);
        let f = idle(&mut app, &up(&status));
        assert!(sent(&click(&mut app, &up(&status), button(&f, None, "Save changes"))).is_empty(), "nothing changed yet");
        app.settings_form.fields.get_mut("view-distance").unwrap().text = "10".into();
        let f = idle(&mut app, &up(&status));
        click(&mut app, &up(&status), on_line(&f, "Only allowed players")[0]);
        let f = idle(&mut app, &up(&status));
        assert!(f.texts().contains(&"2 changes"), "{:?}", f.texts());
        let effects = click(&mut app, &up(&status), button(&f, None, "Save changes"));
        assert_eq!(sent(&effects), [set_settings(&[("allow-list", "true"), ("view-distance", "10")])]);
        let ticket = app.track(&set_settings(&[("allow-list", "true"), ("view-distance", "10")]));
        app.reply(ticket, Reply::done("Saved."));
        assert!(sent(&idle_effects(&mut app, &status)).contains(&Request::World { id: "a1".into(), action: WorldAction::Settings }), "read again");
    }

    #[test]
    fn a_bad_field_disables_save() {
        let status = mockup();
        let mut app = settings_ready(&status);
        app.settings_form.fields.get_mut("view-distance").unwrap().text = "200".into();
        let f = idle(&mut app, &up(&status));
        assert!(f.texts().contains(&"view-distance must be a whole number from 5 to 96."), "{:?}", f.texts());
        assert!(sent(&click(&mut app, &up(&status), button(&f, None, "Save changes"))).is_empty());
    }

    #[test]
    fn managed_keys_have_no_control() {
        let status = mockup();
        let mut app = settings_ready(&status);
        let f = scroll_to(&mut app, &status, "Public address");
        assert!(f.texts().contains(&"Public address is set by the tunnel."), "{:?}", f.texts());
        assert!(beside(&f, "Public address", "203.0.113.10"));
        assert!(on_line(&f, "Public address").is_empty());
        assert!(!app.settings_form.fields.contains_key("server-public-ip"));
    }

    #[test]
    fn game_rule_switch_sends_at_once() {
        let status = mockup();
        let mut app = settings_ready(&status);
        let f = scroll_to(&mut app, &status, "pvp");
        let effects = click(&mut app, &up(&status), on_line(&f, "pvp")[0]);
        assert_eq!(sent(&effects), [Request::World { id: "a1".into(), action: WorldAction::SetGameRule { name: "pvp".into(), value: "false".into() } }]);
        app.settings_form.rules.get_mut("spawnradius").unwrap().text = "10".into();
        let f = scroll_to(&mut app, &status, "spawnradius");
        let effects = click(&mut app, &up(&status), button(&f, None, "Set"));
        assert_eq!(sent(&effects), [Request::World { id: "a1".into(), action: WorldAction::SetGameRule { name: "spawnradius".into(), value: "10".into() } }]);
        let f = scroll_to(&mut app, &status, "Role of new players (saved in the world)");
        assert!(f.texts().contains(&"Stop the world to change it."), "a running world keeps its level.dat");
    }

    #[test]
    fn extras_send_whole_lists() {
        let status = mockup();
        let mut app = settings_ready(&status);
        app.settings_form.drains[0].text = "0.5".into();
        let f = scroll_to(&mut app, &status, "Save limits");
        let effects = click(&mut app, &up(&status), button(&f, None, "Save limits"));
        assert_eq!(sent(&effects), [Request::World { id: "a1".into(), action: WorldAction::SetLimits(vec![("0.5".into(), 200)]) }]);
        app.settings_form.word.text = "ugly".into();
        let f = scroll_to(&mut app, &status, "Find or add a word");
        let words = |list: &[&str]| Request::World { id: "a1".into(), action: WorldAction::SetWords(list.iter().map(|w| w.to_string()).collect()) };
        assert_eq!(sent(&click(&mut app, &up(&status), button(&f, None, "Add"))), [words(&["badword", "worse", "ugly"])]);
        app.settings_form.word.text.clear();
        let f = scroll_to(&mut app, &status, "worse");
        assert_eq!(sent(&click(&mut app, &up(&status), on_line(&f, "worse")[0])), [words(&["badword"])]);
        let f = scroll_to(&mut app, &status, "@minecraft/server-ui");
        let effects = click(&mut app, &up(&status), on_line(&f, "@minecraft/server-ui")[0]);
        assert_eq!(sent(&effects), [Request::World { id: "a1".into(), action: WorldAction::SetModules(vec!["@minecraft/server".into(), "@minecraft/server-ui".into()]) }]);
    }

    #[test]
    fn restart_bar_warns_then_restarts() {
        let mut status = mockup();
        status.worlds[0].pending = vec!["view-distance".into(), "max-threads".into()];
        let mut app = settings_ready(&status);
        let f = idle(&mut app, &up(&status));
        assert!(f.texts().contains(&"Some changes need a restart: view-distance, max-threads"), "{:?}", f.texts());
        let effects = click(&mut app, &up(&status), button(&f, None, "Restart to apply"));
        assert_eq!(sent(&effects), [command("a1", "say The world restarts in 10 seconds to apply new settings.")]);
        assert!(idle(&mut app, &up(&status)).texts().contains(&"Restarting in 10 s…"));
        app.skew += Duration::from_secs(4);
        assert!(idle(&mut app, &up(&status)).texts().contains(&"Restarting in 6 s…"));
        app.skew += Duration::from_secs(6);
        let restart = Request::World { id: "a1".into(), action: WorldAction::Restart };
        assert_eq!(sent(&idle_effects(&mut app, &status)), [restart], "10 s after the warning");
        assert!(sent(&idle_effects(&mut app, &status)).is_empty(), "once");
    }

    #[test]
    fn advanced_search_filters() {
        let status = mockup();
        let mut app = settings_ready(&status);
        app.settings_form.search.text = "IPv6".into();
        let f = idle(&mut app, &up(&status));
        assert!(f.texts().contains(&"Port (IPv6)") && !f.texts().contains(&"Port (IPv4)"), "{:?}", f.texts());
        app.settings_form.search.text = "server-port".into();
        let f = idle(&mut app, &up(&status));
        assert!(f.texts().contains(&"Port (IPv6)") && f.texts().contains(&"Port (IPv4)"), "keys match too");
    }

    #[test]
    fn settings_tab_fits_the_smallest_window() {
        let mut status = mockup();
        status.worlds[0].pending = vec!["view-distance".into()];
        let mut app = on_world("a1", Tab::Settings);
        run(&mut app, &up(&status), Input::default(), SMALL);
        settings_replies(&mut app, "a1");
        for _ in 0..30 {
            let f = run(&mut app, &up(&status), Input { mouse: Point { x: 600.0, y: 500.0 }, wheel: -1.0, ..Input::default() }, SMALL).0;
            let all = visible_buttons(&f);
            let inside = |r: &Rect, o: &Rect| r != o && o.contains(Point { x: r.x, y: r.y }) && o.contains(Point { x: r.right() - 0.5, y: r.bottom() - 0.5 });
            let buttons: Vec<Rect> = all.iter().filter(|r| !all.iter().any(|o| inside(r, o))).copied().collect();
            for (i, a) in buttons.iter().enumerate() {
                assert!(a.right() <= SMALL.w && a.bottom() <= SMALL.h, "{a:?} is outside the window");
                for b in &buttons[i + 1..] {
                    assert!(!a.intersects(b), "{a:?} overlaps {b:?}");
                }
            }
        }
    }

    fn typed(text: &str) -> Input {
        Input { keys: text.chars().map(Key::Char).collect(), ..Input::default() }
    }

    /// Opens the world menu of the open world page and picks `item`.
    fn menu_item(app: &mut App, status: &Status, item: &str) -> Vec<Effect> {
        let f = idle(app, &up(status));
        click(app, &up(status), button(&f, None, "···"));
        let f = idle(app, &up(status));
        click(app, &up(status), button(&f, None, item))
    }

    #[test]
    fn rename_dialog_sends_rename() {
        let status = mockup();
        let mut app = on_world("b2", Tab::Overview);
        menu_item(&mut app, &status, "Rename…");
        let f = idle(&mut app, &up(&status));
        assert!(f.texts().contains(&"Rename Skyblock"), "{:?}", f.texts());
        assert!(sent(&click(&mut app, &up(&status), button(&f, None, "Rename"))).is_empty(), "the same name changes nothing");
        run(&mut app, &up(&status), typed("2"), BIG);
        let f = idle(&mut app, &up(&status));
        let effects = click(&mut app, &up(&status), button(&f, None, "Rename"));
        assert_eq!(sent(&effects), [Request::World { id: "b2".into(), action: WorldAction::Rename("Skyblock2".into()) }]);
        assert!(!idle(&mut app, &up(&status)).texts().contains(&"Rename Skyblock"), "the dialog closes");
    }

    #[test]
    fn clone_dialog_offers_a_copy_name() {
        let status = mockup();
        let mut app = on_world("a1", Tab::Overview);
        menu_item(&mut app, &status, "Clone…");
        let f = idle(&mut app, &up(&status));
        assert!(f.texts().contains(&"Clone Mountainvalley"), "{:?}", f.texts());
        let effects = click(&mut app, &up(&status), button(&f, None, "Clone"));
        assert_eq!(sent(&effects), [Request::World { id: "a1".into(), action: WorldAction::Clone("Mountainvalley copy".into()) }]);
    }

    #[test]
    fn a_cancelled_picker_changes_nothing() {
        let status = mockup();
        let mut app = on_world("a1", Tab::Overview);
        idle(&mut app, &up(&status));
        let before = app.page.clone();
        app.picked(Purpose::Picture("a1".into()), None);
        app.picked(Purpose::ImportWorld, None);
        app.picked(Purpose::ImportServer, None);
        let (f, effects) = run(&mut app, &up(&status), Input::default(), BIG);
        assert!(sent(&effects).iter().all(|r| matches!(r, Request::World { action: WorldAction::Metrics, .. })), "{effects:?}");
        assert!(!f.texts().contains(&"Cancel"), "no dialog: {:?}", f.texts());
        assert_eq!(app.banner, None);
        assert_eq!(app.page, before);
    }

    #[test]
    fn picked_picture_sends_set_picture() {
        let status = mockup();
        let mut app = on_world("a1", Tab::Overview);
        let effects = menu_item(&mut app, &status, "Change picture…");
        assert!(effects.contains(&Effect::Pick { kind: PickKind::Picture, purpose: Purpose::Picture("a1".into()) }), "{effects:?}");
        app.picked(Purpose::Picture("a1".into()), Some(PathBuf::from(r"C:\pics\castle.png")));
        let effects = run(&mut app, &up(&status), Input::default(), BIG).1;
        assert!(sent(&effects).contains(&Request::World { id: "a1".into(), action: WorldAction::SetPicture(r"C:\pics\castle.png".into()) }), "{effects:?}");
    }

    #[test]
    fn delete_asks_then_sends_and_goes_home() {
        let status = mockup();
        let mut app = on_world("b2", Tab::Overview);
        assert!(sent(&menu_item(&mut app, &status, "Delete…")).is_empty(), "it asks first");
        let f = idle(&mut app, &up(&status));
        assert!(f.texts().contains(&"Delete Skyblock?"), "{:?}", f.texts());
        assert!(f.texts().contains(&"A backup is made first. Then the world's folder is removed. Its backups are kept."));
        let effects = click(&mut app, &up(&status), button(&f, None, "Delete"));
        assert_eq!(sent(&effects), [Request::World { id: "b2".into(), action: WorldAction::Delete }]);
        assert_eq!(app.page, Page::Home);
    }

    /// Presses the first "+ World", the one of ServerBot01's section.
    fn add_world(app: &mut App, status: &Status) -> Vec<Effect> {
        let f = idle(app, &up(status));
        let first = f.shapes.iter().find_map(|s| match s {
            Shape::Text { rect, text, .. } if text == "+ World" => Some(*rect),
            _ => None,
        }).unwrap();
        click(app, &up(status), center(&first))
    }

    fn versions_reply(app: &mut App, versions: &[&str]) {
        let ticket = app.track(&Request::Versions);
        app.reply(ticket, Reply::done("Versions").with(obj(vec![("versions", Json::Arr(versions.iter().map(|v| s(*v)).collect()))])));
    }

    #[test]
    fn add_world_new_sends_new_world_then_gives_it_to_the_account() {
        let status = mockup();
        let mut app = App::new();
        let effects = add_world(&mut app, &status);
        assert!(sent(&effects).contains(&Request::Versions), "{effects:?}");
        let f = idle(&mut app, &up(&status));
        assert!(f.texts().contains(&"Add a world to ServerBot01"), "{:?}", f.texts());
        for wanted in ["Import a server folder", "Import a world folder", "New world"] {
            assert!(f.texts().contains(&wanted), "{wanted}");
        }
        versions_reply(&mut app, &["1.26.100.1", "1.26.70.3"]);
        click(&mut app, &up(&status), button(&f, None, "New world"));
        // The step opens, and its field takes focus, in the next frame.
        idle(&mut app, &up(&status));
        run(&mut app, &up(&status), typed("Mine"), BIG);
        let f = idle(&mut app, &up(&status));
        click(&mut app, &up(&status), button(&f, None, "1.26.70.3"));
        let f = idle(&mut app, &up(&status));
        let effects = click(&mut app, &up(&status), button(&f, None, "Create"));
        let request = Request::NewWorld { name: "Mine".into(), version: "1.26.70.3".into() };
        assert_eq!(sent(&effects), std::slice::from_ref(&request));
        let ticket = app.track(&request);
        app.reply(ticket, Reply::done("Made world Mine.").with(obj(vec![("id", s("f6"))])));
        let effects = run(&mut app, &up(&status), Input::default(), BIG).1;
        assert_eq!(sent(&effects), [Request::World { id: "f6".into(), action: WorldAction::SetAccount(Some("c3".into())) }]);
    }

    #[test]
    fn add_world_without_versions_says_import_first() {
        let status = mockup();
        let mut app = App::new();
        add_world(&mut app, &status);
        versions_reply(&mut app, &[]);
        let f = idle(&mut app, &up(&status));
        click(&mut app, &up(&status), button(&f, None, "New world"));
        idle(&mut app, &up(&status));
        run(&mut app, &up(&status), typed("Mine"), BIG);
        let f = idle(&mut app, &up(&status));
        assert!(f.texts().contains(&"Import a server folder first. It brings its version with it."), "{:?}", f.texts());
        assert!(sent(&click(&mut app, &up(&status), button(&f, None, "Create"))).is_empty());
    }

    #[test]
    fn import_world_asks_the_version_after_the_picker() {
        let status = mockup();
        let mut app = App::new();
        add_world(&mut app, &status);
        versions_reply(&mut app, &["1.26.70.3"]);
        let f = idle(&mut app, &up(&status));
        let effects = click(&mut app, &up(&status), button(&f, None, "Import a world folder"));
        assert!(effects.contains(&Effect::Pick { kind: PickKind::Folder, purpose: Purpose::ImportWorld }), "{effects:?}");
        app.picked(Purpose::ImportWorld, Some(PathBuf::from(r"D:\saves\Castle")));
        let f = idle(&mut app, &up(&status));
        let effects = click(&mut app, &up(&status), button(&f, None, "Import"));
        assert_eq!(sent(&effects), [Request::ImportWorld { source: r"D:\saves\Castle".into(), name: None, version: "1.26.70.3".into() }]);
    }

    #[test]
    fn long_request_shows_progress() {
        let status = mockup();
        for (request, words) in [
            (Request::World { id: "a1".into(), action: WorldAction::Clone("x".into()) }, "Cloning…"),
            (Request::World { id: "b2".into(), action: WorldAction::Delete }, "Deleting…"),
            (Request::Import { source: "x".into(), name: None, tunnel: None }, "Importing…"),
        ] {
            let mut app = App::new();
            let ticket = app.track(&request);
            assert!(idle(&mut app, &up(&status)).texts().contains(&words), "{words}");
            app.reply(ticket, Reply::done("Done.").warn(vec!["Watch out.".into()]));
            let f = idle(&mut app, &up(&status));
            assert!(!f.texts().contains(&words), "gone once answered");
            assert_eq!(app.banner.as_deref(), Some("Watch out."), "warnings show in the banner");
        }
    }

    #[test]
    fn keys_stay_inside_a_dialog_with_fields() {
        let status = mockup();
        let mut app = on_world("b2", Tab::Overview);
        menu_item(&mut app, &status, "Rename…");
        idle(&mut app, &up(&status));
        for key in [Key::Space, Key::Enter] {
            let mut copy = App { page: app.page.clone(), form: app.form.clone(), ..App::new() };
            copy.memory = std::mem::take(&mut app.memory);
            idle(&mut copy, &up(&status));
            run(&mut copy, &up(&status), Input { keys: vec![Key::Tab], ..Input::default() }, BIG);
            run(&mut copy, &up(&status), Input { keys: vec![Key::Tab], ..Input::default() }, BIG);
            let effects = run(&mut copy, &up(&status), Input { keys: vec![key], ..Input::default() }, BIG).1;
            assert!(matches!(copy.page, Page::World { .. }), "{key:?} reached the page behind the dialog");
            assert!(sent(&effects).iter().all(|r| !matches!(r, Request::World { action: WorldAction::Start | WorldAction::Restart, .. })), "{effects:?}");
            app.memory = std::mem::take(&mut copy.memory);
        }
        for _ in 0..12 {
            run(&mut app, &up(&status), Input { keys: vec![Key::Tab], ..Input::default() }, BIG);
            let effects = run(&mut app, &up(&status), Input { keys: vec![Key::Space], ..Input::default() }, BIG).1;
            assert!(sent(&effects).iter().all(|r| !matches!(r, Request::World { action: WorldAction::Start | WorldAction::Restart, .. })), "{effects:?}");
            assert!(matches!(app.page, Page::World { .. }), "a key reached the page behind the dialog");
            if !idle(&mut app, &up(&status)).texts().contains(&"Rename Skyblock") {
                break;
            }
        }
    }

    #[test]
    fn enter_does_not_confirm_a_danger_dialog() {
        let status = mockup();
        let mut app = on_world("b2", Tab::Overview);
        menu_item(&mut app, &status, "Delete…");
        idle(&mut app, &up(&status));
        let effects = run(&mut app, &up(&status), Input { keys: vec![Key::Enter], ..Input::default() }, BIG).1;
        assert!(sent(&effects).is_empty(), "{effects:?}");
        assert!(idle(&mut app, &up(&status)).texts().contains(&"Delete Skyblock?"), "the dialog stays open");
    }
}
