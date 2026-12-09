//! The plugin-set seal and sealed sensitive grants (`docs/plugins/packages.md`,
//! section 9; `permissions.md`, section 4.4), under the Passwords keyring.
//!
//! Every write of the records made by the browser is sealed when the keyring is open.
//! At the first unlock of a session the seal is compared with the records as they were
//! read at start-up: plugins added or changed since the browser last sealed are turned
//! off, with the reason, before anything is sealed again. A missing seal while the
//! profile had a keyring at start-up counts as every plugin changed; without a keyring
//! at start-up there was nothing to compare with, and the first seal is made then,
//! except of plugins holding a Critical or Sensitive grant, which nothing could have
//! sealed: those are turned off (`start::unproved`). Sensitive grants are read only
//! after that check, so a plugin added behind the browser's back never gets them, and
//! a plugin holding a Critical or Sensitive grant starts only once the check passed it
//! (`start::start`, ADR 0084).
//!
//! What the browser changes while the keyring is locked only takes access away
//! (ADR 0067): each successful seal keeps a copy of the records it sealed
//! (`installed::SEALED_RECORDS`), which the check uses to accept a record that only
//! narrows the sealed one, and a sensitive grant revoked while locked is written to the
//! plugin's tombstone and taken from its sealed grants when they are next read.

use super::*;
use crate::passwords::keys::{Plain, PluginFile};
use plugins::install::seal::{self, Seal};
use vault::{KeyringId, Zeroizing};

/// The first keyring list of the session: whether the profile has a Passwords keyring.
/// The plugins held back until it was known start, or wait on with their reason.
pub(in crate::shell) fn keyrings_known(passwords: bool) {
    let first = with_plugins(|p| {
        let first = p.keyring_at_start.is_none();
        if first {
            p.keyring_at_start = Some(passwords);
        }
        first
    });
    if first {
        start_held();
        push();
    }
}

/// Keyrings were unlocked: when the Passwords keyring is one of them, the seal is
/// checked once, sensitive grants are read and what changed while it was locked is
/// sealed.
pub(in crate::shell) fn keyring_unlocked(opened: &[KeyringId]) {
    let Some((passwords, true)) = passwords_keyring() else {
        return;
    };
    if !opened.contains(&passwords) {
        return;
    }
    if with_plugins(|p| p.seal_checked) {
        return grants_after_check();
    }
    let opened = open_plugin_file(
        PluginFile::Set,
        Box::new(|result| match result {
            Ok(plain) => compare(plain.map(|p| p.0)),
            Err(e) => {
                // The seal does not open: sealed under another keyring or changed.
                notice(format!(
                    "The plugin seal does not open ({e}); every plugin is treated as changed"
                ));
                flag(None);
            }
        }),
    );
    if let Err(e) = opened {
        notice(format!("The plugin seal cannot be read: {e}"));
    }
}

/// Compares the seal with the records read at start-up.
fn compare(plain: Option<Zeroizing<Vec<u8>>>) {
    let (file, sealed_file, records, had_keyring) = with_plugins(|p| {
        (
            p.loaded_file.clone(),
            p.loaded_sealed.clone(),
            p.loaded_records.clone(),
            p.keyring_at_start == Some(true),
        )
    });
    let list: Vec<&Record> = records.iter().collect();
    match plain {
        Some(plain) => match Seal::decode(&plain)
            .and_then(|s| s.changed(&file, &list, sealed_file.as_deref()))
        {
            Ok(changed) => flag(Some(changed)),
            Err(e) => {
                notice(format!(
                    "The plugin seal is not valid ({e}); every plugin is treated as changed"
                ));
                flag(None);
            }
        },
        // Nothing installed, or no keyring to seal with when the browser started: the
        // records were never sealed, and only those holding a Critical or Sensitive
        // grant are refused the first seal.
        None if records.is_empty() || !had_keyring => {
            let unproved = start::unproved(&list);
            for id in &unproved {
                turn_off(
                    id,
                    "holds permissions granted while Passwords & keys was not set up, which cannot be checked, and has been turned off; turn it on again if you installed it",
                );
            }
            flag(Some(Vec::new()));
        }
        None => {
            notice("The plugin seal is missing; every plugin is treated as changed".to_string());
            flag(None);
        }
    }
}

/// Turns off the plugins in `changed` (`None`: every plugin read at start-up), then
/// seals the records as they are now and reads the sensitive grants.
fn flag(changed: Option<Vec<String>>) {
    let changed = changed.unwrap_or_else(|| {
        with_plugins(|p| p.loaded_records.iter().map(|r| r.id.clone()).collect())
    });
    with_plugins(|p| p.seal_checked = true);
    for id in &changed {
        turn_off(
            id,
            "was added or changed outside the browser and has been turned off",
        );
    }
    // Sealed by the save, whether anything was flagged or not: the records as the
    // browser keeps them are what the next start compares with.
    save();
    grants_after_check();
    // What waited for this check starts now, the plugins just turned off apart.
    start_held();
    push();
}

/// Turns plugin `id` off with the reason `why` (after its name), in its record and its
/// state, and says so; saved by the caller.
fn turn_off(id: &str, why: &str) {
    let name = with_plugins(|p| {
        let plugin = p.list.get_mut(id)?;
        plugin.record.enabled = false;
        let name = plugin
            .manifest
            .as_ref()
            .map_or_else(|| id.to_string(), |m| m.name.clone());
        plugin.state = EntryState::Disabled(format!("{name} {why}"));
        Some(name)
    });
    if let Some(name) = name {
        deactivate(id, UnloadReason::Disabled);
        notice(format!("{name} {why}"));
    }
}

/// Reads the sensitive grants of plugins that are on, and seals those changed while
/// the keyring was locked.
fn grants_after_check() {
    let wanted: Vec<(String, PublicKey, bool, BTreeSet<Capability>)> = with_plugins(|p| {
        p.list
            .iter()
            .filter(|(_, i)| i.state == EntryState::On)
            .filter(|(_, i)| {
                i.manifest.as_ref().is_some_and(|m| {
                    m.required.iter().chain(&m.optional).any(|c| {
                        matches!(c, Listed::Named(n) if Capability::from_name(n).is_some_and(|c| c.grade() == Grade::Sensitive))
                    })
                })
            })
            .map(|(id, i)| {
                (
                    id.clone(),
                    i.key,
                    p.grants_dirty.contains(id),
                    i.sensitive.clone(),
                )
            })
            .collect()
    });
    for (id, key, dirty, sensitive) in wanted {
        if dirty {
            seal_grants(&id, &key, &sensitive);
            continue;
        }
        let file = PluginFile::Grants {
            id: id.clone(),
            key,
        };
        let for_id = id.clone();
        let asked = open_plugin_file(
            file,
            Box::new(move |result| {
                let grants = result
                    .map_err(|e| e.to_string())
                    .and_then(|plain| match plain {
                        Some(plain) => seal::decode_grants(&plain.0, &for_id, &key),
                        None => Ok(BTreeSet::new()),
                    });
                match grants {
                    Ok(grants) => {
                        // Without what was revoked while the keyring was locked; the
                        // keyring is open now, so that is sealed, and the tombstone
                        // goes once it is.
                        let reseal = with_plugins(|p| {
                            let plugin = p.list.get_mut(&for_id)?;
                            plugin.sensitive = &grants - &plugin.revoked;
                            (!plugin.revoked.is_empty()).then(|| plugin.sensitive.clone())
                        });
                        if let Some(sensitive) = reseal {
                            seal_grants(&for_id, &key, &sensitive);
                        }
                        refresh_grants(&for_id);
                    }
                    Err(e) => notice(format!(
                        "The sensitive grants of {for_id} do not open and are not used: {e}"
                    )),
                }
                push();
            }),
        );
        if let Err(e) = asked {
            notice(format!("The sensitive grants of {id} cannot be read: {e}"));
        }
    }
}

/// The records were written as `file`: sealed now when the keyring is open and the
/// seal was checked this session, otherwise at the next unlock (after the check).
pub(super) fn after_save(file: Vec<u8>, records: Vec<Record>) {
    let ready = matches!(passwords_keyring(), Some((_, true))) && with_plugins(|p| p.seal_checked);
    if !ready {
        return push();
    }
    let list: Vec<&Record> = records.iter().collect();
    let plain = match Seal::of(&file, &list).and_then(|s| s.encode()) {
        Ok(plain) => plain,
        Err(e) => {
            notice(format!("The plugin seal cannot be made: {e}"));
            return push();
        }
    };
    let sealed = seal_plugin_file(
        PluginFile::Set,
        Plain(Zeroizing::new(plain)),
        Box::new(move |result| {
            if let Err(e) = result {
                notice(format!("The plugin seal could not be written: {e}"));
                return push();
            }
            // What the seal now proves, for changes made while the keyring is locked.
            let store = store();
            on_worker(Box::new(move || {
                if let Err(e) = store.write_sealed_records(&file) {
                    to_ui(Box::new(move || {
                        notice(format!(
                            "The copy of the sealed plugin list could not be kept: {e}"
                        ));
                        push();
                    }));
                }
            }));
        }),
    );
    if let Err(e) = sealed {
        notice(format!("The plugin seal could not be written: {e}"));
    }
    push();
}

/// Seals plugin `id`'s sensitive grants now when the keyring is open, otherwise at the
/// next unlock.
pub(super) fn seal_grants(id: &str, key: &PublicKey, grants: &BTreeSet<Capability>) {
    if !matches!(passwords_keyring(), Some((_, true))) {
        with_plugins(|p| p.grants_dirty.insert(id.to_string()));
        return;
    }
    let plain = match seal::encode_grants(id, key, grants) {
        Ok(plain) => plain,
        Err(e) => return notice(format!("The grants of {id} cannot be sealed: {e}")),
    };
    with_plugins(|p| p.grants_dirty.remove(id));
    let for_id = id.to_string();
    let sealed_grants = grants.clone();
    let sealed = seal_plugin_file(
        PluginFile::Grants {
            id: id.to_string(),
            key: *key,
        },
        Plain(Zeroizing::new(plain)),
        Box::new(move |result| {
            if let Err(e) = result {
                with_plugins(|p| p.grants_dirty.insert(for_id.clone()));
                notice(format!("The grants of {for_id} could not be sealed: {e}"));
                return push();
            }
            // A revocation this seal reflects (the capability is not in it) needs its
            // tombstone no longer; one made since, which the seal may still hold, stays.
            let revoked = with_plugins(|p| {
                let plugin = p.list.get_mut(&for_id)?;
                plugin.revoked.retain(|c| sealed_grants.contains(c));
                Some(plugin.revoked.clone())
            });
            if let Some(revoked) = revoked {
                write_revoked(&for_id, &revoked);
            }
        }),
    );
    if let Err(e) = sealed {
        with_plugins(|p| p.grants_dirty.insert(id.to_string()));
        notice(format!("The grants of {id} could not be sealed: {e}"));
    }
}
