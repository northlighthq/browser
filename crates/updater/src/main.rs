//! `/opt/<name>/updater`: the root step of AppImage installs (see the library's
//! documentation). Started by `pkexec` for the browser, or by the systemd timer.
//!
//! ```text
//! updater install <silent|ask|notify>   install the AppImage on standard input
//! updater update                        install the newest release now
//! updater timer                         the same, in the silent mode only
//! updater set-mode <silent|ask|notify>  change the update mode
//! updater uninstall                     remove the installation
//! ```

use package::installation::Mode;
use std::process::ExitCode;
use updater::install::{self, Host, Layout};
use updater::net::Http;
use updater::update::{self, Outcome};

const USAGE: &str = "usage: updater install <silent|ask|notify> < AppImage
       updater update | timer | uninstall
       updater set-mode <silent|ask|notify>";

/// Where the lock that keeps two runs apart lives: only root can write `/run`.
fn lock_path() -> String {
    format!("/run/{}-updater.lock", updater::NAME)
}

enum Verb {
    Install(Mode),
    Update,
    Timer,
    SetMode(Mode),
    Uninstall,
}

fn parse(args: &[String]) -> Option<Verb> {
    match args {
        [verb, mode] if verb == "install" => Mode::from_name(mode).map(Verb::Install),
        [verb, mode] if verb == "set-mode" => Mode::from_name(mode).map(Verb::SetMode),
        [verb] if verb == "update" => Some(Verb::Update),
        [verb] if verb == "timer" => Some(Verb::Timer),
        [verb] if verb == "uninstall" => Some(Verb::Uninstall),
        _ => None,
    }
}

/// Takes the lock, or says another run holds it. The descriptor stays open (and the
/// lock held) until the process exits.
fn lock() -> Result<std::fs::File, String> {
    use std::os::unix::fs::OpenOptionsExt;
    use std::os::unix::io::AsRawFd;
    let path = lock_path();
    let file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&path)
        .map_err(|e| format!("cannot open {path}: {e}"))?;
    // SAFETY: `file` is an open descriptor for the duration of the call.
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        return Err(
            "another run of the updater is installing; try again when it is done".to_string(),
        );
    }
    Ok(file)
}

/// The time, which every expiry is checked against; a clock before 1970 is refused
/// rather than read as 0, which would make every expired manifest look current.
fn now() -> Result<i64, String> {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| "the system clock is set before 1970; set it and try again".to_string())
        .and_then(|d| {
            i64::try_from(d.as_secs()).map_err(|_| "the system clock is out of range".to_string())
        })
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // Nothing of the caller's environment is used: pkexec passes the user's arguments
    // and some variables through, and a library could read others (proxies, key logs).
    let names: Vec<std::ffi::OsString> = std::env::vars_os().map(|(k, _)| k).collect();
    for name in names {
        // SAFETY: no other thread exists yet, so nothing reads the environment while
        // it changes.
        unsafe { std::env::remove_var(name) };
    }
    // SAFETY: as above, single-threaded.
    unsafe { std::env::set_var("PATH", "/usr/sbin:/usr/bin:/sbin:/bin") };
    // SAFETY: umask only changes this process's file creation mask.
    unsafe { libc::umask(0o022) };

    let Some(verb) = parse(&args) else {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    };
    // SAFETY: geteuid has no preconditions.
    if unsafe { libc::geteuid() } != 0 {
        eprintln!("error: the updater changes system files and must run as root (through pkexec)");
        return ExitCode::from(1);
    }
    let _lock = match lock() {
        Ok(lock) => lock,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::from(1);
        }
    };
    let host = Host {
        layout: Layout::system(),
        as_root: true,
        in_use: &install::in_use,
        systemctl: &install::systemctl,
    };
    let result = run(&host, verb);
    match result {
        Ok((message, warnings)) => {
            for w in warnings {
                eprintln!("warning: {w}");
            }
            println!("{message}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::from(1)
        }
    }
}

fn run(host: &Host<'_>, verb: Verb) -> Result<(String, Vec<String>), String> {
    let describe = |outcome: Outcome| match outcome {
        Outcome::Installed {
            version,
            from: None,
        } => format!("installed {version}"),
        Outcome::Installed {
            version,
            from: Some(from),
        } => format!("updated {from} to {version}"),
        Outcome::UpToDate { version } => format!("{version} is the newest release"),
        Outcome::NotSilent { mode } => {
            format!(
                "the update mode is {}: the browser tells the user instead",
                mode.name()
            )
        }
    };
    match verb {
        Verb::Install(mode) => {
            let source = updater::source::configured()?;
            let mut stdin = std::io::stdin().lock();
            let (outcome, warnings) =
                update::install_from(host, &source, &mut stdin, mode, now()?)?;
            Ok((describe(outcome), warnings))
        }
        Verb::Update | Verb::Timer => {
            let source = updater::source::configured()?;
            let net = Http::new(source.https_only);
            let timer = matches!(verb, Verb::Timer);
            let (outcome, warnings) = update::update(host, &source, &net, now()?, timer)?;
            Ok((describe(outcome), warnings))
        }
        Verb::SetMode(mode) => {
            update::set_mode(host, mode)?;
            Ok((format!("the update mode is {}", mode.name()), Vec::new()))
        }
        Verb::Uninstall => {
            let warnings = install::uninstall(host)?;
            Ok((
                format!(
                    "{} was removed; each user's profile ({}) stays",
                    updater::NAME,
                    format_args!("~/.local/share/{}", updater::NAME)
                ),
                warnings,
            ))
        }
    }
}
