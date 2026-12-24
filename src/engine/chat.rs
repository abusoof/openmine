//! A world's chat: what players write, what the app writes to them, who came and who went. It is
//! kept beside the world, in `chat.jsonl`, one message per line.

use super::*;
use crate::server::chat::{self, Heard};
use crate::server::packs::beta_waiting;

const FILE: &str = "chat.jsonl";
/// How many of the newest messages a client gets.
const SHOWN: usize = 200;
/// How much of the end of the file is read for them.
const TAIL: u64 = 256 << 10;
/// A file that grew over this keeps only its end.
const LIMIT: u64 = 4 << 20;
/// The name the game shows in front of what the app writes.
const SERVER: &str = "Server";

impl Inner {
    fn chat_path(&self, id: &str) -> PathBuf {
        world_dir(&self.home, id).join(FILE)
    }

    /// Adds one message to the world's chat. `said`: someone wrote it.
    fn note_chat(&self, id: &str, said: bool, name: &str, xuid: &str, text: &str) {
        let at = (self.probes.now)().minute();
        let line = obj(vec![("at", s(at)), ("said", Json::Bool(said)), ("name", s(name)), ("xuid", s(xuid)), ("text", s(text))]);
        let path = self.chat_path(id);
        let _held = lock(&self.chat_file);
        let written = (|| {
            use std::io::Write;
            let mut file = std::fs::OpenOptions::new().create(true).append(true).open(&path)?;
            file.write_all(format!("{line}\n").as_bytes())?;
            Ok::<u64, std::io::Error>(file.metadata()?.len())
        })();
        match written {
            Ok(length) if length > LIMIT => {
                let _ = crate::app::config::write_atomic(&path, worlds::read_tail(&path, TAIL).as_bytes());
            }
            Ok(_) => {}
            Err(e) => crate::log::line(LOG, &format!("The chat of world {id} could not be saved: {e}")),
        }
    }

    /// Someone came or went.
    pub(super) fn chat_player(&self, id: &str, joined: bool, name: &str, xuid: &str) {
        self.note_chat(id, false, name, xuid, &format!("{name} {}", if joined { "joined" } else { "left" }));
    }

    pub(super) fn chat_heard(&self, id: &str, heard: &Heard) {
        match heard {
            Heard::Ready => {
                lock(&self.chatting).insert(id.to_string());
            }
            Heard::Said { name, text } => {
                let xuid = lock(&self.xuids).get(name).cloned().unwrap_or_default();
                self.note_chat(id, true, name, &xuid, text);
            }
        }
    }

    /// `off` until the chat's script may run in the world, `waiting` when it may after a restart,
    /// `failed` when the server runs without it, else `on`.
    fn chat_state(&self, id: &str, runner: &WorldRunner) -> Result<&'static str> {
        let running = matches!(runner.state(), WorldState::Running { .. });
        if running && lock(&self.chatting).contains(id) {
            return Ok("on");
        }
        if beta_waiting(&self.level_dir(id)?) {
            return Ok(if running { "waiting" } else { "on" });
        }
        // A world that never started has no level.dat yet.
        if !self.read_level(id).is_ok_and(|(_, dat)| chat::fits(&dat)) {
            return Ok("off");
        }
        // Until the first measurement the server has just started, and the script may still come.
        Ok(if running && runner.ticks().is_some() { "failed" } else { "on" })
    }

    pub(super) fn chat_of(&self, id: &str, runner: &WorldRunner) -> Result<Reply> {
        let state = self.chat_state(id, runner)?;
        let text = worlds::read_tail(&self.chat_path(id), TAIL);
        let mut messages: Vec<Json> = text.lines().rev().filter_map(|line| Json::parse(line).ok()).take(SHOWN).collect();
        messages.reverse();
        let mut pictures: HashMap<String, Json> = HashMap::new();
        for message in &mut messages {
            let xuid = message.get("xuid").and_then(Json::str).unwrap_or_default().to_string();
            let picture = pictures.entry(xuid).or_insert_with_key(|xuid| self.picture_of(xuid)).clone();
            if let Json::Obj(fields) = message {
                fields.push(("picture".to_string(), picture));
            }
        }
        Ok(Reply::done("Chat").with(obj(vec![("state", s(state)), ("messages", Json::Arr(messages))])))
    }

    pub(super) fn say(&self, id: &str, runner: &WorldRunner, text: &str) -> Result<Reply> {
        let text = chat::clean(text);
        if text.is_empty() {
            return Err(Error::Invalid("Write something first.".into()));
        }
        if text.chars().count() > chat::LONGEST {
            return Err(Error::Invalid(format!("A message can have up to {} letters.", chat::LONGEST)));
        }
        if matches!(runner.state(), WorldState::Running { players } if players.is_empty()) {
            return Err(Error::Invalid("Nobody plays right now, so nobody would see it.".into()));
        }
        runner.send_command(&chat::say_command(&text))?;
        self.note_chat(id, true, SERVER, "", &text);
        Ok(Reply::done("Sent."))
    }

    /// Turns on Minecraft's Beta APIs experiment, which is all the chat waits for (see
    /// [`chat::fits`]). A running world takes it when it restarts.
    pub(super) fn turn_on_chat(&self, id: &str, runner: &WorldRunner) -> Result<Reply> {
        let waits = self.set_experiment(id, runner, "gametest", true)?;
        let mut reply = self.saved_until_restart(id, if waits { vec!["chat".into()] } else { Vec::new() });
        reply.message = format!("The chat shows here after the world {}.", if waits { "restarts" } else { "starts" });
        Ok(reply)
    }
}
