//! `maintainer`: the browser maintainers' tool for the files the project signs.
//!
//! It signs the browser's manifest of reviewed uBlock Origin versions (`scriptlets`)
//! and its manifest of releases (`release`). Every format and signature lives in the
//! `package` crate (uqlock/commons), which the browser uses to verify what this tool
//! writes; this binary only reads and writes files, runs `git` to check a uBlock Origin
//! checkout and asks for passphrases. The keys are ordinary key files, made with
//! `devkit key new` (uqlock/devkit).

mod passphrase;
mod release;
mod scriptlets;

use package::key::SigningKey;
use package::keyfile::{self, KEY_FILE_LEN};
use std::collections::HashMap;
use std::ffi::OsString;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

const USAGE: &str = "\
usage:
  maintainer scriptlets add <dir> <ublock-origin-checkout> --version <version> --commit <commit>
                            --key <key-file> [--days <n>] [--passphrase-file <file>]
  maintainer scriptlets remove <dir> --commit <commit> --key <key-file> [--days <n>]
                               [--passphrase-file <file>]
  maintainer release delegate <dir> --root <key-file> --to <key-file> [--days <n>]
                              [--passphrase-file <file>]
  maintainer release add <dir> <release-file>... --version <version> --date <YYYY-MM-DD>
                         --notes <https-url> --minimum <version> --key <key-file>
                         [--channel stable|beta|nightly] [--arch x86_64|aarch64]
                         [--days <n>] [--passphrase-file <file>]
  maintainer release sign <dir> --key <key-file> [--days <n>] [--passphrase-file <file>]
  maintainer release embed <dir> <AppImage> --out <file>

A passphrase file holds the passphrase, optionally followed by one line break. Without
one, the passphrase is asked for on the terminal. `scriptlets add` adds a reviewed uBlock
Origin commit, checked out clean, to the browser's manifest in <dir> and signs it with
the project's key; `scriptlets remove` drops a release from it and signs it again.
`release delegate` signs with the offline root key (--root) a delegation letting the
release key (--to; only its public half is read) sign the release manifest in <dir> for
--days days (default 365, at most 400); a delegation to a new key revokes the old one.
`release add` adds a release, made of the built files given (.tar.gz, .tar.xz, .tar.zst,
.deb, .rpm, .AppImage, .msi; their sizes and SHA-256 are computed), to the browser's
release manifest in <dir> (one per channel and architecture; --channel and --arch for a
new one, checked against an existing one); copies older than --minimum are told they
must update. `release add` and `release sign` (which signs it again with a new serial
and expiry) sign with the release key, carrying the delegation in <dir>; a manifest is
valid for --days days (default 7, at most 14).
`release embed` writes --out: the AppImage given, which the manifest in <dir> must list,
followed by that signed manifest, which the installer checks before anything else.";

/// How a command failed.
enum Failure {
    /// The command line is wrong: the usage is printed too.
    Usage(String),
    /// The command ran and failed.
    Failed(String),
}

impl From<String> for Failure {
    fn from(why: String) -> Self {
        Failure::Failed(why)
    }
}

fn main() -> ExitCode {
    let mut args = Vec::new();
    for arg in std::env::args_os().skip(1) {
        match arg.into_string() {
            Ok(arg) => args.push(arg),
            Err(arg) => {
                eprintln!("error: the argument {} is not UTF-8", arg.to_string_lossy());
                return ExitCode::from(2);
            }
        }
    }
    match run(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(Failure::Usage(why)) => {
            eprintln!("error: {why}\n\n{USAGE}");
            ExitCode::from(2)
        }
        Err(Failure::Failed(why)) => {
            eprintln!("error: {why}");
            ExitCode::FAILURE
        }
    }
}

fn run(args: &[String]) -> Result<(), Failure> {
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    match words.as_slice() {
        ["scriptlets", "add", rest @ ..] => {
            let args = Args::parse(
                rest,
                &[
                    "--version",
                    "--commit",
                    "--key",
                    "--days",
                    "--passphrase-file",
                ],
                2,
            )?;
            scriptlets::add(
                Path::new(&args.positional[0]),
                Path::new(&args.positional[1]),
                args.value("--version")
                    .ok_or_else(|| missing("--version"))?,
                args.value("--commit").ok_or_else(|| missing("--commit"))?,
                &args.required("--key")?,
                scriptlets::days(args.value("--days"))?,
                args.path("--passphrase-file"),
            )
        }
        ["scriptlets", "remove", rest @ ..] => {
            let args = Args::parse(
                rest,
                &["--commit", "--key", "--days", "--passphrase-file"],
                1,
            )?;
            scriptlets::remove(
                Path::new(&args.positional[0]),
                args.value("--commit").ok_or_else(|| missing("--commit"))?,
                &args.required("--key")?,
                scriptlets::days(args.value("--days"))?,
                args.path("--passphrase-file"),
            )
        }
        ["release", "add", rest @ ..] => {
            let args = Args::parse_at_least(
                rest,
                &[
                    "--version",
                    "--date",
                    "--notes",
                    "--minimum",
                    "--key",
                    "--channel",
                    "--arch",
                    "--days",
                    "--passphrase-file",
                ],
                2,
            )?;
            let key = args.required("--key")?;
            let files: Vec<&Path> = args.positional[1..].iter().map(Path::new).collect();
            release::add(
                &release::Signing {
                    dir: Path::new(&args.positional[0]),
                    key: &key,
                    days: release::days(args.value("--days"))?,
                    arch: release::arch(args.value("--arch"))?,
                    channel: release::channel(args.value("--channel"))?,
                    passphrase_file: args.path("--passphrase-file"),
                },
                args.value("--version")
                    .ok_or_else(|| missing("--version"))?,
                args.value("--date").ok_or_else(|| missing("--date"))?,
                args.value("--notes").ok_or_else(|| missing("--notes"))?,
                args.value("--minimum")
                    .ok_or_else(|| missing("--minimum"))?,
                &files,
            )
        }
        ["release", "delegate", rest @ ..] => {
            let args = Args::parse(rest, &["--root", "--to", "--days", "--passphrase-file"], 1)?;
            let root = args.required("--root")?;
            let to = args.required("--to")?;
            release::delegate(
                Path::new(&args.positional[0]),
                &root,
                &to,
                release::delegation_days(args.value("--days"))?,
                args.path("--passphrase-file"),
            )
        }
        ["release", "sign", rest @ ..] => {
            let args = Args::parse(rest, &["--key", "--days", "--passphrase-file"], 1)?;
            let key = args.required("--key")?;
            release::sign(&release::Signing {
                dir: Path::new(&args.positional[0]),
                key: &key,
                days: release::days(args.value("--days"))?,
                arch: None,
                channel: None,
                passphrase_file: args.path("--passphrase-file"),
            })
        }
        ["release", "embed", rest @ ..] => {
            let args = Args::parse(rest, &["--out"], 2)?;
            let out = args.required("--out")?;
            release::embed(
                Path::new(&args.positional[0]),
                Path::new(&args.positional[1]),
                &out,
            )
        }
        [] => Err(Failure::Usage("no command".to_string())),
        [command, ..] => Err(Failure::Usage(format!("unknown command {command:?}"))),
    }
}

fn missing(option: &str) -> Failure {
    Failure::Usage(format!("{option} is required"))
}

/// A command's arguments: positional ones, and options that each take a value.
struct Args {
    positional: Vec<String>,
    options: HashMap<String, String>,
}

impl Args {
    /// Splits `words` into exactly `positional` positional arguments and the `options`
    /// allowed, each given at most once as `--name value`.
    fn parse(words: &[&str], options: &[&str], positional: usize) -> Result<Args, Failure> {
        let args = Args::split(words, options)?;
        if args.positional.len() != positional {
            return Err(Failure::Usage(format!(
                "expected {positional} argument(s) besides the options, got {}",
                args.positional.len()
            )));
        }
        Ok(args)
    }

    /// Like [`Args::parse`], with `positional` or more positional arguments.
    fn parse_at_least(
        words: &[&str],
        options: &[&str],
        positional: usize,
    ) -> Result<Args, Failure> {
        let args = Args::split(words, options)?;
        if args.positional.len() < positional {
            return Err(Failure::Usage(format!(
                "expected at least {positional} argument(s) besides the options, got {}",
                args.positional.len()
            )));
        }
        Ok(args)
    }

    /// Splits `words` into positional arguments and the `options` allowed.
    fn split(words: &[&str], options: &[&str]) -> Result<Args, Failure> {
        let mut args = Args {
            positional: Vec::new(),
            options: HashMap::new(),
        };
        let mut words = words.iter();
        while let Some(word) = words.next() {
            if word.starts_with('-') {
                if !options.contains(word) {
                    return Err(Failure::Usage(format!("unknown option {word:?}")));
                }
                let Some(value) = words.next() else {
                    return Err(Failure::Usage(format!("{word} needs a value")));
                };
                if args
                    .options
                    .insert(word.to_string(), value.to_string())
                    .is_some()
                {
                    return Err(Failure::Usage(format!("{word} is given more than once")));
                }
            } else {
                args.positional.push(word.to_string());
            }
        }
        Ok(args)
    }

    fn value(&self, option: &str) -> Option<&str> {
        self.options.get(option).map(String::as_str)
    }

    fn path(&self, option: &str) -> Option<&Path> {
        self.value(option).map(Path::new)
    }

    fn required(&self, option: &str) -> Result<PathBuf, Failure> {
        self.path(option)
            .map(Path::to_path_buf)
            .ok_or_else(|| missing(option))
    }
}

/// Reads at most `max` bytes from `path`; a longer file is refused.
pub(crate) fn read_bounded(path: &Path, max: usize) -> Result<Vec<u8>, String> {
    let file =
        fs::File::open(path).map_err(|err| format!("cannot open {}: {err}", path.display()))?;
    let mut bytes = Vec::new();
    file.take(max as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|err| format!("cannot read {}: {err}", path.display()))?;
    if bytes.len() > max {
        return Err(format!("{} is larger than {max} bytes", path.display()));
    }
    Ok(bytes)
}

/// Replaces `path` with `bytes`: written to a new file next to it, then renamed over
/// it, so a failure never leaves a half-written file.
fn write_replacing(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let mut temporary: OsString = path.as_os_str().to_owned();
    temporary.push(format!(".tmp-{}", std::process::id()));
    let temporary = PathBuf::from(temporary);
    let result = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temporary)
        .and_then(|mut file| {
            file.write_all(bytes)?;
            file.sync_all()
        })
        .and_then(|()| fs::rename(&temporary, path));
    result.map_err(|err| {
        // The temporary file is ours; a failure to remove it leaves only a stray file.
        let _ = fs::remove_file(&temporary);
        format!("cannot write {}: {err}", path.display())
    })
}

fn read_key_file(path: &Path) -> Result<Vec<u8>, String> {
    read_bounded(path, KEY_FILE_LEN)
}

fn open_key(path: &Path, passphrase_file: Option<&Path>) -> Result<SigningKey, String> {
    let file = read_key_file(path)?;
    // Check the layout before asking for a passphrase.
    keyfile::public_key(&file).map_err(|why| format!("{}: {why}", path.display()))?;
    let passphrase = match passphrase_file {
        Some(source) => passphrase::from_file(source)?,
        None => passphrase::prompt(&format!("passphrase for {}", path.display()))?,
    };
    keyfile::open(&file, &passphrase).map_err(|why| format!("{}: {why}", path.display()))
}
