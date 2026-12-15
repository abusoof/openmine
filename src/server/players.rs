//! A world's players: BDS's `allowlist.json` and `permissions.json`, and our `players-seen.json`,
//! read as one list keyed by xuid. And who tried to join and was turned away.

use crate::error::{Error, Result};
use crate::json::{Json, obj, s};
use std::collections::{HashMap, VecDeque};
use std::path::Path;
use std::time::{Duration, Instant};

pub const SEEN_FILE: &str = "players-seen.json";
/// How long a relayed player has to show up in the server before they count as turned away.
pub const JOIN_WAIT: Duration = Duration::from_secs(15);
pub const TRIED_KEPT: usize = 50;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Visitor,
    Member,
    Operator,
}

impl Role {
    pub fn word(self) -> &'static str {
        match self {
            Role::Visitor => "visitor",
            Role::Member => "member",
            Role::Operator => "operator",
        }
    }

    pub fn parse(word: &str) -> Option<Role> {
        [Role::Visitor, Role::Member, Role::Operator].into_iter().find(|r| r.word().eq_ignore_ascii_case(word.trim()))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Player {
    /// Empty for an old allow-list line that has only a name.
    pub xuid: String,
    /// As Xbox spells it. Empty when only the xuid is known.
    pub name: String,
    pub allowed: bool,
    pub ignores_limit: bool,
    /// `None`: the world's default role.
    pub role: Option<Role>,
    /// When the server last let them in, `YYYY-MM-DD HH:MM`.
    pub seen: Option<String>,
}

/// A JSON list file; a missing file is an empty list, a damaged one an error.
fn read_list(dir: &Path, file: &str) -> Result<Vec<Json>> {
    let text = match std::fs::read_to_string(dir.join(file)) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(Error::Invalid(format!("{file} could not be read: {e}"))),
    };
    let text = text.trim_start_matches('\u{feff}');
    if text.trim().is_empty() {
        return Ok(Vec::new());
    }
    match Json::parse(text) {
        Ok(Json::Arr(items)) => Ok(items),
        _ => Err(Error::Invalid(format!("{file} is damaged. Fix or delete it, then try again."))),
    }
}

/// Written as a new file (temp, then rename), so a hard link to another world's file is not followed.
fn write_list(dir: &Path, file: &str, items: Vec<Json>) -> Result<()> {
    crate::app::config::write_atomic(&dir.join(file), Json::Arr(items).to_string().as_bytes())
}

fn field<'a>(item: &'a Json, key: &str) -> &'a str {
    item.get(key).and_then(Json::str).unwrap_or_default()
}

pub fn read_players(world_dir: &Path) -> Result<Vec<Player>> {
    let allow = read_list(world_dir, "allowlist.json")?;
    let roles = read_list(world_dir, "permissions.json")?;
    let seen = read_list(world_dir, SEEN_FILE)?;
    let mut players: Vec<Player> = Vec::new();
    let mut entry = |xuid: &str, name: &str| -> usize {
        let at = players.iter().position(|p| if xuid.is_empty() { p.xuid.is_empty() && p.name == name } else { p.xuid == xuid });
        at.unwrap_or_else(|| {
            players.push(Player { xuid: xuid.into(), name: name.into(), allowed: false, ignores_limit: false, role: None, seen: None });
            players.len() - 1
        })
    };
    let mut found = Vec::new();
    for item in &allow {
        let at = entry(field(item, "xuid"), field(item, "name"));
        found.push((at, Some(item.get("ignoresPlayerLimit").and_then(Json::bool).unwrap_or(false)), None, None, field(item, "name").to_string()));
    }
    for item in roles.iter().filter(|i| !field(i, "xuid").is_empty()) {
        let at = entry(field(item, "xuid"), "");
        found.push((at, None, Role::parse(field(item, "permission")), None, String::new()));
    }
    for item in seen.iter().filter(|i| !field(i, "xuid").is_empty()) {
        let at = entry(field(item, "xuid"), "");
        found.push((at, None, None, Some(field(item, "seen").to_string()), field(item, "name").to_string()));
    }
    for (at, allowed, role, when, name) in found {
        let player = &mut players[at];
        if let Some(ignores) = allowed {
            player.allowed = true;
            player.ignores_limit = ignores;
        }
        if role.is_some() {
            player.role = role;
        }
        if when.is_some() {
            player.seen = when;
        }
        // The allow list's spelling is the one BDS matches; the seen list only fills a gap.
        if player.name.is_empty() && !name.is_empty() {
            player.name = name;
        }
    }
    Ok(players)
}

/// Writes one player's allow-list line and role, keeping everyone else's.
pub fn write_player(world_dir: &Path, player: &Player) -> Result<()> {
    let mut allow = read_list(world_dir, "allowlist.json")?;
    let mut roles = read_list(world_dir, "permissions.json")?;
    let same = |item: &Json| field(item, "xuid") == player.xuid || (field(item, "xuid").is_empty() && field(item, "name") == player.name);
    let at = allow.iter().position(same);
    allow.retain(|item| !same(item));
    if player.allowed {
        let line = obj(vec![("ignoresPlayerLimit", Json::Bool(player.ignores_limit)), ("name", s(&player.name)), ("xuid", s(&player.xuid))]);
        allow.insert(at.unwrap_or(allow.len()).min(allow.len()), line);
    }
    let at = roles.iter().position(|item| field(item, "xuid") == player.xuid);
    roles.retain(|item| field(item, "xuid") != player.xuid);
    if let Some(role) = player.role {
        roles.insert(at.unwrap_or(roles.len()).min(roles.len()), obj(vec![("permission", s(role.word())), ("xuid", s(&player.xuid))]));
    }
    write_list(world_dir, "allowlist.json", allow)?;
    write_list(world_dir, "permissions.json", roles)
}

/// Takes the player out of the allow list, the roles and the seen list.
pub fn remove_player(world_dir: &Path, xuid: &str) -> Result<()> {
    let lists = ["allowlist.json", "permissions.json", SEEN_FILE].map(|file| read_list(world_dir, file).map(|items| (file, items)));
    for list in lists {
        let (file, mut items) = list?;
        let before = items.len();
        items.retain(|item| field(item, "xuid") != xuid);
        if items.len() != before {
            write_list(world_dir, file, items)?;
        }
    }
    Ok(())
}

/// Notes that the server let this player in now.
pub fn note_seen(world_dir: &Path, name: &str, xuid: &str, when: &str) -> Result<()> {
    let mut seen = read_list(world_dir, SEEN_FILE)?;
    seen.retain(|item| field(item, "xuid") != xuid);
    seen.push(obj(vec![("name", s(name)), ("xuid", s(xuid)), ("seen", s(when))]));
    write_list(world_dir, SEEN_FILE, seen)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tried {
    pub name: String,
    pub xuid: String,
    /// When the bot relayed them, `YYYY-MM-DD HH:MM`.
    pub at: String,
}

/// Players the bot relayed, waiting to show up in the server, and those who never did: the
/// server turned them away without a word (lesson 8).
#[derive(Debug, Default)]
pub struct Joins {
    waiting: Vec<(String, Tried, Instant)>,
    tried: HashMap<String, VecDeque<Tried>>,
}

impl Joins {
    pub fn relayed(&mut self, world: &str, name: &str, xuid: &str, now: Instant, at: &str) {
        self.waiting.retain(|(w, t, _)| !(w == world && t.xuid == xuid));
        self.waiting.push((world.into(), Tried { name: name.into(), xuid: xuid.into(), at: at.into() }, now));
    }

    pub fn connected(&mut self, world: &str, xuid: &str) {
        self.waiting.retain(|(w, t, _)| !(w == world && t.xuid == xuid));
    }

    /// Moves the players who have waited `JOIN_WAIT` to their world's tried list.
    pub fn tick(&mut self, now: Instant) {
        let (late, still): (Vec<_>, Vec<_>) = std::mem::take(&mut self.waiting).into_iter().partition(|(_, _, since)| now.duration_since(*since) >= JOIN_WAIT);
        self.waiting = still;
        for (world, tried, _) in late {
            let list = self.tried.entry(world).or_default();
            list.retain(|t| t.xuid != tried.xuid);
            list.push_front(tried);
            list.truncate(TRIED_KEPT);
        }
    }

    /// Newest first.
    pub fn tried(&self, world: &str) -> Vec<Tried> {
        self.tried.get(world).map(|l| l.iter().cloned().collect()).unwrap_or_default()
    }

    pub fn allowed(&mut self, world: &str, xuid: &str) {
        if let Some(list) = self.tried.get_mut(world) {
            list.retain(|t| t.xuid != xuid);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::fake::TempDir;
    use std::fs;

    fn folder() -> TempDir {
        let dir = TempDir::new();
        fs::create_dir_all(&dir.0).unwrap();
        dir
    }

    fn find<'a>(players: &'a [Player], xuid: &str) -> &'a Player {
        players.iter().find(|p| p.xuid == xuid).unwrap_or_else(|| panic!("no {xuid} in {players:?}"))
    }

    #[test]
    fn players_merge_the_three_files() {
        let dir = folder();
        fs::write(dir.0.join("allowlist.json"), r#"[{"ignoresPlayerLimit":false,"name":"Steve Miner","xuid":"2533274800000001"},{"ignoresPlayerLimit":true,"name":"Alex Crafter","xuid":"2533274800000002"},{"name":"Old Name Only"}]"#).unwrap();
        fs::write(dir.0.join("permissions.json"), "[\n  {\"permission\": \"operator\", \"xuid\": \"2533274800000001\"},\n  {\"permission\": \"visitor\", \"xuid\": \"777\"}\n]\n").unwrap();
        fs::write(dir.0.join("players-seen.json"), r#"[{"name":"Guest","xuid":"777","seen":"2026-12-15 10:00"},{"name":"Steve Miner","xuid":"2533274800000001","seen":"2026-12-14 09:30"}]"#).unwrap();
        let players = read_players(&dir.0).unwrap();
        assert_eq!(players.len(), 4);
        let abu = find(&players, "2533274800000001");
        assert_eq!((abu.name.as_str(), abu.allowed, abu.ignores_limit, abu.role, abu.seen.as_deref()), ("Steve Miner", true, false, Some(Role::Operator), Some("2026-12-14 09:30")));
        let slr = find(&players, "2533274800000002");
        assert_eq!((slr.allowed, slr.ignores_limit, slr.role, slr.seen.as_deref()), (true, true, None, None));
        let guest = find(&players, "777");
        assert_eq!((guest.name.as_str(), guest.allowed, guest.role), ("Guest", false, Some(Role::Visitor)));
        let old = find(&players, "");
        assert_eq!((old.name.as_str(), old.allowed), ("Old Name Only", true));
        assert!(read_players(&folder().0).unwrap().is_empty(), "no files: no players");
        fs::write(dir.0.join("permissions.json"), "[{").unwrap();
        assert_eq!(read_players(&dir.0).unwrap_err().to_string(), "permissions.json is damaged. Fix or delete it, then try again.");
    }

    #[test]
    fn write_player_keeps_the_others_and_replaces_a_name_only_entry() {
        let dir = folder();
        fs::write(dir.0.join("allowlist.json"), r#"[{"ignoresPlayerLimit":false,"name":"Steve Miner","xuid":"1"},{"name":"Friend"}]"#).unwrap();
        let friend = Player { xuid: "2".into(), name: "Friend".into(), allowed: true, ignores_limit: true, role: Some(Role::Member), seen: None };
        write_player(&dir.0, &friend).unwrap();
        let players = read_players(&dir.0).unwrap();
        assert_eq!(players.len(), 2, "{players:?}");
        let written = find(&players, "2");
        assert_eq!((written.allowed, written.ignores_limit, written.role), (true, true, Some(Role::Member)));
        assert!(find(&players, "1").allowed);
        let text = fs::read_to_string(dir.0.join("permissions.json")).unwrap();
        assert_eq!(Json::parse(&text).unwrap(), Json::parse(r#"[{"permission":"member","xuid":"2"}]"#).unwrap());
        write_player(&dir.0, &Player { allowed: false, role: None, ..friend }).unwrap();
        let players = read_players(&dir.0).unwrap();
        assert!(players.iter().all(|p| p.xuid != "2"), "neither allowed, nor a role, nor seen: gone");
    }

    #[test]
    fn remove_player_takes_them_out_everywhere() {
        let dir = folder();
        let abu = Player { xuid: "1".into(), name: "Steve Miner".into(), allowed: true, ignores_limit: false, role: Some(Role::Operator), seen: None };
        write_player(&dir.0, &abu).unwrap();
        note_seen(&dir.0, "Steve Miner", "1", "2026-12-15 10:00").unwrap();
        note_seen(&dir.0, "Guest", "9", "2026-12-15 10:05").unwrap();
        assert_eq!(find(&read_players(&dir.0).unwrap(), "1").seen.as_deref(), Some("2026-12-15 10:00"));
        remove_player(&dir.0, "1").unwrap();
        let players = read_players(&dir.0).unwrap();
        assert_eq!(players.iter().map(|p| p.xuid.as_str()).collect::<Vec<_>>(), ["9"]);
        note_seen(&dir.0, "Guest Renamed", "9", "2026-12-15 11:00").unwrap();
        let guest = find(&read_players(&dir.0).unwrap(), "9").clone();
        assert_eq!((guest.name.as_str(), guest.seen.as_deref()), ("Guest Renamed", Some("2026-12-15 11:00")));
    }

    #[test]
    fn a_relayed_player_who_never_connects_tried_to_join() {
        let start = Instant::now();
        let mut joins = Joins::default();
        joins.relayed("a1", "Stranger", "5", start, "2026-12-15 10:00");
        joins.tick(start + Duration::from_secs(14));
        assert!(joins.tried("a1").is_empty(), "still within 15 s");
        joins.tick(start + Duration::from_secs(15));
        assert_eq!(joins.tried("a1"), [Tried { name: "Stranger".into(), xuid: "5".into(), at: "2026-12-15 10:00".into() }]);
        assert!(joins.tried("b2").is_empty());
        joins.relayed("a1", "Stranger", "5", start + Duration::from_secs(20), "2026-12-15 10:01");
        joins.tick(start + Duration::from_secs(40));
        assert_eq!(joins.tried("a1").len(), 1, "one line per player, the newest");
        assert_eq!(joins.tried("a1")[0].at, "2026-12-15 10:01");
        joins.allowed("a1", "5");
        assert!(joins.tried("a1").is_empty(), "allowing takes them off");
    }

    #[test]
    fn a_relayed_player_who_connects_did_not() {
        let start = Instant::now();
        let mut joins = Joins::default();
        joins.relayed("a1", "Steve Miner", "1", start, "2026-12-15 10:00");
        joins.connected("a1", "1");
        joins.tick(start + Duration::from_secs(30));
        assert!(joins.tried("a1").is_empty());
    }

    #[test]
    fn tried_keeps_the_last_fifty() {
        let start = Instant::now();
        let mut joins = Joins::default();
        for i in 0..60 {
            joins.relayed("a1", &format!("P{i}"), &i.to_string(), start + Duration::from_secs(i), "t");
        }
        joins.tick(start + Duration::from_secs(100));
        let tried = joins.tried("a1");
        assert_eq!(tried.len(), 50);
        assert_eq!((tried[0].xuid.as_str(), tried[49].xuid.as_str()), ("59", "10"), "newest first");
    }
}
