//! The Worlds page: the worlds, starting and stopping them, and adding new ones.

use super::pictures::Spot;
use super::sheets::Confirm;
use super::status::{Online, WorldInfo};
use super::tasks::sleep;
use super::{Page, Ui, change_row, fill, on, shown, texts, view, words};
use oc24::engine::{Request, WorldAction};
use oc24::json::Json;
use oc24::server::ticks::SLOW_TPS;
use oc24::win::pick::PickKind;
use slint::{ComponentHandle, Image, Model, VecModel};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

/// How many of the people who play show their face. The rest are a number.
const FACES: usize = 5;
/// Below this many ticks a second a world can hardly be played.
const BAD_TPS: f64 = 10.0;

/// World id to the faces of who plays in it.
pub type Faces = RefCell<HashMap<String, Rc<VecModel<view::FaceView>>>>;

/// The words for a world's state, and the color of its dot; `true` when the dot beats.
fn state_words(state: &str) -> (&'static str, &'static str, bool) {
    match state {
        "starting" => ("Starting…", "amber", true),
        "running" => ("Running", "green", false),
        "stopping" => ("Stopping…", "amber", true),
        "waiting" => ("Waiting to start again…", "amber", true),
        "failed" => ("Stopped by a problem", "red", false),
        "outside" => ("Running outside the app", "amber", false),
        _ => ("Stopped", "", false),
    }
}

/// What the button beside a world does.
fn power(state: &str) -> &'static str {
    match state {
        "running" => "stop",
        "starting" | "waiting" => "starting",
        "stopping" => "stopping",
        "outside" => "end",
        _ => "start",
    }
}

fn power_key(world: &str) -> String {
    format!("power {world}")
}

/// `TPS 20` and its color, while the world runs.
fn speed(world: &WorldInfo) -> (String, &'static str) {
    match world.tps {
        _ if !world.is_running() => (String::new(), ""),
        None => ("TPS –".to_string(), ""),
        Some(tps) => {
            let digits = format!("{tps:.1}");
            let ink = if tps >= SLOW_TPS {
                "green"
            } else if tps >= BAD_TPS {
                "amber"
            } else {
                "red"
            };
            (format!("TPS {}", digits.strip_suffix(".0").unwrap_or(&digits)), ink)
        }
    }
}

/// `Survival · 1.26.70`.
fn world_line(world: &WorldInfo) -> String {
    let mode = match world.mode.as_str() {
        "survival" => "Survival",
        "creative" => "Creative",
        "adventure" => "Adventure",
        _ => "Unknown mode",
    };
    format!("{mode} · {}", words::short_version(&world.version))
}

impl Ui {
    pub fn connect_home(&self) {
        let ui = self;
        let home = ui.window.global::<view::Home>();
        home.set_worlds(shown(&ui.worlds));
        on!(ui, async home.on_power(id, action) => ui.power(&id, &action).await);
        on!(ui, home.on_add_world() => ui.open_sheet(view::Sheet::AddWorld));
        on!(ui, async home.on_get_server() => ui.get_server().await);
        on!(ui, async home.on_add_account() => ui.add_account().await);
        on!(ui, home.on_new_world() => ui.open_world_form("New world", "Create", "My world", ""));
        on!(ui, async home.on_world_file() => ui.world_from_file().await);
        on!(ui, home.on_map() => ui.open_browser(None));
        on!(ui, async home.on_server_folder() => ui.bring_server_folder().await);
        let form = ui.window.global::<view::WorldForm>();
        on!(ui, async form.on_submit() => ui.make_world().await);
    }

    pub fn show_home(&self) {
        let (worlds, account, version) = {
            let state = self.state.borrow();
            let account = state.status.accounts.first().map(|a| a.gamertag.clone());
            let version = state.versions.first().map(|v| words::short_version(v));
            (state.status.worlds.clone(), account.unwrap_or_default(), version.unwrap_or_default())
        };
        let rows = worlds.iter().map(|world| self.world_view(world, Spot::Card)).collect();
        fill(&self.worlds, rows);
        let home = self.window.global::<view::Home>();
        home.set_version(version.into());
        home.set_account(account.into());
    }

    /// A world as the window draws it, with the picture for this place.
    pub fn world_view(&self, world: &WorldInfo, spot: Spot) -> view::WorldView {
        let (word, dot, pulse) = match state_words(&world.state) {
            _ if world.is_running() && !world.slow.is_empty() => ("Running slowly", "amber", false),
            words => words,
        };
        let word = match world.players.len() {
            _ if !world.is_running() => word.to_string(),
            0 => format!("{word} · nobody playing"),
            count => format!("{word} · {count} playing"),
        };
        let (friends, friends_tip) = self.friends(world);
        let (tps, tps_ink) = speed(world);
        let more = if world.is_running() { world.online.len().saturating_sub(FACES) } else { 0 };
        view::WorldView {
            id: world.id.as_str().into(),
            name: world.name.as_str().into(),
            picture: self.world_picture(world, spot),
            has_picture: world.picture.is_some(),
            state: world.state.as_str().into(),
            word: word.into(),
            dot: dot.into(),
            pulse,
            players: world.players.join(", ").into(),
            faces: shown(&self.faces_of(world)),
            more: if more > 0 { format!("+{more}").into() } else { Default::default() },
            line: world_line(world).into(),
            friends,
            friends_tip: friends_tip.into(),
            tps: tps.into(),
            tps_ink: tps_ink.into(),
            power: power(&world.state).into(),
        }
    }

    /// The world's picture, for one of its three places.
    pub fn world_picture(&self, world: &WorldInfo, spot: Spot) -> Image {
        let Some(path) = &world.picture else { return Image::default() };
        let id = world.id.clone();
        self.picture(path, self.open_world.picture_version(&id), spot, move |ui, image| match spot {
            Spot::Card => change_row(&ui.worlds, |row| row.id == id.as_str(), |row| row.picture = image),
            _ => ui.put_world_picture(&id, spot, image),
        })
    }

    /// Whether friends see the world in their list now, and that in words.
    fn friends(&self, world: &WorldInfo) -> (bool, String) {
        let state = self.state.borrow();
        let Some(account) = world.account.as_ref().and_then(|id| state.status.account(id)) else {
            return (false, "Only on your network".to_string());
        };
        let name = &account.gamertag;
        let words = if !world.shown {
            "Hidden from friends".to_string()
        } else if account.needs_login {
            format!("{name} must sign in again")
        } else if world.visible {
            format!("Friends of {name} see it")
        } else if world.is_running() {
            format!("Friends of {name} do not see it yet")
        } else {
            format!("Friends of {name} see it while it runs")
        };
        (world.visible, words)
    }

    /// The faces of the first few who play in the world.
    fn faces_of(&self, world: &WorldInfo) -> Rc<VecModel<view::FaceView>> {
        let faces = self.faces.borrow_mut().entry(world.id.clone()).or_default().clone();
        let playing: &[Online] = if world.is_running() { &world.online } else { &[] };
        fill(&faces, playing.iter().take(FACES).map(|player| self.face_view(&world.id, player)).collect());
        faces
    }

    fn face_view(&self, world: &str, player: &Online) -> view::FaceView {
        let picture = player.picture.as_ref().map(|path| {
            let (world, xuid) = (world.to_string(), player.xuid.clone());
            self.picture(path, 0, Spot::Face, move |ui, image| {
                let faces = ui.faces.borrow().get(&world).cloned();
                if let Some(faces) = faces {
                    change_row(&faces, |row| row.xuid == xuid.as_str(), |row| row.picture = image);
                }
            })
        });
        view::FaceView {
            xuid: player.xuid.as_str().into(),
            name: player.name.as_str().into(),
            letter: words::letter(&player.name).into(),
            has_picture: picture.is_some(),
            picture: picture.unwrap_or_default(),
        }
    }

    // ---------- starting and stopping ----------

    async fn power(&self, id: &str, action: &str) {
        let Some(world) = self.world(id) else { return };
        match action {
            "start" => self.start_world(&world).await,
            "stop" => {
                let text = format!("Playing now: {}. They are disconnected.", world.players.join(", "));
                let question = Confirm { heading: &format!("Stop {}?", world.name), text: &text, ok: "Stop", danger: true, ..Default::default() };
                if world.players.is_empty() || self.confirm(question).await {
                    self.quietly(&power_key(id), self.act(id, WorldAction::Stop)).await;
                }
            }
            "end" => {
                self.busy(&power_key(id), self.act(id, WorldAction::End)).await;
            }
            _ => {}
        }
    }

    async fn start_world(&self, world: &WorldInfo) {
        let other = {
            let state = self.state.borrow();
            let other = state.status.worlds.iter().find(|w| w.id != world.id && !w.is_stopped());
            other.filter(|_| !state.status.several_worlds).cloned()
        };
        let Some(other) = other else {
            self.quietly(&power_key(&world.id), self.act(&world.id, WorldAction::Start)).await;
            return;
        };
        let playing = match other.players.len() {
            0 => String::new(),
            count => format!(" {count} playing there are disconnected."),
        };
        let text = format!("{} is running. Stop it and start {}?{playing}", other.name, world.name);
        if self.confirm(Confirm { heading: "One world at a time", text: &text, ok: "Switch", ..Default::default() }).await {
            self.quietly(&power_key(&world.id), self.act(&world.id, WorldAction::StartAlone)).await;
        }
    }

    pub async fn restart_world(&self) {
        let Some(world) = self.current() else { return };
        let text = format!("Playing now: {}. They are disconnected for a moment.", world.players.join(", "));
        let question = Confirm { heading: &format!("Restart {}?", world.name), text: &text, ok: "Restart", ..Default::default() };
        if world.players.is_empty() || self.confirm(question).await {
            self.quietly("restart", self.act(&world.id, WorldAction::Restart)).await;
        }
    }

    // ---------- adding a world ----------

    /// Asks for the name and the version of a new world, or of one from the file `source`.
    pub fn open_world_form(&self, heading: &str, ok: &str, name: &str, source: &str) {
        let form = self.window.global::<view::WorldForm>();
        form.set_heading(heading.into());
        form.set_ok(ok.into());
        form.set_name(name.into());
        form.set_source(source.into());
        form.set_versions(texts(self.state.borrow().versions.iter()));
        form.set_version(0);
        self.open_sheet(view::Sheet::WorldForm);
    }

    async fn world_from_file(&self) {
        if let Some(path) = self.choose(PickKind::World, "Choose a world file").await {
            self.open_world_form("World from a file", "Add", &words::stem(&path), &path);
        }
    }

    async fn make_world(&self) {
        let form = self.window.global::<view::WorldForm>();
        let name = form.get_name().trim().to_string();
        let source = form.get_source().to_string();
        let version = form.get_versions().row_data(form.get_version() as usize).unwrap_or_default().to_string();
        if name.is_empty() {
            self.warn("Give the world a name.");
            return;
        }
        let request = if source.is_empty() { Request::NewWorld { name, version } } else { Request::ImportWorld { source, name: Some(name), version } };
        if let Some(reply) = self.busy("world form", self.call(request)).await {
            self.close_if(view::Sheet::WorldForm);
            self.world_added(&reply.data).await;
        }
    }

    async fn bring_server_folder(&self) {
        let Some(source) = self.choose(PickKind::Folder, "Choose your Bedrock server folder").await else { return };
        self.close_sheet();
        self.say("Bringing your server in. This can take a few minutes.");
        if let Some(reply) = self.busy("server folder", self.call(Request::Import { source, name: None, tunnel: None })).await {
            self.world_added(&reply.data).await;
        }
    }

    /// Opens the new world, then offers the firewall rule friends need.
    async fn world_added(&self, data: &Json) {
        let id = words::text(data, "id");
        if id.is_empty() {
            return;
        }
        for _ in 0..20 {
            if self.world(&id).is_some() {
                break;
            }
            sleep(250).await;
        }
        if self.world(&id).is_some() {
            self.go(Page::World, &id);
        }
        if words::list(data, "admin").is_empty() {
            return;
        }
        let question = Confirm {
            heading: "Let friends in?",
            text: "Windows Firewall blocks the new world until you allow it. Windows asks for permission next.",
            ok: "Allow",
            ..Default::default()
        };
        if self.confirm(question).await {
            self.busy("firewall", self.allow_through_firewall(&id)).await;
        }
    }

    // ---------- the Minecraft server ----------

    async fn get_server(&self) {
        let Some(online) = self.quietly("get server", self.call(Request::OnlineVersions)).await else { return };
        let newest = words::text(&online.data, "newest");
        if newest.is_empty() {
            self.fail("minecraft.net did not say which version is the newest. Try again later.");
            return;
        }
        if self.state.borrow().versions.contains(&newest) {
            self.say(&format!("You have the newest server ({newest})."));
            return;
        }
        let question = Confirm {
            heading: &format!("Download server {newest}?"),
            text: "It comes from minecraft.net. Downloading it means you accept the Minecraft End User License Agreement (minecraft.net/eula).",
            ok: "Download",
            ..Default::default()
        };
        if !self.confirm(question).await {
            return;
        }
        self.say(&format!("Downloading server {newest}. This takes a minute or two."));
        if self.busy("get server", self.call(Request::InstallVersion { version: newest })).await.is_some() {
            self.load_versions().await;
        }
    }
}
