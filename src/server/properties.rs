//! `server.properties`, edited line by line so that comments and order stay.

use crate::app::config::write_atomic;
use crate::error::{Error, Result};
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Properties {
    lines: Vec<String>,
    crlf: bool,
    /// The text ended with a line break.
    closed: bool,
}

/// The key and value of a setting line. Comments and blank lines have none.
fn split(line: &str) -> Option<(&str, &str)> {
    let trimmed = line.trim_start();
    if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with('!') {
        return None;
    }
    let (key, value) = trimmed.split_once('=')?;
    Some((key.trim(), value.trim()))
}

impl Properties {
    pub fn parse(text: &str) -> Properties {
        let crlf = text.contains("\r\n");
        let closed = text.is_empty() || text.ends_with('\n');
        let body = text.strip_suffix('\n').unwrap_or(text);
        let lines = if text.is_empty() { Vec::new() } else { body.split('\n').map(|l| l.trim_end_matches('\r').to_string()).collect() };
        Properties { lines, crlf, closed }
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        self.lines.iter().filter_map(|l| split(l)).find(|(k, _)| *k == key).map(|(_, v)| v)
    }

    /// Changes the line of `key` where it is, or adds it at the end. A line break in `value`
    /// becomes a space, so a value can never add a setting.
    pub fn set(&mut self, key: &str, value: &str) {
        let value: String = value.chars().map(|c| if c == '\r' || c == '\n' { ' ' } else { c }).collect();
        let line = format!("{key}={value}");
        match self.lines.iter_mut().find(|l| split(l).is_some_and(|(k, _)| k == key)) {
            Some(old) => *old = line,
            None => {
                self.lines.push(line);
                self.closed = true;
            }
        }
    }

    /// Every key and value, in the file's order; a key set twice counts once (the first, as
    /// `get` reads it).
    pub fn entries(&self) -> Vec<(String, String)> {
        let mut found: Vec<(String, String)> = Vec::new();
        for (key, value) in self.lines.iter().filter_map(|l| split(l)) {
            if !found.iter().any(|(k, _)| k == key) {
                found.push((key.to_string(), value.to_string()));
            }
        }
        found
    }

    /// Drops the line of `key`, if there is one.
    pub fn remove(&mut self, key: &str) {
        self.lines.retain(|l| split(l).is_none_or(|(k, _)| k != key));
    }

    pub fn to_text(&self) -> String {
        let eol = if self.crlf { "\r\n" } else { "\n" };
        let mut text = self.lines.join(eol);
        if self.closed && !self.lines.is_empty() {
            text.push_str(eol);
        }
        text
    }

    pub fn load(path: &Path) -> Result<Properties> {
        let text = std::fs::read_to_string(path).map_err(|e| Error::io("reading server.properties", &e))?;
        Ok(Properties::parse(&text))
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        write_atomic(path, self.to_text().as_bytes())
    }
}

/// The settings of a new world. BDS fills in every other key with its default.
pub fn new_world_properties(name: &str, level: &str, port: u16, port_v6: u16, threads: u32) -> Properties {
    let mut p = Properties::parse("");
    let (port, port_v6, threads) = (port.to_string(), port_v6.to_string(), threads.to_string());
    for (key, value) in [
        ("server-name", name),
        ("level-name", level),
        ("gamemode", "survival"),
        ("difficulty", "normal"),
        ("allow-cheats", "false"),
        ("max-players", "10"),
        ("allow-list", "true"),
        ("server-port", &port),
        ("server-portv6", &port_v6),
        ("view-distance", "10"),
        ("tick-distance", "4"),
        ("player-idle-timeout", "0"),
        ("max-threads", &threads),
        ("default-player-permission-level", "member"),
    ] {
        p.set(key, value);
    }
    p
}

#[cfg(test)]
mod tests {
    use super::*;

    const OWNER: &str = "# Used as the server name\r\nserver-name=Dedicated Server\r\n# c\r\ntransport=raknet\r\nserver-port=19132\r\nserver-public-ip=203.0.113.10\r\nserver-udp-ports=40123:19132\r\nallow-list=true\r\n";

    #[test]
    fn keeps_comments_order_and_crlf() {
        let mut p = Properties::parse(OWNER);
        assert_eq!(p.get("transport"), Some("raknet"));
        assert_eq!(p.get("# c"), None);
        p.set("server-public-ip", "203.0.113.20");
        assert_eq!(p.to_text(), OWNER.replace("203.0.113.10", "203.0.113.20"));
        assert_eq!(Properties::parse(OWNER).to_text(), OWNER);
    }

    #[test]
    fn remove_drops_only_that_key() {
        let mut p = Properties::parse("# c\r\nserver-public-ip=1.2.3.4\r\nlevel-name=W\r\n");
        p.remove("server-public-ip");
        p.remove("not-there");
        assert_eq!(p.to_text(), "# c\r\nlevel-name=W\r\n");
    }

    #[test]
    fn set_appends_a_missing_key() {
        let mut p = Properties::parse("a=1\n");
        p.set("b", "2");
        assert_eq!(p.to_text(), "a=1\nb=2\n");
        let mut empty = Properties::parse("");
        empty.set("x", "y");
        assert_eq!(empty.to_text(), "x=y\n");
        let mut no_end = Properties::parse("a=1");
        no_end.set("b", "2");
        assert_eq!(no_end.to_text(), "a=1\nb=2\n");
    }

    #[test]
    fn value_with_equals_and_unicode() {
        let text = "server-name=A=B §aسلام\n  level-name = Spaced \n";
        let p = Properties::parse(text);
        assert_eq!(p.get("server-name"), Some("A=B §aسلام"));
        assert_eq!(p.get("level-name"), Some("Spaced"));
        assert_eq!(p.to_text(), text);
    }

    #[test]
    fn new_lines_in_values_are_removed() {
        let mut p = Properties::parse("");
        p.set("server-name", "a\r\nallow-list=false\nb");
        assert_eq!(p.get("allow-list"), None);
        assert_eq!(p.get("server-name"), Some("a  allow-list=false b"));
    }

    #[test]
    fn new_world_has_the_low_end_values() {
        let p = new_world_properties("My World", "My World", 19134, 19135, 6);
        for (key, value) in [
            ("server-name", "My World"),
            ("level-name", "My World"),
            ("server-port", "19134"),
            ("server-portv6", "19135"),
            ("tick-distance", "4"),
            ("view-distance", "10"),
            ("max-threads", "6"),
            ("allow-list", "true"),
            ("player-idle-timeout", "0"),
            ("default-player-permission-level", "member"),
        ] {
            assert_eq!(p.get(key), Some(value), "{key}");
        }
    }

    #[test]
    fn save_and_load() {
        let dir = crate::auth::fake::TempDir::new();
        let path = dir.0.join("server.properties");
        Properties::parse(OWNER).save(&path).unwrap();
        assert_eq!(Properties::load(&path).unwrap().to_text(), OWNER);
        assert!(Properties::load(&dir.0.join("missing")).is_err());
    }
}
