//! What the Bedrock server says on stdout, as events.

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Line {
    Started,
    Version(String),
    Connected { name: String, xuid: String },
    Disconnected { name: String, xuid: String },
    /// The port, or 0 when the line does not name one.
    PortInUse(u16),
    /// After `save query`: the next line lists the files.
    SaveReady,
    /// `world/db/000005.ldb:1234, world/level.dat:3082`: each file and the length to copy.
    SaveFiles(Vec<(String, u64)>),
    Stopped,
    Other,
}

pub fn parse_line(line: &str) -> Line {
    let text = line.trim_end_matches(['\r', '\n']);
    let text = match text.strip_prefix('[').and_then(|t| t.split_once("] ")) {
        Some((_, rest)) => rest,
        None => text,
    };
    if text == "Server started." {
        return Line::Started;
    }
    if text == "Quit correctly" {
        return Line::Stopped;
    }
    if text.starts_with("Data saved. Files are now ready to be copied") {
        return Line::SaveReady;
    }
    if let Some(version) = text.strip_prefix("Version: ") {
        return Line::Version(version.trim().to_string());
    }
    if let Some(rest) = text.strip_prefix("Player connected: ") {
        return player(rest).map_or(Line::Other, |(name, xuid)| Line::Connected { name, xuid });
    }
    if let Some(rest) = text.strip_prefix("Player disconnected: ") {
        return player(rest).map_or(Line::Other, |(name, xuid)| Line::Disconnected { name, xuid });
    }
    let lower = text.to_lowercase();
    let words: Vec<&str> = lower.split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| !w.is_empty()).collect();
    let in_use = words.windows(2).any(|pair| pair == ["in", "use"]);
    if lower.contains("port occupied") || (words.contains(&"port") && in_use) {
        let port = text.split(|c: char| !c.is_ascii_digit()).find_map(|n| n.parse::<u16>().ok().filter(|p| *p > 0));
        return Line::PortInUse(port.unwrap_or(0));
    }
    files(text).map_or(Line::Other, Line::SaveFiles)
}

/// `Steve Miner, xuid: 2533274800000001[, pfid: ...]`. Only plain gamertags and numeric xuids pass.
fn player(rest: &str) -> Option<(String, String)> {
    let (name, rest) = rest.split_once(", xuid: ")?;
    let xuid = rest.split(',').next()?.trim();
    let name_ok = (1..=16).contains(&name.len()) && name.chars().all(|c| c.is_ascii_alphanumeric() || c == ' ');
    let xuid_ok = !xuid.is_empty() && xuid.len() <= 20 && xuid.chars().all(|c| c.is_ascii_digit());
    (name_ok && xuid_ok).then(|| (name.to_string(), xuid.to_string()))
}

fn files(text: &str) -> Option<Vec<(String, u64)>> {
    text.split(", ")
        .map(|part| {
            let (name, length) = part.rsplit_once(':')?;
            (name.contains('/') && !name.is_empty()).then_some(())?;
            Some((name.to_string(), length.parse().ok()?))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(text: &str) -> String {
        text.to_string()
    }

    #[test]
    fn reads_every_known_line() {
        for prefix in ["", "[2026-12-15 03:37:10:123 INFO] "] {
            let p = |text: &str| parse_line(&format!("{prefix}{text}"));
            assert_eq!(p("Server started."), Line::Started);
            assert_eq!(p("Version: 1.26.70.3"), Line::Version(s("1.26.70.3")));
            assert_eq!(p("Player connected: Steve Miner, xuid: 2533274800000001"), Line::Connected { name: s("Steve Miner"), xuid: s("2533274800000001") });
            assert_eq!(p("Player disconnected: Steve Miner, xuid: 2533274800000001, pfid: 1a2b3c"), Line::Disconnected { name: s("Steve Miner"), xuid: s("2533274800000001") });
            assert_eq!(p("Data saved. Files are now ready to be copied."), Line::SaveReady);
            assert_eq!(p("Quit correctly"), Line::Stopped);
            assert_eq!(p("Network port occupied, can't start server."), Line::PortInUse(0));
            assert_eq!(p("Port 19132 is in use by another program"), Line::PortInUse(19132));
            assert_eq!(p("Level Name: Mountainvalley"), Line::Other);
            assert_eq!(p("[Scripting] report: slot in use"), Line::Other, "report is not port");
            assert_eq!(p("Teleport support is in use"), Line::Other);
        }
        assert_eq!(parse_line("Mountainvalley/db/000005.ldb:1234, Mountainvalley/level.dat:3082"), Line::SaveFiles(vec![(s("Mountainvalley/db/000005.ldb"), 1234), (s("Mountainvalley/level.dat"), 3082)]));
        assert_eq!(parse_line(""), Line::Other);
    }

    #[test]
    fn file_list_with_spaces_and_arabic_names() {
        assert_eq!(parse_line("My World/db/a b.ldb:12, عالم/level.dat:3"), Line::SaveFiles(vec![(s("My World/db/a b.ldb"), 12), (s("عالم/level.dat"), 3)]));
        assert_eq!(parse_line("Time: 12, Day: 3"), Line::Other, "no folder, so not a file list");
    }

    #[test]
    fn strange_player_names_are_other() {
        for line in [
            "Player connected: A (123), xuid: 9",
            "Player connected: \u{202e}Abu, xuid: 9",
            "Player connected: Abu, xuid: 9x",
            "Player connected: , xuid: 9",
            "Player connected: Seventeen letters, xuid: 9",
        ] {
            assert_eq!(parse_line(line), Line::Other, "{line}");
        }
    }
}
