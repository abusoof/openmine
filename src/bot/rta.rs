//! Xbox's real-time channel: it keeps the session alive and reports changes.

use crate::json::Json;

pub const URL: &str = "wss://rta.xboxlive.com/connect";

const SUBSCRIBED: i64 = 1;
const EVENT: i64 = 3;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RtaEvent {
    /// The session is bound to this id, and ends when the channel closes.
    ConnectionId(String),
    FriendRequest,
    SessionChanged,
    Other,
}

pub fn subscribe_connection() -> String {
    r#"[1,1,"https://sessiondirectory.xboxlive.com/connections/"]"#.into()
}

pub fn subscribe_friends(xuid: &str) -> String {
    format!(r#"[1,2,"https://social.xboxlive.com/users/xuid({xuid})/friends"]"#)
}

pub fn parse(text: &str) -> RtaEvent {
    let Ok(json) = Json::parse(text) else { return RtaEvent::Other };
    match json.at(0).and_then(Json::i64) {
        Some(SUBSCRIBED) => match json.path(&["4", "ConnectionId"]).and_then(Json::str) {
            Some(id) => RtaEvent::ConnectionId(id.to_string()),
            None => RtaEvent::Other,
        },
        Some(EVENT) => {
            let Some(data) = json.at(2) else { return RtaEvent::Other };
            if data.get("NotificationType").and_then(Json::str) == Some("IncomingFriendRequestCountChanged") {
                RtaEvent::FriendRequest
            } else if data.get("ncid").is_some() {
                RtaEvent::SessionChanged
            } else {
                RtaEvent::Other
            }
        }
        _ => RtaEvent::Other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rta_messages() {
        assert_eq!(parse(r#"[1,1,0,7,{"ConnectionId":"abc"}]"#), RtaEvent::ConnectionId("abc".into()));
        assert_eq!(parse(r#"[3,7,{"NotificationType":"IncomingFriendRequestCountChanged"}]"#), RtaEvent::FriendRequest);
        assert_eq!(parse(r#"[3,7,{"ncid":"x"}]"#), RtaEvent::SessionChanged);
        for other in ["[4]", "", "{}", "[]", "[3]", r#"[1,1,1001,""]"#, r#"[3,7,{"ConnectionId":"abc"}]"#] {
            assert_eq!(parse(other), RtaEvent::Other, "{other}");
        }
    }

    #[test]
    fn subscriptions() {
        assert_eq!(subscribe_connection(), r#"[1,1,"https://sessiondirectory.xboxlive.com/connections/"]"#);
        assert_eq!(subscribe_friends("25"), r#"[1,2,"https://social.xboxlive.com/users/xuid(25)/friends"]"#);
    }
}
