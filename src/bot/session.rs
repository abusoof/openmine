//! The entry that friends see, in Xbox's session directory. Follows `SessionManager.java`.

use crate::bds::Status;
use crate::error::{Error, Result};
use crate::json::{Json, n, obj, s};
use crate::net::{Http, Request, Response};
use std::collections::BTreeMap;

const SERVICE_CONFIG: &str = "4fc10100-5f7a-4470-899b-280835760c07";
const TEMPLATE: &str = "MinecraftLobby";
/// Asks Minecraft to use its signaling service.
const CONNECTION_TYPE: u8 = 7;

/// What friends see in their list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listing {
    pub host_name: String,
    pub world_name: String,
    pub players: i64,
    pub max_players: i64,
    pub world_type: &'static str,
    pub version: String,
    pub protocol: i64,
}

impl Listing {
    pub fn from_status(status: &Status, gamertag: &str) -> Listing {
        let or = |text: String, other: &str| if text.is_empty() { other.to_string() } else { text };
        let host_name = or(plain(&status.level), gamertag);
        let world_name = or(plain(&status.name), &host_name);
        // With no players, or with no free place, the game hides the Join button.
        let players = status.players.max(1);
        Listing {
            host_name,
            world_name,
            players,
            max_players: status.max_players.max(players + 1),
            world_type: match status.game_type {
                1 => "Creative",
                2 => "Adventure",
                _ => "Survival",
            },
            version: status.version.clone(),
            protocol: status.protocol,
        }
    }
}

/// Removes color codes: `§` and the letter after it.
fn plain(text: &str) -> String {
    let mut out = String::new();
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c == '§' {
            chars.next();
        } else {
            out.push(c);
        }
    }
    out.trim().to_string()
}

/// How consoles reach this bot over one connection to Xbox.
#[derive(Clone)]
pub struct Identity {
    pub xuid: String,
    pub connection_id: String,
    pub nether_net_id: u64,
    pub pmsg_id: String,
    pub subscription_id: String,
}

fn system_properties(closed: bool) -> Json {
    obj(vec![("joinRestriction", s("followed")), ("readRestriction", s("followed")), ("closed", Json::Bool(closed))])
}

pub fn session_body(listing: &Listing, me: &Identity, nonces: &BTreeMap<String, String>) -> Json {
    let subscription = obj(vec![("id", s(&me.subscription_id)), ("changeTypes", Json::Arr(vec![s("everything")]))]);
    let member = obj(vec![
        ("constants", obj(vec![("system", obj(vec![("xuid", s(&me.xuid)), ("initialize", Json::Bool(true))]))])),
        (
            "properties",
            obj(vec![(
                "system",
                obj(vec![("active", Json::Bool(true)), ("connection", s(&me.connection_id)), ("subscription", subscription)]),
            )]),
        ),
    ]);
    let connection = obj(vec![
        ("ConnectionType", n(CONNECTION_TYPE)),
        ("HostIpAddress", s("")),
        ("HostPort", n(0)),
        ("NetherNetId", n(me.nether_net_id)),
        ("PmsgId", s(&me.pmsg_id)),
    ]);
    let custom = obj(vec![
        ("BroadcastSetting", n(3)),
        ("CrossPlayDisabled", Json::Bool(false)),
        ("Joinability", s("joinable_by_friends")),
        ("LanGame", Json::Bool(false)),
        ("MaxMemberCount", n(listing.max_players)),
        ("MemberCount", n(listing.players)),
        ("OnlineCrossPlatformGame", Json::Bool(true)),
        ("SupportedConnections", Json::Arr(vec![connection])),
        ("TitleId", n(0)),
        ("TransportLayer", n(2)),
        ("levelId", s("level")),
        ("hostName", s(&listing.host_name)),
        ("ownerId", s(&me.xuid)),
        ("rakNetGUID", s("")),
        ("worldName", s(&listing.world_name)),
        ("worldType", s(listing.world_type)),
        ("protocol", n(listing.protocol)),
        ("version", s(&listing.version)),
        ("isEditorWorld", Json::Bool(false)),
        ("isHardcore", Json::Bool(false)),
        ("nonces", Json::Obj(nonces.iter().map(|(xuid, nonce)| (xuid.clone(), s(nonce))).collect())),
    ]);
    obj(vec![
        ("members", obj(vec![("me", member)])),
        ("properties", obj(vec![("system", system_properties(false)), ("custom", custom)])),
    ])
}

fn request(method: &'static str, url: String, auth: &str, contract: &str) -> Request {
    Request::new(method, url).header("Authorization", auth).header("x-xbl-contract-version", contract)
}

fn session_request(method: &'static str, auth: &str, session_id: &str) -> Request {
    let url = format!(
        "https://sessiondirectory.xboxlive.com/serviceconfigs/{SERVICE_CONFIG}/sessionTemplates/{TEMPLATE}/sessions/{session_id}"
    );
    request(method, url, auth, "107")
}

fn members(answer: &Response) -> Result<Vec<String>> {
    let json = answer.json()?;
    let Some(Json::Obj(members)) = json.get("members") else { return Ok(Vec::new()) };
    let xuid = |m: &Json| m.path(&["constants", "system", "xuid"])?.str().map(str::to_string);
    Ok(members.iter().filter_map(|(_, member)| xuid(member)).collect())
}

/// Creates or updates the session. Returns the accounts that are in it.
pub fn put_session(http: &dyn Http, auth: &str, session_id: &str, body: &Json) -> Result<Vec<String>> {
    members(&http.send(&session_request("PUT", auth, session_id).json(body))?.ok()?)
}

pub fn get_members(http: &dyn Http, auth: &str, session_id: &str) -> Result<Vec<String>> {
    members(&http.send(&session_request("GET", auth, session_id))?.ok()?)
}

/// Makes the session the thing this account is playing now, which puts it in friends' lists.
pub fn create_activity(http: &dyn Http, auth: &str, session_id: &str) -> Result<()> {
    let session = obj(vec![("scid", s(SERVICE_CONFIG)), ("templateName", s(TEMPLATE)), ("name", s(session_id))]);
    let body = obj(vec![("version", n(1)), ("type", s("activity")), ("sessionRef", session)]);
    let request = request("POST", "https://sessiondirectory.xboxlive.com/handles".into(), auth, "107").json(&body);
    http.send(&request)?.ok().map(drop)
}

/// `hide` also removes the closed session from the lists of friends' friends.
pub fn close_session(http: &dyn Http, auth: &str, session_id: &str, hide: bool) -> Result<()> {
    let mut properties = vec![("system", system_properties(true))];
    if hide {
        properties.push(("custom", obj(vec![("BroadcastSetting", n(1)), ("Joinability", s("invite_only"))])));
    }
    let body = obj(vec![("properties", obj(properties))]);
    http.send(&session_request("PUT", auth, session_id).json(&body))?.ok().map(drop)
}

/// Marks the account as playing. Returns the seconds until this must be repeated.
pub fn set_presence(http: &dyn Http, auth: &str, xuid: &str) -> Result<u64> {
    let url = format!("https://userpresence.xboxlive.com/users/xuid({xuid})/devices/current/titles/current");
    let answer = http.send(&request("POST", url, auth, "3").json(&obj(vec![("state", s("active"))])))?.ok()?;
    Ok(answer.header("x-heartbeat-after").and_then(|v| v.parse().ok()).map_or(300, |v: u64| v.clamp(30, 3600)))
}

/// True when the account's privacy setting keeps friends from seeing that it is online.
pub fn online_status_hidden(http: &dyn Http, auth: &str) -> Result<bool> {
    let json = http.send(&request("GET", "https://privacy.xboxlive.com/users/me/privacy/settings".into(), auth, "2"))?.ok()?.json()?;
    let Some(Json::Arr(settings)) = json.get("settings") else {
        return Err(Error::Protocol("no privacy settings".into()));
    };
    let text = |setting: &Json, key| setting.get(key).and_then(Json::str).map(str::to_string);
    Ok(settings
        .iter()
        .any(|v| text(v, "setting").as_deref() == Some("SharePresence") && text(v, "value").as_deref() == Some("Blocked")))
}

/// Every member needs a nonce before the game lets it join. Returns whether something changed.
pub fn sync_nonces(nonces: &mut BTreeMap<String, String>, members: &[String], own_xuid: &str, make: &mut dyn FnMut() -> String) -> bool {
    let before = nonces.len();
    nonces.retain(|xuid, _| members.contains(xuid));
    let mut changed = nonces.len() != before;
    for xuid in members.iter().filter(|xuid| *xuid != own_xuid) {
        if !nonces.contains_key(xuid) {
            nonces.insert(xuid.clone(), make());
            changed = true;
        }
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::fake::FakeHttp;

    fn status() -> Status {
        Status {
            name: "Dedicated Server".into(),
            level: "Mountainvalley".into(),
            version: "1.26.70".into(),
            protocol: 2259,
            players: 0,
            max_players: 10,
            game_type: 0,
        }
    }

    #[test]
    fn session_body_matches_upstream_shape() {
        let me = Identity {
            xuid: "1".into(),
            connection_id: "C".into(),
            nether_net_id: 9_223_372_036_854_775_807,
            pmsg_id: "PM".into(),
            subscription_id: "S".into(),
        };
        let body = session_body(&Listing::from_status(&status(), "Bot"), &me, &BTreeMap::new());
        assert_eq!(body.to_string(), concat!(
            r#"{"members":{"me":{"constants":{"system":{"xuid":"1","initialize":true}},"properties":{"system":{"active":true,"connection":"C","subscription":{"id":"S","changeTypes":["everything"]}}}}},"#,
            r#""properties":{"system":{"joinRestriction":"followed","readRestriction":"followed","closed":false},"#,
            r#""custom":{"BroadcastSetting":3,"CrossPlayDisabled":false,"Joinability":"joinable_by_friends","LanGame":false,"MaxMemberCount":10,"MemberCount":1,"OnlineCrossPlatformGame":true,"#,
            r#""SupportedConnections":[{"ConnectionType":7,"HostIpAddress":"","HostPort":0,"NetherNetId":9223372036854775807,"PmsgId":"PM"}],"#,
            r#""TitleId":0,"TransportLayer":2,"levelId":"level","hostName":"Mountainvalley","ownerId":"1","rakNetGUID":"","worldName":"Dedicated Server","worldType":"Survival","protocol":2259,"version":"1.26.70","isEditorWorld":false,"isHardcore":false,"nonces":{}}}}"#));
    }

    #[test]
    fn listing_handles_colors_arabic_and_empty_names() {
        let names = |level: &str, name: &str| {
            let l = Listing::from_status(&Status { level: level.into(), name: name.into(), ..status() }, "Bot");
            (l.host_name, l.world_name)
        };
        assert_eq!(names("§aعالم \"أبو\" ", "§"), ("عالم \"أبو\"".into(), "عالم \"أبو\"".into()));
        assert_eq!(names("", ""), ("Bot".into(), "Bot".into()));
        assert_eq!(names("§l§r", "World 🎮"), ("Bot".into(), "World 🎮".into()));
    }

    #[test]
    fn empty_and_full_servers_still_look_joinable() {
        let count = |players| {
            let l = Listing::from_status(&Status { players, ..status() }, "Bot");
            (l.players, l.max_players)
        };
        assert_eq!((count(0), count(10)), ((1, 10), (10, 11)));
    }

    #[test]
    fn world_type_follows_the_game_type() {
        let kind = |game_type| Listing::from_status(&Status { game_type, ..status() }, "Bot").world_type;
        assert_eq!([0, 1, 2, 9].map(kind), ["Survival", "Creative", "Adventure", "Survival"]);
    }

    #[test]
    fn nonces_follow_the_members() {
        let (mut nonces, mut n) = (BTreeMap::new(), 0);
        let mut make = || {
            n += 1;
            format!("n{n}")
        };
        let members = |other: &str| ["own".to_string(), other.to_string()];
        assert!(sync_nonces(&mut nonces, &members("A"), "own", &mut make));
        assert_eq!(nonces, BTreeMap::from([("A".to_string(), "n1".to_string())]));
        assert!(!sync_nonces(&mut nonces, &members("A"), "own", &mut make));
        assert!(sync_nonces(&mut nonces, &members("B"), "own", &mut make));
        assert_eq!(nonces, BTreeMap::from([("B".to_string(), "n2".to_string())]));
    }

    const SESSION: &str = "https://sessiondirectory.xboxlive.com/serviceconfigs/4fc10100-5f7a-4470-899b-280835760c07/sessionTemplates/MinecraftLobby/sessions/ID";
    const MEMBERS: &str = r#"{"members":{"0":{"constants":{"system":{"xuid":"5"}}},"1":{}}}"#;

    #[test]
    fn members_are_read_from_constants() {
        let http = FakeHttp::new(vec![("GET https://session", 200, MEMBERS), ("PUT https://session", 201, MEMBERS)]);
        assert_eq!(get_members(&http, "AUTH", "ID").unwrap(), ["5"]);
        assert_eq!(put_session(&http, "AUTH", "ID", &Json::Null).unwrap(), ["5"]);
        for request in http.requests() {
            assert_eq!(request.url, SESSION);
            let has = |name: &str, value: &str| request.headers.contains(&(name.to_string(), value.to_string()));
            assert!(has("Authorization", "AUTH") && has("x-xbl-contract-version", "107"));
        }
    }

    #[test]
    fn refused_session_update_is_an_error() {
        let http = FakeHttp::new(vec![("PUT ", 403, "")]);
        assert!(matches!(put_session(&http, "A", "ID", &Json::Null), Err(Error::Http { status: 403, .. })));
    }

    #[test]
    fn activity_points_at_the_session() {
        let http = FakeHttp::new(vec![("POST https://sessiondirectory.xboxlive.com/handles", 201, "{}")]);
        create_activity(&http, "A", "ID").unwrap();
        assert_eq!(
            http.requests()[0].body,
            br#"{"version":1,"type":"activity","sessionRef":{"scid":"4fc10100-5f7a-4470-899b-280835760c07","templateName":"MinecraftLobby","name":"ID"}}"#
        );
    }

    #[test]
    fn presence_interval_comes_from_the_header() {
        let http = FakeHttp::default();
        http.add("POST https://userpresence.xboxlive.com/users/xuid(7)/devices/current/titles/current", 200, "", &[("X-Heartbeat-After", "120")]);
        http.add("POST ", 200, "", &[]);
        http.add("POST ", 500, "", &[]);
        assert_eq!(set_presence(&http, "A", "7").unwrap(), 120);
        assert_eq!(set_presence(&http, "A", "7").unwrap(), 300);
        assert!(set_presence(&http, "A", "7").is_err());
        assert_eq!(http.requests()[0].body, br#"{"state":"active"}"#);
    }

    #[test]
    fn hidden_online_status_is_found() {
        let answer = |value: &str| format!(r#"{{"settings":[{{"setting":"Other","value":"Blocked"}},{{"setting":"SharePresence","value":"{value}"}}]}}"#);
        let http = FakeHttp::new(vec![("GET ", 200, &answer("Blocked")), ("GET ", 200, &answer("Everyone"))]);
        assert!(online_status_hidden(&http, "A").unwrap());
        assert!(!online_status_hidden(&http, "A").unwrap());
    }

    #[test]
    fn closing_sends_closed_true() {
        let http = FakeHttp::new(vec![("PUT ", 200, "{}")]);
        close_session(&http, "A", "ID", true).unwrap();
        close_session(&http, "A", "ID", false).unwrap();
        let system = r#""system":{"joinRestriction":"followed","readRestriction":"followed","closed":true}"#;
        let bodies: Vec<String> = http.requests().into_iter().map(|r| String::from_utf8(r.body).unwrap()).collect();
        assert_eq!(bodies[0], format!(r#"{{"properties":{{{system},"custom":{{"BroadcastSetting":1,"Joinability":"invite_only"}}}}}}"#));
        assert_eq!(bodies[1], format!(r#"{{"properties":{{{system}}}}}"#));
    }
}
