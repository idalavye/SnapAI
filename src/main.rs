mod app;
mod capture;
mod clipboard;
mod config;
mod display;
mod font;
mod hotkeys;
mod image;
mod ipc;
mod notify;
mod overlay;
mod record;
mod shortcuts;
mod toast;
mod tray;
mod update;
mod util;

use std::process::ExitCode;

use clap::{Parser, Subcommand, ValueEnum};

use crate::app::Action;
use crate::config::Config;

/// SnapAI — fast screenshots & screen recordings straight to the clipboard, for AI agents.
#[derive(Parser)]
#[command(name = "snapai", version, about)]
struct Cli {
    #[command(subcommand)]
    cmd: Option<Cmd>,
}

#[derive(Subcommand)]
enum Cmd {
    /// Run the menu-bar daemon (hotkeys + IPC). Default when no subcommand is given.
    Daemon,
    /// Take a screenshot (uses the running daemon if present, else standalone).
    Shot {
        #[arg(value_enum, default_value_t = ShotKind::Region)]
        kind: ShotKind,
    },
    /// Toggle recording (start if idle, stop if recording).
    Rec {
        /// Standalone mode only: stop automatically after N seconds.
        #[arg(long)]
        duration: Option<u64>,
        /// Explicit start/stop instead of toggle.
        #[arg(value_enum)]
        what: Option<RecWhat>,
    },
    /// Send a raw command to the daemon (`ping`, `shot region`, `rec stop`, `quit`).
    Ctl { words: Vec<String> },
    /// Look for a newer release; `--install` updates the running daemon and relaunches it.
    Update {
        #[arg(long)]
        install: bool,
    },
    /// Check that macOS's own screenshot shortcuts don't fire on SnapAI's hotkeys.
    Doctor,
    /// Show or create the config file.
    Config {
        /// Create the config file with defaults if it doesn't exist.
        #[arg(long)]
        init: bool,
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum ShotKind {
    Region,
    Screen,
    Window,
}

#[derive(Clone, Copy, ValueEnum)]
enum RecWhat {
    Toggle,
    Start,
    Stop,
}

fn main() -> ExitCode {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info"))
        .format_timestamp_millis()
        .init();
    let cli = Cli::parse();
    let cfg = match Config::load() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("config error: {e:#}");
            return ExitCode::FAILURE;
        }
    };

    match cli.cmd.unwrap_or(Cmd::Daemon) {
        Cmd::Daemon => {
            if ipc::daemon_running() {
                eprintln!("snapai daemon already running");
                return ExitCode::FAILURE;
            }
            match app::run(cfg, None, false) {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => {
                    eprintln!("error: {e:#}");
                    ExitCode::FAILURE
                }
            }
        }
        Cmd::Shot { kind } => {
            let (cmd, action) = match kind {
                ShotKind::Region => ("shot region", Action::ShotRegion),
                ShotKind::Screen => ("shot screen", Action::ShotScreen),
                ShotKind::Window => ("shot window", Action::ShotWindow),
            };
            via_daemon_or_oneshot(cfg, cmd, action)
        }
        Cmd::Rec { duration, what } => {
            let (cmd, action) = match what.unwrap_or(RecWhat::Toggle) {
                RecWhat::Toggle => ("rec toggle", Action::RecToggle),
                RecWhat::Start => ("rec start", Action::RecStart),
                RecWhat::Stop => ("rec stop", Action::RecStop),
            };
            if let Some(reply) = ipc::try_send(cmd) {
                return print_reply(&reply);
            }
            if matches!(action, Action::RecStop) {
                eprintln!("err no daemon running");
                return ExitCode::FAILURE;
            }
            // Standalone: record until Ctrl-C or --duration, then exit.
            let secs = duration;
            std::thread::spawn(move || {
                if let Some(s) = secs {
                    std::thread::sleep(std::time::Duration::from_secs(s));
                    app::post(app::Event::Action(Action::RecStop, None));
                }
            });
            install_sigint_stop();
            match app::run(cfg, Some(Action::RecStart), true) {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => {
                    eprintln!("error: {e:#}");
                    ExitCode::FAILURE
                }
            }
        }
        Cmd::Ctl { words } => {
            let cmd = words.join(" ");
            match ipc::try_send(&cmd) {
                Some(r) => print_reply(&r),
                None => {
                    eprintln!("err no daemon running");
                    ExitCode::FAILURE
                }
            }
        }
        Cmd::Update { install } => update_cmd(install),
        Cmd::Doctor => doctor(&cfg),
        Cmd::Config { init } => {
            let path = if init {
                match Config::ensure_file() {
                    Ok(p) => p,
                    Err(e) => {
                        eprintln!("error: {e:#}");
                        return ExitCode::FAILURE;
                    }
                }
            } else {
                Config::path()
            };
            println!("{}", path.display());
            if !path.exists() {
                println!("(not created yet — run `snapai config --init`)");
            }
            ExitCode::SUCCESS
        }
    }
}

fn via_daemon_or_oneshot(cfg: Config, cmd: &str, action: Action) -> ExitCode {
    if let Some(reply) = ipc::try_send(cmd) {
        return print_reply(&reply);
    }
    match app::run(cfg, Some(action), true) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e:#}");
            ExitCode::FAILURE
        }
    }
}

fn update_cmd(install: bool) -> ExitCode {
    if let Some(reply) = ipc::try_send(if install { "update install" } else { "update check" }) {
        return print_reply(&reply);
    }
    if install {
        eprintln!("err no daemon running (start SnapAI, then run `snapai update --install`)");
        return ExitCode::FAILURE;
    }
    match update::check() {
        Ok(Some(r)) => println!("ok {} is available (running {})\n{}", r.version, update::CURRENT, r.page_url),
        Ok(None) => println!("ok up to date ({})", update::CURRENT),
        Err(e) => {
            eprintln!("err {e:#}");
            return ExitCode::FAILURE;
        }
    }
    ExitCode::SUCCESS
}

/// Print each hotkey and whether a macOS screenshot shortcut also fires on it.
fn doctor(cfg: &Config) -> ExitCode {
    use std::str::FromStr;
    let mut conflicts = 0;
    for (spec, action) in hotkeys::configured(&cfg.hotkeys) {
        let status = match global_hotkey::hotkey::HotKey::from_str(spec) {
            Err(e) => format!("err invalid hotkey: {e}"),
            Ok(hk) => match shortcuts::system_owner(&hk) {
                Some(owner) => {
                    conflicts += 1;
                    format!("err macOS \"{owner}\" fires too")
                }
                None => "ok".to_string(),
            },
        };
        println!("{:<12} {:<16} {status}", format!("{action:?}"), spec.trim());
    }
    if conflicts == 0 {
        return ExitCode::SUCCESS;
    }
    println!("fix: {} (in the SnapAI repo; `restore` undoes it)", shortcuts::FIX);
    ExitCode::FAILURE
}

fn print_reply(reply: &str) -> ExitCode {
    if reply.starts_with("ok") {
        println!("{reply}");
        ExitCode::SUCCESS
    } else {
        eprintln!("{reply}");
        ExitCode::FAILURE
    }
}

fn install_sigint_stop() {
    extern "C" fn on_sigint(_: libc::c_int) {
        // Stop recording gracefully; the app exits once the file is finalized.
        app::post(app::Event::Action(Action::RecStop, None));
    }
    unsafe {
        libc::signal(libc::SIGINT, on_sigint as extern "C" fn(libc::c_int) as libc::sighandler_t);
        libc::signal(libc::SIGTERM, on_sigint as extern "C" fn(libc::c_int) as libc::sighandler_t);
    }
}
