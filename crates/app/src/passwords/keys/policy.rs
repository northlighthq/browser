//! Rules for the unlock methods of a keyring, free of I/O.
//!
//! Losing every unlock method loses the keyring's data, by design (there is no
//! backdoor), and hardware methods are the easiest to lose: a security key breaks or is
//! left behind, and a TPM forgets its secrets when it is cleared, by a firmware update or
//! a new motherboard. So every keyring keeps at least one method that is not hardware:
//! a password or a recovery code. A keyring created with a hardware method gets a
//! recovery code at once, and the last password-like method cannot be removed while
//! only hardware would be left. The keyring of saved passwords gets one at once
//! whatever it starts with: a forgotten password would lose every saved login.

use serde::Serialize;
use std::collections::BTreeMap;
use vault::{MethodKind, SlotId};

/// An unlock method as the user sees it. Password and recovery-code slots are the same
/// kind in the vault; the browser keeps which is which (see [`Labels`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, serde::Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "snake_case")]
pub enum Method {
    Password,
    RecoveryCode,
    SecurityKey,
    Tpm,
}

impl Method {
    /// Whether it lives in a device that can be lost (see the module documentation).
    pub fn is_hardware(self) -> bool {
        matches!(self, Method::SecurityKey | Method::Tpm)
    }

    /// The method of a slot of `kind`, given whether the browser labelled it a recovery
    /// code; `None` for kinds this build does not know.
    pub fn of(kind: MethodKind, recovery_code: bool) -> Option<Method> {
        match kind {
            MethodKind::PASSWORD if recovery_code => Some(Method::RecoveryCode),
            MethodKind::PASSWORD => Some(Method::Password),
            MethodKind::FIDO2 => Some(Method::SecurityKey),
            MethodKind::TPM => Some(Method::Tpm),
            _ => None,
        }
    }
}

/// Whether slot `slot` may be removed from a keyring whose slots are `slots`.
///
/// # Errors
/// The slot is unknown, it is the last one, or only hardware methods would be left.
pub fn may_remove(slots: &[(SlotId, Option<Method>)], slot: SlotId) -> Result<(), String> {
    if !slots.iter().any(|(id, _)| *id == slot) {
        return Err("that unlock method is no longer in the keyring".into());
    }
    let left: Vec<Option<Method>> = slots
        .iter()
        .filter(|(id, _)| *id != slot)
        .map(|(_, method)| *method)
        .collect();
    if left.is_empty() {
        return Err(
            "this is the keyring's last way to unlock; add another before removing it".into(),
        );
    }
    let portable = left
        .iter()
        .any(|m| matches!(m, Some(Method::Password | Method::RecoveryCode)));
    if !portable {
        return Err(
            "keep a password or a recovery code: security keys and the TPM can be \
                    lost, and nothing else could open the keyring then"
                .into(),
        );
    }
    Ok(())
}

/// Whether a keyring created with `first` needs a recovery code at once;
/// `saved_passwords`: it is the keyring of saved passwords.
pub fn needs_recovery_code(first: Method, saved_passwords: bool) -> bool {
    first.is_hardware() || saved_passwords
}

/// Which password slots of a keyring hold recovery codes, kept beside the keyring file
/// (`<keyring id>.labels`). Only labels for display: a wrong label changes no security
/// decision, since both are password slots in the vault. The file is written by the
/// browser and validated like any profile file.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Labels {
    /// Slot ids (32 lowercase hex digits) of recovery codes.
    pub recovery_codes: Vec<String>,
}

/// Most labels kept: a keyring has at most `vault::MAX_SLOTS` slots.
const MAX_LABELS: usize = vault::MAX_SLOTS;

impl Labels {
    /// Parses a labels file, keeping only well-formed slot ids. Returns the labels and
    /// a warning for anything dropped.
    pub fn parse(text: &str) -> (Labels, Option<String>) {
        match serde_json::from_str::<Labels>(text) {
            Ok(mut labels) => {
                let before = labels.recovery_codes.len();
                labels
                    .recovery_codes
                    .retain(|id| SlotId::from_hex(id).is_some_and(|s| s.to_string() == *id));
                labels.recovery_codes.sort();
                labels.recovery_codes.dedup();
                labels.recovery_codes.truncate(MAX_LABELS);
                let dropped = before - labels.recovery_codes.len();
                let warning = (dropped > 0)
                    .then(|| format!("ignored {dropped} malformed recovery-code labels"));
                (labels, warning)
            }
            Err(e) => (
                Labels::default(),
                Some(format!("ignoring the unlock-method labels: {e}")),
            ),
        }
    }

    pub fn is_recovery_code(&self, slot: SlotId) -> bool {
        let id = slot.to_string();
        self.recovery_codes.contains(&id)
    }

    pub fn mark_recovery_code(&mut self, slot: SlotId) {
        let id = slot.to_string();
        if !self.recovery_codes.contains(&id) {
            self.recovery_codes.push(id);
            self.recovery_codes.sort();
        }
    }

    /// Keeps only the labels of slots that still exist.
    pub fn retain(&mut self, slots: &[SlotId]) {
        let ids: Vec<String> = slots.iter().map(SlotId::to_string).collect();
        self.recovery_codes.retain(|id| ids.contains(id));
    }

    /// The methods of `slots` as the user sees them.
    pub fn methods(&self, slots: &[(SlotId, MethodKind)]) -> Vec<(SlotId, Option<Method>)> {
        slots
            .iter()
            .map(|&(id, kind)| (id, Method::of(kind, self.is_recovery_code(id))))
            .collect()
    }
}

/// Minutes of inactivity after which unlocked keyrings lock, by default.
pub const DEFAULT_AUTO_LOCK_MINUTES: u32 = 15;
/// Shortest and longest auto-lock times accepted. There is no "never": an unlocked
/// keyring is what a resident infostealer reads from memory.
pub const AUTO_LOCK_MINUTES: std::ops::RangeInclusive<u32> = 1..=720;

/// The auto-lock time to use for `minutes` from the settings file, with a warning when
/// it is out of range.
pub fn auto_lock_minutes(minutes: u32) -> (u32, Option<String>) {
    if AUTO_LOCK_MINUTES.contains(&minutes) {
        (minutes, None)
    } else {
        (
            DEFAULT_AUTO_LOCK_MINUTES,
            Some(format!(
                "ignoring an auto-lock time of {minutes} minutes: it must be between {} and {}",
                AUTO_LOCK_MINUTES.start(),
                AUTO_LOCK_MINUTES.end()
            )),
        )
    }
}

/// The labels of every keyring are small; this map is what the worker keeps.
pub type AllLabels = BTreeMap<vault::KeyringId, Labels>;

#[cfg(test)]
mod tests {
    use super::*;

    fn slot(n: u8) -> SlotId {
        SlotId::from_hex(&format!("{n:02x}").repeat(16)).unwrap()
    }

    #[test]
    fn the_last_method_and_the_last_portable_method_stay() {
        let only = [(slot(1), Some(Method::Password))];
        assert!(may_remove(&only, slot(1)).unwrap_err().contains("last"));
        let with_key = [
            (slot(1), Some(Method::Password)),
            (slot(2), Some(Method::SecurityKey)),
            (slot(3), Some(Method::Tpm)),
        ];
        let refused = may_remove(&with_key, slot(1)).unwrap_err();
        assert!(refused.contains("recovery code"), "{refused}");
        assert!(may_remove(&with_key, slot(2)).is_ok());
        assert!(may_remove(&with_key, slot(3)).is_ok());
        let two_portable = [
            (slot(1), Some(Method::Password)),
            (slot(2), Some(Method::RecoveryCode)),
            (slot(3), Some(Method::Tpm)),
        ];
        assert!(may_remove(&two_portable, slot(1)).is_ok());
        assert!(may_remove(&two_portable, slot(2)).is_ok());
        assert!(may_remove(&two_portable, slot(9)).is_err(), "unknown slot");
        // A slot of a kind this build does not know is not portable.
        let unknown = [(slot(1), Some(Method::Password)), (slot(2), None)];
        assert!(may_remove(&unknown, slot(1)).is_err());
    }

    #[test]
    fn every_hardware_first_method_gets_a_recovery_code() {
        for method in [
            Method::Password,
            Method::RecoveryCode,
            Method::SecurityKey,
            Method::Tpm,
        ] {
            assert_eq!(
                needs_recovery_code(method, false),
                method.is_hardware(),
                "{method:?}"
            );
        }
        assert!(
            needs_recovery_code(Method::Tpm, false)
                && needs_recovery_code(Method::SecurityKey, false)
        );
    }

    #[test]
    fn the_saved_passwords_keyring_gets_a_recovery_code_whatever_it_starts_with() {
        for method in [Method::Password, Method::SecurityKey, Method::Tpm] {
            assert!(needs_recovery_code(method, true), "{method:?}");
        }
    }

    #[test]
    fn slots_map_to_the_methods_users_see() {
        assert_eq!(
            Method::of(MethodKind::PASSWORD, false),
            Some(Method::Password)
        );
        assert_eq!(
            Method::of(MethodKind::PASSWORD, true),
            Some(Method::RecoveryCode)
        );
        assert_eq!(
            Method::of(MethodKind::FIDO2, false),
            Some(Method::SecurityKey)
        );
        assert_eq!(Method::of(MethodKind::TPM, false), Some(Method::Tpm));
        // A recovery-code label on another kind is ignored.
        assert_eq!(Method::of(MethodKind::TPM, true), Some(Method::Tpm));
    }

    #[test]
    fn labels_files_are_validated() {
        let good = slot(0xab).to_string();
        let text = format!(
            r#"{{"recovery_codes":["{good}","{good}","AB","../x","{}"]}}"#,
            good.to_uppercase()
        );
        let (labels, warning) = Labels::parse(&text);
        assert_eq!(labels.recovery_codes, vec![good.clone()]);
        assert!(warning.is_some());
        assert!(labels.is_recovery_code(slot(0xab)));
        assert!(!labels.is_recovery_code(slot(1)));
        let (labels, warning) = Labels::parse(r#"{"recovery_codes":[],"extra":1}"#);
        assert_eq!(labels, Labels::default());
        assert!(warning.is_some());
        let (_, warning) = Labels::parse("not json");
        assert!(warning.is_some());
        let many: Vec<String> = (0..40u8).map(|n| format!("\"{}\"", slot(n))).collect();
        let (labels, _) = Labels::parse(&format!(r#"{{"recovery_codes":[{}]}}"#, many.join(",")));
        assert_eq!(labels.recovery_codes.len(), vault::MAX_SLOTS);
    }

    #[test]
    fn auto_lock_times_are_bounded_and_never_off() {
        assert_eq!(auto_lock_minutes(5), (5, None));
        assert_eq!(auto_lock_minutes(720).0, 720);
        for bad in [0, 721, u32::MAX] {
            let (minutes, warning) = auto_lock_minutes(bad);
            assert_eq!(minutes, DEFAULT_AUTO_LOCK_MINUTES);
            assert!(warning.is_some());
        }
    }
}
