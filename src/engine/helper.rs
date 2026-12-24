//! The jobs that need administrator rights. Task 13 runs them in an elevated copy of oc24.exe.

use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AdminJob {
    /// An inbound firewall rule for one world's server, for every network profile (lesson 3).
    FirewallAllow { exe: PathBuf, name: String },
    /// The logon task that starts the engine with Windows.
    Autostart { exe: PathBuf, on: bool },
}

use crate::error::{Error, Result};
use crate::server::layout::world_dir;
use std::path::Path;

const RULE_PREFIX: &str = "One Click 24 ";
const TASK_NAME: &str = "One Click 24";

impl AdminJob {
    /// The words after `--admin` that ask the elevated copy for this job.
    pub fn to_args(&self) -> Vec<String> {
        match self {
            AdminJob::FirewallAllow { exe, name } => vec!["firewall".into(), exe.to_string_lossy().into_owned(), name.clone()],
            AdminJob::Autostart { exe, on } => vec!["autostart".into(), exe.to_string_lossy().into_owned(), if *on { "on" } else { "off" }.into()],
        }
    }
}

/// The arguments of `oc24.exe` for `job`. The elevated copy does not inherit `OC24_HOME`, so the
/// install folder travels in them: `--admin <home> <job...>`.
pub fn admin_args(job: &AdminJob, home: &Path) -> Vec<String> {
    let mut args = vec!["--admin".to_string(), home.to_string_lossy().into_owned()];
    args.extend(job.to_args());
    args
}

/// Asks the user through UAC to run `job` in an elevated `oc24.exe`, and waits. Call it from
/// the program the user is looking at (oc24cli, later the window): Windows shows the prompt in
/// front only for the program in the foreground.
pub fn run_elevated(oc24: &Path, job: &AdminJob, home: &Path) -> Result<()> {
    run_admin_args(oc24, &admin_args(job, home))
}

/// As `run_elevated`, with arguments the engine prepared.
pub fn run_admin_args(oc24: &Path, args: &[String]) -> Result<()> {
    match crate::win::elevate::run_as_admin(oc24, args)? {
        0 => Ok(()),
        2 => Err(Error::Invalid("The administrator helper refused the job.".into())),
        code => Err(Error::Invalid(format!("The administrator helper failed (exit code {code})."))),
    }
}

/// Reads and checks a job in the elevated copy. Only the fixed list passes, and only for files
/// that belong to this install.
pub fn job_from_args(args: &[String], home: &Path) -> Result<AdminJob> {
    let me = std::env::current_exe().map_err(|e| Error::io("finding oc24.exe", &e))?;
    job_from_args_with(args, home, &me)
}

fn job_from_args_with(args: &[String], home: &Path, me: &Path) -> Result<AdminJob> {
    let refuse = |why: &str| Err(Error::Invalid(format!("Refused: {why}.")));
    match args {
        [kind, exe, name] if kind == "firewall" => {
            let exe = PathBuf::from(exe);
            if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric()) {
                return refuse("a world id has only letters and digits");
            }
            if exe != world_dir(home, name).join("bedrock_server.exe") {
                return refuse("the program is not a world's bedrock_server.exe");
            }
            if !exe.is_file() {
                return refuse("the program does not exist");
            }
            Ok(AdminJob::FirewallAllow { exe, name: name.clone() })
        }
        [kind, exe, on] if kind == "autostart" => {
            let on = match on.as_str() {
                "on" => true,
                "off" => false,
                _ => return refuse("autostart is on or off"),
            };
            if !Path::new(exe).as_os_str().eq_ignore_ascii_case(me.as_os_str()) {
                return refuse("only oc24.exe itself can start with Windows");
            }
            Ok(AdminJob::Autostart { exe: me.to_path_buf(), on })
        }
        _ => refuse("unknown job"),
    }
}

/// One program run of a job.
#[derive(Debug)]
struct Command {
    program: &'static str,
    args: Vec<String>,
    /// False for clean-up steps whose failure means there was nothing to clean up.
    must_succeed: bool,
}

/// Windows ends a task when the PC goes to battery and after three days, unless told otherwise.
/// Both would take the servers down with the engine: one blink of the power did on 2026-12-24.
/// `schtasks` has no switch for either.
const TASK_SETTINGS: &str = r"$ErrorActionPreference = 'Stop'; $task = Get-ScheduledTask -TaskName 'One Click 24' -TaskPath '\'; $task.Settings.StopIfGoingOnBatteries = $false; $task.Settings.DisallowStartIfOnBatteries = $false; $task.Settings.ExecutionTimeLimit = 'PT0S'; $null = Set-ScheduledTask -InputObject $task";

fn commands(job: &AdminJob, user: &str) -> Vec<Command> {
    let strings = |items: &[&str]| items.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    match job {
        AdminJob::FirewallAllow { exe, name } => {
            let rule = format!("name=\"{RULE_PREFIX}{name}\"");
            let mut add = strings(&["advfirewall", "firewall", "add", "rule"]);
            add.extend([rule.clone(), "dir=in".into(), "action=allow".into(), format!("program=\"{}\"", exe.display()), "profile=any".into(), "enable=yes".into()]);
            let mut delete = strings(&["advfirewall", "firewall", "delete", "rule"]);
            delete.push(rule);
            vec![Command { program: "netsh", args: delete, must_succeed: false }, Command { program: "netsh", args: add, must_succeed: true }]
        }
        AdminJob::Autostart { exe, on: true } => {
            let mut args = strings(&["/create", "/tn", TASK_NAME, "/tr"]);
            args.push(format!("\"{}\" --engine", exe.display()));
            // /it: runs only while the user is signed in, so no password is stored or asked for.
            args.extend(strings(&["/sc", "onlogon", "/ru", user, "/it", "/rl", "LIMITED", "/f"]));
            let mut settings = strings(&["-NoProfile", "-NonInteractive", "-Command"]);
            settings.push(TASK_SETTINGS.into());
            vec![Command { program: "schtasks", args, must_succeed: true }, Command { program: "powershell", args: settings, must_succeed: true }]
        }
        AdminJob::Autostart { on: false, .. } => vec![Command { program: "schtasks", args: strings(&["/delete", "/tn", TASK_NAME, "/f"]), must_succeed: false }],
    }
}

/// One netsh or schtasks run takes seconds; anything longer is stuck.
const JOB_LIMIT: std::time::Duration = std::time::Duration::from_secs(60);

/// Runs a job command with nothing to read on stdin, so a question it asks ends it at once, and
/// ends it after `limit`.
fn run_limited(command: &mut std::process::Command, limit: std::time::Duration) -> Result<std::process::ExitStatus> {
    use std::process::Stdio;
    let mut child = command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().map_err(|e| Error::io("running the administrator job", &e))?;
    let end = std::time::Instant::now() + limit;
    loop {
        if let Some(status) = child.try_wait().map_err(|e| Error::io("running the administrator job", &e))? {
            return Ok(status);
        }
        if std::time::Instant::now() >= end {
            let _ = child.kill();
            let _ = child.wait();
            return Err(Error::Invalid("The administrator job did not finish in time.".into()));
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

/// Runs a checked job. Only the elevated copy calls this.
pub fn perform(job: &AdminJob) -> Result<()> {
    use std::os::windows::process::CommandExt;
    let user = match (std::env::var("USERDOMAIN"), std::env::var("USERNAME")) {
        (Ok(domain), Ok(name)) => format!("{domain}\\{name}"),
        _ => return Err(Error::Invalid("The Windows user name is unknown.".into())),
    };
    for command in commands(job, &user) {
        let mut run = std::process::Command::new(command.program);
        run.creation_flags(0x0800_0000);
        for arg in &command.args {
            // netsh wants `name="..."` exactly; schtasks reads normal quoting.
            if command.program == "netsh" {
                run.raw_arg(arg);
            } else {
                run.arg(arg);
            }
        }
        let status = run_limited(&mut run, JOB_LIMIT)?;
        if command.must_succeed && !status.success() {
            return Err(Error::Invalid(format!("{} failed (exit code {}).", command.program, status.code().unwrap_or(-1))));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::layout::world_dir;

    struct Home(PathBuf);
    impl Drop for Home {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn home() -> Home {
        let dir = std::env::temp_dir().join(format!("oc24-helper-{}", crate::codec::hex(&crate::win::crypto::random::<6>().unwrap())));
        let world = world_dir(&dir, "a1");
        std::fs::create_dir_all(&world).unwrap();
        std::fs::write(world.join("bedrock_server.exe"), b"MZ").unwrap();
        Home(dir)
    }

    fn args(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    fn firewall(home: &Path, exe: &Path, name: &str) -> Result<AdminJob> {
        job_from_args_with(&args(&["firewall", &exe.to_string_lossy(), name]), home, Path::new(r"C:\oc24\oc24.exe"))
    }

    #[test]
    fn firewall_job_only_for_world_exes() {
        let h = home();
        let good = world_dir(&h.0, "a1").join("bedrock_server.exe");
        assert_eq!(firewall(&h.0, &good, "a1").unwrap(), AdminJob::FirewallAllow { exe: good.clone(), name: "a1".into() });
        assert!(firewall(&h.0, Path::new(r"C:\Windows\System32\cmd.exe"), "a1").is_err());
        let sneaky = world_dir(&h.0, "a1").join("..").join("a1").join("bedrock_server.exe");
        assert!(firewall(&h.0, &sneaky, "a1").is_err(), "a .. in the path");
        assert!(firewall(&h.0, &good, "b2").is_err(), "the name must be the world's id");
        assert!(firewall(&h.0, &world_dir(&h.0, "b2").join("bedrock_server.exe"), "b2").is_err(), "a missing file");
        assert!(firewall(&h.0, &world_dir(&h.0, "a\"1").join("bedrock_server.exe"), "a\"1").is_err(), "a quote in the id");
        assert!(firewall(&h.0, &world_dir(&h.0, "a1").join("other.exe"), "a1").is_err());
    }

    #[test]
    fn firewall_command_line_is_exact() {
        let exe = PathBuf::from(r"C:\Minecraft Server\worlds\a1\bedrock_server.exe");
        let commands = commands(&AdminJob::FirewallAllow { exe, name: "a1".into() }, r"PC\abu");
        assert_eq!(commands.len(), 2);
        assert_eq!(commands[0].program, "netsh");
        assert_eq!(commands[0].args, args(&["advfirewall", "firewall", "delete", "rule", "name=\"One Click 24 a1\""]));
        assert!(!commands[0].must_succeed, "deleting a rule that is not there is fine");
        assert_eq!(commands[1].program, "netsh");
        assert_eq!(
            commands[1].args,
            args(&["advfirewall", "firewall", "add", "rule", "name=\"One Click 24 a1\"", "dir=in", "action=allow", r#"program="C:\Minecraft Server\worlds\a1\bedrock_server.exe""#, "profile=any", "enable=yes"])
        );
        assert!(commands[1].must_succeed);
    }

    #[test]
    fn autostart_command_lines_are_exact() {
        let exe = PathBuf::from(r"C:\Program Files\One Click 24\oc24.exe");
        let on = commands(&AdminJob::Autostart { exe: exe.clone(), on: true }, r"PC\abu");
        assert_eq!(on.len(), 2);
        assert_eq!(on[0].program, "schtasks");
        assert_eq!(
            on[0].args,
            args(&["/create", "/tn", "One Click 24", "/tr", r#""C:\Program Files\One Click 24\oc24.exe" --engine"#, "/sc", "onlogon", "/ru", r"PC\abu", "/it", "/rl", "LIMITED", "/f"])
        );
        let off = commands(&AdminJob::Autostart { exe, on: false }, r"PC\abu");
        assert_eq!(off[0].args, args(&["/delete", "/tn", "One Click 24", "/f"]));
        assert!(!off[0].must_succeed, "turning off a task that is not there is fine");
    }

    #[test]
    fn a_job_command_never_waits_for_typing_or_forever() {
        let mut asks = std::process::Command::new("cmd");
        asks.args(["/c", "set /p answer=Password: "]);
        let started = std::time::Instant::now();
        assert!(run_limited(&mut asks, std::time::Duration::from_secs(20)).is_ok(), "stdin is empty, so a prompt ends at once");
        assert!(started.elapsed() < std::time::Duration::from_secs(10));
        let mut slow = std::process::Command::new("ping");
        slow.args(["-n", "30", "127.0.0.1"]);
        let started = std::time::Instant::now();
        assert!(run_limited(&mut slow, std::time::Duration::from_secs(1)).is_err());
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
    }

    #[test]
    fn unknown_job_is_refused() {
        let h = home();
        let me = Path::new(r"C:\oc24\oc24.exe");
        for bad in [&[][..], &["format", "C:"][..], &["autostart", r"C:\other.exe", "on"][..], &["autostart", r"C:\oc24\oc24.exe", "maybe"][..], &["firewall"][..]] {
            assert!(job_from_args_with(&args(bad), &h.0, me).is_err(), "{bad:?}");
        }
        assert_eq!(job_from_args_with(&args(&["autostart", r"C:\oc24\oc24.exe", "off"]), &h.0, me).unwrap(), AdminJob::Autostart { exe: me.to_path_buf(), on: false });
    }

    #[test]
    fn admin_arguments_carry_the_home() {
        let h = home();
        let me = Path::new(r"C:\oc24\oc24.exe");
        let job = AdminJob::FirewallAllow { exe: world_dir(&h.0, "a1").join("bedrock_server.exe"), name: "a1".into() };
        let args = admin_args(&job, &h.0);
        assert_eq!(args[..2], ["--admin".to_string(), h.0.to_string_lossy().into_owned()]);
        assert_eq!(job_from_args_with(&args[2..], &h.0, me).unwrap(), job);
    }

    #[test]
    fn jobs_round_trip_through_arguments() {
        let h = home();
        let me = Path::new(r"C:\oc24\oc24.exe");
        let exe = world_dir(&h.0, "a1").join("bedrock_server.exe");
        for job in [AdminJob::FirewallAllow { exe, name: "a1".into() }, AdminJob::Autostart { exe: me.to_path_buf(), on: true }] {
            assert_eq!(job_from_args_with(&job.to_args(), &h.0, me).unwrap(), job);
        }
    }
}
