//! Manual check of the FIDO2 unlock method against a real security key.
//!
//! ```sh
//! cargo run -p vault --example fido2_check            # one key
//! cargo run -p vault --example fido2_check -- --two-keys
//! cargo run -p vault --example fido2_check -- --keep  # keep the throwaway vault
//! ```
//!
//! Enrolls the connected key into a new keyring in a throwaway directory, seals data,
//! drops the unlocked keyring, unlocks it again with the key, and opens the data. With
//! `--two-keys` it then enrolls a second key as another slot and unlocks with each key
//! alone. It never touches a browser profile. Each step prints `[ok]` or `[FAIL]`; the
//! exit code is non-zero if any step failed.

mod common;

use std::process::ExitCode;

use common::{Report, Scratch, Terminal, pause};
use vault::{Error, Fido2, MethodError};

const CONTEXT: &[u8] = b"fido2 check";
const DATA: &[u8] = b"sealed under a security key";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let two_keys = args.iter().any(|a| a == "--two-keys");
    let keep = args.iter().any(|a| a == "--keep");
    if let Some(unknown) = args.iter().find(|a| *a != "--two-keys" && *a != "--keep") {
        eprintln!("error: unknown argument {unknown:?} (expected --two-keys, --keep)");
        return ExitCode::from(2);
    }

    let mut report = Report::default();
    let Some((mut scratch, mut vault)) = report.step(
        "create a throwaway vault directory",
        Scratch::new("vault-fido2-check"),
    ) else {
        return report.finish();
    };
    scratch.keep = keep;
    println!("      directory: {}", scratch.dir.display());
    let mut terminal = Terminal;

    println!("enrolling: connect ONE security key (PIN and two touches if it has a PIN)");
    let Some(mut keyring) = report.step(
        "enroll the key into a new keyring",
        vault.create(&mut Fido2::new(&mut terminal)),
    ) else {
        return report.finish();
    };
    let id = keyring.id();
    println!("      keyring {id}, slots {:?}", keyring.slots());
    let Some(sealed) = report.step(
        "seal data under the keyring",
        vault.seal(&keyring, CONTEXT, DATA),
    ) else {
        return report.finish();
    };

    if two_keys {
        pause("unplug the first key and connect the SECOND key");
        if report
            .step(
                "enroll the second key as another slot",
                vault.add_slot(&mut keyring, &mut Fido2::new(&mut terminal)),
            )
            .is_none()
        {
            return report.finish();
        }
    }
    drop(keyring);
    println!("      keyring locked (unlocked handle dropped)");

    println!("unlocking: touch the key (and enter its PIN if asked)");
    if let Some(unlocked) = report.step(
        "unlock with the key",
        vault.unlock(id, &mut Fido2::new(&mut terminal)),
    ) {
        let opened = unlocked.open(CONTEXT, &sealed);
        report.check(
            "open the sealed data",
            opened.as_ref().is_ok_and(|plain| plain.as_slice() == DATA),
            &format!("{opened:?}"),
        );
        report.check(
            "the stored keyring lists the same slots",
            vault
                .load(id)
                .is_ok_and(|stored| stored.slots() == unlocked.slots()),
            "stored file differs",
        );
    }

    if two_keys {
        pause("now connect ONLY the FIRST key");
        let result = vault.unlock(id, &mut Fido2::new(&mut terminal));
        report.check(
            "unlock with the first key alone (the second key's slot is skipped)",
            result.is_ok(),
            &format!("{result:?}"),
        );
    }

    if !report.failed() {
        pause("now unplug every security key");
        println!("      waiting for a key to be connected; leave it unplugged (60 s timeout)");
        let result = vault.unlock(id, &mut Fido2::new(&mut terminal));
        report.check(
            "without a key, unlocking fails with \"device not present\"",
            matches!(result, Err(Error::Method(MethodError::NoDevice(_)))),
            &format!("{result:?}"),
        );
    }
    report.finish()
}
