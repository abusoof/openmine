//! Every key of `server.properties` with its type, its section in the window, and whether it
//! applies at once. Kinds come from the "Allowed values" comments of BDS 1.26.70's own file.

use crate::error::{Error, Result};
use crate::server::properties::Properties;

/// What values a key takes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Bool,
    /// One of these, matched without case and written as listed.
    Choice(&'static [&'static str]),
    /// A whole number; `i64::MIN` and `i64::MAX` mean no bound.
    Int { min: i64, max: i64 },
    /// A number; `f64::MAX` means no upper bound.
    Number { min: f64, max: f64 },
    /// Any text without these characters.
    Text { no: &'static str },
    Port,
    /// A whole number from 1, or "unlimited".
    Limit,
    /// "Disabled", or a number from 0.0 to 1.0.
    Ratio,
}

/// Where a key shows in the Settings tab.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    Game,
    WhoCanJoin,
    Performance,
    Chat,
    Advanced,
}

impl Section {
    pub fn word(self) -> &'static str {
        match self {
            Section::Game => "game",
            Section::WhoCanJoin => "who_can_join",
            Section::Performance => "performance",
            Section::Chat => "chat",
            Section::Advanced => "advanced",
        }
    }
}

#[derive(Debug)]
pub struct Known {
    pub key: &'static str,
    pub label: &'static str,
    pub section: Section,
    pub kind: Kind,
    /// BDS's own value when the file does not set the key.
    pub default: &'static str,
    /// Applied at once with `changesetting`; every other key needs a restart.
    pub live: bool,
    /// Set by One Click 24 itself: the end of the sentence that says by what.
    pub managed: Option<&'static str>,
}

const ANY: i64 = i64::MAX;
const BOOL: Kind = Kind::Bool;
const fn int(min: i64, max: i64) -> Kind {
    Kind::Int { min, max }
}
const fn num(min: f64, max: f64) -> Kind {
    Kind::Number { min, max }
}
const TEXT: Kind = Kind::Text { no: "" };
const VALIDATION: Kind = Kind::Choice(&["disabled", "observe", "enforce"]);
const TUNNEL: Option<&str> = Some("is set by the tunnel.");

macro_rules! known {
    (@managed) => { None };
    (@managed $managed:expr) => { $managed };
    ($($key:literal, $label:literal, $section:ident, $kind:expr, $default:literal $(, live $live:literal)? $(, managed $managed:expr)?;)*) => {
        &[$(Known { key: $key, label: $label, section: Section::$section, kind: $kind, default: $default, live: false $(|| $live)?, managed: known!(@managed $($managed)?) },)*]
    };
}

/// Every key of BDS 1.26.70's `server.properties`, in its file's order.
pub const KNOWN: &[Known] = known! {
    "server-name", "Server name", WhoCanJoin, Kind::Text { no: ";" }, "Dedicated Server";
    "gamemode", "Game mode", Game, Kind::Choice(&["survival", "creative", "adventure"]), "survival";
    "force-gamemode", "Force the game mode", Game, BOOL, "false";
    "difficulty", "Difficulty", Game, Kind::Choice(&["peaceful", "easy", "normal", "hard"]), "easy", live true;
    "allow-cheats", "Cheats", Game, BOOL, "false", live true;
    "max-players", "Most players at once", WhoCanJoin, int(1, ANY), "10";
    "online-mode", "Xbox sign-in required", WhoCanJoin, BOOL, "true";
    "allow-list", "Only allowed players", WhoCanJoin, BOOL, "false";
    "server-port", "Port (IPv4)", Advanced, Kind::Port, "19132";
    "server-portv6", "Port (IPv6)", Advanced, Kind::Port, "19133";
    "server-ip", "Signaling address", Advanced, Kind::Text { no: " " }, "";
    "server-public-ip", "Public address", Advanced, TEXT, "", managed TUNNEL;
    "transport", "Transport", Advanced, Kind::Text { no: " " }, "";
    "server-udp-ports", "UDP ports", Advanced, TEXT, "", managed TUNNEL;
    "enable-lan-visibility", "Show on the LAN", WhoCanJoin, BOOL, "true";
    "view-distance", "View distance (chunks)", Performance, int(5, 96), "32";
    "tick-distance", "Tick distance (chunks)", Performance, int(4, 12), "4";
    "server-performance-warning-threshold-ms", "Slow tick warning (ms)", Performance, int(i64::MIN, ANY), "125";
    "server-performance-warning-cooldown-minutes", "Minutes between slow tick warnings", Performance, int(0, ANY), "2";
    "persistent-ticking-area-max-count", "Most saved ticking areas", Advanced, Kind::Limit, "10";
    "persistent-ticking-area-max-chunks", "Most chunks in a saved ticking area", Advanced, Kind::Limit, "100";
    "transient-ticking-area-max-chunks", "Most chunks in temporary ticking areas", Advanced, Kind::Limit, "300";
    "player-idle-timeout", "Kick idle players after (minutes, 0 = never)", WhoCanJoin, int(0, ANY), "30";
    "allow-player-joining", "Players can join", WhoCanJoin, BOOL, "true";
    "max-threads", "Most threads (0 = all)", Performance, int(0, ANY), "8";
    "level-name", "World folder", Advanced, TEXT, "Bedrock level", managed Some("changes when the world is renamed.");
    "level-seed", "Seed", Game, TEXT, "", managed Some("is only used when a world is made.");
    "default-player-permission-level", "Role of new players", Game, Kind::Choice(&["visitor", "member", "operator"]), "member";
    "texturepack-required", "Players must use the world's packs", Chat, BOOL, "false";
    "content-log-file-enabled", "Content log file", Advanced, BOOL, "false";
    "content-log-console-output-enabled", "Content log in the console", Advanced, BOOL, "false";
    "content-log-level", "Content log level", Advanced, Kind::Choice(&["error", "warning", "info", "verbose"]), "info";
    "compression-threshold", "Compress packets from (bytes)", Advanced, int(0, 65535), "1";
    "compression-algorithm", "Compression", Advanced, Kind::Choice(&["zlib", "snappy"]), "zlib";
    "server-authoritative-movement-strict", "Strict movement checks", Advanced, BOOL, "false";
    "server-authoritative-dismount-strict", "Strict dismount checks", Advanced, BOOL, "false";
    "server-authoritative-entity-interactions-strict", "Strict entity interaction checks", Advanced, BOOL, "false";
    "server-authoritative-entity-attack-request-validation", "Attack request checks", Advanced, VALIDATION, "disabled";
    "server-authoritative-entity-attack-range-validation", "Attack range checks", Advanced, VALIDATION, "disabled";
    "server-authoritative-entity-attack-range-tolerance", "Attack range tolerance (blocks)", Advanced, num(0.0, f64::MAX), "0.5";
    "player-position-acceptance-threshold", "Position tolerance", Advanced, num(0.0, f64::MAX), "0.5";
    "player-movement-action-direction-threshold", "Attack direction match (0 to 1)", Advanced, num(0.0, 1.0), "0.85";
    "server-authoritative-block-breaking-pick-range-scalar", "Block breaking reach", Advanced, num(0.0, f64::MAX), "1.5";
    "chat-restriction", "Chat", Chat, Kind::Choice(&["None", "Dropped", "Disabled"]), "None";
    "disable-player-interaction", "Players cannot interact with each other", Chat, BOOL, "false";
    "client-side-chunk-generation-enabled", "Players build far chunks", Advanced, BOOL, "true";
    "block-network-ids-are-hashes", "Hashed block ids", Advanced, BOOL, "true";
    "disable-persona", "No persona skins", Advanced, BOOL, "false";
    "disable-custom-skins", "No custom skins", Advanced, BOOL, "false";
    "server-build-radius-ratio", "Server-built share of the view", Advanced, Kind::Ratio, "Disabled";
    "allow-outbound-script-debugging", "Script debugger can connect out", Advanced, BOOL, "false";
    "allow-inbound-script-debugging", "Script debugger can listen", Advanced, BOOL, "false";
    "force-inbound-debug-port", "Script debugger port", Advanced, Kind::Port, "19144";
    "script-debugger-listen-address", "Script debugger address", Advanced, Kind::Text { no: " " }, "127.0.0.1";
    "script-debugger-auto-attach", "Script debugger at start", Advanced, Kind::Choice(&["disabled", "connect", "listen"]), "disabled";
};

pub fn known(key: &str) -> Option<&'static Known> {
    KNOWN.iter().find(|k| k.key == key)
}

fn invalid(text: String) -> Error {
    Error::Invalid(text)
}

/// The value to write for `key`, trimmed and spelled as BDS expects, or why it cannot be.
pub fn check_value(key: &str, value: &str) -> Result<String> {
    if value.contains(['\r', '\n']) {
        return Err(invalid("A setting cannot have a line break in it.".into()));
    }
    let value = value.trim();
    let Some(known) = known(key) else { return Ok(value.to_string()) };
    if let Some(by) = known.managed {
        return Err(invalid(format!("{key} {by}")));
    }
    let whole = |min: i64, max: i64| -> Result<String> {
        let bounds = match (min, max) {
            (i64::MIN, ANY) => String::new(),
            (min, ANY) => format!(" of at least {min}"),
            (min, max) => format!(" from {min} to {max}"),
        };
        match value.parse::<i64>() {
            Ok(n) if n >= min && n <= max => Ok(n.to_string()),
            _ => Err(invalid(format!("{key} must be a whole number{bounds}."))),
        }
    };
    let number = |min: f64, max: f64| -> Option<String> {
        value.parse::<f64>().ok().filter(|n| n.is_finite() && *n >= min && *n <= max).map(|_| value.to_string())
    };
    match known.kind {
        Kind::Bool => match value.to_ascii_lowercase().as_str() {
            v @ ("true" | "false") => Ok(v.to_string()),
            _ => Err(invalid(format!("{key} must be true or false."))),
        },
        Kind::Choice(choices) => choices
            .iter()
            .find(|c| c.eq_ignore_ascii_case(value))
            .map(|c| (*c).to_string())
            .ok_or_else(|| invalid(format!("{key} must be one of: {}.", choices.join(", ")))),
        Kind::Int { min, max } => whole(min, max),
        Kind::Number { min, max } => number(min, max).ok_or_else(|| {
            let bounds = if max == f64::MAX { format!("of at least {min}") } else { format!("from {min} to {max}") };
            invalid(format!("{key} must be a number {bounds}."))
        }),
        Kind::Text { no } => match no.chars().find(|c| value.contains(*c)) {
            Some(c) => Err(invalid(format!("{key} cannot have \"{c}\" in it."))),
            None => Ok(value.to_string()),
        },
        Kind::Port => whole(1, 65535).map_err(|_| invalid(format!("{key} must be a port from 1 to 65535."))),
        Kind::Limit if value.eq_ignore_ascii_case("unlimited") => Ok("unlimited".into()),
        Kind::Limit => whole(1, 2_147_483_647).map_err(|_| invalid(format!("{key} must be a whole number from 1 to 2147483647, or unlimited."))),
        Kind::Ratio if value.eq_ignore_ascii_case("disabled") => Ok("Disabled".into()),
        Kind::Ratio => number(0.0, 1.0).ok_or_else(|| invalid(format!("{key} must be Disabled or a number from 0.0 to 1.0."))),
    }
}

/// A key of one world's file, with what we know about it.
#[derive(Debug, Clone)]
pub struct Setting {
    pub key: String,
    pub value: String,
    pub known: Option<&'static Known>,
}

/// The section a setting shows in: its own, or Advanced for a key we do not know.
pub fn section_of(setting: &Setting) -> Section {
    setting.known.map_or(Section::Advanced, |k| k.section)
}

/// The file's keys in its order, then the known keys it does not set, with BDS's default.
pub fn settings_of(props: &Properties) -> Vec<Setting> {
    let mut found: Vec<Setting> = props.entries().into_iter().map(|(key, value)| Setting { known: known(&key), key, value }).collect();
    for k in KNOWN {
        if !found.iter().any(|s| s.key == k.key) {
            found.push(Setting { key: k.key.to_string(), value: k.default.to_string(), known: Some(k) });
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The keys of BDS 1.26.70's server.properties (the owner's file, including its
    /// commented-out keys), and the one the engine adds.
    const KEYS_1_26_70: [&str; 55] = [
        "server-name", "gamemode", "force-gamemode", "difficulty", "allow-cheats", "max-players", "online-mode", "allow-list",
        "server-port", "server-portv6", "server-ip", "server-public-ip", "transport", "server-udp-ports", "enable-lan-visibility",
        "view-distance", "tick-distance", "server-performance-warning-threshold-ms", "server-performance-warning-cooldown-minutes",
        "persistent-ticking-area-max-count", "persistent-ticking-area-max-chunks", "transient-ticking-area-max-chunks",
        "player-idle-timeout", "allow-player-joining", "max-threads", "level-name", "level-seed", "default-player-permission-level",
        "texturepack-required", "content-log-file-enabled", "content-log-console-output-enabled", "content-log-level",
        "compression-threshold", "compression-algorithm", "server-authoritative-movement-strict", "server-authoritative-dismount-strict",
        "server-authoritative-entity-interactions-strict", "server-authoritative-entity-attack-request-validation",
        "server-authoritative-entity-attack-range-validation", "server-authoritative-entity-attack-range-tolerance",
        "player-position-acceptance-threshold", "player-movement-action-direction-threshold",
        "server-authoritative-block-breaking-pick-range-scalar", "chat-restriction", "disable-player-interaction",
        "client-side-chunk-generation-enabled", "block-network-ids-are-hashes", "disable-persona", "disable-custom-skins",
        "server-build-radius-ratio", "allow-outbound-script-debugging", "allow-inbound-script-debugging", "force-inbound-debug-port",
        "script-debugger-listen-address", "script-debugger-auto-attach",
    ];

    #[test]
    fn every_key_of_the_owner_file_is_known() {
        for key in KEYS_1_26_70 {
            assert!(known(key).is_some(), "{key} is not known");
        }
        assert_eq!(KNOWN.len(), KEYS_1_26_70.len(), "no key is listed twice or made up");
        assert!(KNOWN.iter().all(|k| !k.label.is_empty()));
        let live: Vec<&str> = KNOWN.iter().filter(|k| k.live).map(|k| k.key).collect();
        assert_eq!(live, ["difficulty", "allow-cheats"]);
    }

    #[test]
    fn values_are_checked_by_type() {
        assert_eq!(check_value("view-distance", " 12 ").unwrap(), "12");
        assert_eq!(check_value("view-distance", "3").unwrap_err().to_string(), "view-distance must be a whole number from 5 to 96.");
        assert_eq!(check_value("max-players", "-1").unwrap_err().to_string(), "max-players must be a whole number of at least 1.");
        assert_eq!(check_value("difficulty", "Hard!").unwrap_err().to_string(), "difficulty must be one of: peaceful, easy, normal, hard.");
        assert_eq!(check_value("difficulty", "HARD").unwrap(), "hard");
        assert_eq!(check_value("chat-restriction", "dropped").unwrap(), "Dropped");
        assert_eq!(check_value("allow-cheats", "True").unwrap(), "true");
        assert_eq!(check_value("allow-cheats", "yes").unwrap_err().to_string(), "allow-cheats must be true or false.");
        assert_eq!(check_value("server-name", "My;Server").unwrap_err().to_string(), "server-name cannot have \";\" in it.");
        assert_eq!(check_value("server-name", "عالمي").unwrap(), "عالمي");
        assert_eq!(check_value("server-port", "70000").unwrap_err().to_string(), "server-port must be a port from 1 to 65535.");
        assert_eq!(check_value("player-movement-action-direction-threshold", "0.85").unwrap(), "0.85");
        assert_eq!(check_value("player-movement-action-direction-threshold", "1.5").unwrap_err().to_string(), "player-movement-action-direction-threshold must be a number from 0 to 1.");
        assert_eq!(check_value("persistent-ticking-area-max-count", "Unlimited").unwrap(), "unlimited");
        assert!(check_value("persistent-ticking-area-max-count", "0").is_err());
        assert_eq!(check_value("server-build-radius-ratio", "disabled").unwrap(), "Disabled");
        assert_eq!(check_value("server-build-radius-ratio", "0.5").unwrap(), "0.5");
        assert!(check_value("server-build-radius-ratio", "2").is_err());
        assert_eq!(check_value("server-public-ip", "1.2.3.4").unwrap_err().to_string(), "server-public-ip is set by the tunnel.");
        assert_eq!(check_value("level-name", "x").unwrap_err().to_string(), "level-name changes when the world is renamed.");
        assert_eq!(check_value("server-performance-warning-threshold-ms", "-5").unwrap(), "-5");
        assert_eq!(check_value("anything-new", "a\nb").unwrap_err().to_string(), "A setting cannot have a line break in it.");
        assert!(check_value("max-threads", "NaN").is_err() && check_value("player-position-acceptance-threshold", "inf").is_err());
    }

    #[test]
    fn unknown_keys_are_text_in_advanced() {
        let props = Properties::parse("future-thing=on\nview-distance=12\n");
        let found = settings_of(&props);
        let future = found.iter().find(|s| s.key == "future-thing").unwrap();
        assert!(future.known.is_none());
        assert_eq!(future.value, "on");
        assert_eq!(section_of(future), Section::Advanced);
        assert_eq!(check_value("future-thing", " anything ").unwrap(), "anything");
    }

    #[test]
    fn settings_keep_the_file_order() {
        let props = Properties::parse("# hi\nview-distance=12\nserver-name=Mine\n");
        let found = settings_of(&props);
        assert_eq!((found[0].key.as_str(), found[0].value.as_str()), ("view-distance", "12"));
        assert_eq!((found[1].key.as_str(), found[1].value.as_str()), ("server-name", "Mine"));
        assert_eq!(found.len(), KNOWN.len(), "the known keys the file lacks follow, with BDS's default");
        let idle = found.iter().find(|s| s.key == "player-idle-timeout").unwrap();
        assert_eq!(idle.value, "30");
    }
}
