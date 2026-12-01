//! Manual check of the TPM unlock method against a real TPM or the swtpm simulator.
//!
//! ```sh
//! cargo run -p sealer --example tpm_check              # this machine's TPM (/dev/tpmrm0)
//! cargo run -p sealer --example tpm_check -- --wrong-pin
//! cargo run -p sealer --example tpm_check -- --swtpm   # two private swtpm instances
//! ```
//!
//! With the real TPM: creates a keyring with a TPM slot in a throwaway directory (asks
//! for a new PIN twice), seals data, drops the unlocked keyring, unlocks it with the PIN
//! and opens the data. `--wrong-pin` first enters one wrong PIN on purpose to show the
//! TPM's counter going down; that failure counts against the TPM's dictionary-attack
//! limit like any other and is forgotten after the TPM's recovery interval.
//!
//! With `--swtpm` it runs without any input against simulators it starts on free local
//! ports: seal and unseal, wrong PINs counted until lockout, a slot refused by another
//! TPM, and no TPM listening. It never touches a browser profile. Each step prints
//! `[ok]` or `[FAIL]`; the exit code is non-zero if any step failed.

// tpm2-tss exists only on Linux (see the helper's library documentation); elsewhere the
// check only says so, and the rest of this file is unused there.
#![cfg_attr(not(target_os = "linux"), allow(dead_code, unused_imports))]

// Shared with the vault's FIDO2 check: terminal prompts, the step report and the
// throwaway directory.
#[path = "../../vault/examples/common/mod.rs"]
mod common;

use std::collections::VecDeque;
use std::fs;
use std::io::ErrorKind;
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Child, Command, ExitCode, Stdio};
use std::thread::sleep;
use std::time::{Duration, Instant};

use common::{Report, Scratch, Terminal};
#[cfg(target_os = "linux")]
use sealer::Esapi;
use vault::{
    Error, Keyring, MethodError, OsRandom, PinRequest, Prompter, Random, Status, Tpm, Zeroizing,
};

const CONTEXT: &[u8] = b"tpm check";
const DATA: &[u8] = b"sealed under a TPM";

#[cfg(not(target_os = "linux"))]
fn main() -> ExitCode {
    eprintln!(
        "error: the TPM check needs tpm2-tss, which is not available on {}",
        std::env::consts::OS
    );
    ExitCode::FAILURE
}

#[cfg(target_os = "linux")]
fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let known = ["--swtpm", "--wrong-pin", "--keep"];
    if let Some(unknown) = args.iter().find(|a| !known.contains(&a.as_str())) {
        eprintln!(
            "error: unknown argument {unknown:?} (expected {})",
            known.join(", ")
        );
        return ExitCode::from(2);
    }
    let flag = |name: &str| args.iter().any(|a| a == name);
    if flag("--swtpm") {
        simulated()
    } else {
        real(flag("--wrong-pin"), flag("--keep"))
    }
}

/// The interactive check against this machine's TPM.
#[cfg(target_os = "linux")]
fn real(wrong_pin: bool, keep: bool) -> ExitCode {
    let mut report = Report::default();
    let Some((mut scratch, mut vault)) = report.step(
        "create a throwaway vault directory",
        Scratch::new("vault-tpm-check"),
    ) else {
        return report.finish();
    };
    scratch.keep = keep;
    println!("      directory: {}", scratch.dir.display());
    let mut terminal = Terminal;

    println!("enrolling: choose a TPM PIN for this test keyring");
    let Some(keyring) = report.step(
        "seal a new keyring's key in the TPM",
        vault.create(&mut Tpm::new(&mut terminal, Box::new(Esapi::kernel()))),
    ) else {
        return report.finish();
    };
    let id = keyring.id();
    let Some(sealed) = report.step(
        "seal data under the keyring",
        vault.seal(&keyring, CONTEXT, DATA),
    ) else {
        return report.finish();
    };
    drop(keyring);
    println!("      keyring locked (unlocked handle dropped)");

    if wrong_pin {
        println!("enter a WRONG PIN first, then the right one; the tries left must go down by one");
    } else {
        println!("unlocking: enter the PIN");
    }
    if let Some(unlocked) = report.step(
        "unlock with the TPM and the PIN",
        vault.unlock(id, &mut Tpm::new(&mut terminal, Box::new(Esapi::kernel()))),
    ) {
        let opened = unlocked.open(CONTEXT, &sealed);
        report.check(
            "open the sealed data",
            opened.as_ref().is_ok_and(|plain| plain.as_slice() == DATA),
            &format!("{opened:?}"),
        );
    }
    report.finish()
}

/// A running swtpm with a fresh state directory, stopped and removed on drop.
struct Simulator {
    port: u16,
    child: Child,
    dir: PathBuf,
}

/// Two consecutive free local ports (server, control).
fn free_ports() -> Result<u16, String> {
    for _ in 0..50 {
        let first = TcpListener::bind("127.0.0.1:0").map_err(|err| err.to_string())?;
        let port = first.local_addr().map_err(|err| err.to_string())?.port();
        if port < u16::MAX && TcpListener::bind(("127.0.0.1", port + 1)).is_ok() {
            return Ok(port);
        }
    }
    Err("no two consecutive free local ports".into())
}

impl Simulator {
    fn start() -> Result<Self, String> {
        let mut suffix = [0u8; 8];
        OsRandom.fill(&mut suffix).map_err(|err| err.to_string())?;
        let name: String = suffix.iter().map(|b| format!("{b:02x}")).collect();
        let dir = std::env::temp_dir().join(format!("vault-swtpm-{name}"));
        fs::create_dir(&dir).map_err(|err| format!("cannot create {}: {err}", dir.display()))?;
        let port = free_ports()?;
        let child = Command::new("swtpm")
            .arg("socket")
            .arg("--tpm2")
            .arg("--tpmstate")
            .arg(format!("dir={}", dir.display()))
            .arg("--server")
            .arg(format!("type=tcp,port={port},bindaddr=127.0.0.1"))
            .arg("--ctrl")
            .arg(format!("type=tcp,port={},bindaddr=127.0.0.1", port + 1))
            .arg("--flags")
            .arg("not-need-init,startup-clear")
            .stdout(Stdio::null())
            .spawn();
        let child = match child {
            Ok(child) => child,
            Err(err) => {
                let _ = fs::remove_dir_all(&dir);
                return Err(if err.kind() == ErrorKind::NotFound {
                    "swtpm is not installed (Arch: pacman -S swtpm)".into()
                } else {
                    format!("cannot start swtpm: {err}")
                });
            }
        };
        let mut simulator = Self { port, child, dir };
        let deadline = Instant::now() + Duration::from_secs(10);
        while TcpStream::connect(("127.0.0.1", port)).is_err() {
            if let Ok(Some(status)) = simulator.child.try_wait() {
                return Err(format!(
                    "swtpm exited with {status} (see its message above)"
                ));
            }
            if Instant::now() > deadline {
                return Err(format!("swtpm did not listen on port {port}"));
            }
            sleep(Duration::from_millis(20));
        }
        Ok(simulator)
    }
}

impl Drop for Simulator {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = fs::remove_dir_all(&self.dir);
    }
}

/// Answers PIN requests from a script and records them.
#[derive(Default)]
struct Script {
    pins: VecDeque<&'static str>,
    requests: Vec<PinRequest>,
}

impl Script {
    fn new(pins: &[&'static str]) -> Self {
        Self {
            pins: pins.iter().copied().collect(),
            requests: Vec::new(),
        }
    }
}

impl Prompter for Script {
    fn status(&mut self, _status: Status) {}

    fn canceled(&self) -> bool {
        false
    }

    fn pin(&mut self, request: &PinRequest) -> Option<Zeroizing<String>> {
        self.requests.push(*request);
        self.pins
            .pop_front()
            .map(|pin| Zeroizing::new(pin.to_owned()))
    }
}

/// The scripted check against swtpm.
#[cfg(target_os = "linux")]
fn simulated() -> ExitCode {
    let mut report = Report::default();
    let Some(first) = report.step("start a TPM simulator", Simulator::start()) else {
        return report.finish();
    };
    let Some(second) = report.step("start a second TPM simulator", Simulator::start()) else {
        return report.finish();
    };

    let mut user = Script::new(&["2468"]);
    let Some(keyring) = report.step(
        "seal a new keyring's key in the simulator",
        Keyring::create(
            &mut OsRandom,
            &mut Tpm::new(&mut user, Box::new(Esapi::simulator(first.port))),
        ),
    ) else {
        return report.finish();
    };
    let Some(sealed) = report.step(
        "seal data under the keyring",
        keyring.seal(&mut OsRandom, CONTEXT, DATA),
    ) else {
        return report.finish();
    };
    let bytes = keyring.to_bytes();
    drop(keyring);
    let parsed = match Keyring::parse(&bytes) {
        Ok(parsed) => parsed,
        Err(err) => {
            report.step::<(), _>("parse the keyring file", Err(err));
            return report.finish();
        }
    };

    let mut user = Script::new(&["2468"]);
    let unlocked = parsed.unlock(&mut Tpm::new(
        &mut user,
        Box::new(Esapi::simulator(first.port)),
    ));
    report.check(
        "unlock with the PIN and open the data",
        unlocked
            .as_ref()
            .is_ok_and(|k| k.open(CONTEXT, &sealed).is_ok_and(|p| p.as_slice() == DATA)),
        &format!("{unlocked:?}"),
    );

    let mut user = Script::new(&["0000", "1111", "2468"]);
    let result = parsed.unlock(&mut Tpm::new(
        &mut user,
        Box::new(Esapi::simulator(first.port)),
    ));
    let shown: Vec<_> = user
        .requests
        .iter()
        .map(|r| (r.retries_left, r.retry))
        .collect();
    let max = shown.first().and_then(|(left, _)| *left).unwrap_or(0);
    println!("      the simulator allows {max} failures");
    report.check(
        "two wrong PINs are counted by the TPM, then the right PIN unlocks",
        result.is_ok()
            && max >= 3
            && shown
                == [
                    (Some(max), false),
                    (Some(max - 1), true),
                    (Some(max - 2), true),
                ],
        &format!("{result:?}, prompts {shown:?}"),
    );

    let mut user = Script {
        pins: vec!["9999"; max as usize].into_iter().collect(),
        requests: Vec::new(),
    };
    let result = parsed.unlock(&mut Tpm::new(
        &mut user,
        Box::new(Esapi::simulator(first.port)),
    ));
    report.check(
        "wrong PINs end in the TPM's lockout",
        matches!(result, Err(Error::Method(MethodError::LockedOut(_)))),
        &format!("{result:?}"),
    );
    let mut user = Script::new(&["2468"]);
    let result = parsed.unlock(&mut Tpm::new(
        &mut user,
        Box::new(Esapi::simulator(first.port)),
    ));
    report.check(
        "a locked-out TPM is reported without asking for the PIN",
        matches!(result, Err(Error::Method(MethodError::LockedOut(_)))) && user.requests.is_empty(),
        &format!("{result:?}"),
    );

    let mut user = Script::default();
    let result = parsed.unlock(&mut Tpm::new(
        &mut user,
        Box::new(Esapi::simulator(second.port)),
    ));
    report.check(
        "another TPM does not load the slot, and no PIN is asked",
        matches!(result, Err(Error::Method(MethodError::NotEnrolledHere(_))))
            && user.requests.is_empty(),
        &format!("{result:?}"),
    );

    match free_ports() {
        Ok(port) => {
            let mut user = Script::new(&["2468"]);
            let result = Keyring::create(
                &mut OsRandom,
                &mut Tpm::new(&mut user, Box::new(Esapi::simulator(port))),
            );
            report.check(
                "no TPM listening is reported as no device, before any PIN",
                matches!(result, Err(Error::Method(MethodError::NoDevice(_))))
                    && user.requests.is_empty(),
                &format!("{result:?}"),
            );
        }
        Err(err) => {
            report.step::<(), _>("find a free port", Err(err));
        }
    }
    report.finish()
}
