//! The network check, opening a port on the router, and Fix join problems.

use super::*;
use crate::server::network::{check, find_gateway, open_port};
use crate::server::properties::Properties;

/// One finding of Fix join problems.
fn finding(ok: bool, title: &str, words: &str, fix: &str) -> Json {
    obj(vec![("ok", Json::Bool(ok)), ("title", s(title)), ("words", s(words)), ("fix", s(fix))])
}

/// Whether Windows has the firewall rule One Click 24 made for this world.
fn has_firewall_rule(id: &str) -> Option<bool> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let out = std::process::Command::new("netsh").args(["advfirewall", "firewall", "show", "rule", &format!("name=One Click 24 {id}")]).creation_flags(CREATE_NO_WINDOW).output().ok()?;
    Some(out.status.success())
}

impl Inner {
    pub(super) fn network_check(&self) -> Result<Reply> {
        let report = check(&*self.http);
        crate::log::line(LOG, &format!("Network check: {} (UPnP {}).", report.kind.word(), if report.upnp { "on" } else { "off" }));
        let ip = |ip: Option<std::net::Ipv4Addr>| ip.map_or(Json::Null, |i| s(i.to_string()));
        Ok(Reply::done(report.why.clone()).with(obj(vec![
            ("kind", s(report.kind.word())),
            ("public_ip", ip(report.public_ip)),
            ("wan_ip", ip(report.wan_ip)),
            ("upnp", Json::Bool(report.upnp)),
            ("why", s(&report.why)),
        ])))
    }

    pub(super) fn open_ports(&self, id: &str) -> Result<Reply> {
        let world = self.world_config(id)?;
        let gateway = find_gateway().ok_or_else(|| Error::Invalid("The router does not answer UPnP. Turn UPnP on in the router, or forward the port by hand.".into()))?;
        open_port(&gateway, world.port, &world.id)?;
        crate::log::line(LOG, &format!("Opened port {} on the router for {} ({id}).", world.port, world.name));
        Ok(Reply::done(format!("The router now sends port {} (UDP and TCP) to this PC for {}. Ask a friend on another network to join to be sure.", world.port, world.name)))
    }

    pub(super) fn diagnose(&self, id: &str) -> Result<Reply> {
        let world = self.world_config(id)?;
        let runner = self.runner(id)?;
        let mut found = Vec::new();
        let running = matches!(runner.state(), WorldState::Running { .. });
        found.push(if running {
            finding(true, "The world is running", "", "")
        } else {
            finding(false, "The world is not running", "Friends can only join a running world.", "Start it.")
        });
        let config = lock(&self.config).clone();
        let account = world.account.as_ref().and_then(|a| config.accounts.iter().find(|x| x.id == *a));
        match account {
            None => found.push(finding(false, "No Xbox account shows this world", "Without a bot account the world is not in anyone's friends list. Players on your network can still add it by address.", "Choose an account in the world's Overview.")),
            Some(account) => {
                let shows = account.active_world.as_deref() == Some(id);
                let bot = lock(&self.bots).contains_key(&account.id);
                let login = lock(&self.needs_login).contains(&account.id);
                if login {
                    found.push(finding(false, &format!("{} needs to sign in again", account.gamertag), "Its sign-in ran out.", "Settings > Xbox accounts > Bot settings > Sign in again."));
                } else if !shows {
                    found.push(finding(false, &format!("{} shows another world", account.gamertag), "An account shows one world at a time.", "Make this the account's world in the Overview."));
                } else if !bot && running {
                    found.push(finding(false, &format!("The bot of {} is not running", account.gamertag), "It restarts by itself after network drops; this can take a minute.", "Wait a minute, or restart the world."));
                } else {
                    found.push(finding(true, &format!("{} shows this world", account.gamertag), "Friends must be friends of this account (it accepts requests by itself when that is on).", ""));
                }
            }
        }
        match has_firewall_rule(id) {
            Some(true) => found.push(finding(true, "The firewall lets the world through", "", "")),
            Some(false) => found.push(finding(false, "The firewall may block the world", "Windows has no rule for this world's server, so only some networks can reach it.", "World menu > Let friends through the firewall…")),
            None => {}
        }
        match (&world.tunnel, &world.tunnel_ip) {
            (Some(tunnel), Some(_)) => found.push(finding(true, "The world uses a tunnel", &format!("Friends reach it through {tunnel}. The playit service must be running."), "")),
            (Some(tunnel), None) => found.push(finding(false, "The tunnel's address is not known", &format!("{tunnel} did not resolve. Is the internet up?"), "Check the address in the world's Overview.")),
            (None, _) => found.push(finding(true, "No tunnel", "Fine with a real public address and an open port. Behind CGNAT friends need a tunnel: run Check my network in Settings.", "")),
        }
        let props = Properties::load(&world_dir(&self.home, id).join("server.properties")).ok();
        if props.as_ref().and_then(|p| p.get("allow-list")) == Some("true") {
            found.push(finding(true, "Only invited players can join", "A player who is not on the list sees \"You are not invited to this world\". Add them in the Players tab; the Players tab also lists who tried.", ""));
        }
        if self.standby {
            found.push(finding(false, "This PC can sleep in Modern Standby", "A short power cut can freeze the server until someone wakes the PC.", "Keep the charger in; the app keeps the PC awake while worlds run."));
        }
        found.push(finding(true, "If a friend still cannot join", "\"It works for me but not my friend\" means the world cannot be reached from the internet. Ask a friend on another network (or a phone hotspot) to try after each fix.", ""));
        Ok(Reply::done("Checked.").with(obj(vec![("findings", Json::Arr(found))])))
    }
}
