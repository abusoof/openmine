//! One log line format for every part of the program: on the console in the tools, in daily
//! files in the engine.

use crate::app::clock::{LocalTime, local_now, parse_date};
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Mutex, PoisonError};

pub enum Sink {
    Console,
    Files { dir: PathBuf, keep_days: u32 },
}

enum Output {
    Console,
    Files(FileLog),
}

static OUTPUT: Mutex<Option<Output>> = Mutex::new(None);
static LISTENERS: Mutex<Vec<Sender<String>>> = Mutex::new(Vec::new());

/// Chooses where lines go. Call it once, at start. Until then they go to the console.
pub fn set_sink(sink: Sink) {
    let output = match sink {
        Sink::Console => Output::Console,
        Sink::Files { dir, keep_days } => Output::Files(FileLog::new(dir, keep_days)),
    };
    *OUTPUT.lock().unwrap_or_else(PoisonError::into_inner) = Some(output);
}

/// Every line logged after this call.
pub fn subscribe() -> Receiver<String> {
    let (tx, rx) = channel();
    LISTENERS.lock().unwrap_or_else(PoisonError::into_inner).push(tx);
    rx
}

/// Logs `2026-12-15 10:20:30 [BOT] message` in local time. Callers never pass tokens or SDP.
pub fn line(source: &str, message: &str) {
    let now = local_now();
    let text = format_line(&now, source, message);
    match &mut *OUTPUT.lock().unwrap_or_else(PoisonError::into_inner) {
        Some(Output::Files(files)) => files.write(&now, &text),
        // A closed console must not end the program.
        _ => drop(writeln!(std::io::stdout(), "{text}")),
    }
    LISTENERS.lock().unwrap_or_else(PoisonError::into_inner).retain(|l| l.send(text.clone()).is_ok());
}

fn format_line(now: &LocalTime, source: &str, message: &str) -> String {
    let text: String = message.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    format!("{} {:02}:{:02}:{:02} [{source}] {text}", now.date(), now.hour, now.minute, now.second)
}

/// `oc24-YYYY-MM-DD.log`, one per local day. Old ones are removed when a day starts.
struct FileLog {
    dir: PathBuf,
    keep_days: u32,
    open: Option<(String, File)>,
    /// A failure is reported once, on the console, until writing works again.
    failing: bool,
}

impl FileLog {
    fn new(dir: PathBuf, keep_days: u32) -> FileLog {
        FileLog { dir, keep_days, open: None, failing: false }
    }

    fn write(&mut self, now: &LocalTime, text: &str) {
        let date = now.date();
        if self.open.as_ref().is_none_or(|(day, _)| *day != date) {
            self.open = None;
            self.remove_old(now.day_number());
            let path = self.dir.join(format!("oc24-{date}.log"));
            let file = std::fs::create_dir_all(&self.dir).and_then(|()| OpenOptions::new().create(true).append(true).open(path));
            match file {
                Ok(file) => self.open = Some((date, file)),
                Err(e) => return self.report(&e),
            }
        }
        if let Some((_, file)) = &mut self.open {
            match write!(file, "{text}\r\n") {
                Ok(()) => self.failing = false,
                Err(e) => self.report(&e),
            }
        }
    }

    fn report(&mut self, error: &std::io::Error) {
        if !std::mem::replace(&mut self.failing, true) {
            let _ = writeln!(std::io::stderr(), "The log file cannot be written: {error}");
        }
    }

    fn remove_old(&self, today: i64) {
        let Ok(entries) = std::fs::read_dir(&self.dir) else { return };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let day = name.strip_prefix("oc24-").and_then(|n| n.strip_suffix(".log")).and_then(parse_date);
            if day.is_some_and(|day| today - day >= i64::from(self.keep_days)) {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::clock::LocalTime;
    use crate::auth::fake::TempDir;

    fn at(day: u8, hour: u8, minute: u8, second: u8) -> LocalTime {
        LocalTime { year: 2026, month: 12, day, hour, minute, second }
    }

    #[test]
    fn line_has_time_source_and_one_line_of_text() {
        assert_eq!(format_line(&at(15, 3, 4, 5), "BOT", "a\nb"), "2026-12-15 03:04:05 [BOT] a b");
    }

    #[test]
    fn lines_go_to_the_file_of_their_local_day() {
        let dir = TempDir::new();
        let mut log = FileLog::new(dir.0.clone(), 14);
        log.write(&at(15, 23, 59, 59), "one");
        log.write(&at(16, 0, 0, 1), "two");
        let read = |name: &str| std::fs::read_to_string(dir.0.join(name)).unwrap();
        assert_eq!(read("oc24-2026-12-15.log"), "one\r\n");
        assert_eq!(read("oc24-2026-12-16.log"), "two\r\n");
    }

    #[test]
    fn old_logs_are_deleted_but_other_files_stay() {
        let dir = TempDir::new();
        std::fs::create_dir_all(&dir.0).unwrap();
        for name in ["oc24-2026-11-01.log", "oc24-2026-12-01.log", "oc24-2026-12-02.log", "oc24-2026-12-10.log", "notes.txt", "oc24-old.log"] {
            std::fs::write(dir.0.join(name), "x").unwrap();
        }
        FileLog::new(dir.0.clone(), 14).write(&at(15, 1, 0, 0), "now");
        let mut left: Vec<String> = std::fs::read_dir(&dir.0).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        left.sort();
        assert_eq!(left, ["notes.txt", "oc24-2026-12-02.log", "oc24-2026-12-10.log", "oc24-2026-12-15.log", "oc24-old.log"]);
    }

    #[test]
    fn subscribers_see_new_lines() {
        let seen = subscribe();
        line("TEST", "subscribers_see_new_lines");
        let got = seen.recv_timeout(std::time::Duration::from_secs(1)).unwrap();
        assert!(got.ends_with("[TEST] subscribers_see_new_lines"), "{got}");
    }

    #[test]
    fn unwritable_dir_does_not_panic() {
        let dir = TempDir::new();
        std::fs::write(&dir.0, "a file where the folder should be").unwrap();
        let mut log = FileLog::new(dir.0.join("logs"), 14);
        log.write(&at(15, 1, 0, 0), "lost");
        log.write(&at(15, 1, 0, 1), "lost again");
        std::fs::remove_file(&dir.0).unwrap();
    }
}
