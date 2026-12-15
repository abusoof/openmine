//! The world page's Players tab: who may join, their roles, who is online, and who was turned away.

use crate::engine::WorldAction;
use crate::json::Json;
use crate::ui::ctx::{Id, Key, Ui};
use crate::ui::draw::{Shape, TextStyle};
use crate::ui::edit::TextEdit;
use crate::ui::geom::Rect;
use crate::ui::icons::landscape;
use crate::ui::theme::{MUTED, RUNNING, TEXT};
use crate::ui::widgets::{ButtonKind, ItemKind, button, field, menu, open_menu, scroll, switch};
use std::path::PathBuf;

const GAP: f32 = 16.0;
const ADD_KEY: &str = "players:add";
const TITLE: f32 = 30.0;
/// A player's panel: the name line, then the role and switches line.
const PLAYER_H: f32 = 104.0;
const TRIED_H: f32 = 52.0;
const ROLES: [(&str, &str); 3] = [("Operator", "operator"), ("Member", "member"), ("Visitor", "visitor")];
const MODES: [(&str, &str); 3] = [("Game mode: Survival", "survival"), ("Game mode: Creative", "creative"), ("Game mode: Adventure", "adventure")];

#[derive(Clone, Debug, PartialEq)]
pub struct PlayerRow {
    pub xuid: String,
    pub name: String,
    pub allowed: bool,
    pub ignores_limit: bool,
    pub role: Option<String>,
    pub online: bool,
    pub seen: Option<String>,
    pub picture: Option<PathBuf>,
}

impl PlayerRow {
    /// The name, or the xuid when the name is not known.
    pub fn shown(&self) -> &str {
        if self.name.is_empty() { &self.xuid } else { &self.name }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct TriedRow {
    pub name: String,
    pub xuid: String,
    pub at: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PlayerList {
    pub players: Vec<PlayerRow>,
    pub tried: Vec<TriedRow>,
    pub allow_list: bool,
}

/// The list from a `players` reply.
pub fn read_players(data: &Json) -> PlayerList {
    let text = |j: &Json, key: &str| j.get(key).and_then(Json::str).map(String::from);
    let flag = |j: &Json, key: &str| matches!(j.get(key), Some(Json::Bool(true)));
    let items = |key: &str| match data.get(key) {
        Some(Json::Arr(items)) => items.clone(),
        _ => Vec::new(),
    };
    let players = items("players")
        .iter()
        .map(|p| PlayerRow {
            xuid: text(p, "xuid").unwrap_or_default(),
            name: text(p, "name").unwrap_or_default(),
            allowed: flag(p, "allowed"),
            ignores_limit: flag(p, "ignores_limit"),
            role: text(p, "role"),
            online: flag(p, "online"),
            seen: text(p, "seen"),
            picture: text(p, "picture").map(PathBuf::from),
        })
        .collect();
    let tried = items("tried").iter().map(|t| TriedRow { name: text(t, "name").unwrap_or_default(), xuid: text(t, "xuid").unwrap_or_default(), at: text(t, "at").unwrap_or_default() }).collect();
    PlayerList { players, tried, allow_list: flag(data, "allow_list") }
}

/// What the person asked for on the Players tab.
#[derive(Clone, Debug, PartialEq)]
pub enum PlayerAction {
    /// A `SetPlayer`.
    Set(WorldAction),
    /// Asks first, then `RemovePlayer`.
    Remove { xuid: String, name: String },
    /// A server command: kick or game mode.
    Command(String),
    /// Find this gamertag on Xbox, then allow them as a member.
    Find(String),
}

fn set(p: &PlayerRow, allowed: bool, ignores_limit: bool, role: Option<&str>) -> PlayerAction {
    PlayerAction::Set(WorldAction::SetPlayer { xuid: p.xuid.clone(), name: p.name.clone(), allowed, ignores_limit, role: role.map(String::from) })
}

fn status_words(p: &PlayerRow) -> String {
    match (&p.seen, p.online) {
        (_, true) => "Online".into(),
        (Some(when), false) => format!("Last seen {when}"),
        (None, false) => "Never joined".into(),
    }
}

fn player_row(ui: &mut Ui, panel: Rect, p: &PlayerRow, allow_list: bool, actions: &mut Vec<PlayerAction>) {
    ui.shape(Shape::Panel { rect: panel });
    let mut top = Rect::new(panel.x + 12.0, panel.y + 10.0, panel.w - 24.0, 40.0);
    let picture = top.take_left(40.0);
    match &p.picture {
        Some(path) => ui.shape(Shape::Image { rect: picture, path: path.clone() }),
        None => ui.shape(Shape::Pixels { rect: picture, art: landscape(if p.xuid.is_empty() { &p.name } else { &p.xuid }), alpha: 1.0 }),
    }
    top.take_left(12.0);
    let more = top.take_right(52.0);
    top.take_right(12.0);
    let words = status_words(p);
    let state = top.take_right(260.0_f32.min(top.w * 0.45));
    ui.shape(Shape::Text { rect: top, text: p.shown().to_string(), style: TextStyle::new(17.0, TEXT).bold() });
    ui.shape(Shape::Text { rect: state, text: words, style: TextStyle::new(15.0, if p.online { RUNNING } else { MUTED }) });
    let key = format!("players:more:{}", p.xuid);
    if button(ui, &key, more, "···", ButtonKind::Stone, true) {
        open_menu(ui, &key);
    }
    let mut items: Vec<(&str, bool, ItemKind)> = Vec::new();
    if p.online {
        items.push(("Kick", true, ItemKind::Normal));
        items.extend(MODES.iter().map(|(label, _)| (*label, true, ItemKind::Normal)));
    }
    items.push(("Remove…", true, ItemKind::Danger));
    if let Some(picked) = menu(ui, &key, more, &items) {
        let name = p.name.replace('"', "");
        match items[picked].0 {
            "Kick" => actions.push(PlayerAction::Command(format!("kick \"{name}\""))),
            "Remove…" => actions.push(PlayerAction::Remove { xuid: p.xuid.clone(), name: p.shown().to_string() }),
            label => {
                if let Some((_, mode)) = MODES.iter().find(|(l, _)| *l == label) {
                    actions.push(PlayerAction::Command(format!("gamemode {mode} \"{name}\"")));
                }
            }
        }
    }
    let mut line = Rect::new(panel.x + 64.0, panel.y + 56.0, panel.w - 76.0, 36.0);
    let known = !p.xuid.is_empty();
    for (label, word) in ROLES {
        let chosen = p.role.as_deref() == Some(word);
        let kind = if chosen { ButtonKind::Gold } else { ButtonKind::Stone };
        if button(ui, &format!("players:role:{}:{word}", p.xuid), line.take_left(96.0), label, kind, known) && !chosen {
            actions.push(set(p, p.allowed, p.ignores_limit, Some(word)));
        }
        line.take_left(6.0);
    }
    line.take_left(14.0);
    if allow_list {
        let mut allowed = p.allowed;
        let at = line.take_left(56.0);
        if switch(ui, &format!("players:allowed:{}", p.xuid), Rect::new(at.x, at.y + 2.0, at.w, 32.0), &mut allowed) && known {
            actions.push(set(p, allowed, p.ignores_limit, p.role.as_deref()));
        }
        line.take_left(8.0);
        ui.shape(Shape::Text { rect: line.take_left(76.0), text: "Allowed".into(), style: TextStyle::new(15.0, TEXT) });
    }
    let mut ignores = p.ignores_limit;
    let at = line.take_left(56.0);
    if switch(ui, &format!("players:limit:{}", p.xuid), Rect::new(at.x, at.y + 2.0, at.w, 32.0), &mut ignores) && known {
        actions.push(set(p, p.allowed, ignores, p.role.as_deref()));
    }
    line.take_left(8.0);
    ui.shape(Shape::Text { rect: line, text: "Ignore player limit".into(), style: TextStyle::new(15.0, TEXT) });
}

/// The Players tab. `finding` is the gamertag being looked up on Xbox.
pub fn players_tab(ui: &mut Ui, area: Rect, list: Option<&PlayerList>, add: &mut TextEdit, finding: Option<&str>) -> Vec<PlayerAction> {
    let mut actions = Vec::new();
    let rows = list.map_or(1, |l| l.players.len().max(1)) as f32;
    let tried = list.map_or(1, |l| l.tried.len().max(1)) as f32;
    let content_h = 32.0 + TITLE + 44.0 + 28.0 + GAP + TITLE + rows * (PLAYER_H + 8.0) + GAP + TITLE + tried * (TRIED_H + 8.0);
    scroll(ui, "world:players", area, content_h, |ui, mut area| {
        let title = TextStyle::new(20.0, TEXT).bold().shadowed();
        let note = match list {
            Some(l) if !l.allow_list => "Anyone can join: the allow-list is off. Settings > Who can join.",
            _ => "",
        };
        ui.shape(Shape::Text { rect: area.take_top(32.0), text: note.into(), style: TextStyle::new(15.0, MUTED) });
        ui.shape(Shape::Text { rect: area.take_top(TITLE), text: "Add player".into(), style: title });
        let mut row = area.take_top(44.0);
        let name = row.take_left(320.0_f32.min(row.w - 140.0));
        // A focused field takes Enter as a press of itself, so look before it does.
        let enter = ui.memory.focus == Some(Id::of(ADD_KEY)) && !ui.blocked() && ui.input.keys.contains(&Key::Enter);
        field(ui, ADD_KEY, Rect::new(name.x, name.y + 2.0, name.w, 40.0), add, "Gamertag");
        row.take_left(12.0);
        let wanted = add.text.trim().to_string();
        let free = finding.is_none();
        if (button(ui, "players:add:go", Rect::new(row.x, row.y + 2.0, 110.0, 40.0), "Add", ButtonKind::Gold, free && !wanted.is_empty()) || enter && free) && !wanted.is_empty() {
            actions.push(PlayerAction::Find(wanted));
        }
        let words = finding.map(|g| format!("Finding {g}…")).unwrap_or_default();
        ui.shape(Shape::Text { rect: area.take_top(28.0), text: words, style: TextStyle::new(15.0, TEXT) });
        area.take_top(GAP);
        ui.shape(Shape::Text { rect: area.take_top(TITLE), text: "Players".into(), style: title });
        match list {
            None => ui.shape(Shape::Text { rect: area.take_top(PLAYER_H), text: "Reading the players…".into(), style: TextStyle::new(16.0, MUTED) }),
            Some(l) if l.players.is_empty() => ui.shape(Shape::Text { rect: area.take_top(PLAYER_H), text: "No players yet.".into(), style: TextStyle::new(16.0, MUTED) }),
            Some(l) => {
                for p in &l.players {
                    let slot = area.take_top(PLAYER_H + 8.0);
                    player_row(ui, Rect::new(slot.x, slot.y, slot.w, PLAYER_H), p, l.allow_list, &mut actions);
                }
            }
        }
        area.take_top(GAP);
        ui.shape(Shape::Text { rect: area.take_top(TITLE), text: "Tried to join".into(), style: title });
        match list {
            Some(l) if !l.tried.is_empty() => {
                for t in &l.tried {
                    let slot = area.take_top(TRIED_H + 8.0);
                    let panel = Rect::new(slot.x, slot.y, slot.w, TRIED_H);
                    ui.shape(Shape::Panel { rect: panel });
                    let mut inner = Rect::new(panel.x + 14.0, panel.y + 6.0, panel.w - 22.0, 40.0);
                    let allow = inner.take_right(110.0);
                    let at = inner.take_right(170.0);
                    ui.shape(Shape::Text { rect: inner, text: t.name.clone(), style: TextStyle::new(16.0, TEXT) });
                    ui.shape(Shape::Text { rect: at, text: t.at.clone(), style: TextStyle::new(15.0, MUTED) });
                    if button(ui, &format!("players:tried:{}", t.xuid), allow, "Allow", ButtonKind::Stone, !t.xuid.is_empty()) {
                        actions.push(PlayerAction::Set(WorldAction::SetPlayer { xuid: t.xuid.clone(), name: t.name.clone(), allowed: true, ignores_limit: false, role: Some("member".into()) }));
                    }
                }
            }
            _ => ui.shape(Shape::Text { rect: area.take_top(TRIED_H), text: "Nobody was turned away.".into(), style: TextStyle::new(16.0, MUTED) }),
        }
    });
    actions
}
