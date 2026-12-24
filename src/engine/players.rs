//! A world's players: who may join, their roles, who was seen, and who was turned away.

use super::*;

use crate::server::players::{Player, Role, read_players, remove_player, write_player};

/// Only pictures from Xbox's own image server are fetched.
const PICTURES: &str = "https://images-eds-ssl.xboxlive.com/";
/// A picture older than this is asked for again when its player joins.
const PICTURE_AGE: Duration = Duration::from_secs(7 * 24 * 3600);

fn is_xuid(text: &str) -> bool {
    !text.is_empty() && text.len() <= 20 && text.bytes().all(|b| b.is_ascii_digit())
}

/// Gets the picture of each player who joins, one after the other, until the engine ends.
pub(super) fn start_pictures(inner: std::sync::Weak<Inner>, joins: Receiver<(String, String)>) {
    std::thread::spawn(move || {
        for (name, xuid) in joins {
            match inner.upgrade() {
                Some(me) if !me.exit.load(Ordering::SeqCst) => me.refresh_picture(&name, &xuid),
                _ => return,
            }
        }
    });
}

impl Inner {
    fn picture_file(&self, xuid: &str) -> PathBuf {
        self.home.join("cache").join("players").join(format!("{xuid}.png"))
    }

    /// The file of a player's picture, or null while there is none.
    pub(super) fn picture_of(&self, xuid: &str) -> Json {
        Some(self.picture_file(xuid)).filter(|f| is_xuid(xuid) && f.is_file()).map_or(Json::Null, |f| s(f.to_string_lossy()))
    }

    /// Someone who plays now.
    pub(super) fn online_player(&self, name: &str) -> Json {
        let xuid = lock(&self.xuids).get(name).cloned().unwrap_or_default();
        obj(vec![("name", s(name)), ("xuid", s(&xuid)), ("picture", self.picture_of(&xuid))])
    }

    fn refresh_picture(&self, name: &str, xuid: &str) {
        let age = std::fs::metadata(self.picture_file(xuid)).and_then(|m| m.modified()).ok().map(|at| at.elapsed().unwrap_or_default());
        if !is_xuid(xuid) || age.is_some_and(|age| age < PICTURE_AGE) || lock(&self.config).accounts.is_empty() {
            return;
        }
        if let Err(e) = self.find_player(name, None) {
            crate::log::line(LOG, &format!("The picture of {name} could not be fetched: {e}"));
        }
    }

    /// The Xbox player with this gamertag, asked with `account`'s sign-in, or the first account's.
    pub(super) fn find_player(&self, gamertag: &str, account: Option<&str>) -> Result<Reply> {
        let gamertag = gamertag.trim();
        if gamertag.is_empty() || gamertag.chars().any(|c| c == '"' || c.is_control()) {
            return Err(Error::Invalid("Write the player's gamertag.".into()));
        }
        let account = {
            let config = lock(&self.config);
            match account {
                Some(id) => config.accounts.iter().find(|a| a.id == id).ok_or_else(|| Error::Invalid(format!("There is no account {id}.")))?.id.clone(),
                None => config.accounts.first().ok_or_else(|| Error::Invalid("Add an account first. Its Xbox sign-in finds players by name.".into()))?.id.clone(),
            }
        };
        let auth = {
            let mut finders = lock(&self.finders);
            match finders.get(&account) {
                Some(auth) => auth.clone(),
                None => {
                    let dir = self.home.join("accounts").join(&account);
                    let saved = SavedLogin::load(&dir)?.ok_or_else(|| Error::SignInAgain("this account has not signed in yet".into()))?;
                    let auth = Arc::new(Auth::new(self.http.clone(), saved, dir)?);
                    finders.insert(account.clone(), auth.clone());
                    auth
                }
            }
        };
        let found = auth.find_player(gamertag)?.ok_or_else(|| Error::Invalid(format!("No Xbox player is called {gamertag}.")))?;
        if !is_xuid(&found.xuid) {
            return Err(Error::Protocol("Xbox sent a player id that is not a number".into()));
        }
        let picture = found.picture.as_deref().filter(|url| url.starts_with(PICTURES)).and_then(|url| {
            let joiner = if url.contains('?') { '&' } else { '?' };
            let image = self.http.send(&crate::net::Request::new("GET", format!("{url}{joiner}w=64&h=64"))).ok()?.ok().ok()?;
            let file = self.picture_file(&found.xuid);
            std::fs::create_dir_all(file.parent()?).ok()?;
            crate::app::config::write_atomic(&file, &image.body).ok()?;
            Some(file)
        });
        let picture = picture.map_or(Json::Null, |p| s(p.to_string_lossy()));
        Ok(Reply::done(format!("Found {}.", found.gamertag)).with(obj(vec![("xuid", s(&found.xuid)), ("name", s(&found.gamertag)), ("picture", picture)])))
    }

    pub(super) fn on_relayed(&self, world: &str, name: &str, xuid: &str, now: Instant) {
        let at = (self.probes.now)().minute();
        lock(&self.joins).relayed(world, name, xuid, now, &at);
    }

    pub(super) fn players(&self, id: &str, runner: &WorldRunner) -> Result<Reply> {
        self.world_config(id)?;
        let wdir = world_dir(&self.home, id);
        let online = match runner.state() {
            WorldState::Running { players } => players,
            _ => Vec::new(),
        };
        let players = read_players(&wdir)?
            .iter()
            .map(|p| {
                obj(vec![
                    ("xuid", s(&p.xuid)),
                    ("name", s(&p.name)),
                    ("allowed", Json::Bool(p.allowed)),
                    ("ignores_limit", Json::Bool(p.ignores_limit)),
                    ("role", p.role.map_or(Json::Null, |r| s(r.word()))),
                    ("online", Json::Bool(!p.name.is_empty() && online.contains(&p.name))),
                    ("seen", p.seen.as_ref().map_or(Json::Null, s)),
                    ("picture", self.picture_of(&p.xuid)),
                ])
            })
            .collect();
        let tried = {
            let mut joins = lock(&self.joins);
            joins.tick(Instant::now());
            joins.tried(id)
        };
        let tried = tried.iter().map(|t| obj(vec![("name", s(&t.name)), ("xuid", s(&t.xuid)), ("at", s(&t.at))])).collect();
        let allow_list = super::worlds::level(&wdir).is_ok_and(|(props, _)| props.get("allow-list").is_some_and(|v| v.eq_ignore_ascii_case("true")));
        Ok(Reply::done("Players").with(obj(vec![("players", Json::Arr(players)), ("tried", Json::Arr(tried)), ("allow_list", Json::Bool(allow_list))])))
    }

    /// `allowlist reload` and `permission reload` on a running world (lesson 8).
    fn reload_players(runner: &WorldRunner) {
        if matches!(runner.state(), WorldState::Running { .. }) {
            let _ = runner.send_command("allowlist reload");
            let _ = runner.send_command("permission reload");
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn set_player(&self, id: &str, runner: &WorldRunner, xuid: &str, name: &str, allowed: bool, ignores_limit: bool, role: Option<&str>) -> Result<Reply> {
        self.world_config(id)?;
        let xuid = xuid.trim();
        if xuid.is_empty() || xuid.len() > 20 || !xuid.bytes().all(|b| b.is_ascii_digit()) {
            return Err(Error::Invalid("A player's xuid is a number, like 2533274800000001.".into()));
        }
        let name = name.trim();
        if name.is_empty() {
            return Err(Error::Invalid("Write the player's gamertag.".into()));
        }
        if name.chars().any(|c| c == '"' || c.is_control()) {
            return Err(Error::Invalid("A gamertag cannot have quotes or line breaks in it.".into()));
        }
        let role = match role {
            Some(word) => Some(Role::parse(word).ok_or_else(|| Error::Invalid("The role must be visitor, member or operator.".into()))?),
            None => None,
        };
        let wdir = world_dir(&self.home, id);
        write_player(&wdir, &Player { xuid: xuid.into(), name: name.into(), allowed, ignores_limit, role, seen: None })?;
        if allowed {
            lock(&self.joins).allowed(id, xuid);
        }
        Self::reload_players(runner);
        Ok(Reply::done("Saved."))
    }

    pub(super) fn remove_player(&self, id: &str, runner: &WorldRunner, xuid: &str) -> Result<Reply> {
        self.world_config(id)?;
        remove_player(&world_dir(&self.home, id), xuid)?;
        Self::reload_players(runner);
        Ok(Reply::done("Removed."))
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{bench, plenty, world};
    use super::*;
    use crate::net::fake::FakeHttp;

    fn act(b: &super::super::tests::Bench, id: &str, action: WorldAction) -> Reply {
        b.engine.handle(Request::World { id: id.into(), action })
    }

    fn allow(xuid: &str, name: &str, role: Option<&str>) -> WorldAction {
        WorldAction::SetPlayer { xuid: xuid.into(), name: name.into(), allowed: true, ignores_limit: false, role: role.map(String::from) }
    }

    fn list<'a>(reply: &'a Reply, key: &str) -> &'a [Json] {
        match reply.data.get(key) {
            Some(Json::Arr(items)) => items,
            other => panic!("no {key}: {other:?} ({})", reply.message),
        }
    }

    fn player<'a>(reply: &'a Reply, xuid: &str) -> Option<&'a Json> {
        list(reply, "players").iter().find(|p| p.get("xuid").and_then(Json::str) == Some(xuid))
    }

    fn sent(b: &super::super::tests::Bench, id: &str, command: &str) {
        let file = b.home().join("worlds").join(id).join("commands.txt");
        let end = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            let commands = std::fs::read_to_string(&file).unwrap_or_default();
            if commands.lines().any(|l| l == command) {
                return;
            }
            assert!(std::time::Instant::now() < end, "{command} was not sent: {commands}");
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    const FIND: &str = "GET https://profile.xboxlive.com/users/gt(steve%20miner)/profile/settings?settings=Gamertag,GameDisplayPicRaw";
    const PICTURE: &str = "https://images-eds-ssl.xboxlive.com/image?url=abc";

    fn found(picture: &str) -> String {
        format!(r#"{{"profileUsers":[{{"id":"2533274800000001","settings":[{{"id":"Gamertag","value":"Steve Miner"}},{{"id":"GameDisplayPicRaw","value":"{picture}"}}]}}]}}"#)
    }

    /// A bench with one signed-in account, c3, whose Xbox answers `answers`. Returns every URL asked.
    fn finder(answers: &[(&str, u16, &str)], with_account: bool) -> (super::super::tests::Bench, Arc<Mutex<Vec<crate::net::Request>>>) {
        let asked = Arc::new(Mutex::new(Vec::new()));
        let noted = asked.clone();
        let http = crate::auth::fake::services().watch(move |r| noted.lock().unwrap().push(r.clone()));
        for (start, status, body) in answers {
            http.add(start, *status, body, &[]);
        }
        let accounts = if with_account { vec![super::super::tests::account("c3", None)] } else { Vec::new() };
        let b = bench(Config { worlds: vec![world("a1", 19132, false)], accounts, ..Config::default() }, &[], plenty, http);
        if with_account {
            crate::auth::fake::login().save(&b.home().join("accounts/c3")).unwrap();
        }
        (b, asked)
    }

    fn find(b: &super::super::tests::Bench, gamertag: &str) -> Reply {
        b.engine.handle(Request::FindPlayer { gamertag: gamertag.into(), account: None })
    }

    #[test]
    fn find_player_returns_the_xbox_spelling() {
        let body = found(PICTURE);
        let picture = format!("GET {PICTURE}&w=64&h=64");
        let (b, asked) = finder(&[(FIND, 200, &body), (&picture, 200, "PNGDATA")], true);
        let reply = find(&b, "steve miner");
        assert!(reply.ok, "{}", reply.message);
        assert_eq!((reply.data.get("xuid").and_then(Json::str), reply.data.get("name").and_then(Json::str)), (Some("2533274800000001"), Some("Steve Miner")));
        let file = b.home().join("cache").join("players").join("2533274800000001.png");
        assert_eq!(reply.data.get("picture").and_then(Json::str), Some(file.to_string_lossy().as_ref()));
        assert_eq!(std::fs::read(&file).unwrap(), b"PNGDATA");
        let asked = asked.lock().unwrap().clone();
        let profile = asked.iter().find(|r| r.url.contains("gt(steve%20miner)")).unwrap();
        let header = |name: &str| profile.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str());
        assert_eq!((header("x-xbl-contract-version"), header("Authorization")), (Some("2"), Some("XBL3.0 x=UHS;XBLTOKEN")));
        let image = asked.iter().find(|r| r.url.starts_with(PICTURE)).unwrap();
        assert!(image.headers.iter().all(|(k, _)| !k.eq_ignore_ascii_case("Authorization")), "the picture is fetched without the token");
        assert!(act(&b, "a1", allow("2533274800000001", "Steve Miner", None)).ok);
        let abu = player(&act(&b, "a1", WorldAction::Players), "2533274800000001").unwrap().clone();
        assert_eq!(abu.get("picture").and_then(Json::str), Some(file.to_string_lossy().as_ref()));
        b.engine.shutdown();
    }

    #[test]
    fn an_unknown_gamertag_is_named() {
        let (b, _) = finder(&[("GET https://profile.xboxlive.com/users/gt(Nobody%20Here)/", 404, "")], true);
        assert_eq!(find(&b, "Nobody Here").message, "No Xbox player is called Nobody Here.");
        b.engine.shutdown();
    }

    #[test]
    fn without_an_account_it_says_add_one() {
        let (b, _) = finder(&[], false);
        assert_eq!(find(&b, "steve miner").message, "Add an account first. Its Xbox sign-in finds players by name.");
        let reply = b.engine.handle(Request::FindPlayer { gamertag: "steve miner".into(), account: Some("zz".into()) });
        assert_eq!(reply.message, "There is no account zz.");
        b.engine.shutdown();
    }

    #[test]
    fn a_picture_from_elsewhere_is_not_fetched() {
        let body = found("https://images.example/p.png");
        let (b, asked) = finder(&[(FIND, 200, &body)], true);
        let reply = find(&b, "steve miner");
        assert!(reply.ok, "{}", reply.message);
        assert_eq!(reply.data.get("picture"), Some(&Json::Null));
        assert!(asked.lock().unwrap().iter().all(|r| !r.url.contains("images.example")));
        b.engine.shutdown();
    }

    #[test]
    fn the_token_never_reaches_the_log() {
        let logged = crate::log::subscribe();
        let (b, _) = finder(&[(FIND, 500, r#"{"message":"bad"}"#)], true);
        let reply = find(&b, "steve miner");
        assert!(!reply.ok);
        let lines: Vec<String> = logged.try_iter().collect();
        for secret in ["XBLTOKEN", "NEWREFRESH", "DEVICETOKEN", "OLDREFRESH"] {
            assert!(!reply.message.contains(secret));
            assert!(lines.iter().all(|l| !l.contains(secret)), "{secret} in {lines:?}");
        }
        b.engine.shutdown();
    }

    #[test]
    fn set_player_writes_both_files_and_reloads() {
        let b = bench(Config { worlds: vec![world("a1", 19132, true)], ..Config::default() }, &[], plenty, FakeHttp::default());
        b.wait_state("a1", "running", 10);
        let reply = act(&b, "a1", allow("2533274800000001", "Steve Miner", Some("operator")));
        assert!(reply.ok, "{}", reply.message);
        let wdir = b.home().join("worlds/a1");
        let allowlist = Json::parse(&std::fs::read_to_string(wdir.join("allowlist.json")).unwrap()).unwrap();
        assert_eq!(allowlist, Json::parse(r#"[{"ignoresPlayerLimit":false,"name":"Steve Miner","xuid":"2533274800000001"}]"#).unwrap());
        let permissions = Json::parse(&std::fs::read_to_string(wdir.join("permissions.json")).unwrap()).unwrap();
        assert_eq!(permissions, Json::parse(r#"[{"permission":"operator","xuid":"2533274800000001"}]"#).unwrap());
        sent(&b, "a1", "allowlist reload");
        sent(&b, "a1", "permission reload");
        let reply = act(&b, "a1", WorldAction::Players);
        let abu = player(&reply, "2533274800000001").unwrap();
        assert_eq!((abu.get("role").and_then(Json::str), abu.get("allowed")), (Some("operator"), Some(&Json::Bool(true))));
        assert_eq!(abu.get("online"), Some(&Json::Bool(false)));
        assert!(reply.data.get("allow_list").is_some());
        b.engine.shutdown();
    }

    #[test]
    fn bad_players_are_refused() {
        let b = bench(Config { worlds: vec![world("a1", 19132, false)], ..Config::default() }, &[], plenty, FakeHttp::default());
        assert_eq!(act(&b, "a1", allow("abc", "Abu", None)).message, "A player's xuid is a number, like 2533274800000001.");
        assert_eq!(act(&b, "a1", allow("1", "Abu \"Soof\"", None)).message, "A gamertag cannot have quotes or line breaks in it.");
        assert_eq!(act(&b, "a1", allow("1", " ", None)).message, "Write the player's gamertag.");
        assert_eq!(act(&b, "a1", allow("1", "Abu", Some("boss"))).message, "The role must be visitor, member or operator.");
        assert!(!b.home().join("worlds/a1/allowlist.json").exists() || std::fs::read_to_string(b.home().join("worlds/a1/allowlist.json")).unwrap().trim() == "[]");
        b.engine.shutdown();
    }

    #[test]
    fn remove_player_takes_them_out_and_reloads() {
        let b = bench(Config { worlds: vec![world("a1", 19132, true)], ..Config::default() }, &[], plenty, FakeHttp::default());
        b.wait_state("a1", "running", 10);
        assert!(act(&b, "a1", allow("1", "Steve Miner", Some("member"))).ok);
        let reply = act(&b, "a1", WorldAction::RemovePlayer("1".into()));
        assert!(reply.ok, "{}", reply.message);
        assert!(player(&act(&b, "a1", WorldAction::Players), "1").is_none());
        let removed = std::fs::read_to_string(b.home().join("worlds/a1/commands.txt")).unwrap_or_default().lines().filter(|l| *l == "allowlist reload").count();
        assert!(removed >= 1);
        b.engine.shutdown();
    }

    #[test]
    fn the_engine_lists_who_tried_to_join() {
        let b = bench(Config { worlds: vec![world("a1", 19132, false)], ..Config::default() }, &[], plenty, FakeHttp::default());
        let long_ago = Instant::now().checked_sub(Duration::from_secs(20)).unwrap();
        b.engine.inner.on_relayed("a1", "Stranger", "5", long_ago);
        b.engine.inner.on_relayed("a1", "Steve Miner", "1", long_ago);
        b.engine.inner.on_world(WorldEvent::Player { world: "a1".into(), joined: true, name: "Steve Miner".into(), xuid: "1".into() });
        let reply = act(&b, "a1", WorldAction::Players);
        let tried = list(&reply, "tried");
        assert_eq!(tried.len(), 1, "Steve Miner got in");
        assert_eq!(tried[0].get("name").and_then(Json::str), Some("Stranger"));
        let abu = player(&reply, "1").expect("a player the server let in is noted as seen");
        assert!(abu.get("seen").and_then(Json::str).is_some_and(|s| s.len() == 16), "{abu:?}");
        assert!(act(&b, "a1", allow("5", "Stranger", None)).ok);
        assert!(list(&act(&b, "a1", WorldAction::Players), "tried").is_empty(), "allowing takes them off");
        b.engine.shutdown();
    }
}
