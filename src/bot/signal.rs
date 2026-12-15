//! Join messages between a player's console and the server.
//! Follows `HttpRelaySignaling.java` and `NetherNetConstants.parseSignal`.

use crate::codec::unb64;
use crate::json::Json;
use std::net::Ipv6Addr;
use std::time::{Duration, Instant};

/// Consoles send their addresses after the offer. The offer waits until they stop coming.
const QUIET: Duration = Duration::from_millis(500);
const LONGEST_WAIT: Duration = Duration::from_millis(3000);
const MAX_OFFERS: usize = 32;
const PER_SENDER: usize = 4;
const MAX_SDP: usize = 64 * 1024;

/// Error codes the game shows to the player.
pub const SERVER_UNREACHABLE: u8 = 1;
pub const SERVER_REFUSED: u8 = 6;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Signal {
    Offer { id: String, sdp: String },
    Candidate { id: String, line: String },
    Failed { id: String },
    Other,
}

/// `None` for a message without a usable id.
pub fn parse(raw: &str) -> Option<Signal> {
    let (kind, rest) = raw.split_once(' ')?;
    let (id, payload) = rest.split_once(' ').unwrap_or((rest, ""));
    if id.is_empty() || !id.bytes().all(|b| b.is_ascii_graphic()) {
        return None;
    }
    let (id, payload) = (id.to_string(), payload.to_string());
    Some(match kind {
        "CONNECTREQUEST" => Signal::Offer { id, sdp: payload },
        "CANDIDATEADD" => Signal::Candidate { id, line: payload },
        "CONNECTERROR" => Signal::Failed { id },
        _ => Signal::Other,
    })
}

/// An offer that is ready for the server.
#[derive(Clone)]
pub struct Offer {
    pub sender: String,
    pub id: String,
    pub sdp: String,
}

struct Waiting {
    offer: Offer,
    first: Instant,
    last: Instant,
}

impl Waiting {
    fn deadline(&self) -> Instant {
        (self.last + QUIET).min(self.first + LONGEST_WAIT)
    }
}

/// Offers that still collect addresses, oldest first.
#[derive(Default)]
pub struct Offers {
    waiting: Vec<Waiting>,
}

impl Offers {
    pub fn on_signal(&mut self, now: Instant, sender: &str, signal: Signal) {
        // Both must match, so one player cannot touch the join of another.
        let find = |id: &str| self.waiting.iter().position(|w| w.offer.sender == sender && w.offer.id == id);
        match signal {
            Signal::Offer { id, sdp } => {
                if let Some(old) = find(&id) {
                    self.waiting.remove(old);
                }
                if sdp.len() > MAX_SDP {
                    return;
                }
                // A sender with many offers loses its own oldest, never another sender's.
                let own = self.waiting.iter().filter(|w| w.offer.sender == sender).count();
                let oldest_own = self.waiting.iter().position(|w| w.offer.sender == sender);
                if own >= PER_SENDER && let Some(oldest) = oldest_own {
                    self.waiting.remove(oldest);
                } else if self.waiting.len() == MAX_OFFERS {
                    self.waiting.remove(0);
                }
                let sdp = format!("{}\r\n", sdp.trim_end());
                self.waiting.push(Waiting { offer: Offer { sender: sender.to_string(), id, sdp }, first: now, last: now });
            }
            Signal::Candidate { id, line } => {
                let Some(found) = find(&id) else { return };
                let waiting = &mut self.waiting[found];
                waiting.last = now;
                let line = line.trim();
                let line = line.strip_prefix("a=").unwrap_or(line);
                let fits = waiting.offer.sdp.len() + line.len() + 4 <= MAX_SDP;
                if !line.is_empty() && !line.contains(char::is_control) && fits {
                    waiting.offer.sdp.push_str(&format!("a={line}\r\n"));
                }
            }
            Signal::Failed { id } => {
                if let Some(found) = find(&id) {
                    self.waiting.remove(found);
                }
            }
            Signal::Other => {}
        }
    }

    /// Takes out the offers that have waited long enough.
    pub fn due(&mut self, now: Instant, allow_ipv6: bool) -> Vec<Offer> {
        let ready = self.waiting.extract_if(.., |w| w.deadline() <= now);
        ready
            .map(|w| Offer { sdp: if allow_ipv6 { w.offer.sdp } else { without_ipv6(&w.offer.sdp) }, ..w.offer })
            .collect()
    }

    pub fn next_deadline(&self) -> Option<Instant> {
        self.waiting.iter().map(Waiting::deadline).min()
    }
}

fn without_ipv6(sdp: &str) -> String {
    let is_ipv6 = |line: &str| {
        line.starts_with("a=candidate:") && line.split(' ').nth(4).is_some_and(|ip| ip.parse::<Ipv6Addr>().is_ok())
    };
    sdp.split_inclusive('\n').filter(|line| !is_ipv6(line)).collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Player {
    pub xuid: String,
    pub gamertag: String,
}

/// Who the offer says it is from. The server checks this, not the bot: use it for the log only.
pub fn claimed_player(sdp: &str) -> Option<Player> {
    let json = |text: Vec<u8>| Json::parse(&String::from_utf8(text).ok()?).ok();
    let identity = sdp.lines().find_map(|line| line.strip_prefix("a=identity:"))?;
    let outer = json(unb64(identity.split(' ').next()?).ok()?)?;
    let assertion = Json::parse(outer.get("assertion")?.str()?).ok()?;
    let claims = json(unb64(assertion.get("token")?.str()?.split('.').nth(1)?).ok()?)?;
    let (xuid, gamertag) = (claims.get("xid")?.str()?, claims.get("xname")?.str()?);
    let valid = !xuid.is_empty() && xuid.bytes().all(|b| b.is_ascii_digit()) && gamertag.chars().count() <= 32;
    valid.then(|| Player { xuid: xuid.to_string(), gamertag: gamertag.to_string() })
}

pub fn answer(id: &str, sdp: &str) -> String {
    format!("CONNECTRESPONSE {id} {sdp}")
}

pub fn error(id: &str, code: u8) -> String {
    format!("CONNECTERROR {id} {code}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codec::{b64, b64url};

    const SDP: &str = "v=0\r\n";

    fn offer(id: &str) -> Signal {
        Signal::Offer { id: id.into(), sdp: SDP.into() }
    }

    fn candidate(id: &str, line: &str) -> Signal {
        Signal::Candidate { id: id.into(), line: line.into() }
    }

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn parses_like_upstream() {
        assert_eq!(
            parse("CONNECTREQUEST 12345 v=0\r\na=b c"),
            Some(Signal::Offer { id: "12345".into(), sdp: "v=0\r\na=b c".into() })
        );
        assert_eq!(parse("CANDIDATEADD Zm9v-bar_baz.1"), Some(candidate("Zm9v-bar_baz.1", "")));
        assert_eq!(parse("CONNECTERROR 7"), Some(Signal::Failed { id: "7".into() }));
        assert_eq!(parse("CONNECTRESPONSE 18446744073709551615"), Some(Signal::Other));
        for bad in ["", "CONNECTREQUEST", "CONNECTREQUEST  v=0", "CONNECTREQUEST 12\n34 v=0", "CONNECTREQUEST 12\u{1b}[31m34 v=0", "CONNECTREQUEST 12\t34 v=0", "CONNECTREQUEST é v=0"] {
            assert_eq!(parse(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn relays_after_500ms_of_quiet() {
        let (mut o, t) = (Offers::default(), Instant::now());
        o.on_signal(t, "A", offer("1"));
        o.on_signal(t + ms(400), "A", candidate("1", "candidate:1"));
        assert_eq!(o.next_deadline(), Some(t + ms(900)));
        assert!(o.due(t + ms(899), false).is_empty());
        let due = o.due(t + ms(900), false);
        assert_eq!((due.len(), due[0].sender.as_str(), due[0].id.as_str()), (1, "A", "1"));
        assert!(o.due(t + ms(5000), false).is_empty() && o.next_deadline().is_none());
    }

    #[test]
    fn never_waits_past_3_seconds() {
        let (mut o, t) = (Offers::default(), Instant::now());
        o.on_signal(t, "A", offer("1"));
        for i in 1..=7 {
            o.on_signal(t + ms(400 * i), "A", candidate("1", "candidate:1"));
        }
        assert!(o.due(t + ms(2999), false).is_empty());
        assert_eq!(o.due(t + ms(3000), false).len(), 1);
    }

    #[test]
    fn completes_the_sdp() {
        let (v4, v6) = ("candidate:1 1 udp 1 10.0.0.2 5000 typ host", "a=candidate:2 1 udp 1 fe80::1 5000 typ host");
        let complete = |allow_ipv6| {
            let (mut o, t) = (Offers::default(), Instant::now());
            o.on_signal(t, "A", offer("1"));
            o.on_signal(t, "A", candidate("1", v4));
            o.on_signal(t, "A", candidate("1", v6));
            o.on_signal(t, "A", candidate("1", " "));
            o.on_signal(t, "A", candidate("1", "candidate:3\r\na=injected"));
            o.due(t + ms(500), allow_ipv6).remove(0).sdp
        };
        assert_eq!(complete(false), format!("v=0\r\na={v4}\r\n"));
        assert_eq!(complete(true), format!("v=0\r\na={v4}\r\n{v6}\r\n"));
    }

    #[test]
    fn second_offer_with_the_same_id_replaces_the_first() {
        let (mut o, t) = (Offers::default(), Instant::now());
        o.on_signal(t, "A", offer("1"));
        o.on_signal(t + ms(400), "A", Signal::Offer { id: "1".into(), sdp: "v=0\r\ns=new\r\n".into() });
        assert!(o.due(t + ms(600), false).is_empty());
        let due = o.due(t + ms(900), false);
        assert_eq!((due.len(), due[0].sdp.as_str()), (1, "v=0\r\ns=new\r\n"));
    }

    #[test]
    fn failed_signal_cancels_the_offer_of_the_same_player_only() {
        let (mut o, t) = (Offers::default(), Instant::now());
        o.on_signal(t, "A", offer("1"));
        o.on_signal(t, "B", Signal::Failed { id: "1".into() });
        o.on_signal(t, "B", candidate("1", "candidate:evil"));
        let due = o.due(t + ms(500), false);
        assert_eq!((due.len(), due[0].sdp.as_str()), (1, SDP));
        o.on_signal(t, "A", offer("2"));
        o.on_signal(t, "A", Signal::Failed { id: "2".into() });
        assert!(o.due(t + ms(5000), false).is_empty());
    }

    #[test]
    fn offer_flood_is_bounded() {
        let (mut o, t) = (Offers::default(), Instant::now());
        for i in 0..1000 {
            o.on_signal(t, "A", offer(&i.to_string()));
        }
        o.on_signal(t, "A", Signal::Offer { id: "huge".into(), sdp: "v".repeat(MAX_SDP + 1) });
        let due = o.due(t + ms(500), false);
        assert_eq!((due.len(), due.last().unwrap().id.as_str()), (4, "999"), "one sender keeps its newest 4");
        for i in 0..1000 {
            o.on_signal(t, &format!("S{i}"), offer("1"));
        }
        let due = o.due(t + ms(500), false);
        assert_eq!((due.len(), due.last().unwrap().sender.as_str()), (32, "S999"));
        o.on_signal(t, "A", offer("1"));
        for _ in 0..100_000 {
            o.on_signal(t, "A", candidate("1", "candidate:1"));
        }
        assert!(o.due(t + ms(500), false)[0].sdp.len() <= MAX_SDP);
    }

    #[test]
    fn reads_the_claimed_player() {
        let identity = |claims: &str| {
            let token = format!("h.{}.s", b64url(claims.as_bytes()));
            let assertion = crate::json::obj(vec![("token", crate::json::s(token))]).to_string();
            let outer = crate::json::obj(vec![("idp", crate::json::Json::Null), ("assertion", crate::json::s(assertion))]);
            format!("v=0\r\na=identity:{}\r\ns=-\r\n", b64(outer.to_string().as_bytes()))
        };
        let player = claimed_player(&identity(r#"{"xid":"2535","xname":"Steve Miner"}"#));
        assert_eq!(player, Some(Player { xuid: "2535".into(), gamertag: "Steve Miner".into() }));
        assert_eq!(claimed_player(&identity(r#"{"xid":"x) fake (1","xname":"A"}"#)), None);
        assert_eq!(claimed_player("v=0\r\na=identity:%%%\r\n"), None);
        assert_eq!(claimed_player("v=0\r\n"), None);
    }
}
