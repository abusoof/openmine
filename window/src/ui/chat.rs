//! The Chat tab: what the players write, and a line to answer them.

use super::pictures::Spot;
use super::tasks::sleep;
use super::words::{flag, letter, list, some_text, text, when};
use super::{Ui, fill, on, shown, view};
use oc24::app::clock::local_now;
use oc24::engine::WorldAction;
use oc24::json::Json;
use slint::{ComponentHandle, Image, Model};

/// Messages of one person that come this close together, in minutes, stand under one name.
const TOGETHER: i32 = 5;

/// The day and the minute of that day of `2026-12-24 05:12`.
fn moment(at: &str) -> Option<(&str, i32)> {
    let (day, clock) = at.split_once(' ')?;
    let (hour, minute) = clock.split_once(':')?;
    Some((day, hour.parse::<i32>().ok()? * 60 + minute.parse::<i32>().ok()?))
}

/// `05:12` today, and with its day before that.
fn shown_time(at: &str, today: &str) -> String {
    match at.split_once(' ') {
        Some((day, clock)) if day == today => clock.to_string(),
        Some((day, clock)) => when(&format!("{day}_{}", clock.replace(':', ""))),
        None => at.to_string(),
    }
}

/// True when this message stands on its own: someone else wrote before it, or much earlier.
fn starts_anew(before: Option<&Json>, message: &Json) -> bool {
    let Some(before) = before else { return true };
    if flag(before, "said") != flag(message, "said") {
        return true;
    }
    if !flag(message, "said") {
        return false;
    }
    let (earlier, now) = (text(before, "at"), text(message, "at"));
    let near = match (moment(&earlier), moment(&now)) {
        (Some((a, from)), Some((b, to))) => a == b && to - from <= TOGETHER,
        _ => false,
    };
    !near || text(before, "name") != text(message, "name")
}

impl Ui {
    pub fn connect_chat(&self) {
        let ui = self;
        let page = ui.window.global::<view::Chat>();
        page.set_messages(shown(&ui.chat));
        on!(ui, async page.on_send() => ui.send_chat().await);
        on!(ui, async page.on_turn_on() => ui.turn_on_chat().await);
    }

    /// Shows the open world's chat for as long as the tab is open.
    pub async fn follow_chat(&self) {
        let turn = self.turn();
        let page = self.window.global::<view::Chat>();
        page.set_state(Default::default());
        page.set_text(Default::default());
        fill(&self.chat, Vec::new());
        self.read_chat(turn).await;
        page.set_opened(page.get_opened().wrapping_add(1));
        while self.same_turn(turn) {
            sleep(1000).await;
            self.read_chat(turn).await;
        }
    }

    async fn read_chat(&self, turn: u32) {
        if !self.same_turn(turn) {
            return;
        }
        let world = self.state.borrow().world.clone();
        let reply = self.act(&world, WorldAction::Chat).await;
        if !self.same_turn(turn) {
            return;
        }
        let data = match reply {
            Ok(reply) => reply.data,
            Err(words) => return self.tab_failed(&words),
        };
        self.tab_ready();
        let page = self.window.global::<view::Chat>();
        page.set_state(text(&data, "state").into());
        let today = local_now().date();
        let messages = list(&data, "messages");
        let rows = messages.iter().enumerate().map(|(at, message)| self.message_view(messages.get(at.wrapping_sub(1)), message, &today)).collect();
        fill(&self.chat, rows);
    }

    /// One message as the window draws it. `before` is the one above it.
    fn message_view(&self, before: Option<&Json>, message: &Json, today: &str) -> view::MessageView {
        let (name, at) = (text(message, "name"), shown_time(&text(message, "at"), today));
        let (said, first) = (flag(message, "said"), starts_anew(before, message));
        let picture = some_text(message, "picture").filter(|_| said && first).map(|path| {
            let name = name.clone();
            self.picture(&path, 0, Spot::Chat, move |ui, image| ui.put_chat_picture(&name, &image))
        });
        let words = text(message, "text");
        view::MessageView {
            said,
            first,
            letter: letter(&name).into(),
            name: name.into(),
            has_picture: picture.is_some(),
            picture: picture.unwrap_or_default(),
            text: if said { words.into() } else { format!("{words} · {at}").into() },
            at: at.into(),
        }
    }

    /// The picture of someone who wrote was read: it goes to all their messages.
    fn put_chat_picture(&self, name: &str, image: &Image) {
        for at in 0..self.chat.row_count() {
            if let Some(mut row) = self.chat.row_data(at)
                && row.has_picture
                && row.name == name
                && row.picture != *image
            {
                row.picture = image.clone();
                self.chat.set_row_data(at, row);
            }
        }
    }

    async fn send_chat(&self) {
        let (world, turn) = (self.state.borrow().world.clone(), self.turn());
        let page = self.window.global::<view::Chat>();
        let typed = page.get_text().trim().to_string();
        if typed.is_empty() {
            return;
        }
        page.set_text(Default::default());
        if let Err(words) = self.act(&world, WorldAction::Say(typed.clone())).await {
            self.fail(&words);
            page.set_text(typed.into());
        }
        self.read_chat(turn).await;
    }

    async fn turn_on_chat(&self) {
        let (world, turn) = (self.state.borrow().world.clone(), self.turn());
        self.busy("chat", self.act(&world, WorldAction::TurnOnChat)).await;
        self.read_chat(turn).await;
    }
}
