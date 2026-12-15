//! Keeping the computer awake while a world runs (CLAUDE.md lesson 4).

use std::sync::mpsc::{Sender, channel};

const ES_CONTINUOUS: u32 = 0x8000_0000;
const ES_SYSTEM_REQUIRED: u32 = 0x0000_0001;
const ES_AWAYMODE_REQUIRED: u32 = 0x0000_0040;

/// While this lives, Windows does not sleep. The request belongs to a thread, so one thread
/// holds it and lets it go when the guard is dropped.
pub struct Awake {
    release: Option<Sender<()>>,
}

impl Drop for Awake {
    fn drop(&mut self) {
        drop(self.release.take());
    }
}

pub fn keep_awake() -> Awake {
    let (release, wait) = channel::<()>();
    std::thread::spawn(move || {
        // SAFETY: a plain call with flag values.
        unsafe { SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED | ES_AWAYMODE_REQUIRED) };
        let _ = wait.recv();
        // SAFETY: as above; clears this thread's request.
        unsafe { SetThreadExecutionState(ES_CONTINUOUS) };
    });
    Awake { release: Some(release) }
}

/// Whether `powercfg /a` lists Modern Standby (S0) as available, where an AC blip can freeze
/// desktop programs. The first section of its output lists what is available, in any language.
pub fn modern_standby_available() -> bool {
    use std::os::windows::process::CommandExt;
    let output = std::process::Command::new("powercfg").arg("/a").creation_flags(0x0800_0000).output();
    output.is_ok_and(|o| lists_s0(&String::from_utf8_lossy(&o.stdout)))
}

fn lists_s0(text: &str) -> bool {
    let mut lines = text.lines().skip_while(|l| l.trim().is_empty());
    lines.next();
    lines.take_while(|l| l.starts_with(' ') || l.starts_with('\t')).any(|l| l.contains("(S0"))
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn SetThreadExecutionState(flags: u32) -> u32;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn standby_list_is_read_from_the_first_section_only() {
        let s0 = "The following sleep states are available on this system:\r\n    Standby (S0 Low Power Idle) Network Connected\r\n    Hibernate\r\n\r\nThe following sleep states are not available on this system:\r\n    Standby (S1)\r\n";
        let s3 = "The following sleep states are available on this system:\r\n    Standby (S3)\r\n\r\nThe following sleep states are not available on this system:\r\n    Standby (S0 Low Power Idle)\r\n        The system firmware does not support this standby state.\r\n";
        assert!(lists_s0(s0));
        assert!(!lists_s0(s3));
        let _awake = keep_awake();
    }
}
