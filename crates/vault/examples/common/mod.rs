//! Shared parts of the manual hardware checks: a terminal prompter, a throwaway vault
//! directory and step reporting. These tools are run by hand with the hardware present;
//! `cargo test` only compiles them.

// Each example compiles this module on its own and uses only part of it.
#![allow(dead_code)]

use std::fs;
use std::io::{self, BufRead, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};

use vault::{DirStore, OsRandom, PinKind, PinRequest, Prompter, Random, Status, Vault, Zeroizing};

/// Asks on the terminal. An empty answer cancels.
pub struct Terminal;

impl Prompter for Terminal {
    fn status(&mut self, status: Status) {
        match status {
            Status::ConnectKey => {
                println!("      -> connect your security key (waiting up to 60 s)")
            }
            Status::TouchKey => println!("      -> touch your security key now"),
            Status::EnrollingWithoutPin => println!(
                "      !  this key has no PIN: the slot will need only the key and a touch"
            ),
        }
    }

    fn canceled(&self) -> bool {
        false
    }

    fn pin(&mut self, request: &PinRequest) -> Option<Zeroizing<String>> {
        let what = match request.kind {
            PinKind::SecurityKey => "security key PIN",
            PinKind::Tpm => "TPM PIN",
            PinKind::NewTpm => "new TPM PIN",
        };
        if request.retry {
            println!("      !  wrong PIN");
        }
        let retries = request
            .retries_left
            .map(|n| format!(", {n} tries left"))
            .unwrap_or_default();
        let pin = read_hidden(&format!("      {what}{retries} (empty to cancel): "))?;
        if request.kind == PinKind::NewTpm {
            let again = read_hidden("      repeat the new TPM PIN: ")?;
            if *again != *pin {
                println!("      !  the PINs differ; canceling");
                return None;
            }
        }
        Some(pin)
    }
}

/// Reads a line without echo (through `stty`), or `None` for an empty line or no
/// terminal.
fn read_hidden(prompt: &str) -> Option<Zeroizing<String>> {
    print!("{prompt}");
    io::stdout().flush().ok()?;
    let stty = |arg: &str| {
        Command::new("stty")
            .arg(arg)
            .stdin(Stdio::inherit())
            .status()
            .is_ok_and(|status| status.success())
    };
    let hidden = stty("-echo");
    let mut line = Zeroizing::new(String::new());
    let read = io::stdin().lock().read_line(&mut line);
    if hidden {
        stty("echo");
        println!();
    }
    read.ok()?;
    let pin = Zeroizing::new(line.trim_end_matches(['\r', '\n']).to_owned());
    (!pin.is_empty()).then_some(pin)
}

/// A vault in a fresh private directory under the system temporary directory,
/// removed on drop unless `keep` is set.
pub struct Scratch {
    pub dir: PathBuf,
    pub keep: bool,
}

impl Scratch {
    pub fn new(tool: &str) -> io::Result<(Self, Vault<DirStore, OsRandom>)> {
        let mut suffix = [0u8; 8];
        OsRandom
            .fill(&mut suffix)
            .map_err(|err| io::Error::other(err.to_string()))?;
        let name: String = suffix.iter().map(|b| format!("{b:02x}")).collect();
        let dir = std::env::temp_dir().join(format!("{tool}-{name}"));
        let store = DirStore::open(&dir)?;
        Ok((Self { dir, keep: false }, Vault::new(store, OsRandom)))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        if self.keep {
            println!("kept the throwaway vault in {}", self.dir.display());
        } else if let Err(err) = fs::remove_dir_all(&self.dir) {
            eprintln!("warning: cannot remove {}: {err}", self.dir.display());
        }
    }
}

/// Counts failed steps and prints each step's outcome.
#[derive(Default)]
pub struct Report {
    failed: usize,
}

impl Report {
    pub fn step<T, E: std::fmt::Display>(&mut self, name: &str, result: Result<T, E>) -> Option<T> {
        match result {
            Ok(value) => {
                println!("[ok]   {name}");
                Some(value)
            }
            Err(err) => {
                println!("[FAIL] {name}: {err}");
                self.failed += 1;
                None
            }
        }
    }

    pub fn check(&mut self, name: &str, ok: bool, detail: &str) {
        if ok {
            println!("[ok]   {name}");
        } else {
            println!("[FAIL] {name}: {detail}");
            self.failed += 1;
        }
    }

    /// Prints the summary and returns the process exit code.
    pub fn finish(self) -> std::process::ExitCode {
        if self.failed == 0 {
            println!("all steps passed");
            std::process::ExitCode::SUCCESS
        } else {
            println!("{} step(s) failed", self.failed);
            std::process::ExitCode::FAILURE
        }
    }

    pub fn failed(&self) -> bool {
        self.failed > 0
    }
}

/// Waits for Enter, for steps where the user swaps devices.
pub fn pause(message: &str) {
    print!("{message} [press Enter] ");
    let _ = io::stdout().flush();
    let mut line = String::new();
    let _ = io::stdin().lock().read_line(&mut line);
}
