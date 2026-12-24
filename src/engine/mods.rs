//! The mods of a world: each install is one card, checked before the world gets it, and undone
//! as one.
//!
//! An install goes through four gates: what the file is (`server::content`), whether every part
//! it needs is there, a backup, and the change to the world. A server loads mods as it starts, so
//! a running world keeps running and takes the change at its next start; the world page offers
//! the restart. Check test-loads one card on a hidden copy of the world, when asked. The record of
//! each install lives in the level folder (`oc24_mods.json`), so it travels with the backups.

use super::*;
use crate::server::content::{self, Plan};
use crate::server::looks::{self, Contents, Sort};
use crate::server::options;
use crate::server::packs::{self as packs_fs, Kind, Pack, WorldPack, world_packs};
use std::collections::BTreeSet;
use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};

const RECORDS: &str = "oc24_mods.json";
/// How long a test server may take to load before the test gives up.
const LOAD_LIMIT: Duration = Duration::from_secs(240);
/// How long the test server runs after it started, so scripts get to run.
const SETTLE: Duration = Duration::from_secs(5);
/// How long the test waits for the server to start once the packs and their scripts loaded.
/// The server signs in to Xbox first, which can take half a minute; mods have nothing to do
/// with it, and the world does not tick before it, so a slow sign-in only skips the first ticks.
const START_WAIT: Duration = Duration::from_secs(10);
const STOP_LIMIT: Duration = Duration::from_secs(30);
/// How long the backup before a change of mods also serves the changes after it.
const BACKUP_SERVES: Duration = Duration::from_secs(10 * 60);
const NO_WINDOW: u32 = 0x0800_0000;

/// Where a mod comes from.
pub(super) enum Source<'a> {
    /// A downloaded or picked file: a .mcpack, .mcaddon, .mcworld or .zip. `texture`: its maker
    /// offers it as a texture pack.
    File { path: &'a Path, texture: bool },
    /// Pack folders of the library: a pack and the packs that come with it.
    Library(Vec<PathBuf>),
}

/// One install, as recorded in the world.
#[derive(Clone, Debug, PartialEq)]
struct Record {
    id: String,
    title: String,
    kind: String,
    /// `(kind, uuid, version)` of each pack it added.
    packs: Vec<(String, String, String)>,
    beta: bool,
    /// Its maker offers it as a texture pack.
    texture: bool,
}

impl Record {
    fn to_json(&self) -> Json {
        let packs = self.packs.iter().map(|(k, u, v)| obj(vec![("kind", s(k)), ("uuid", s(u)), ("version", s(v))])).collect();
        obj(vec![("id", s(&self.id)), ("title", s(&self.title)), ("kind", s(&self.kind)), ("packs", Json::Arr(packs)), ("beta", Json::Bool(self.beta)), ("texture", Json::Bool(self.texture))])
    }

    fn from_json(json: &Json) -> Option<Record> {
        let text = |key: &str| json.get(key).and_then(Json::str).map(String::from);
        let packs = match json.get("packs") {
            Some(Json::Arr(items)) => items.iter().filter_map(|p| Some((p.get("kind")?.str()?.to_string(), p.get("uuid")?.str()?.to_string(), p.get("version")?.str()?.to_string()))).collect(),
            _ => Vec::new(),
        };
        let flag = |key: &str| json.get(key).and_then(Json::bool).unwrap_or(false);
        Some(Record { id: text("id")?, title: text("title")?, kind: text("kind").unwrap_or_else(|| "mod".into()), packs, beta: flag("beta"), texture: flag("texture") })
    }

    fn holds(&self, pack: &Pack) -> bool {
        self.packs.iter().any(|(k, u, _)| *k == pack.kind.word() && *u == pack.uuid)
    }
}

/// The installs of the world. Version 0.4.3 noted the app's own chat script as one of them.
fn read_records(level: &Path) -> Vec<Record> {
    let is_chat = |record: &Record| record.packs.iter().any(|(_, uuid, _)| uuid == crate::server::chat::PACK);
    match std::fs::read_to_string(level.join(RECORDS)).ok().and_then(|t| Json::parse(&t).ok()) {
        Some(Json::Arr(items)) => items.iter().filter_map(Record::from_json).filter(|record| !is_chat(record)).collect(),
        _ => Vec::new(),
    }
}

fn write_records(level: &Path, records: &[Record]) -> Result<()> {
    crate::app::config::write_atomic(&level.join(RECORDS), Json::Arr(records.iter().map(Record::to_json).collect()).to_string().as_bytes())
}

/// The packs that came before this system and have no record: each behavior pack with the
/// resource packs that belong to it, then each resource pack left on its own.
fn loose_groups(packs: &[WorldPack], records: &[Record]) -> Vec<(String, Vec<Pack>)> {
    let free: Vec<&Pack> = packs.iter().map(|p| &p.pack).filter(|p| !records.iter().any(|r| r.holds(p))).collect();
    let mut taken: Vec<String> = Vec::new();
    let mut groups = Vec::new();
    for bp in free.iter().filter(|p| p.kind == Kind::Behavior) {
        let base = packs_fs::base_name(&bp.name);
        let mut group = vec![(*bp).clone()];
        let open: Vec<&Pack> = free.iter().copied().filter(|p| p.kind == Kind::Resource && !taken.contains(&p.uuid)).collect();
        for rp in open {
            let needed = bp.needs.iter().any(|(u, _)| *u == rp.uuid);
            let same = !base.is_empty() && packs_fs::base_name(&rp.name) == base && rp.version == bp.version;
            if needed || same {
                taken.push(rp.uuid.clone());
                group.push((*rp).clone());
            }
        }
        groups.push((content::title_of(&group), group));
    }
    for rp in free.iter().filter(|p| p.kind == Kind::Resource && !taken.contains(&p.uuid)) {
        groups.push((content::title_of(std::slice::from_ref(*rp)), vec![(*rp).clone()]));
    }
    groups
}

/// One row of the world page: an install, or packs from before that belong together.
struct Card {
    id: String,
    title: String,
    /// What the record says it is, for a card whose files are gone.
    kind: String,
    members: Vec<WorldPack>,
    beta: bool,
    /// Its maker offers it as a texture pack.
    texture: bool,
}

/// What the pages say about a card, read from its packs.
struct Study {
    /// Its section of the world page: `mod` (it changes the game itself), `texture` or `shader`.
    section: &'static str,
    /// What is special about it there: `texture` for a texture pack among the mods, `light` for
    /// a texture pack that changes the light too, else empty.
    tag: &'static str,
    /// How high it belongs in the stack: 0 for a mod, then as [`looks::Nature`] says.
    rank: u8,
    /// What players see changed.
    changes: Vec<&'static str>,
}

impl Study {
    /// The place of its section in the stack, 0 on top. A mod needs its own pictures, so mods
    /// cover everything; then come the shaders, so their light shows over a texture pack's.
    fn shelf(&self) -> u8 {
        self.rank.min(2)
    }
}

impl Card {
    fn is_mod(&self) -> bool {
        self.members.iter().any(|p| p.pack.kind == Kind::Behavior) || (self.members.is_empty() && self.kind == "mod")
    }

    fn resource_packs(&self) -> impl Iterator<Item = &WorldPack> {
        self.members.iter().filter(|p| p.pack.kind == Kind::Resource)
    }

    /// Reads its packs, each with the look players get.
    fn study(&self, level: &Path) -> Study {
        let texture_mod = self.is_mod() && (self.texture || content::is_texture_mod(&self.members.iter().map(|p| &p.pack).collect::<Vec<_>>()));
        if self.is_mod() && !texture_mod {
            return Study { section: "mod", tag: "", rank: 0, changes: Vec::new() };
        }
        let mut changes = Vec::new();
        let mut natures = Vec::new();
        for pack in self.resource_packs().map(|p| &p.pack) {
            let look = packs_fs::look_of(level, pack).map(|look| look.folder);
            let contents = Contents::read(pack);
            natures.push(contents.nature(look.as_deref()));
            for word in contents.changes(look.as_deref()) {
                if !changes.contains(&word) {
                    changes.push(word);
                }
            }
        }
        if texture_mod {
            return Study { section: "mod", tag: "texture", rank: 0, changes };
        }
        let shader = if natures.is_empty() { self.kind == Sort::Shader.word() } else { natures.iter().all(|n| n.sort == Sort::Shader) };
        let light = !shader && natures.iter().any(|n| n.lights || n.sort == Sort::Shader);
        // A shader that comes with a texture pack stands where that one belongs.
        let rank = natures.iter().filter(|n| shader || n.sort == Sort::Texture).map(|n| n.rank).min();
        Study {
            section: if shader { Sort::Shader.word() } else { Sort::Texture.word() },
            tag: if light { "light" } else { "" },
            rank: rank.unwrap_or(if shader { 1 } else { 3 }),
            changes,
        }
    }

    /// Everything its packs of one kind decide while they are on.
    fn keys(&self, level: &Path, kind: Kind) -> BTreeSet<String> {
        let on = self.members.iter().filter(|p| p.on && p.pack.kind == kind).map(|p| &p.pack);
        on.flat_map(|pack| match kind {
            Kind::Behavior => looks::rules(pack),
            Kind::Resource => Contents::read(pack).parts(packs_fs::look_of(level, pack).map(|look| look.folder).as_deref()),
        })
        .collect()
    }

    /// How many blocks of its own it brings to the game.
    fn own_blocks(&self) -> usize {
        self.members.iter().filter(|p| p.pack.kind == Kind::Behavior).map(|p| content::own_blocks(&p.pack)).sum()
    }

    /// Whether people can set anything on it, here or inside the game.
    fn settable(&self) -> bool {
        self.members.iter().map(|p| &p.pack).any(|p| p.looks.len() > 1 || !options::declared(p, &[]).is_empty() || (p.kind == Kind::Behavior && options::offers(p)))
    }
}

/// Every card of the world: the recorded installs, then the packs from before.
fn cards(level: &Path) -> Vec<Card> {
    let packs = world_packs(level);
    let records = read_records(level);
    let mut cards: Vec<Card> = records
        .iter()
        .map(|r| Card {
            id: r.id.clone(),
            title: content::short_title(&r.title),
            kind: r.kind.clone(),
            members: packs.iter().filter(|p| r.holds(&p.pack)).cloned().collect(),
            beta: r.beta,
            texture: r.texture,
        })
        .collect();
    for (title, group) in loose_groups(&packs, &records) {
        cards.push(Card {
            id: format!("pack:{}", group[0].uuid),
            title,
            kind: String::new(),
            members: packs.iter().filter(|p| group.iter().any(|g| g.uuid == p.pack.uuid && g.kind == p.pack.kind)).cloned().collect(),
            beta: group.iter().any(|p| p.beta),
            texture: false,
        });
    }
    cards
}

fn card_of(level: &Path, id: &str) -> Result<Card> {
    cards(level).into_iter().find(|c| c.id == id).ok_or_else(|| Error::Invalid("That mod is not in the world any more.".into()))
}

/// The world's cards by the place of their packs in `order`, section by section, top first.
fn sorted(level: &Path, order: &[String]) -> Vec<(Study, Card)> {
    let place = |pack: &WorldPack| order.iter().position(|id| *id == pack.pack.uuid).unwrap_or(usize::MAX);
    let mut stack: Vec<(Study, Card)> = cards(level).into_iter().map(|card| (card.study(level), card)).collect();
    for (_, card) in &mut stack {
        card.members.sort_by_key(place);
    }
    // The behavior packs come first in the order, so a mod stands where its behavior pack does.
    stack.sort_by_key(|(study, card)| (study.shelf(), card.members.first().map_or(usize::MAX, place)));
    stack
}

/// The world's cards as they stack now: the mods as the server has them, then the shaders and the
/// texture packs as the players' game has them.
fn stack_of(level: &Path) -> Vec<(Study, Card)> {
    sorted(level, &packs_fs::full_order(level))
}

/// Stacks the world's packs the way these cards stand.
fn save_stack(level: &Path, stack: &[(Study, Card)]) -> Result<()> {
    let of = |kind: Kind| stack.iter().flat_map(|(_, card)| &card.members).filter(move |p| p.pack.kind == kind).map(|p| p.pack.uuid.clone());
    let order: Vec<String> = of(Kind::Behavior).chain(of(Kind::Resource)).collect();
    packs_fs::set_order(level, &order)
}

/// Puts every card at its place after a change: where it stood (see [`packs_fs::note_order`]),
/// and one that just came on top of the cards of its own rank, so it shows.
pub(super) fn restack(level: &Path) -> Result<()> {
    let noted = packs_fs::noted_order(level);
    let stood = |card: &Card| card.members.iter().any(|p| noted.contains(&p.pack.uuid));
    let (mut stack, new): (Vec<_>, Vec<_>) = sorted(level, &noted).into_iter().partition(|(_, card)| stood(card));
    // From the last one up, so cards that came together keep their own order.
    for (study, card) in new.into_iter().rev() {
        let at = stack.iter().position(|(other, _)| other.rank >= study.rank).unwrap_or(stack.len());
        stack.insert(at, (study, card));
    }
    save_stack(level, &stack)
}

/// For each card of the stack: the cards above it that change the same things, and whether they
/// leave anything of it. Of the same thing, only what the higher one says counts.
fn covers(level: &Path, stack: &[(Study, Card)]) -> Vec<(Vec<Json>, bool)> {
    const KINDS: [Kind; 2] = [Kind::Behavior, Kind::Resource];
    let order = packs_fs::full_order(level);
    let top = |card: &Card, kind: Kind| card.members.iter().filter(|p| p.on && p.pack.kind == kind).filter_map(|p| order.iter().position(|id| *id == p.pack.uuid)).min();
    let layers: Vec<[(Option<usize>, BTreeSet<String>); 2]> = stack.iter().map(|(_, card)| KINDS.map(|kind| (top(card, kind), card.keys(level, kind)))).collect();
    let mut found = Vec::new();
    for ((study, _), own) in stack.iter().zip(&layers) {
        let mut by = Vec::new();
        let mut hidden = BTreeSet::new();
        for ((other, card), theirs) in stack.iter().zip(&layers) {
            let both: BTreeSet<&String> = own.iter().zip(theirs).filter(|((low, _), (high, _))| high < low).flat_map(|((_, mine), (_, above))| mine.intersection(above)).collect();
            if both.is_empty() {
                continue;
            }
            let names: BTreeSet<String> = both.iter().map(|key| looks::part_name(key)).collect();
            // Two mods that change the same thing get in each other's way. A texture pack over
            // another is what the order is for, unless it covers one that belongs above it.
            let odd = other.rank > study.rank || (other.rank == 0 && study.rank == 0);
            by.push(obj(vec![("title", s(&card.title)), ("names", Json::Arr(names.iter().take(8).map(s).collect())), ("odd", Json::Bool(odd))]));
            hidden.extend(both);
        }
        let all: usize = own.iter().map(|(_, keys)| keys.len()).sum();
        // A mod can also do things by script, which nothing covers.
        found.push((by, study.rank > 0 && all > 0 && hidden.len() == all));
    }
    found
}

/// A free UDP port, for the test server.
fn free_port() -> Result<u16> {
    let socket = std::net::UdpSocket::bind("0.0.0.0:0").map_err(|e| Error::io("finding a free port", &e))?;
    socket.local_addr().map(|a| a.port()).map_err(|e| Error::io("finding a free port", &e))
}

/// `[2026-12-16 17:21:58:868 ERROR] [Scripting] x` as `[Scripting] x`, so runs compare.
fn without_stamp(line: &str) -> String {
    match line.find("] ") {
        Some(at) if line.starts_with('[') => line[at + 2..].trim().to_string(),
        _ => line.trim().to_string(),
    }
}

/// The error lines of a test run that are about content, not about the test itself.
fn content_errors(lines: &[String]) -> Vec<String> {
    const NOISE: [&str; 6] = ["allow list", "allowlist", "previous save", "permissions.json", "no ca certificates", "telemetry"];
    let mut errors: Vec<String> = lines
        .iter()
        .filter(|l| l.contains(" ERROR]") || (l.contains("[Scripting]") && (l.contains("Error") || l.contains("Exception"))))
        .filter(|l| {
            let lower = l.to_ascii_lowercase();
            !NOISE.iter().any(|n| lower.contains(n))
        })
        .map(|l| without_stamp(l))
        .collect();
    errors.dedup();
    errors
}

/// Runs the server in `dir` until it started and settled (or, while its start waits on an Xbox
/// sign-in, until its packs loaded), then stops it. Every output line.
fn run_test_server(dir: &Path) -> Result<Vec<String>> {
    use std::os::windows::process::CommandExt;
    let mut child = Command::new(dir.join("bedrock_server.exe"))
        .current_dir(dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(NO_WINDOW)
        .spawn()
        .map_err(|e| Error::io("starting the test server", &e))?;
    let stdout = child.stdout.take().ok_or_else(|| Error::Protocol("the test server has no output".into()))?;
    let (lines_tx, lines_rx) = channel::<String>();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(std::result::Result::ok) {
            if lines_tx.send(line).is_err() {
                break;
            }
        }
    });
    let mut lines = Vec::new();
    // Reads lines until one that `stop_at` accepts (Some(true)), until `deadline` (Some(false)),
    // or until the server closes its output (None).
    let collect_until = |deadline: Instant, stop_at: &dyn Fn(&str) -> bool, lines: &mut Vec<String>| -> Option<bool> {
        loop {
            match lines_rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                Ok(line) => {
                    let stop = stop_at(&line);
                    lines.push(line);
                    if stop {
                        return Some(true);
                    }
                }
                Err(RecvTimeoutError::Timeout) => return Some(false),
                Err(RecvTimeoutError::Disconnected) => return None,
            }
        }
    };
    /// How far the test server got.
    #[derive(PartialEq)]
    enum Reached {
        Started,
        PacksLoaded,
        Nothing,
        Closed,
    }
    let is_start = |line: &str| line.contains("Server started.");
    let never = |_: &str| false;
    let load_end = Instant::now() + LOAD_LIMIT;
    let mut reached = match collect_until(load_end, &|l| is_start(l) || l.contains("Pack Stack"), &mut lines) {
        Some(true) if lines.last().is_some_and(|l| is_start(l)) => Reached::Started,
        Some(true) => Reached::PacksLoaded,
        Some(false) => Reached::Nothing,
        None => Reached::Closed,
    };
    // The packs and their scripts load as soon as the pack stack is listed.
    if reached == Reached::PacksLoaded {
        match collect_until(load_end.min(Instant::now() + START_WAIT), &is_start, &mut lines) {
            Some(true) => reached = Reached::Started,
            Some(false) => {}
            None => reached = Reached::Closed,
        }
    }
    if reached == Reached::Started {
        collect_until(Instant::now() + SETTLE, &never, &mut lines);
    }
    let result = match reached {
        Reached::Started | Reached::PacksLoaded => Ok(()),
        Reached::Nothing => Err(Error::Invalid("The test copy of the world did not finish loading in 4 minutes.".into())),
        Reached::Closed => Err(Error::Invalid("The test copy of the world closed while it was loading.".into())),
    };
    if let Some(stdin) = child.stdin.as_mut() {
        let _ = stdin.write_all(b"stop\n");
        let _ = stdin.flush();
    }
    // Before it started, the server reads no commands, and a test copy has nothing to lose.
    let end = Instant::now() + if reached == Reached::Started { STOP_LIMIT } else { Duration::ZERO };
    while child.try_wait().ok().flatten().is_none() {
        if Instant::now() >= end {
            let _ = child.kill();
            break;
        }
        collect_until(Instant::now() + Duration::from_millis(200), &never, &mut lines);
    }
    let _ = child.wait();
    match result {
        Ok(()) => Ok(lines),
        Err(e) => {
            let found = content_errors(&lines);
            match found.first() {
                Some(first) => Err(Error::Invalid(format!("{e} Minecraft said: {first}"))),
                None => Err(e),
            }
        }
    }
}

fn remove_dir_retrying(dir: &Path) {
    for _ in 0..20 {
        if std::fs::remove_dir_all(dir).is_ok() || !dir.exists() {
            return;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

impl Inner {
    /// The world's cards, each with its section, as they stack: top first.
    pub(super) fn mods_of(&self, id: &str) -> Result<Reply> {
        let level = self.level_dir(id)?;
        let packs = world_packs(&level);
        let beta_on = packs_fs::beta_waiting(&level)
            || self.level_dat_path(id).ok().and_then(|p| std::fs::read(p).ok()).and_then(|b| crate::server::nbt::read_level_dat(&b).ok()).is_some_and(|d| crate::server::nbt::beta_apis(&d));
        let stack = stack_of(&level);
        let rows = stack.iter().zip(covers(&level, &stack)).map(|((study, card), covered)| card_row(&level, study, card, covered)).collect();
        let problems = packs_fs::problems(&packs, beta_on);
        Ok(Reply::done("Mods").with(obj(vec![("mods", Json::Arr(rows)), ("problems", Json::Arr(problems.iter().map(s).collect()))])))
    }

    /// Everything people can set on one card, and what they find inside the game.
    pub(super) fn mod_settings(&self, id: &str, card: &str) -> Result<Reply> {
        let level = self.level_dir(id)?;
        let card = card_of(&level, card)?;
        let lang = options::texts_of(card.members.iter().map(|p| &p.pack));
        let looks = card.members.iter().map(|p| &p.pack).filter(|p| p.looks.len() > 1).map(|pack| {
            let picked = packs_fs::look_of(&level, pack).map(|look| look.folder).unwrap_or_default();
            let first = pack.default_look().map(|look| look.folder.clone()).unwrap_or_default();
            let options = pack.looks.iter().map(|look| obj(vec![("folder", s(&look.folder)), ("name", s(&look.name)), ("note", s(&look.note)), ("default", Json::Bool(look.folder == first))]));
            obj(vec![("uuid", s(&pack.uuid)), ("name", s(content::short_title(&pack.name))), ("picked", s(picked)), ("options", Json::Arr(options.collect()))])
        });
        let looks: Vec<Json> = looks.collect();
        let mut words: Vec<String> = Vec::new();
        let mut settings = Vec::new();
        let mut in_game = options::InGame::default();
        for pack in card.members.iter().map(|p| &p.pack).filter(|p| p.kind == Kind::Behavior) {
            let declared = options::declared(pack, &lang);
            words.extend(declared.iter().filter(|s| s.field == options::Field::Words).map(|s| s.text.clone()));
            let values = options::values(&level, pack);
            if !declared.is_empty() {
                settings.push(obj(vec![("uuid", s(&pack.uuid)), ("items", Json::Arr(declared.iter().map(|d| d.to_json(&values)).collect()))]));
            }
            let found = options::in_game(pack, &lang);
            in_game.menu |= found.menu;
            in_game.listens |= found.listens;
            in_game.commands.extend(found.commands);
        }
        // A resource pack's settings live in each player's own game; only their words show here.
        let mut players = Vec::new();
        for pack in card.resource_packs().map(|p| &p.pack) {
            for setting in options::declared(pack, &lang) {
                if setting.field != options::Field::Words {
                    players.push(s(&setting.text));
                } else if !words.contains(&setting.text) {
                    words.push(setting.text.clone());
                    settings.push(obj(vec![("uuid", s(&pack.uuid)), ("items", Json::Arr(vec![setting.to_json(&[])]))]));
                }
            }
        }
        let commands = in_game.commands.iter().map(|c| obj(vec![("name", s(format!("/{}", c.name))), ("text", s(&c.text)), ("sets", Json::Bool(c.sets()))])).collect();
        Ok(Reply::done("Settings").with(obj(vec![
            ("title", s(&card.title)),
            ("looks", Json::Arr(looks)),
            ("settings", Json::Arr(settings)),
            ("players", Json::Arr(players)),
            ("commands", Json::Arr(commands)),
            ("menu", Json::Bool(in_game.menu)),
            ("listens", Json::Bool(in_game.listens)),
        ])))
    }

    /// Saves looks (`(pack, look)`) and values (`(pack, setting, value)`) of one card.
    pub(super) fn set_mod_settings(&self, id: &str, runner: &WorldRunner, card: &str, looks: &[(String, String)], values: &[(String, String, Json)]) -> Result<Reply> {
        let level = self.level_dir(id)?;
        let card = card_of(&level, card)?;
        let pack_of = |uuid: &str| card.members.iter().map(|p| &p.pack).find(|p| p.uuid == uuid).ok_or_else(|| Error::Invalid("That mod is not in the world any more.".into()));
        packs_fs::note_order(&level)?;
        for (uuid, look) in looks {
            packs_fs::set_look(&level, pack_of(uuid)?, look)?;
        }
        if !looks.is_empty() {
            // Another look can make a shader of it, or a texture pack.
            restack(&level)?;
        }
        let mut packs: Vec<&String> = values.iter().map(|(uuid, _, _)| uuid).collect();
        packs.sort();
        packs.dedup();
        for uuid in packs {
            let pack = pack_of(uuid)?;
            let changes: Vec<(String, Json)> = values.iter().filter(|(u, _, _)| u == uuid).map(|(_, name, value)| (name.clone(), value.clone())).collect();
            options::set_values(&level, pack, &options::declared(pack, &[]), &changes)?;
        }
        crate::log::line(LOG, &format!("Settings of mod {} in world {id} changed.", card.title));
        Ok(self.applies_later(id, runner, &format!("Saved the settings of {}.", card.title)))
    }

    /// Stacks the world's cards in this order, top first. Each keeps to its own section, and one
    /// that is not named (it came in the meantime) stays right below the one it stands below.
    pub(super) fn set_pack_order(&self, id: &str, runner: &WorldRunner, wanted: &[String]) -> Result<Reply> {
        let level = self.level_dir(id)?;
        let mut stack = stack_of(&level);
        let mut above = 0;
        let mut places = HashMap::new();
        for (_, card) in &stack {
            let named = wanted.iter().position(|w| *w == card.id);
            above = named.map_or(above, |at| 2 * at + 1);
            places.insert(card.id.clone(), if named.is_some() { above } else { above + 1 });
        }
        stack.sort_by_key(|(study, card)| (study.shelf(), places.get(&card.id).copied()));
        save_stack(&level, &stack)?;
        crate::log::line(LOG, &format!("The order of the mods and packs in world {id} changed."));
        Ok(self.applies_later(id, runner, "Saved the order."))
    }

    /// The packs of one card: a recorded install, or a `pack:<uuid>` group from before.
    fn card_packs(&self, level: &Path, card: &str) -> Result<(Option<Record>, Vec<Pack>)> {
        let found = card_of(level, card)?;
        let record = read_records(level).into_iter().find(|r| r.id == card).map(|r| Record { title: found.title.clone(), ..r });
        Ok((record, found.members.into_iter().map(|p| p.pack).collect()))
    }

    /// A server loads mods as it starts, so a change waits for the world's next start, and the
    /// world page offers a restart while it runs. Nothing restarts by itself. Whether it waits.
    fn waits_for_restart(&self, id: &str, runner: &WorldRunner) -> bool {
        if !is_busy(&runner.state()) {
            return false;
        }
        let mut pending = lock(&self.pending);
        let list = pending.entry(id.to_string()).or_default();
        if !list.iter().any(|k| k == "mods") {
            list.push("mods".to_string());
        }
        true
    }

    /// `words`, then when the players get it.
    fn applies_later(&self, id: &str, runner: &WorldRunner, words: &str) -> Reply {
        Reply::done(format!("{words} It applies when the world {}.", if self.waits_for_restart(id, runner) { "restarts" } else { "starts" }))
    }

    pub(super) fn set_mod(&self, id: &str, runner: &WorldRunner, card: &str, on: bool) -> Result<Reply> {
        let level = self.level_dir(id)?;
        let card = card_of(&level, card)?;
        let members: Vec<Pack> = card.members.iter().map(|p| p.pack.clone()).collect();
        packs_fs::note_order(&level)?;
        for pack in &members {
            packs_fs::set_on(&level, pack, on)?;
        }
        if on {
            restack(&level)?;
        }
        let word = if on { "on" } else { "off" };
        crate::log::line(LOG, &format!("Mod {} in world {id}: now {word}.", card.title));
        let mut reply = self.applies_later(id, runner, &format!("{} is {word}.", card.title));
        if !on && card.own_blocks() > 0 {
            reply.message.push_str(" Its own blocks show as \u{201c}?\u{201d} in the world while it is off.");
        }
        Ok(reply)
    }

    /// The way back from a change of mods: a backup from before it. A world meets its new mods only
    /// as it starts, so changes made soon after one another, with no start in between, share the
    /// backup from before the first of them.
    fn backup_for_mods(&self, id: &str, runner: &WorldRunner) -> Result<()> {
        let made = lock(&self.mods_backup).get(id).cloned();
        if made.is_some_and(|(folder, at)| at.elapsed() < BACKUP_SERVES && folder.is_dir()) {
            return Ok(());
        }
        let folder = self.fresh_backup(id, runner)?;
        lock(&self.mods_backup).insert(id.to_string(), (folder, Instant::now()));
        Ok(())
    }

    pub(super) fn undo_mod(&self, id: &str, runner: &WorldRunner, card: &str) -> Result<Reply> {
        let _busy = self.begin_long(id, "undoing a mod")?;
        let world = self.world_config(id)?;
        let level = self.level_dir(id)?;
        let (record, members) = self.card_packs(&level, card)?;
        self.backup_for_mods(id, runner)?;
        // A running server may still send its packs to players: the folders go at its next start.
        for pack in &members {
            packs_fs::remove_at_start(&level, pack)?;
        }
        if is_stopped(&runner.state()) {
            packs_fs::finish_at_start(&level)?;
        }
        if let Some(record) = &record {
            let mut records = read_records(&level);
            records.retain(|r| r.id != record.id);
            write_records(&level, &records)?;
        }
        if !world_packs(&level).iter().any(|p| p.on && p.pack.kind == Kind::Resource) {
            self.set_settings(id, runner, &[("texturepack-required".to_string(), "false".to_string())])?;
        }
        let title = record.map_or_else(|| content::title_of(&members), |r| r.title);
        crate::log::line(LOG, &format!("Undid mod {title} in world {id}."));
        let words = if self.waits_for_restart(id, runner) { format!("{title} leaves {} when it restarts.", world.name) } else { format!("{title} is out of {}.", world.name) };
        Ok(Reply::done(format!("{words} The world was backed up first.")))
    }

    /// Adds the mod, texture pack or map in `path` to world `id`, through every gate.
    pub(super) fn install_mod(&self, id: &str, runner: &WorldRunner, source: Source, title: Option<&str>) -> Result<Reply> {
        let world = self.world_config(id)?;
        let _busy = self.begin_long(id, "adding a mod")?;
        let scratch = self.home.join("downloads").join(format!("mod-{}", lock(&self.config).new_id()));
        let _ = std::fs::remove_dir_all(&scratch);
        std::fs::create_dir_all(&scratch).map_err(|e| Error::io("creating the downloads folder", &e))?;
        let result = self.install_from(id, runner, &world, &source, title, &scratch);
        remove_dir_retrying(&scratch);
        if let Err(e) = &result {
            crate::log::line(LOG, &format!("A mod was not added to world {id}: {e}"));
        }
        result
    }

    fn install_from(&self, id: &str, runner: &WorldRunner, world: &WorldConfig, source: &Source, title: Option<&str>, scratch: &Path) -> Result<Reply> {
        // Gate 1: what it is.
        let server = content::server_version(&world.version);
        let found = match source {
            Source::File { path, .. } => {
                let found = content::inspect(path, scratch, server)?;
                if found.world.is_some() {
                    let mut reply = self.import_world(&path.to_string_lossy(), title, &world.version)?;
                    reply.message = format!("This is a whole world (a map), so it became a new world. {}", reply.message);
                    return Ok(reply);
                }
                found
            }
            Source::Library(dirs) => content::Inspection { packs: dirs.iter().map(|d| content::classify(d, server)).collect(), world: None },
        };
        // Gate 2: every part it needs.
        let level = self.level_dir(id)?;
        let in_world: Vec<String> = world_packs(&level).iter().map(|p| p.pack.uuid.clone()).collect();
        let mut plan = content::plan(&found.packs, &in_world)?;
        let name = title.map_or_else(|| content::title_of(&plan.packs), String::from);
        // Gate 3: a backup, with the world's packs.
        self.backup_for_mods(id, runner)?;
        // A file's packs go to the library, and the world gets them from there.
        if matches!(source, Source::File { .. }) {
            plan.packs = packs_fs::shelve_all(&self.home, plan.packs, scratch);
        }
        // Gate 4: the change. A running world keeps running and loads it at its next start.
        self.apply_plan(id, runner, &level, &plan, &name, matches!(source, Source::File { texture: true, .. }))?;
        let when = if self.waits_for_restart(id, runner) { "It loads when the world restarts." } else { "It loads when the world starts." };
        let study = cards(&level).iter().find(|card| plan.packs.iter().any(|p| card.members.iter().any(|m| m.pack.uuid == p.uuid))).map(|card| card.study(&level));
        let place = match study.map(|study| (study.section, study.tag)) {
            Some(("mod", "texture")) => "under Mods, because it changes the game itself and not only how it looks",
            Some(("texture", _)) => "under Textures",
            Some(("shader", _)) => "under Shaders",
            _ => "under Mods",
        };
        let mut words = format!("{name} is in {}, {place}. {when} The world was backed up first.", world.name);
        if plan.beta {
            words.push_str(" It uses beta scripts, so Beta APIs is on; a server update may break it.");
        }
        if !plan.skipped.is_empty() {
            words.push_str(&format!(" Left out: {}", plan.skipped.join(" ")));
        }
        Ok(Reply::done(words))
    }

    fn apply_plan(&self, id: &str, runner: &WorldRunner, level: &Path, plan: &Plan, name: &str, texture: bool) -> Result<()> {
        std::fs::create_dir_all(level).map_err(|e| Error::io("creating the world folder", &e))?;
        packs_fs::note_order(level)?;
        for pack in &plan.packs {
            packs_fs::put_in_world(level, pack)?;
        }
        if plan.beta {
            // A running server writes its own level.dat as it stops: it goes on at the next start.
            packs_fs::beta_at_start(level)?;
        }
        if is_stopped(&runner.state()) {
            packs_fs::finish_at_start(level)?;
        }
        let wdir = world_dir(&self.home, id);
        allow_modules(&wdir, &plan.modules)?;
        if plan.textures {
            // Consoles skip optional resource packs too easily: the player must download them.
            self.set_settings(id, runner, &[("texturepack-required".to_string(), "true".to_string())])?;
        }
        let mut records = read_records(level);
        let uuids: Vec<&str> = plan.packs.iter().map(|p| p.uuid.as_str()).collect();
        // A reinstall or an update replaces the card of the same packs.
        let same = |r: &Record| r.packs.iter().any(|(_, u, _)| uuids.contains(&u.as_str()));
        let texture = texture || records.iter().any(|r| same(r) && r.texture);
        records.retain(|r| !same(r));
        records.push(Record {
            id: format!("m{}", lock(&self.config).new_id()),
            title: name.to_string(),
            kind: plan.kind.to_string(),
            packs: plan.packs.iter().map(|p| (p.kind.word().to_string(), p.uuid.clone(), p.version_text())).collect(),
            beta: plan.beta,
            texture,
        });
        write_records(level, &records)?;
        restack(level)?;
        let parts: Vec<String> = plan.packs.iter().map(|p| format!("{} {}", p.name, p.version_text())).collect();
        crate::log::line(LOG, &format!("Added mod {name} to world {id}: {}.", parts.join(", ")));
        Ok(())
    }

    /// Test-loads one card on a hidden copy of the world, as the world's next start will have
    /// it, and says what Minecraft reports. The world itself is not touched and keeps running.
    pub(super) fn check_mod(&self, id: &str, card: &str) -> Result<Reply> {
        let world = self.world_config(id)?;
        let _busy = self.begin_long(id, "checking a mod")?;
        let level = self.level_dir(id)?;
        let (record, members) = self.card_packs(&level, card)?;
        let title = record.as_ref().map_or_else(|| content::title_of(&members), |r| r.title.clone());
        if members.is_empty() {
            return Err(Error::Invalid(format!("The files of {title} are missing from the world. Remove it and add it again.")));
        }
        if !members.iter().any(|p| p.kind == Kind::Behavior) {
            let words = format!("{title} only changes how the world looks, on the players' devices. The server runs nothing of it, so there is nothing to test.");
            return Ok(Reply::done(words).with(obj(vec![("errors", Json::Arr(Vec::new()))])));
        }
        let beta = record.as_ref().is_some_and(|r| r.beta) || members.iter().any(|p| p.beta);
        let errors = self.dry_run(id, &world, &level, &members, beta)?;
        if errors.is_empty() {
            crate::log::line(LOG, &format!("Checked mod {title} in world {id}: no errors."));
            let words = format!("{title} loaded on a test copy of {} without errors.", world.name);
            return Ok(Reply::done(words).with(obj(vec![("errors", Json::Arr(Vec::new()))])));
        }
        for error in &errors {
            crate::log::line(LOG, &format!("Check of {title}: {error}"));
        }
        let words = format!("Minecraft reported {} error(s) for {title} on a test copy of {}, so it may not work right.", errors.len(), world.name);
        Ok(Reply::done(words).with(obj(vec![("errors", Json::Arr(errors.iter().map(s).collect()))])))
    }

    /// Loads a copy of the level in `source` on a hidden server with `members` on, and gives the
    /// errors Minecraft reports for them. Errors the world has without them do not count.
    fn dry_run(&self, id: &str, world: &WorldConfig, source: &Path, members: &[Pack], beta: bool) -> Result<Vec<String>> {
        let dir = self.home.join("dryrun");
        remove_dir_retrying(&dir);
        let result = (|| {
            link_world(&version_dir(&self.home, &world.version), &dir)?;
            let wdir = world_dir(&self.home, id);
            if wdir.join("config").is_dir() {
                crate::server::backup::copy_dir(&wdir.join("config"), &dir.join("config"))?;
            }
            let mut props = crate::server::properties::Properties::load(&wdir.join("server.properties"))?;
            props.set("level-name", "test");
            props.set("server-port", &free_port()?.to_string());
            props.set("server-portv6", &free_port()?.to_string());
            props.set("content-log-console-output-enabled", "true");
            props.set("content-log-file-enabled", "false");
            props.set("enable-lan-visibility", "false");
            props.remove("server-udp-ports");
            props.remove("server-public-ip");
            props.save(&dir.join("server.properties"))?;
            let level = dir.join("worlds").join("test");
            copy_for_test(source, &level)?;
            // The copy as the world's next start will have it.
            packs_fs::finish_at_start(&level)?;
            if beta && level.join("level.dat").is_file() {
                let bytes = std::fs::read(level.join("level.dat")).map_err(|e| Error::io("reading level.dat", &e))?;
                let mut dat = crate::server::nbt::read_level_dat(&bytes)?;
                crate::server::nbt::set_beta_apis(&mut dat);
                std::fs::write(level.join("level.dat"), crate::server::nbt::write_level_dat(&dat)).map_err(|e| Error::io("writing level.dat", &e))?;
            }
            // A card that is off is tested as it would be on.
            for pack in members {
                packs_fs::set_on(&level, pack, true)?;
            }
            crate::log::line(LOG, &format!("Testing a mod for world {id} on a hidden copy of it."));
            let with_mod = content_errors(&run_test_server(&dir)?);
            if with_mod.is_empty() {
                return Ok(Vec::new());
            }
            // Errors the world had before do not count against the mod.
            for pack in members {
                packs_fs::set_on(&level, pack, false)?;
            }
            let before = content_errors(&run_test_server(&dir)?);
            Ok(with_mod.into_iter().filter(|e| !before.contains(e)).collect())
        })();
        remove_dir_retrying(&dir);
        result
    }
}

/// The parts of a level its packs load from: level.dat, the pack lists, the pack folders, their
/// settings and what waits for the next start, without the map (`db`). The copy takes moments,
/// what is saved in the map adds no errors of its own, and the world's server may keep running
/// meanwhile.
fn copy_for_test(source: &Path, level: &Path) -> Result<()> {
    std::fs::create_dir_all(level).map_err(|e| Error::io("creating the test world", &e))?;
    let copy = |name: &str| -> Result<()> {
        let from = source.join(name);
        if from.is_dir() {
            crate::server::backup::copy_dir(&from, &level.join(name))
        } else if from.is_file() {
            std::fs::copy(&from, level.join(name)).map(drop).map_err(|e| Error::io("copying the test world", &e))
        } else {
            Ok(())
        }
    };
    for kind in [Kind::Behavior, Kind::Resource] {
        copy(kind.folder())?;
        copy(kind.list_file())?;
    }
    copy(packs_fs::NEXT_START)?;
    copy(options::VALUES)?;
    copy("levelname.txt")?;
    if !source.join("level.dat").is_file() {
        return Ok(());
    }
    // A running server rewrites level.dat now and then: take a copy that reads whole.
    for _ in 0..20 {
        if let Some(bytes) = std::fs::read(source.join("level.dat")).ok().filter(|b| crate::server::nbt::read_level_dat(b).is_ok()) {
            return std::fs::write(level.join("level.dat"), bytes).map_err(|e| Error::io("copying the test world", &e));
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    Err(Error::Invalid("The world's level.dat could not be read just now. Try again in a moment.".into()))
}

fn icon_of(card: &Card) -> Json {
    card.members.iter().find_map(|p| p.pack.icon()).map_or(Json::Null, |path| s(path.to_string_lossy()))
}

/// One card as the world page shows it. `covered`: see [`covers`].
fn card_row(level: &Path, study: &Study, card: &Card, covered: (Vec<Json>, bool)) -> Json {
    let on = !card.members.is_empty() && card.members.iter().all(|p| p.on);
    let mut notes = Vec::new();
    if card.beta {
        notes.push(s("Uses beta scripts: a server update may break it."));
    }
    if card.members.is_empty() {
        notes.push(s("Its files are missing from the world. Remove it and add it again."));
    }
    let looks: Vec<Json> = card.members.iter().filter(|p| p.pack.looks.len() > 1).filter_map(|p| packs_fs::look_of(level, &p.pack)).map(|look| s(look.name)).collect();
    let parts = card.members.iter().map(|p| s(format!("{} {}", p.pack.name, p.pack.version_text()))).collect();
    obj(vec![
        ("id", s(&card.id)),
        ("title", s(&card.title)),
        ("section", s(study.section)),
        ("tag", s(study.tag)),
        ("rank", n(study.rank)),
        ("on", Json::Bool(on)),
        ("parts", Json::Arr(parts)),
        ("notes", Json::Arr(notes)),
        ("changes", Json::Arr(study.changes.iter().copied().map(s).collect())),
        ("blocks", n(card.own_blocks())),
        ("looks", Json::Arr(looks)),
        ("settings", Json::Bool(card.settable())),
        ("covered", Json::Arr(covered.0)),
        ("gone", Json::Bool(covered.1)),
        ("icon", icon_of(card)),
    ])
}

/// Lets the server load the script modules a mod uses.
fn allow_modules(world_dir: &Path, wanted: &[String]) -> Result<()> {
    let wanted: Vec<&String> = wanted.iter().filter(|m| m.starts_with("@minecraft/")).collect();
    if wanted.is_empty() {
        return Ok(());
    }
    let modules = crate::server::extras::read_modules(world_dir)?;
    let mut allowed: Vec<String> = modules.iter().filter(|(_, on)| *on).map(|(name, _)| name.clone()).collect();
    let before = allowed.len();
    for module in wanted {
        if !allowed.contains(module) {
            allowed.push(module.clone());
        }
    }
    if allowed.len() == before {
        return Ok(());
    }
    crate::server::extras::write_modules(world_dir, &allowed)
}
