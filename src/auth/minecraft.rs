//! The Minecraft session, which opens the signaling service.

use super::Token;
use crate::codec::{iso_to_unix_ms, unb64};
use crate::error::{Error, Result};
use crate::json::{Json, n, obj, s};
use crate::net::{Http, Request};

#[derive(Clone)]
pub struct MinecraftToken {
    /// The whole `Authorization` header.
    pub header: String,
    /// The id that other players' consoles send their join messages to.
    pub pmsg_id: String,
}

/// Signs in to PlayFab and returns its session ticket.
pub(super) fn ticket(http: &dyn Http, xbox_token: &str) -> Result<Token> {
    let wanted = obj(vec![("GetPlayerProfile", Json::Bool(true)), ("GetUserAccountInfo", Json::Bool(true))]);
    let body = obj(vec![
        ("CreateAccount", Json::Bool(true)),
        ("InfoRequestParameters", wanted),
        ("TitleId", s("20CA2")),
        ("XboxToken", s(xbox_token)),
    ]);
    let request = Request::new("POST", "https://20ca2.playfabapi.com/Client/LoginWithXbox").json(&body);
    let json = http.send(&request)?.ok()?.json()?;
    Ok(Token {
        value: json.need_str(&["data", "SessionTicket"])?.to_string(),
        expires: iso_to_unix_ms(json.need_str(&["data", "EntityToken", "TokenExpiration"])?)?,
    })
}

/// Returns the token and when it expires.
pub(super) fn session(http: &dyn Http, ticket: &str, device_id: &str, game_version: &str) -> Result<(MinecraftToken, i64)> {
    let device = obj(vec![
        ("applicationType", s("MinecraftPE")),
        ("gameVersion", s(game_version)),
        ("id", s(device_id.replace('-', ""))),
        ("memory", n(34_359_738_368u64)),
        ("hardwareMemoryTier", n(5)),
        ("platform", s("Windows10")),
        ("playFabTitleId", s("20CA2")),
        ("storePlatform", s("uwp.store")),
        ("type", s("Windows10")),
    ]);
    let user = obj(vec![
        ("language", s("en")),
        ("regionCode", s("US")),
        ("languageCode", s("en-US")),
        ("tokenType", s("PlayFab")),
        ("token", s(ticket)),
    ]);
    let request = Request::new("POST", "https://authorization.franchise.minecraft-services.net/api/v1.0/session/start")
        .json(&obj(vec![("device", device), ("user", user)]));
    let json = http.send(&request)?.ok()?.json()?;
    let header = json.need_str(&["result", "authorizationHeader"])?.to_string();
    let pmsg_id = claim(&header, "pmid")?;
    Ok((MinecraftToken { header, pmsg_id }, iso_to_unix_ms(json.need_str(&["result", "validUntil"])?)?))
}

/// Reads one claim of the token in `MCToken <header>.<claims>.<signature>`.
fn claim(header: &str, name: &str) -> Result<String> {
    let claims = header.split('.').nth(1).ok_or_else(|| Error::Protocol("the Minecraft token has no claims".into()))?;
    let text = String::from_utf8(unb64(claims)?).map_err(|_| Error::Protocol("the Minecraft token is not text".into()))?;
    Ok(Json::parse(&text)?.need_str(&[name])?.to_string())
}
