//! The Microsoft account: a code that the user types in a browser, then refresh tokens.

use super::store::SavedLogin;
use crate::codec::{form, uuid_v4};
use crate::error::{Error, Result};
use crate::json::Json;
use crate::net::{Http, Request};
use crate::win::crypto::{DeviceKey, random};

/// The public id of Minecraft for Android. Xbox gives title tokens only to game ids.
pub(super) const CLIENT_ID: &str = "0000000048183522";
const SCOPE: &str = "service::user.auth.xboxlive.com::MBI_SSL";
const TOKEN_URL: &str = "https://login.live.com/oauth20_token.srf";

pub struct DeviceCode {
    pub user_code: String,
    pub verification_uri: String,
    device_code: String,
    interval_ms: u64,
    lifetime_ms: u64,
}

pub(super) struct MsaToken {
    pub access: String,
    pub refresh: Option<String>,
    pub lifetime_ms: i64,
}

fn post(http: &dyn Http, url: &str, fields: &[(&str, &str)]) -> Result<Json> {
    let mut request = Request::new("POST", url).header("Content-Type", "application/x-www-form-urlencoded");
    request.body = form(fields).into_bytes();
    http.send(&request)?.ok()?.json()
}

fn token(json: &Json) -> Result<MsaToken> {
    Ok(MsaToken {
        access: json.need_str(&["access_token"])?.to_string(),
        refresh: json.get("refresh_token").and_then(Json::str).map(str::to_string),
        lifetime_ms: json.get("expires_in").and_then(Json::i64).unwrap_or(3600) * 1000,
    })
}

pub fn request_code(http: &dyn Http) -> Result<DeviceCode> {
    let fields = [("client_id", CLIENT_ID), ("scope", SCOPE), ("response_type", "device_code")];
    let json = post(http, "https://login.live.com/oauth20_connect.srf", &fields)?;
    let seconds = |key, default| json.get(key).and_then(Json::i64).map_or(default, |v| v.clamp(1, 3600) as u64);
    Ok(DeviceCode {
        user_code: json.need_str(&["user_code"])?.to_string(),
        verification_uri: json.need_str(&["verification_uri"])?.to_string(),
        device_code: json.need_str(&["device_code"])?.to_string(),
        interval_ms: seconds("interval", 5) * 1000,
        lifetime_ms: seconds("expires_in", 900) * 1000,
    })
}

/// Asks until the user has typed the code. The result is a new device with its own key.
pub fn wait_for_code(http: &dyn Http, code: &DeviceCode, sleep: &dyn Fn(u64)) -> Result<SavedLogin> {
    let fields = [("client_id", CLIENT_ID), ("grant_type", "device_code"), ("device_code", &code.device_code)];
    let mut waited = 0;
    let found = loop {
        match post(http, TOKEN_URL, &fields) {
            Ok(json) => break token(&json)?,
            // A short network problem must not throw away a code the user is typing.
            Err(Error::Net(_)) => {}
            Err(Error::Http { code, .. }) if code == "authorization_pending" || code == "slow_down" => {}
            Err(Error::Http { code, .. }) if code == "authorization_declined" => {
                return Err(Error::SignInAgain("the sign-in was declined".into()));
            }
            Err(e) => return Err(e),
        }
        if waited >= code.lifetime_ms {
            return Err(Error::SignInAgain("the code expired before it was used".into()));
        }
        sleep(code.interval_ms);
        waited += code.interval_ms;
    };
    Ok(SavedLogin {
        device_id: uuid_v4(random()?),
        device_key: DeviceKey::generate()?.to_blob()?,
        refresh_token: found.refresh.ok_or_else(|| Error::Protocol("no refresh token".into()))?,
    })
}

pub(super) fn refresh(http: &dyn Http, refresh_token: &str) -> Result<MsaToken> {
    let fields = [("client_id", CLIENT_ID), ("scope", SCOPE), ("grant_type", "refresh_token"), ("refresh_token", refresh_token)];
    match post(http, TOKEN_URL, &fields) {
        Err(Error::Http { code, .. }) if code == "invalid_grant" => {
            Err(Error::SignInAgain("Microsoft no longer accepts the saved login".into()))
        }
        other => token(&other?),
    }
}
