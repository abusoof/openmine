//! Shows a running Bedrock server in the friends list of an Xbox account.

use oc24::auth::{Auth, SavedLogin, request_code, wait_for_code};
use oc24::bds::Bds;
use oc24::bot::core::{BotSettings, Finish};
use oc24::bot::runner::Bot;
use oc24::error::Error;
use oc24::win::http::WinHttp;
use oc24::win::process::{on_stop_request, quick_edit_off, single_instance};
use std::net::{Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

const USAGE: &str = "Usage:
  ocbot check [--port 19132]               Show what the local server says about itself
  ocbot login --data <folder>              Sign in to the Xbox account of the bot
  ocbot run --data <folder> [--port 19132] Show the server to friends until Ctrl+C";

const FAILED: u8 = 1;
const WRONG_USAGE: u8 = 2;
const SIGN_IN_AGAIN: u8 = 3;

#[derive(Debug, PartialEq, Eq)]
enum Command {
    Check { port: u16 },
    Login { data: PathBuf },
    Run { data: PathBuf, port: u16 },
}

fn parse_args(args: &[String]) -> Result<Command, String> {
    let Some((command, options)) = args.split_first() else { return Err(USAGE.into()) };
    let (mut data, mut port) = (None, None);
    let mut options = options.iter();
    while let Some(option) = options.next() {
        match option.as_str() {
            "--data" => data = Some(PathBuf::from(options.next().ok_or("--data needs a folder after it.")?)),
            "--port" => {
                let number = options.next().and_then(|p| p.parse::<u16>().ok()).filter(|p| *p != 0);
                port = Some(number.ok_or("The port must be a number from 1 to 65535.")?);
            }
            other => return Err(format!("Unknown option: {other}\n{USAGE}")),
        }
    }
    let needed = |data: Option<PathBuf>| data.ok_or(format!("Add the folder of the account: --data <folder>\n{USAGE}"));
    let unused = |name: &str| Err(format!("{command} does not use {name}.\n{USAGE}"));
    match command.as_str() {
        "check" if data.is_some() => unused("--data"),
        "check" => Ok(Command::Check { port: port.unwrap_or(19132) }),
        "login" if port.is_some() => unused("--port"),
        "login" => Ok(Command::Login { data: needed(data)? }),
        "run" => Ok(Command::Run { data: needed(data)?, port: port.unwrap_or(19132) }),
        other => Err(format!("Unknown command: {other}\n{USAGE}")),
    }
}

/// OneDrive locks and uploads files while they are used, and a login must not leave this computer.
fn in_onedrive(folder: &Path) -> bool {
    folder.components().any(|part| part.as_os_str().to_string_lossy().to_lowercase().starts_with("onedrive"))
}

fn server(port: u16) -> SocketAddr {
    (Ipv4Addr::LOCALHOST, port).into()
}

fn check(port: u16) -> Result<(), Error> {
    let status = Bds { addr: server(port) }.status()?;
    println!("World:   {}", status.level);
    println!("Name:    {}", status.name);
    println!("Version: {} (protocol {})", status.version, status.protocol);
    println!("Players: {}/{}", status.players, status.max_players);
    Ok(())
}

fn login(data: &Path) -> Result<(), Error> {
    let http = Arc::new(WinHttp::new()?);
    let code = request_code(&*http)?;
    println!("1. Open this page in any browser: {}", code.verification_uri);
    println!("2. Enter this code: {}", code.user_code);
    println!("3. Sign in with the Xbox account of the bot. Do not use the account you play with.");
    println!("Waiting...");
    let saved = wait_for_code(&*http, &code, &|ms| std::thread::sleep(Duration::from_millis(ms)))?;
    saved.save(data)?;
    let profile = Auth::new(http, saved, data.to_path_buf())?.profile()?;
    println!("Signed in as {} ({}).", profile.gamertag, profile.xuid);
    Ok(())
}

fn run(data: &Path, port: u16) -> Result<Finish, Error> {
    let saved = match SavedLogin::load(data) {
        Ok(Some(saved)) => saved,
        Ok(None) => return Err(Error::SignInAgain("nobody has signed in with this folder yet".into())),
        Err(e) => return Err(Error::SignInAgain(format!("the saved login cannot be read ({e})"))),
    };
    let Some(_guard) = single_instance(&format!("oc24-bot-{}", saved.device_id))? else {
        println!("The bot of this account is already running.");
        return Ok(Finish::Stopped);
    };
    let _console = quick_edit_off();
    let net = Arc::new(WinHttp::new()?);
    let auth = Arc::new(Auth::new(net.clone(), saved, data.to_path_buf())?);
    let bot = Bot::new(auth, server(port), BotSettings::default(), net.clone(), net);
    let handle = bot.handle();
    on_stop_request(move || handle.stop())?;
    bot.run()
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args_os().skip(1).map(|a| a.to_string_lossy().into_owned()).collect();
    let command = match parse_args(&args) {
        Ok(command) => command,
        Err(message) => {
            eprintln!("{message}");
            return ExitCode::from(WRONG_USAGE);
        }
    };
    let result = match &command {
        Command::Check { port } => check(*port).map(|()| Finish::Stopped),
        Command::Login { data } | Command::Run { data, .. } if in_onedrive(data) => {
            eprintln!("Choose a folder outside OneDrive, for example C:\\MinecraftServer\\accounts\\bot.");
            return ExitCode::from(WRONG_USAGE);
        }
        Command::Login { data } => login(data).map(|()| Finish::Stopped),
        Command::Run { data, port } => run(data, *port),
    };
    match result {
        Ok(Finish::Stopped) => ExitCode::SUCCESS,
        Ok(Finish::SignInAgain) => ExitCode::from(SIGN_IN_AGAIN),
        Err(Error::SignInAgain(why)) => {
            eprintln!("Sign in with \"ocbot login\" first: {why}.");
            ExitCode::from(SIGN_IN_AGAIN)
        }
        Err(e) => {
            eprintln!("Failed: {e}.");
            ExitCode::from(FAILED)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(line: &str) -> Result<Command, String> {
        parse_args(&line.split_whitespace().map(String::from).collect::<Vec<_>>())
    }

    #[test]
    fn understands_every_command() {
        assert_eq!(parse("check"), Ok(Command::Check { port: 19132 }));
        assert_eq!(parse("check --port 19134"), Ok(Command::Check { port: 19134 }));
        assert_eq!(parse("login --data C:\\a"), Ok(Command::Login { data: "C:\\a".into() }));
        assert_eq!(parse("run --data C:\\a"), Ok(Command::Run { data: "C:\\a".into(), port: 19132 }));
        assert_eq!(parse("run --port 7 --data C:\\a"), Ok(Command::Run { data: "C:\\a".into(), port: 7 }));
    }

    #[test]
    fn explains_wrong_usage() {
        for (line, word) in [
            ("", "Usage"),
            ("fly", "fly"),
            ("login", "--data"),
            ("run --port 5", "--data"),
            ("run --data", "--data"),
            ("check --port 0", "port"),
            ("check --port 70000", "port"),
            ("check --port", "port"),
            ("check --data x", "--data"),
            ("login --data x --port 5", "--port"),
            ("check extra", "extra"),
        ] {
            let message = parse(line).unwrap_err();
            assert!(message.contains(word), "{line}: {message}");
        }
    }

    #[test]
    fn refuses_onedrive_folders() {
        assert!(in_onedrive(Path::new("C:\\Users\\me\\OneDrive\\Desktop\\bot")));
        assert!(in_onedrive(Path::new("C:\\Users\\me\\onedrive - Work\\bot")));
        assert!(!in_onedrive(Path::new("C:\\MinecraftServer\\accounts\\test")));
    }
}
