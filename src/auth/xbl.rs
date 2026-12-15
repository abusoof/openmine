//! Xbox Live tokens.

use super::{Token, msa};
use crate::codec::{b64, b64url, iso_to_unix_ms};
use crate::error::{Error, Result};
use crate::json::{Json, obj, s};
use crate::net::{Http, Request, split_url};
use crate::win::crypto::DeviceKey;

pub(super) const XBOX: &str = "http://xboxlive.com";
pub(super) const PLAYFAB: &str = "https://b980a380.minecraft.playfabapi.com/";

pub struct Profile {
    pub xuid: String,
    pub gamertag: String,
}

/// Another Xbox player, found by gamertag.
pub struct FoundPlayer {
    pub xuid: String,
    /// As Xbox spells it.
    pub gamertag: String,
    /// The address of their picture, if they have one.
    pub picture: Option<String>,
}

/// `steve miner` as a URL path part: `steve%20miner`.
fn escape(text: &str) -> String {
    text.bytes()
        .map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") })
        .collect()
}

/// The player with this gamertag, or `None` when Xbox knows nobody by it.
pub(super) fn find_player(http: &dyn Http, authorization: &str, gamertag: &str) -> Result<Option<FoundPlayer>> {
    let url = format!("https://profile.xboxlive.com/users/gt({})/profile/settings?settings=Gamertag,GameDisplayPicRaw", escape(gamertag));
    let request = Request::new("GET", url).header("x-xbl-contract-version", "2").header("Authorization", authorization);
    let response = http.send(&request)?;
    if response.status == 404 {
        return Ok(None);
    }
    let json = response.ok()?.json()?;
    let Some(user) = json.get("profileUsers").and_then(|u| u.at(0)) else { return Ok(None) };
    let setting = |id: &str| match user.get("settings") {
        Some(Json::Arr(all)) => all.iter().find(|s| s.get("id").and_then(Json::str) == Some(id)).and_then(|s| s.get("value")).and_then(Json::str).map(String::from),
        _ => None,
    };
    let xuid = user.need_str(&["id"])?.to_string();
    let gamertag = setting("Gamertag").ok_or_else(|| Error::Protocol("Xbox sent a player without a gamertag".into()))?;
    Ok(Some(FoundPlayer { xuid, gamertag, picture: setting("GameDisplayPicRaw").filter(|p| !p.is_empty()) }))
}

/// What the `Signature` header signs.
pub fn signature_payload(win_time: u64, method: &str, path_and_query: &str, authorization: &str, body: &[u8]) -> Vec<u8> {
    let (version, time) = (1u32.to_be_bytes(), win_time.to_be_bytes());
    let parts = [&version[..], &time, method.as_bytes(), path_and_query.as_bytes(), authorization.as_bytes(), body];
    parts.iter().flat_map(|part| part.iter().copied().chain([0])).collect()
}

pub(super) fn proof_key(key: &DeviceKey) -> Result<Json> {
    let (x, y) = key.public_xy()?;
    Ok(obj(vec![
        ("kty", s("EC")),
        ("alg", s("ES256")),
        ("crv", s("P-256")),
        ("use", s("sig")),
        ("x", s(b64url(&x))),
        ("y", s(b64url(&y))),
    ]))
}

fn signed(request: Request, key: &DeviceKey, now_ms: i64) -> Result<Request> {
    // Windows counts 100 ns steps since 1601.
    let win_time = (now_ms.div_euclid(1000) + 11_644_473_600).max(0) as u64 * 10_000_000;
    let path = split_url(&request.url)?.path_and_query;
    let signature = key.sign(&signature_payload(win_time, request.method, &path, "", &request.body))?;
    let header = [&1u32.to_be_bytes()[..], &win_time.to_be_bytes(), &signature].concat();
    Ok(request.header("Signature", b64(&header)))
}

fn token(json: &Json, path: &[&str]) -> Result<Token> {
    let json = json.path(path).ok_or_else(|| Error::Protocol(format!("no token at {}", path.join("."))))?;
    Ok(Token { value: json.need_str(&["Token"])?.to_string(), expires: iso_to_unix_ms(json.need_str(&["NotAfter"])?)? })
}

pub(super) fn device(http: &dyn Http, key: &DeviceKey, device_id: &str, now_ms: i64) -> Result<Token> {
    let body = obj(vec![
        (
            "Properties",
            obj(vec![
                ("DeviceType", s("Android")),
                ("Id", s(format!("{{{device_id}}}"))),
                ("AuthMethod", s("ProofOfPossession")),
                ("ProofKey", proof_key(key)?),
            ]),
        ),
        ("RelyingParty", s("http://auth.xboxlive.com")),
        ("TokenType", s("JWT")),
    ]);
    let request = Request::new("POST", "https://device.auth.xboxlive.com/device/authenticate")
        .header("x-xbl-contract-version", "1")
        .json(&body);
    token(&http.send(&signed(request, key, now_ms)?)?.ok()?.json()?, &[])
}

/// Returns the user token and the title token.
pub(super) fn sisu(http: &dyn Http, key: &DeviceKey, access: &str, device: &str, now_ms: i64) -> Result<(Token, Token)> {
    let body = obj(vec![
        ("Sandbox", s("RETAIL")),
        ("UseModernGamertag", Json::Bool(true)),
        ("AppId", s(msa::CLIENT_ID)),
        ("AccessToken", s(format!("t={access}"))),
        ("DeviceToken", s(device)),
        ("ProofKey", proof_key(key)?),
        ("RelyingParty", s("https://multiplayer.minecraft.net/")),
    ]);
    let request = Request::new("POST", "https://sisu.xboxlive.com/authorize").json(&body);
    let json = http.send(&signed(request, key, now_ms)?)?.ok()?.json()?;
    Ok((token(&json, &["UserToken"])?, token(&json, &["TitleToken"])?))
}

/// The token's value is the whole `Authorization` header.
pub(super) fn xsts(http: &dyn Http, device: &str, user: &str, title: &str, relying_party: &str) -> Result<Token> {
    let body = obj(vec![
        (
            "Properties",
            obj(vec![
                ("SandboxId", s("RETAIL")),
                ("DeviceToken", s(device)),
                ("UserTokens", Json::Arr(vec![s(user)])),
                ("TitleToken", s(title)),
            ]),
        ),
        ("RelyingParty", s(relying_party)),
        ("TokenType", s("JWT")),
    ]);
    let request = Request::new("POST", "https://xsts.auth.xboxlive.com/xsts/authorize")
        .header("x-xbl-contract-version", "1")
        .json(&body);
    let json = http.send(&request)?.ok()?.json()?;
    let plain = token(&json, &[])?;
    let user_hash = json.need_str(&["DisplayClaims", "xui", "0", "uhs"])?;
    Ok(Token { value: format!("XBL3.0 x={user_hash};{}", plain.value), expires: plain.expires })
}

pub(super) fn profile(http: &dyn Http, authorization: &str) -> Result<Profile> {
    let request = Request::new("GET", "https://profile.xboxlive.com/users/me/profile/settings?settings=Gamertag")
        .header("x-xbl-contract-version", "3")
        .header("Authorization", authorization);
    let json = http.send(&request)?.ok()?.json()?;
    Ok(Profile {
        xuid: json.need_str(&["profileUsers", "0", "id"])?.to_string(),
        gamertag: json.need_str(&["profileUsers", "0", "settings", "0", "value"])?.to_string(),
    })
}
