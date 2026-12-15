//! The JSON-RPC messages of Minecraft's signaling service. Follows `NetherNetXboxRpcSignaling.java`.

use crate::json::{Json, obj, s};

const TURN_AUTH: &str = "Signaling_TurnAuth_v1_0";
const PING: &str = "System_Ping_v1_0";
const PONG: &str = "System_Pong_v1_0";
const SEND: &str = "Signaling_SendClientMessage_v1_0";
const RECEIVE: &str = "Signaling_ReceiveMessage_v1_0";
const WEBRTC: &str = "Signaling_WebRtc_v1_0";
const DELIVERED: &str = "Signaling_DeliveryNotification_V1_0";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Incoming {
    Signal { from: String, raw: String },
    TurnAnswered,
    PingAnswered,
    /// The service no longer knows this login. Only a new connection helps.
    LoginExpired,
}

pub struct Rpc {
    make_uuid: Box<dyn FnMut() -> String + Send>,
    /// Ids of the last requests whose answers matter.
    turn: Option<String>,
    ping: Option<String>,
}

impl Rpc {
    pub fn new(make_uuid: Box<dyn FnMut() -> String + Send>) -> Rpc {
        Rpc { make_uuid, turn: None, ping: None }
    }

    pub fn uuid(&mut self) -> String {
        (self.make_uuid)()
    }

    pub fn turn_auth(&mut self) -> String {
        let (text, id) = self.request(TURN_AUTH, obj(vec![]));
        self.turn = Some(id);
        text
    }

    pub fn ping(&mut self) -> String {
        let (text, id) = self.request(PING, obj(vec![]));
        self.ping = Some(id);
        text
    }

    pub fn send_signal(&mut self, to: &str, nether_net_id: u64, raw: &str) -> String {
        let params = obj(vec![("netherNetId", s(nether_net_id.to_string())), ("message", s(raw))]);
        self.send_to(to, WEBRTC, params)
    }

    /// Returns the replies to send, and what the frame means. A frame that makes no sense gives nothing.
    pub fn on_text(&mut self, text: &str) -> (Vec<String>, Vec<Incoming>) {
        let (mut replies, mut incoming) = (Vec::new(), Vec::new());
        let Ok(json) = Json::parse(text) else { return (replies, incoming) };
        let id = json.get("id").filter(|id| **id != Json::Null);
        match json.get("method").and_then(Json::str) {
            Some(method @ (RECEIVE | PING | PONG)) => {
                if let Some(id) = id {
                    replies.push(obj(vec![("id", id.clone()), ("result", Json::Null), ("jsonrpc", s("2.0"))]).to_string());
                }
                if method == RECEIVE {
                    let messages = match json.get("params") {
                        Some(Json::Arr(items)) => &items[..],
                        Some(single) => std::slice::from_ref(single),
                        None => &[],
                    };
                    for message in messages {
                        self.receive(message, &mut replies, &mut incoming);
                    }
                }
            }
            Some(_) => {}
            None => {
                let is_answer = json.get("result").is_some() || json.get("error").is_some();
                // Also an error shows that the other side is alive.
                if is_answer && self.ping.take_if(|p| id.and_then(Json::str) == Some(p)).is_some() {
                    incoming.push(Incoming::PingAnswered);
                }
                if let Some(error) = json.get("error").filter(|e| **e != Json::Null) {
                    let unknown = error.get("message").and_then(Json::str).is_some_and(|m| m.contains("Player not registered"));
                    let expired = error.path(&["data", "Code"]).and_then(Json::str) == Some("MissingOrExpiredIdentity");
                    if unknown || expired {
                        incoming.push(Incoming::LoginExpired);
                    }
                } else if json.get("result").is_some() && self.turn.take_if(|t| id.and_then(Json::str) == Some(t)).is_some() {
                    incoming.push(Incoming::TurnAnswered);
                }
            }
        }
        (replies, incoming)
    }

    fn receive(&mut self, message: &Json, replies: &mut Vec<String>, incoming: &mut Vec<Incoming>) {
        let text = |key| message.get(key).and_then(Json::str);
        let (Some(from), Some(inner)) = (text("From"), text("Message")) else { return };
        let message_id = text("Id").map_or_else(|| self.uuid(), str::to_string);
        replies.push(self.send_to(from, DELIVERED, obj(vec![("messageId", s(message_id))])));
        let Ok(inner) = Json::parse(inner) else { return };
        if inner.get("method").and_then(Json::str) == Some(WEBRTC)
            && let Some(raw) = inner.path(&["params", "message"]).and_then(Json::str)
        {
            incoming.push(Incoming::Signal { from: from.to_string(), raw: raw.to_string() });
        }
    }

    fn send_to(&mut self, to: &str, method: &str, params: Json) -> String {
        let message = obj(vec![("params", params), ("jsonrpc", s("2.0")), ("method", s(method))]).to_string();
        let message_id = self.uuid();
        self.request(SEND, obj(vec![("toPlayerId", s(to)), ("messageId", s(message_id)), ("message", s(message))])).0
    }

    fn request(&mut self, method: &str, params: Json) -> (String, String) {
        let id = self.uuid();
        let text = obj(vec![("params", params), ("jsonrpc", s("2.0")), ("method", s(method)), ("id", s(&id))]).to_string();
        (text, id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::json::n;

    fn rpc() -> Rpc {
        let mut next = 0;
        Rpc::new(Box::new(move || {
            next += 1;
            format!("u{next}")
        }))
    }

    #[test]
    fn requests_have_the_upstream_shape() {
        let mut r = rpc();
        assert_eq!(r.turn_auth(), r#"{"params":{},"jsonrpc":"2.0","method":"Signaling_TurnAuth_v1_0","id":"u1"}"#);
        assert_eq!(r.ping(), r#"{"params":{},"jsonrpc":"2.0","method":"System_Ping_v1_0","id":"u2"}"#);
        let sent = Json::parse(&r.send_signal("P", 9_223_372_036_854_775_807, "CONNECTERROR 1 6")).unwrap();
        assert_eq!(sent.need_str(&["method"]).unwrap(), "Signaling_SendClientMessage_v1_0");
        assert_eq!(sent.need_str(&["params", "toPlayerId"]).unwrap(), "P");
        assert_eq!(
            sent.need_str(&["params", "message"]).unwrap(),
            r#"{"params":{"netherNetId":"9223372036854775807","message":"CONNECTERROR 1 6"},"jsonrpc":"2.0","method":"Signaling_WebRtc_v1_0"}"#
        );
        assert_ne!(sent.need_str(&["params", "messageId"]).unwrap(), sent.need_str(&["id"]).unwrap());
    }

    fn message(from: &str, id: &str, raw: &str) -> Json {
        let inner = obj(vec![("method", s("Signaling_WebRtc_v1_0")), ("params", obj(vec![("message", s(raw))]))]);
        obj(vec![("From", s(from)), ("Message", s(inner.to_string())), ("Id", s(id))])
    }

    #[test]
    fn received_batch_is_acknowledged_and_delivered() {
        let batch = Json::Arr(vec![message("A", "m1", "CONNECTERROR 1 1"), message("B", "m2", "CONNECTERROR 2 1")]);
        let text = obj(vec![("method", s("Signaling_ReceiveMessage_v1_0")), ("id", s("r")), ("params", batch)]).to_string();
        let (replies, incoming) = rpc().on_text(&text);
        assert_eq!(replies.len(), 3);
        assert_eq!(replies[0], r#"{"id":"r","result":null,"jsonrpc":"2.0"}"#);
        let note = Json::parse(&replies[2]).unwrap();
        assert_eq!(note.need_str(&["params", "toPlayerId"]).unwrap(), "B");
        assert_eq!(
            note.need_str(&["params", "message"]).unwrap(),
            r#"{"params":{"messageId":"m2"},"jsonrpc":"2.0","method":"Signaling_DeliveryNotification_V1_0"}"#
        );
        assert_eq!(
            incoming,
            [
                Incoming::Signal { from: "A".into(), raw: "CONNECTERROR 1 1".into() },
                Incoming::Signal { from: "B".into(), raw: "CONNECTERROR 2 1".into() }
            ]
        );
    }

    #[test]
    fn single_message_and_server_ping_are_answered() {
        let single = obj(vec![("method", s("Signaling_ReceiveMessage_v1_0")), ("id", n(5)), ("params", message("A", "m", "X 1"))]);
        let (replies, incoming) = rpc().on_text(&single.to_string());
        assert_eq!((replies.len(), incoming.len()), (2, 1));
        assert!(replies[0].starts_with(r#"{"id":5,"#));
        for method in ["System_Ping_v1_0", "System_Pong_v1_0"] {
            let (replies, incoming) = rpc().on_text(&format!(r#"{{"method":"{method}","id":"p"}}"#));
            assert_eq!(replies, [r#"{"id":"p","result":null,"jsonrpc":"2.0"}"#]);
            assert!(incoming.is_empty());
        }
    }

    #[test]
    fn a_delivery_note_is_not_a_signal() {
        let inner = r#"{"params":{"messageId":"x"},"jsonrpc":"2.0","method":"Signaling_DeliveryNotification_V1_0"}"#;
        let msg = obj(vec![("From", s("A")), ("Message", s(inner)), ("Id", s("m"))]);
        let text = obj(vec![("method", s("Signaling_ReceiveMessage_v1_0")), ("params", msg)]).to_string();
        assert!(rpc().on_text(&text).1.is_empty());
    }

    #[test]
    fn answers_are_matched_to_requests() {
        let mut r = rpc();
        r.turn_auth();
        r.ping();
        assert_eq!(r.on_text(r#"{"id":"u2","result":{}}"#).1, [Incoming::PingAnswered]);
        assert_eq!(r.on_text(r#"{"id":"u2","result":{}}"#).1, []);
        assert_eq!(r.on_text(r#"{"id":"u1","result":{"TurnAuthServers":[]}}"#).1, [Incoming::TurnAnswered]);
        assert_eq!(r.on_text(r#"{"id":"other","result":{}}"#).1, []);
        r.ping();
        assert_eq!(r.on_text(r#"{"id":"u3","error":{"message":"busy"}}"#).1, [Incoming::PingAnswered]);
    }

    #[test]
    fn expired_identity_is_reported() {
        for error in [r#"{"message":"Player not registered."}"#, r#"{"message":"x","data":{"Code":"MissingOrExpiredIdentity"}}"#] {
            let (replies, incoming) = rpc().on_text(&format!(r#"{{"id":"u1","error":{error}}}"#));
            assert_eq!((replies.len(), incoming), (0, vec![Incoming::LoginExpired]));
        }
    }

    #[test]
    fn junk_frames_do_nothing() {
        let no_from = r#"{"method":"Signaling_ReceiveMessage_v1_0","params":[{"Message":"{}"},5,null]}"#;
        for text in ["", "[]", "{}", "5", no_from, r#"{"method":5}"#, r#"{"error":5}"#] {
            assert_eq!(rpc().on_text(text), (vec![], vec![]), "{text}");
        }
    }
}
