//! Xbox's real-time channel: it keeps the session alive and reports changes.

use crate::json::Json;

pub const URL: &str = "wss://rta.xboxlive.com/connect";

const SUBSCRIBED: i64 = 1;
const UNSUBSCRIBED: i64 = 2;
const EVENT: i64 = 3;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RtaEvent {
    /// The session is bound to this id, and ends when the channel closes.
    ConnectionId(String),
    FriendRequest,
    SessionChanged,
    /// Xbox answered request `seq`. `sub` is the new subscription, when one was made.
    Answered { seq: i64, sub: Option<i64> },
    Other,
}

pub fn subscribe_connection() -> String {
    r#"[1,1,"https://sessiondirectory.xboxlive.com/connections/"]"#.into()
}

pub fn subscribe_friends(xuid: &str) -> String {
    format!(r#"[1,2,"https://social.xboxlive.com/users/xuid({xuid})/friends"]"#)
}

/// Asks for the friends again under a new number, only to learn that the channel still answers.
pub fn probe(seq: i64, xuid: &str) -> String {
    format!(r#"[1,{seq},"https://social.xboxlive.com/users/xuid({xuid})/friends"]"#)
}

pub fn unsubscribe(seq: i64, sub: i64) -> String {
    format!("[{UNSUBSCRIBED},{seq},{sub}]")
}

pub fn parse(text: &str) -> RtaEvent {
    let Ok(json) = Json::parse(text) else { return RtaEvent::Other };
    match json.at(0).and_then(Json::i64) {
        Some(SUBSCRIBED) => match json.path(&["4", "ConnectionId"]).and_then(Json::str) {
            Some(id) => RtaEvent::ConnectionId(id.to_string()),
            None => match json.at(1).and_then(Json::i64) {
                Some(seq) => {
                    let ok = json.at(2).and_then(Json::i64) == Some(0);
                    RtaEvent::Answered { seq, sub: json.at(3).and_then(Json::i64).filter(|_| ok) }
                }
                None => RtaEvent::Other,
            },
        },
        Some(UNSUBSCRIBED) => match json.at(1).and_then(Json::i64) {
            Some(seq) => RtaEvent::Answered { seq, sub: None },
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
        for other in ["[4]", "", "{}", "[]", "[3]", r#"[3,7,{"ConnectionId":"abc"}]"#] {
            assert_eq!(parse(other), RtaEvent::Other, "{other}");
        }
    }

    #[test]
    fn subscriptions() {
        assert_eq!(subscribe_connection(), r#"[1,1,"https://sessiondirectory.xboxlive.com/connections/"]"#);
        assert_eq!(subscribe_friends("25"), r#"[1,2,"https://social.xboxlive.com/users/xuid(25)/friends"]"#);
    }
}
