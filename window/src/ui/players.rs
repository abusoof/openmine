//! The Players tab: who may join the world, and as what.

use super::pictures::Spot;
use super::sheets::Confirm;
use super::tasks::both;
use super::words::{flag, letter, list, some_text, text};
use super::{Tab, Ui, change_row, fill, on, shown, view};
use oc24::engine::{Request, WorldAction};
use oc24::json::Json;
use slint::{ComponentHandle, Image, VecModel};
use std::cell::RefCell;
use std::rc::Rc;

/// The roles in the list beside a player. The first one there is the world's default.
const ROLES: [&str; 3] = ["operator", "member", "visitor"];
/// The roles in the list for new players.
const USUAL_ROLES: [&str; 3] = ["visitor", "member", "operator"];

#[derive(Clone)]
struct Player {
    xuid: String,
    name: String,
    allowed: bool,
    ignores_limit: bool,
    /// `None` for the world's default.
    role: Option<String>,
    online: bool,
    seen: String,
    picture: String,
}

impl Player {
    fn from_json(data: &Json) -> Player {
        Player {
            xuid: text(data, "xuid"),
            name: text(data, "name"),
            allowed: flag(data, "allowed"),
            ignores_limit: flag(data, "ignores_limit"),
            role: some_text(data, "role"),
            online: flag(data, "online"),
            seen: text(data, "seen"),
            picture: text(data, "picture"),
        }
    }

    /// The gamertag, or the number of the account when nobody knows it.
    fn title(&self) -> &str {
        if self.name.is_empty() { &self.xuid } else { &self.name }
    }

    /// Writes this player as they are now.
    fn save(self) -> WorldAction {
        WorldAction::SetPlayer { xuid: self.xuid, name: self.name, allowed: self.allowed, ignores_limit: self.ignores_limit, role: self.role }
    }
}

/// Lets a player in who is not on the list yet.
fn let_in(xuid: String, name: String) -> WorldAction {
    WorldAction::SetPlayer { xuid, name, allowed: true, ignores_limit: false, role: None }
}

#[derive(Default)]
pub struct Players {
    known: RefCell<Vec<Player>>,
    rows: Rc<VecModel<view::PlayerView>>,
    tried: Rc<VecModel<view::TriedView>>,
}

impl Players {
    fn player(&self, xuid: &str) -> Option<Player> {
        self.known.borrow().iter().find(|p| p.xuid == xuid).cloned()
    }
}

impl Ui {
    pub fn connect_players(&self) {
        let ui = self;
        let page = ui.window.global::<view::Players>();
        page.set_players(shown(&ui.players.rows));
        page.set_tried(shown(&ui.players.tried));
        on!(ui, async page.on_add() => ui.add_player().await);
        on!(ui, async page.on_allow(xuid) => if let Some(player) = ui.players.player(&xuid) {
            ui.change_players(&format!("allow {xuid}"), Player { allowed: true, ..player }.save()).await;
        });
        on!(ui, async page.on_allow_tried(xuid, name) => {
            ui.change_players(&format!("allow {xuid}"), let_in(xuid.into(), name.into())).await;
        });
        on!(ui, async page.on_set_role(xuid, index) => if let Some(player) = ui.players.player(&xuid) {
            change_row(&ui.players.rows, |row| row.xuid == xuid, |row| row.role = index);
            let role = usize::try_from(index - 1).ok().and_then(|at| ROLES.get(at)).map(|role| role.to_string());
            ui.change_players(&format!("role {xuid}"), Player { role, ..player }.save()).await;
        });
        on!(ui, async page.on_remove(xuid) => if let Some(player) = ui.players.player(&xuid) {
            let heading = format!("Remove {}?", player.title());
            let question = Confirm { heading: &heading, text: "They leave the list and lose their role in this world.", ok: "Remove", danger: true, ..Default::default() };
            if ui.confirm(question).await {
                ui.change_players(&format!("remove {xuid}"), WorldAction::RemovePlayer(xuid.into())).await;
            }
        });
        on!(ui, async page.on_set_allow_list(is_on) => {
            ui.window.global::<view::Players>().set_allow_list(is_on);
            ui.change_players("allow list", WorldAction::SetSettings(vec![("allow-list".to_string(), is_on.to_string())])).await;
        });
        on!(ui, async page.on_set_usual_role(index) => {
            let Some(role) = usize::try_from(index).ok().and_then(|at| USUAL_ROLES.get(at)) else { return };
            ui.window.global::<view::Players>().set_usual_role(index);
            ui.change_players("usual role", WorldAction::SetDefaultRole(role.to_string())).await;
        });
    }

    /// Does one thing to the players of the open world, then shows them as they are.
    async fn change_players(&self, key: &str, action: WorldAction) {
        let world = self.state.borrow().world.clone();
        self.busy(key, self.act(&world, action)).await;
        self.reload(&world, Tab::Players);
    }

    async fn add_player(&self) {
        let world = self.state.borrow().world.clone();
        let note = "Type it as it shows on Xbox. The app finds the player and puts them on the list.";
        let Some(gamertag) = self.ask_text("Add a player", note, "Xbox gamertag", "", "Add").await else { return };
        self.say(&format!("Looking for {gamertag} on Xbox…"));
        match self.find_and_let_in(&world, gamertag).await {
            Ok(name) => self.say(&format!("{name} can join now.")),
            Err(words) => self.fail(&words),
        }
        self.reload(&world, Tab::Players);
    }

    async fn find_and_let_in(&self, world: &str, gamertag: String) -> Result<String, String> {
        let found = self.call(Request::FindPlayer { gamertag, account: None }).await?.data;
        let name = text(&found, "name");
        self.act(world, let_in(text(&found, "xuid"), name.clone())).await?;
        Ok(name)
    }

    pub async fn load_players(&self) {
        let world = self.state.borrow().world.clone();
        let (players, rules) = both(self.act(&world, WorldAction::Players), self.act(&world, WorldAction::GameRules)).await;
        if !self.still_on(&world, Tab::Players) {
            return;
        }
        match players {
            Ok(reply) => {
                let usual = rules.map(|reply| text(&reply.data, "default_role")).unwrap_or_default();
                self.show_players(&reply.data, &usual);
                self.tab_ready();
            }
            Err(words) => self.tab_failed(&words),
        }
    }

    fn show_players(&self, data: &Json, usual_role: &str) {
        let players: Vec<Player> = list(data, "players").iter().map(Player::from_json).collect();
        let tried = list(data, "tried").iter().map(|t| {
            let (xuid, name) = (text(t, "xuid"), text(t, "name"));
            let title = if name.is_empty() { &xuid } else { &name };
            view::TriedView { letter: letter(&name).into(), name: title.into(), at: text(t, "at").into(), xuid: xuid.into() }
        });
        let page = self.window.global::<view::Players>();
        page.set_summary(if players.is_empty() { "Nobody added yet.".into() } else { format!("{} known", players.len()).into() });
        page.set_allow_list(flag(data, "allow_list"));
        page.set_stopped(self.current().is_some_and(|w| w.is_stopped()));
        page.set_usual_role(USUAL_ROLES.iter().position(|role| *role == usual_role).map_or(-1, |at| at as i32));
        fill(&self.players.tried, tried.collect());
        fill(&self.players.rows, players.iter().map(|p| self.player_view(p)).collect());
        *self.players.known.borrow_mut() = players;
    }

    fn player_view(&self, player: &Player) -> view::PlayerView {
        let picture = if player.picture.is_empty() {
            Image::default()
        } else {
            let xuid = player.xuid.clone();
            self.picture(&player.picture, 0, Spot::Player, move |ui, image| {
                change_row(&ui.players.rows, |row| row.xuid == xuid.as_str(), |row| row.picture = image);
            })
        };
        let seen = if player.online {
            "Playing now".to_string()
        } else if player.seen.is_empty() {
            "Not seen yet".to_string()
        } else {
            format!("Last seen {}", player.seen)
        };
        let role = player.role.as_ref().and_then(|role| ROLES.iter().position(|r| r == role));
        view::PlayerView {
            xuid: player.xuid.as_str().into(),
            name: player.title().into(),
            letter: letter(&player.name).into(),
            picture,
            has_picture: !player.picture.is_empty(),
            online: player.online,
            seen: seen.into(),
            allowed: player.allowed,
            role: role.map_or(0, |at| at as i32 + 1),
        }
    }
}
