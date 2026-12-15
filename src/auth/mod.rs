//! Sign-in: Microsoft, then Xbox, then Minecraft. The requests follow RaphiMC/MinecraftAuth.

mod minecraft;
mod msa;
mod store;
mod xbl;

pub use minecraft::MinecraftToken;
pub use msa::{DeviceCode, request_code, wait_for_code};
pub use store::SavedLogin;
pub use xbl::{FoundPlayer, Profile, signature_payload};

use crate::codec::{http_date_to_unix, now_ms};
use crate::error::{Error, Result};
use crate::log;
use crate::net::{Http, Request};
use crate::win::crypto::DeviceKey;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Instant;

/// A token is renewed when less than this is left.
const MARGIN_MS: i64 = 5 * 60 * 1000;

/// Milliseconds from any fixed start.
type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

#[derive(Clone)]
struct Token {
    value: String,
    /// Unix milliseconds.
    expires: i64,
}

fn fresh(token: &Option<Token>, now: i64) -> Option<String> {
    token.as_ref().filter(|t| t.expires - now > MARGIN_MS).map(|t| t.value.clone())
}

/// One signed-in account. Tokens are fetched when they are needed and renewed before they expire.
pub struct Auth {
    http: Arc<dyn Http>,
    key: DeviceKey,
    dir: PathBuf,
    clock: Clock,
    state: Mutex<State>,
}

struct State {
    login: SavedLogin,
    /// The newest refresh token is not on the disk yet.
    unsaved: bool,
    /// Real time minus `clock`, learned from a Microsoft server once.
    offset: Option<i64>,
    access: Option<Token>,
    device: Option<Token>,
    device_generation: u64,
    user: Option<Token>,
    title: Option<Token>,
    xbox: Option<Token>,
    ticket: Option<Token>,
    minecraft: Option<(String, MinecraftToken, i64)>,
}

/// Never jumps when somebody changes the time of this computer.
fn steady_ms() -> i64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_millis() as i64
}

impl Auth {
    pub fn new(http: Arc<dyn Http>, login: SavedLogin, dir: PathBuf) -> Result<Auth> {
        Auth::with_clock(http, login, dir, Arc::new(steady_ms))
    }

    fn with_clock(http: Arc<dyn Http>, login: SavedLogin, dir: PathBuf, clock: Clock) -> Result<Auth> {
        let key = DeviceKey::from_blob(&login.device_key)?;
        let state = State {
            login,
            unsaved: false,
            offset: None,
            access: None,
            device: None,
            device_generation: 0,
            user: None,
            title: None,
            xbox: None,
            ticket: None,
            minecraft: None,
        };
        Ok(Auth { http, key, dir, clock, state: Mutex::new(state) })
    }

    /// The `Authorization` header for Xbox services.
    pub fn xbox_header(&self) -> Result<String> {
        self.xbox(&mut self.lock())
    }

    /// The login for the signaling service, for players of `game_version`.
    pub fn minecraft(&self, game_version: &str) -> Result<MinecraftToken> {
        let state = &mut *self.lock();
        let now = self.now(state)?;
        if let Some((version, token, expires)) = &state.minecraft
            && version == game_version
            && expires - now > MARGIN_MS
        {
            return Ok(token.clone());
        }
        let ticket = match fresh(&state.ticket, now) {
            Some(ticket) => ticket,
            None => {
                let xbox_token = self.xsts(state, xbl::PLAYFAB)?.value;
                state.ticket.insert(minecraft::ticket(&*self.http, &xbox_token)?).value.clone()
            }
        };
        let (token, expires) = minecraft::session(&*self.http, &ticket, &state.login.device_id, game_version)?;
        state.minecraft = Some((game_version.to_string(), token.clone(), expires));
        Ok(token)
    }

    pub fn profile(&self) -> Result<Profile> {
        let header = self.xbox_header()?;
        xbl::profile(&*self.http, &header)
    }

    /// The Xbox player with this gamertag, if there is one.
    pub fn find_player(&self, gamertag: &str) -> Result<Option<FoundPlayer>> {
        let header = self.xbox_header()?;
        xbl::find_player(&*self.http, &header, gamertag)
    }

    /// Rises each time the device token is renewed. Xbox then wants a new connection.
    pub fn device_generation(&self) -> u64 {
        self.lock().device_generation
    }

    /// Fetches every token again when it is next needed. For when a service refuses one before it expires.
    pub fn forget_tokens(&self) {
        let state = &mut *self.lock();
        for token in [&mut state.access, &mut state.device, &mut state.user, &mut state.title, &mut state.xbox, &mut state.ticket] {
            *token = None;
        }
        state.minecraft = None;
        // A refused token can mean that this computer's clock jumped.
        state.offset = None;
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Real time in Unix milliseconds, also when the clock of this computer is wrong.
    fn now(&self, state: &mut State) -> Result<i64> {
        if state.offset.is_none() {
            let answer = self.http.send(&Request::new("GET", "https://login.live.com/"))?;
            let server = answer.header("date").and_then(|d| http_date_to_unix(d).ok()).map(|s| s * 1000);
            state.offset = Some(server.unwrap_or_else(now_ms) - (self.clock)());
        }
        Ok((self.clock)() + state.offset.unwrap_or(0))
    }

    fn xbox(&self, state: &mut State) -> Result<String> {
        if state.unsaved {
            self.save(state);
        }
        let now = self.now(state)?;
        match fresh(&state.xbox, now) {
            Some(header) => Ok(header),
            None => {
                let token = self.xsts(state, xbl::XBOX)?;
                Ok(state.xbox.insert(token).value.clone())
            }
        }
    }

    fn xsts(&self, state: &mut State, relying_party: &str) -> Result<Token> {
        let now = self.now(state)?;
        let stale = fresh(&state.user, now).is_none() || fresh(&state.title, now).is_none();
        // A revoked login must be found before anything else is asked.
        let access = if stale { Some(self.access(state, now)?) } else { None };
        let device = self.device(state, now)?;
        if let Some(access) = access {
            let (user, title) = xbl::sisu(&*self.http, &self.key, &access, &device, now)?;
            (state.user, state.title) = (Some(user), Some(title));
        }
        match (&state.user, &state.title) {
            (Some(user), Some(title)) => xbl::xsts(&*self.http, &device, &user.value, &title.value, relying_party),
            _ => Err(Error::Protocol("no Xbox user".into())),
        }
    }

    fn access(&self, state: &mut State, now: i64) -> Result<String> {
        if let Some(access) = fresh(&state.access, now) {
            return Ok(access);
        }
        let new = msa::refresh(&*self.http, &state.login.refresh_token)?;
        // Microsoft may stop accepting the old refresh token, so the new one is saved at once.
        if let Some(refresh) = new.refresh {
            state.login.refresh_token = refresh;
            self.save(state);
        }
        let token = Token { value: new.access, expires: now + new.lifetime_ms };
        Ok(state.access.insert(token).value.clone())
    }

    /// The account keeps working when this fails. It is tried again until it succeeds.
    fn save(&self, state: &mut State) {
        let failed = state.login.save(&self.dir).err();
        if let Some(e) = &failed
            && !state.unsaved
        {
            log::line("BOT", &format!("{e}. The bot goes on, but after a restart the account may have to sign in again. Check the free space and the permissions of its folder."));
        }
        state.unsaved = failed.is_some();
    }

    fn device(&self, state: &mut State, now: i64) -> Result<String> {
        if let Some(device) = fresh(&state.device, now) {
            return Ok(device);
        }
        let token = xbl::device(&*self.http, &self.key, &state.login.device_id, now)?;
        state.device_generation += 1;
        Ok(state.device.insert(token).value.clone())
    }
}

/// A signed-in account and its services, for tests.
#[cfg(test)]
pub(crate) mod fake {
    use super::*;
    use crate::codec::b64url;
    use crate::net::fake::FakeHttp;

    pub const TOKEN: &str = "POST https://login.live.com/oauth20_token.srf";
    pub const SERVER_DATE: &str = "Thu, 29 Feb 2024 12:00:00 GMT";

    /// A folder that is removed at the end of the test.
    pub struct TempDir(pub PathBuf);

    impl TempDir {
        pub fn new() -> TempDir {
            let name = crate::codec::hex(&crate::win::crypto::random::<8>().unwrap());
            TempDir(std::env::temp_dir().join(format!("oc24-test-{name}")))
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    pub fn login() -> SavedLogin {
        SavedLogin {
            device_id: "11111111-2222-4333-8444-555555555555".into(),
            device_key: DeviceKey::generate().unwrap().to_blob().unwrap(),
            refresh_token: "OLDREFRESH".into(),
        }
    }

    /// Every service of the sign-in chain. Tokens last 24 hours after `SERVER_DATE`.
    pub fn services() -> FakeHttp {
        let end = "2024-03-01T12:00:00.0000000Z";
        let token = |t: &str| format!(r#"{{"Token":"{t}","NotAfter":"{end}"}}"#);
        let xsts = |t: &str| {
            format!(r#"{{"Token":"{t}","NotAfter":"{end}","DisplayClaims":{{"xui":[{{"uhs":"UHS"}}]}}}}"#)
        };
        let mc = format!("MCToken h.{}.s", b64url(br#"{"pmid":"PM"}"#));
        let fake = FakeHttp::new(vec![
            (TOKEN, 200, r#"{"access_token":"MSA","refresh_token":"NEWREFRESH","expires_in":86400}"#),
            ("POST https://device.auth.xboxlive.com/device/authenticate", 200, &token("DEVICETOKEN")),
            (
                "POST https://sisu.xboxlive.com/authorize",
                200,
                &format!(r#"{{"UserToken":{},"TitleToken":{}}}"#, token("USER"), token("TITLE")),
            ),
            ("POST https://xsts.auth.xboxlive.com/xsts/authorize", 200, &xsts("XBLTOKEN")),
            (
                "POST https://20ca2.playfabapi.com/Client/LoginWithXbox",
                200,
                &format!(r#"{{"data":{{"SessionTicket":"TICKET","EntityToken":{{"TokenExpiration":"{end}"}}}}}}"#),
            ),
            (
                "POST https://authorization.franchise.minecraft-services.net/api/v1.0/session/start",
                200,
                &format!(r#"{{"result":{{"authorizationHeader":"{mc}","validUntil":"{end}"}}}}"#),
            ),
            (
                "GET https://profile.xboxlive.com/users/me/profile/settings?settings=Gamertag",
                200,
                r#"{"profileUsers":[{"id":"2535","settings":[{"id":"Gamertag","value":"Bot Name"}]}]}"#,
            ),
        ]);
        fake.add("GET https://login.live.com/", 200, "", &[("Date", SERVER_DATE)]);
        fake
    }
}

#[cfg(test)]
mod tests {
    use super::fake::*;
    use super::*;
    use crate::codec::unb64;
    use crate::json::Json;
    use crate::net::Request;
    use crate::net::fake::FakeHttp;
    use crate::win::crypto::DeviceKey;
    use std::sync::atomic::{AtomicI64, Ordering};

    const DEVICE: &str = "https://device.auth.xboxlive.com/";
    const HOUR: i64 = 3_600_000;

    struct Setup {
        auth: Auth,
        http: Arc<FakeHttp>,
        clock: Arc<AtomicI64>,
        _dir: TempDir,
        key: DeviceKey,
    }

    fn setup(http: FakeHttp) -> Setup {
        let (http, dir, login) = (Arc::new(http), TempDir::new(), login());
        let key = DeviceKey::from_blob(&login.device_key).unwrap();
        // The clock of this computer says something unrelated to the real time.
        let clock = Arc::new(AtomicI64::new(5_000));
        let tick = clock.clone();
        let auth = Auth::with_clock(http.clone(), login, dir.0.clone(), Arc::new(move || tick.load(Ordering::SeqCst))).unwrap();
        Setup { auth, http, clock, _dir: dir, key }
    }

    fn header<'a>(r: &'a Request, name: &str) -> &'a str {
        &r.headers.iter().find(|(k, _)| k == name).unwrap_or_else(|| panic!("no {name}")).1
    }

    fn body(r: &Request) -> Json {
        Json::parse(std::str::from_utf8(&r.body).unwrap()).unwrap()
    }

    #[test]
    fn signature_payload_layout() {
        let expected = [&[0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 2, 0][..], b"POST", &[0], b"/p", &[0], &[0], b"{}", &[0]].concat();
        assert_eq!(signature_payload(2, "POST", "/p", "", b"{}"), expected);
    }

    #[test]
    fn proof_key_is_padded_to_32_bytes() {
        let key = DeviceKey::generate().unwrap();
        let proof = xbl::proof_key(&key).unwrap();
        let (x, y) = key.public_xy().unwrap();
        assert_eq!(unb64(proof.need_str(&["x"]).unwrap()).unwrap(), x);
        assert_eq!(unb64(proof.need_str(&["y"]).unwrap()).unwrap(), y);
        assert_eq!(proof.need_str(&["crv"]).unwrap(), "P-256");
    }

    const CODE: &str = r#"{"user_code":"AB12","device_code":"DC","verification_uri":"https://www.microsoft.com/link","interval":5,"expires_in":900}"#;
    const CONNECT: &str = "POST https://login.live.com/oauth20_connect.srf";

    #[test]
    fn code_poll_waits_then_succeeds() {
        let http = FakeHttp::new(vec![
            (CONNECT, 200, CODE),
            (TOKEN, 400, r#"{"error":"authorization_pending"}"#),
            (TOKEN, 400, r#"{"error":"authorization_pending"}"#),
            (TOKEN, 200, r#"{"access_token":"A","refresh_token":"R","expires_in":3600}"#),
        ]);
        let code = request_code(&http).unwrap();
        assert_eq!((code.user_code.as_str(), code.verification_uri.as_str()), ("AB12", "https://www.microsoft.com/link"));
        let sleeps = Mutex::new(vec![]);
        let login = wait_for_code(&http, &code, &|ms| sleeps.lock().unwrap().push(ms)).unwrap();
        assert_eq!(*sleeps.lock().unwrap(), [5000, 5000]);
        assert_eq!(login.refresh_token, "R");
        assert!(DeviceKey::from_blob(&login.device_key).is_ok() && login.device_id.len() == 36);
    }

    #[test]
    fn declined_code_is_an_error_and_stops_polling() {
        let http = FakeHttp::new(vec![(CONNECT, 200, CODE), (TOKEN, 400, r#"{"error":"authorization_declined"}"#)]);
        let code = request_code(&http).unwrap();
        assert!(wait_for_code(&http, &code, &|_| ()).is_err());
        assert_eq!(http.requests().len(), 2);
    }

    #[test]
    fn unused_code_expires() {
        let http = FakeHttp::new(vec![(CONNECT, 200, CODE), (TOKEN, 400, r#"{"error":"authorization_pending"}"#)]);
        let code = request_code(&http).unwrap();
        assert!(wait_for_code(&http, &code, &|_| ()).is_err());
        assert_eq!(http.requests().len(), 1 + 1 + 900 / 5);
    }

    #[test]
    fn full_chain_produces_both_headers() {
        let s = setup(services());
        assert_eq!(s.auth.xbox_header().unwrap(), "XBL3.0 x=UHS;XBLTOKEN");
        let token = s.auth.minecraft("1.26.70").unwrap();
        assert!(token.header.starts_with("MCToken h.") && token.pmsg_id == "PM");
        let profile = s.auth.profile().unwrap();
        assert_eq!((profile.xuid.as_str(), profile.gamertag.as_str()), ("2535", "Bot Name"));

        for (url, path) in [(DEVICE, "/device/authenticate"), ("https://sisu.xboxlive.com/", "/authorize")] {
            let request = &s.http.sent_to(url)[0];
            let signature = unb64(header(request, "Signature")).unwrap();
            assert_eq!(signature.len(), 4 + 8 + 64);
            let win_time = u64::from_be_bytes(signature[4..12].try_into().unwrap());
            let payload = signature_payload(win_time, "POST", path, "", &request.body);
            assert!(s.key.verify(&payload, signature[12..].try_into().unwrap()).unwrap(), "{url}");
        }
        let sisu = body(&s.http.sent_to("https://sisu.xboxlive.com/")[0]);
        assert_eq!(sisu.need_str(&["AccessToken"]).unwrap(), "t=MSA");
        assert_eq!(sisu.need_str(&["DeviceToken"]).unwrap(), "DEVICETOKEN");
        let xsts: Vec<Json> = s.http.sent_to("https://xsts.auth.xboxlive.com/").iter().map(body).collect();
        assert_eq!(xsts[0].need_str(&["RelyingParty"]).unwrap(), "http://xboxlive.com");
        assert_eq!(xsts[1].need_str(&["RelyingParty"]).unwrap(), "https://b980a380.minecraft.playfabapi.com/");
        assert_eq!(xsts[0].need_str(&["Properties", "UserTokens", "0"]).unwrap(), "USER");
        let start = body(&s.http.sent_to("https://authorization.franchise.")[0]);
        assert_eq!(start.need_str(&["device", "gameVersion"]).unwrap(), "1.26.70");
        assert_eq!(start.need_str(&["device", "id"]).unwrap(), "11111111222243338444555555555555");
        assert_eq!(start.need_str(&["user", "token"]).unwrap(), "TICKET");
    }

    #[test]
    fn cached_tokens_are_reused_until_five_minutes_before_expiry() {
        let s = setup(services());
        s.auth.xbox_header().unwrap();
        s.auth.minecraft("1.26.70").unwrap();
        let first = s.http.requests().len();
        let generation = s.auth.device_generation();

        s.clock.fetch_add(24 * HOUR - 6 * 60_000, Ordering::SeqCst);
        s.auth.xbox_header().unwrap();
        s.auth.minecraft("1.26.70").unwrap();
        assert_eq!(s.http.requests().len(), first);
        assert_eq!(s.auth.device_generation(), generation);

        s.clock.fetch_add(2 * 60_000, Ordering::SeqCst);
        s.auth.xbox_header().unwrap();
        assert_eq!(s.http.sent_to(DEVICE).len(), 2);
        assert!(s.auth.device_generation() > generation);
    }

    #[test]
    fn new_game_version_gets_a_new_session_only() {
        let s = setup(services());
        s.auth.minecraft("1.26.70").unwrap();
        let first = s.http.requests().len();
        s.auth.minecraft("1.26.80").unwrap();
        assert_eq!(s.http.requests().len(), first + 1);
    }

    #[test]
    fn a_login_that_cannot_be_saved_still_works_and_is_saved_later() {
        let dir = TempDir::new();
        std::fs::write(&dir.0, "a file where the folder should be").unwrap();
        let http = Arc::new(services());
        let auth = Auth::new(http.clone(), login(), dir.0.clone()).unwrap();
        for _ in 0..5 {
            assert_eq!(auth.xbox_header().unwrap(), "XBL3.0 x=UHS;XBLTOKEN");
        }
        assert_eq!(http.sent_to("https://login.live.com/oauth20_token.srf").len(), 1);
        std::fs::remove_file(&dir.0).unwrap();
        auth.xbox_header().unwrap();
        assert_eq!(SavedLogin::load(&dir.0).unwrap().unwrap().refresh_token, "NEWREFRESH");
    }

    #[test]
    fn forgotten_tokens_are_fetched_again() {
        let s = setup(services());
        s.auth.minecraft("1.26.70").unwrap();
        s.auth.forget_tokens();
        s.auth.minecraft("1.26.70").unwrap();
        for url in [DEVICE, "https://sisu.xboxlive.com/", "https://20ca2.playfabapi.com/", "https://authorization.franchise."] {
            assert_eq!(s.http.sent_to(url).len(), 2, "{url}");
        }
    }

    #[test]
    fn forget_tokens_learns_the_clock_again() {
        let s = setup(services());
        s.auth.minecraft("1.26.70").unwrap();
        let clock_asks = |s: &Setup| s.http.sent_to("https://login.live.com/").iter().filter(|r| r.method == "GET" && r.url == "https://login.live.com/").count();
        assert_eq!(clock_asks(&s), 1);
        s.auth.forget_tokens();
        s.auth.minecraft("1.26.70").unwrap();
        assert_eq!(clock_asks(&s), 2);
    }

    #[test]
    fn revoked_login_asks_to_sign_in_again() {
        let http = FakeHttp::new(vec![(TOKEN, 400, r#"{"error":"invalid_grant"}"#)]);
        http.add("GET https://login.live.com/", 200, "", &[("Date", SERVER_DATE)]);
        let s = setup(http);
        assert!(matches!(s.auth.xbox_header(), Err(Error::SignInAgain(_))));
        assert_eq!(s.http.sent_to("https://login.live.com/oauth20_token.srf").len(), 1);
        assert!(s.http.sent_to(DEVICE).is_empty());
    }

    #[test]
    fn rotated_refresh_token_is_saved_first() {
        let dir = TempDir::new();
        let seen = Arc::new(Mutex::new(None));
        let (path, note) = (dir.0.clone(), seen.clone());
        let http = services().watch(move |r| {
            if r.url.starts_with("https://sisu.xboxlive.com/") {
                *note.lock().unwrap() = SavedLogin::load(&path).unwrap().map(|l| l.refresh_token);
            }
        });
        let auth = Auth::new(Arc::new(http), login(), dir.0.clone()).unwrap();
        auth.xbox_header().unwrap();
        assert_eq!(seen.lock().unwrap().as_deref(), Some("NEWREFRESH"));
    }

    #[test]
    fn wrong_pc_clock_is_corrected() {
        let s = setup(services());
        s.auth.xbox_header().unwrap();
        let signature = unb64(header(&s.http.sent_to(DEVICE)[0], "Signature")).unwrap();
        let win_time = u64::from_be_bytes(signature[4..12].try_into().unwrap());
        let server = http_date_to_unix(SERVER_DATE).unwrap() as u64;
        assert_eq!(win_time, (server + 11_644_473_600) * 10_000_000);
        assert_eq!(s.http.requests().iter().filter(|r| r.method == "GET").count(), 1);
    }

    #[test]
    fn saved_login_is_not_readable_as_text() {
        let dir = TempDir::new();
        assert!(SavedLogin::load(&dir.0).unwrap().is_none());
        let saved = login();
        saved.save(&dir.0).unwrap();
        saved.save(&dir.0).unwrap();
        let files: Vec<_> = std::fs::read_dir(&dir.0).unwrap().map(|f| f.unwrap().file_name()).collect();
        assert_eq!(files, ["login.dat"]);
        let bytes = std::fs::read(dir.0.join("login.dat")).unwrap();
        for word in ["OLDREFRESH", "refresh"] {
            assert!(!bytes.windows(word.len()).any(|w| w == word.as_bytes()), "{word}");
        }
        let back = SavedLogin::load(&dir.0).unwrap().unwrap();
        assert_eq!((back.device_id, back.device_key, back.refresh_token), (saved.device_id, saved.device_key, saved.refresh_token));
    }

    #[test]
    fn damaged_login_file_is_an_error_not_a_crash() {
        let dir = TempDir::new();
        std::fs::create_dir_all(&dir.0).unwrap();
        std::fs::write(dir.0.join("login.dat"), b"garbage").unwrap();
        assert!(SavedLogin::load(&dir.0).is_err());
    }
}
