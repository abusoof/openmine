//! The Settings tab of a world.

use super::forms::{Form, Setting};
use super::pictures::Spot;
use super::sheets::Confirm;
use super::tasks::both;
use super::words::{flag, list, newer, plain, text};
use super::{Tab, Ui, change_row, fill, on, shown, texts, view};
use oc24::engine::{Request, WorldAction};
use oc24::json::Json;
use oc24::win::pick::PickKind;
use slint::{ComponentHandle, Model, ModelRc, VecModel};
use std::cell::RefCell;
use std::rc::Rc;

/// Settings with a place of their own elsewhere on the page or in the Players tab.
const ELSEWHERE: [&str; 3] = ["allow-list", "default-player-permission-level", "level-name"];
/// The game rules as people say them. A rule that is not here shows its own name.
const RULES: [(&str, &str); 38] = [
    ("commandblockoutput", "Command block output"),
    ("commandblocksenabled", "Command blocks work"),
    ("dodaylightcycle", "Day and night"),
    ("doentitydrops", "Entities drop items"),
    ("dofiretick", "Fire spreads"),
    ("doimmediaterespawn", "Respawn at once"),
    ("doinsomnia", "Phantoms"),
    ("dolimitedcrafting", "Limited crafting"),
    ("domobloot", "Mobs drop loot"),
    ("domobspawning", "Mobs spawn"),
    ("dotiledrops", "Blocks drop items"),
    ("doweathercycle", "Weather changes"),
    ("drowningdamage", "Drowning hurts"),
    ("falldamage", "Falling hurts"),
    ("firedamage", "Fire hurts"),
    ("freezedamage", "Freezing hurts"),
    ("functioncommandlimit", "Function command limit"),
    ("keepinventory", "Keep inventory after death"),
    ("locatorbar", "Locator bar"),
    ("maxcommandchainlength", "Longest command chain"),
    ("mobgriefing", "Mobs change blocks"),
    ("naturalregeneration", "Health comes back by itself"),
    ("playerssleepingpercentage", "Players asleep to skip the night (%)"),
    ("projectilesbreakblocks", "Projectiles break blocks"),
    ("pvp", "Players can hurt each other"),
    ("randomtickspeed", "Random tick speed"),
    ("recipesunlock", "Unlock recipes"),
    ("respawnblocksexplode", "Respawn blocks explode"),
    ("sendcommandfeedback", "Command feedback"),
    ("showbordereffect", "Border effect"),
    ("showcoordinates", "Show coordinates"),
    ("showdaysplayed", "Show days played"),
    ("showdeathmessages", "Death messages"),
    ("showrecipemessages", "Recipe messages"),
    ("showtags", "Show item tags"),
    ("spawnradius", "Spawn radius"),
    ("tntexplodes", "TNT explodes"),
    ("tntexplosiondropdecay", "TNT drops decay"),
];

#[derive(Default)]
pub struct WorldSettings {
    form: RefCell<Form>,
    /// The name and the tunnel that were last put in their places.
    typed: RefCell<Option<(String, String)>>,
    game: Rc<VecModel<view::FieldView>>,
    who: Rc<VecModel<view::FieldView>>,
    performance: Rc<VecModel<view::FieldView>>,
    chat: Rc<VecModel<view::FieldView>>,
    advanced: Rc<VecModel<view::FieldView>>,
    rules: Rc<VecModel<view::RuleView>>,
}

impl WorldSettings {
    pub fn is_dirty(&self) -> bool {
        self.form.borrow().is_dirty()
    }

    /// Forgets what the person changed and did not save.
    pub fn clear(&self) {
        self.form.borrow_mut().discard();
        self.typed.take();
    }
}

impl Ui {
    pub fn connect_world_settings(&self) {
        let ui = self;
        let page = ui.window.global::<view::WorldSettings>();
        page.set_game(shown(&ui.world_settings.game));
        page.set_who(shown(&ui.world_settings.who));
        page.set_performance(shown(&ui.world_settings.performance));
        page.set_chat(shown(&ui.world_settings.chat));
        page.set_advanced(shown(&ui.world_settings.advanced));
        page.set_rules(shown(&ui.world_settings.rules));
        on!(ui, page.on_edited(key, value) => {
            ui.world_settings.form.borrow_mut().edit(&key, &value);
            ui.window.global::<view::WorldSettings>().set_dirty(ui.world_settings.is_dirty());
        });
        on!(ui, async page.on_save() => {
            let world = ui.state.borrow().world.clone();
            let changes = ui.world_settings.form.borrow().changes();
            if !changes.is_empty() && ui.busy("save settings", ui.act(&world, WorldAction::SetSettings(changes.clone()))).await.is_some() {
                ui.world_settings.form.borrow_mut().done(&changes);
                ui.reload(&world, Tab::Settings);
            }
        });
        on!(ui, page.on_discard() => {
            ui.world_settings.form.borrow_mut().discard();
            let world = ui.state.borrow().world.clone();
            ui.reload(&world, Tab::Settings);
        });
        on!(ui, async page.on_rename() => {
            let name = ui.window.global::<view::WorldSettings>().get_name().trim().to_string();
            if let Some(world) = ui.current()
                && !name.is_empty()
                && name != world.name
            {
                ui.change_world("rename", &world.id, WorldAction::Rename(name)).await;
            }
        });
        on!(ui, async page.on_change_picture() => ui.change_picture().await);
        on!(ui, async page.on_move_version() => ui.move_version().await);
        on!(ui, async page.on_pick_account(index) => {
            let world = ui.state.borrow().world.clone();
            // The first line of the list is nobody.
            let account = usize::try_from(index - 1).ok().and_then(|at| ui.state.borrow().status.accounts.get(at).map(|a| a.id.clone()));
            ui.window.global::<view::WorldSettings>().set_account(index);
            ui.change_world("account", &world, WorldAction::SetAccount(account)).await;
        });
        on!(ui, async page.on_set_rule(name, value) => {
            let world = ui.state.borrow().world.clone();
            change_row(&ui.world_settings.rules, |rule| rule.name == name, |rule| rule.value = value.clone());
            let action = WorldAction::SetGameRule { name: name.to_string(), value: value.into() };
            if ui.busy(&format!("rule {name}"), ui.act(&world, action)).await.is_none() {
                ui.reload(&world, Tab::Settings);
            }
        });
        on!(ui, async page.on_save_tunnel() => {
            let world = ui.state.borrow().world.clone();
            let tunnel = Some(ui.window.global::<view::WorldSettings>().get_tunnel().trim().to_string()).filter(|t| !t.is_empty());
            ui.busy("tunnel", ui.act(&world, WorldAction::SetTunnel(tunnel))).await;
        });
        on!(ui, async page.on_diagnose() => ui.diagnose().await);
        on!(ui, async page.on_firewall() => {
            let world = ui.state.borrow().world.clone();
            ui.busy("firewall", ui.allow_through_firewall(&world)).await;
        });
        on!(ui, async page.on_ports() => {
            let world = ui.state.borrow().world.clone();
            ui.busy("ports", ui.call(Request::OpenPorts { world })).await;
        });
        on!(ui, async page.on_make_copy() => if let Some(world) = ui.current() {
            let name = ui.ask_text("Make a copy", "", "Name of the copy", &format!("{} copy", world.name), "Make the copy").await;
            if let Some(name) = name {
                ui.busy("copy", ui.act(&world.id, WorldAction::Clone(name))).await;
            }
        });
        on!(ui, async page.on_save_file() => ui.export_world().await);
        on!(ui, async page.on_delete() => if let Some(world) = ui.current() {
            let heading = format!("Delete {}?", world.name);
            let question = Confirm { heading: &heading, text: "It is backed up first, and its backups stay in the backups folder.", ok: "Delete", danger: true, ..Default::default() };
            if ui.confirm(question).await && ui.busy("delete", ui.act(&world.id, WorldAction::Delete)).await.is_some() {
                // Without the world its page closes.
                ui.refresh().await;
            }
        });
    }

    /// `fresh` when the tab just opened: what was typed in it before is gone.
    pub async fn load_world_settings(&self, fresh: bool) {
        let id = self.state.borrow().world.clone();
        let (settings, rules) = both(self.act(&id, WorldAction::Settings), self.act(&id, WorldAction::GameRules)).await;
        if !self.still_on(&id, Tab::Settings) {
            return;
        }
        let (settings, rules) = match (settings, rules) {
            (Ok(settings), Ok(rules)) => (settings.data, rules.data),
            (Err(words), _) | (_, Err(words)) => return self.tab_failed(&words),
        };
        let mut settings = Setting::list(&settings);
        settings.retain(|s| !ELSEWHERE.contains(&s.key.as_str()));
        self.show_world_settings(&settings);
        fill(&self.world_settings.rules, list(&rules, "rules").iter().map(rule_view).collect());
        self.show_world_fields(fresh);
        self.tab_ready();
    }

    /// The settings of the server, each in its section. The ones without a section of their own
    /// stand under Advanced.
    fn show_world_settings(&self, settings: &[Setting]) {
        let page = &self.world_settings;
        let mut form = page.form.borrow_mut();
        form.start(settings);
        let sections = [("game", &page.game), ("who_can_join", &page.who), ("performance", &page.performance), ("chat", &page.chat)];
        for (name, rows) in sections {
            fill(rows, settings.iter().filter(|s| s.section == name).map(|s| form.row(s)).collect());
        }
        let others = settings.iter().filter(|s| sections.iter().all(|(name, _)| s.section != *name));
        fill(&page.advanced, others.map(|s| form.row(s)).collect());
        self.window.global::<view::WorldSettings>().set_dirty(form.is_dirty());
    }

    /// The first part of the tab, which comes from the status: name, picture, version and account.
    fn show_world_fields(&self, fresh: bool) {
        let Some(world) = self.current() else { return };
        let page = self.window.global::<view::WorldSettings>();
        let tunnel = world.tunnel.clone().unwrap_or_default();
        let before = self.world_settings.typed.replace(Some((world.name.clone(), tunnel.clone())));
        let is_new = |now: &str, before: Option<&String>| fresh || before.is_none_or(|before| before != now);
        if is_new(&world.name, before.as_ref().map(|(name, _)| name)) {
            page.set_name(world.name.as_str().into());
        }
        if is_new(&tunnel, before.as_ref().map(|(_, tunnel)| tunnel)) {
            page.set_tunnel(tunnel.into());
        }
        page.set_stopped(world.is_stopped());
        page.set_version(world.version.as_str().into());
        page.set_picture(self.world_picture(&world, Spot::Small));
        page.set_has_picture(world.picture.is_some());
        let state = self.state.borrow();
        let newer: Vec<&String> = state.versions.iter().filter(|v| newer(v, &world.version)).collect();
        if fresh || page.get_newer_index() as usize >= newer.len() {
            page.set_newer_index(0);
        }
        page.set_newer(texts(newer));
        let accounts = &state.status.accounts;
        let names = ["None: only your network"].into_iter().chain(accounts.iter().map(|a| a.gamertag.as_str()));
        page.set_accounts(texts(names));
        page.set_account(accounts.iter().position(|a| Some(&a.id) == world.account.as_ref()).map_or(0, |at| at as i32 + 1));
    }

    /// Changes something the status tells about a world, then shows the tab as it is now.
    async fn change_world(&self, key: &str, world: &str, action: WorldAction) {
        self.busy(key, self.act(world, action)).await;
        self.refresh().await;
        self.reload(world, Tab::Settings);
    }

    async fn change_picture(&self) {
        let world = self.state.borrow().world.clone();
        let Some(path) = self.choose(PickKind::Picture, "Choose a picture for the world").await else { return };
        if self.busy("picture", self.act(&world, WorldAction::SetPicture(path))).await.is_some() {
            self.open_world.picture_changed(&world);
            self.refresh().await;
            self.show_head();
            self.reload(&world, Tab::Settings);
        }
    }

    async fn move_version(&self) {
        let Some(world) = self.current() else { return };
        let page = self.window.global::<view::WorldSettings>();
        let Some(version) = page.get_newer().row_data(page.get_newer_index() as usize) else { return };
        let question = Confirm {
            heading: &format!("Move to {version}?"),
            text: &format!("{} is backed up first. A world never goes back to an older version.", world.name),
            ok: "Move it",
            ..Default::default()
        };
        if self.confirm(question).await {
            self.change_world("version", &world.id, WorldAction::SetVersion(version.into())).await;
        }
    }

    async fn diagnose(&self) {
        let world = self.state.borrow().world.clone();
        let Some(reply) = self.quietly("diagnose", self.call(Request::Diagnose { world })).await else { return };
        let finding = |f: &Json| view::FindingView { ok: flag(f, "ok"), title: text(f, "title").into(), words: text(f, "words").into(), fix: text(f, "fix").into() };
        let findings: Vec<_> = list(&reply.data, "findings").iter().map(finding).collect();
        self.window.global::<view::Findings>().set_list(ModelRc::new(VecModel::from(findings)));
        self.open_sheet(view::Sheet::Findings);
    }

    async fn export_world(&self) {
        let Some(world) = self.current() else { return };
        let Some(folder) = self.choose(PickKind::Folder, "Choose where to save the .mcworld file").await else { return };
        let safe: String = world.name.chars().map(|c| if c.is_control() || "<>:\"/\\|?*".contains(c) { '_' } else { c }).collect();
        let name = if safe.trim().is_empty() { "world" } else { safe.trim() };
        let path = format!("{}\\{name}.mcworld", folder.trim_end_matches(['\\', '/']));
        self.busy("export", self.act(&world.id, WorldAction::Export(path))).await;
    }
}

fn rule_view(rule: &Json) -> view::RuleView {
    let name = text(rule, "name");
    let label = RULES.iter().find(|(rule, _)| *rule == name).map_or(name.as_str(), |(_, words)| words);
    view::RuleView {
        label: label.into(),
        is_switch: text(rule, "kind") == "bool",
        value: rule.get("value").map(plain).unwrap_or_default().into(),
        name: name.into(),
    }
}
