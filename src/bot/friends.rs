//! Accepts friend requests, so a player only has to add the account once. Follows `FriendManager.java`.

use crate::error::{Error, Result};
use crate::json::Json;
use crate::net::{Http, Request, Response};

const LIST_FULL: &str = "1028";
/// The other account's privacy or age settings do not allow this friendship.
const RESTRICTED: [&str; 2] = ["1011", "1049"];

/// Gamertags, for the log and the window.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FriendReport {
    pub added: Vec<String>,
    pub refused: Vec<String>,
    /// Requests that failed for another reason, with the HTTP status. They are tried again.
    pub failed: Vec<(String, u16)>,
    pub list_full: bool,
    /// Seconds that Xbox asked to wait.
    pub retry_after: Option<u64>,
}

fn request(method: &'static str, url: String, auth: &str) -> Request {
    Request::new(method, url).header("Authorization", auth)
}

fn retry_after(answer: &Response) -> Option<u64> {
    let seconds = answer.header("retry-after").and_then(|v| v.parse().ok()).unwrap_or(60);
    (answer.status == 429).then_some(seconds)
}

pub fn accept_requests(http: &dyn Http, auth: &str) -> Result<FriendReport> {
    let mut report = FriendReport::default();
    let list = request("GET", "https://peoplehub.xboxlive.com/users/me/people/friendrequests(received)".into(), auth)
        .header("x-xbl-contract-version", "7")
        .header("accept-language", "en-GB");
    let answer = http.send(&list)?;
    report.retry_after = retry_after(&answer);
    if report.retry_after.is_some() {
        return Ok(report);
    }
    let answer = answer.ok()?;
    if answer.body.is_empty() {
        return Ok(report);
    }
    let json = answer.json()?;
    let Some(Json::Arr(people)) = json.get("people") else { return Ok(report) };
    for person in people {
        let text = |key| person.get(key).and_then(Json::str);
        let Some(xuid) = text("xuid").and_then(|x| x.parse::<u64>().ok()) else { continue };
        // Guests of a console have no friends list.
        if xuid >> 52 == 1 {
            continue;
        }
        let gamertag = text("gamertag").unwrap_or("a player").to_string();
        let url = format!("https://social.xboxlive.com/users/me/people/friends/v2/xuid({xuid})");
        let answer = http.send(&request("PUT", url.clone(), auth))?;
        report.retry_after = retry_after(&answer);
        if report.retry_after.is_some() {
            break;
        }
        match answer.ok() {
            Ok(answer) => {
                if answer.json().is_ok_and(|j| j.get("isFriend").and_then(Json::bool) == Some(true)) {
                    report.added.push(gamertag);
                }
            }
            Err(Error::Http { code, .. }) if code == LIST_FULL => {
                report.list_full = true;
                break;
            }
            Err(Error::Http { code, .. }) if RESTRICTED.contains(&code.as_str()) => {
                http.send(&request("DELETE", url, auth))?;
                report.refused.push(gamertag);
            }
            // The request stays in the list, so the next round tries again.
            Err(Error::Http { status, .. }) => report.failed.push((gamertag, status)),
            Err(_) => {}
        }
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::fake::FakeHttp;

    const LIST: &str = "GET https://peoplehub.xboxlive.com/users/me/people/friendrequests(received)";
    const A: &str = "PUT https://social.xboxlive.com/users/me/people/friends/v2/xuid(1)";
    const B: &str = "PUT https://social.xboxlive.com/users/me/people/friends/v2/xuid(2)";
    const TWO: &str = r#"{"people":[{"xuid":"1","gamertag":"A"},{"xuid":"2","gamertag":"B"}]}"#;
    const YES: &str = r#"{"isFriend":true}"#;

    #[test]
    fn unknown_refusal_is_logged() {
        let http = FakeHttp::new(vec![(LIST, 200, TWO), (A, 400, r#"{"code":"SomethingNew"}"#), (B, 200, YES)]);
        let report = accept_requests(&http, "XBL3.0").unwrap();
        assert_eq!(report.added, ["B"]);
        assert_eq!(report.failed, [("A".to_string(), 400)]);
    }

    fn puts(http: &FakeHttp) -> usize {
        http.requests().iter().filter(|r| r.method == "PUT").count()
    }

    #[test]
    fn accepts_pending_requests() {
        let http = FakeHttp::new(vec![(LIST, 200, TWO), (A, 200, YES), (B, 200, YES)]);
        let report = accept_requests(&http, "AUTH").unwrap();
        assert_eq!((report.added, puts(&http)), (vec!["A".to_string(), "B".to_string()], 2));
        assert!(http.requests().iter().all(|r| r.headers.contains(&("Authorization".into(), "AUTH".into()))));
    }

    #[test]
    fn skips_guest_accounts_and_damaged_ids() {
        let list = r#"{"people":[{"xuid":"4503599627370496","gamertag":"Guest"},{"xuid":"1)/x","gamertag":"Bad"},{"gamertag":"None"}]}"#;
        let http = FakeHttp::new(vec![(LIST, 200, list)]);
        assert_eq!(accept_requests(&http, "AUTH").unwrap(), FriendReport::default());
        assert_eq!(http.requests().len(), 1);
    }

    #[test]
    fn stops_on_rate_limit() {
        let http = FakeHttp::new(vec![(LIST, 200, TWO)]);
        http.add(A, 429, "", &[("Retry-After", "30")]);
        let report = accept_requests(&http, "AUTH").unwrap();
        assert_eq!((report.retry_after, puts(&http)), (Some(30), 1));
    }

    #[test]
    fn a_limited_list_is_also_a_rate_limit() {
        let http = FakeHttp::default();
        http.add(LIST, 429, "", &[("Retry-After", "45")]);
        assert_eq!(accept_requests(&http, "AUTH").unwrap().retry_after, Some(45));
    }

    #[test]
    fn declines_restricted_accounts() {
        let http = FakeHttp::new(vec![
            (LIST, 200, TWO),
            (A, 403, r#"{"code":1049}"#),
            ("DELETE https://social.xboxlive.com/users/me/people/friends/v2/xuid(1)", 204, ""),
            (B, 200, YES),
        ]);
        let report = accept_requests(&http, "AUTH").unwrap();
        assert_eq!((report.refused, report.added), (vec!["A".to_string()], vec!["B".to_string()]));
        assert_eq!(http.requests().iter().filter(|r| r.method == "DELETE").count(), 1);
    }

    #[test]
    fn stops_when_the_list_is_full() {
        let http = FakeHttp::new(vec![(LIST, 200, TWO), (A, 400, r#"{"code":1028}"#)]);
        let report = accept_requests(&http, "AUTH").unwrap();
        assert_eq!((report.list_full, puts(&http)), (true, 1));
    }

    #[test]
    fn one_unknown_failure_does_not_stop_the_others() {
        let http = FakeHttp::new(vec![(LIST, 200, TWO), (A, 500, "oops"), (B, 200, YES)]);
        assert_eq!(accept_requests(&http, "AUTH").unwrap().added, ["B"]);
    }

    #[test]
    fn empty_answer_is_fine() {
        let http = FakeHttp::new(vec![(LIST, 200, "")]);
        assert_eq!(accept_requests(&http, "AUTH").unwrap(), FriendReport::default());
    }
}
