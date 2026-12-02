//! The plugin-set seal and sealed sensitive grants (`docs/plugins/packages.md`,
//! section 9; `permissions.md`, section 4.4), under the Passwords keyring.
//!
//! Every write of the records made by the browser is sealed when the keyring is open.
//! At the first unlock of a session the seal is compared with the records as they were
//! read at start-up: plugins added or changed since the browser last sealed are turned
//! off, with the reason, before anything is sealed again. A missing seal while the
//! profile had a keyring at start-up counts as every plugin changed; without a keyring
//! at start-up there was nothing to compare with, and the first seal is made then.
//! Sensitive grants are read only after that check, so a plugin added behind the
//! browser's back never gets them.

use super::*;
use crate::passwords::keys::{Plain, PluginFile};
use plugins::install::seal::{self, Seal};
use vault::{KeyringId, Zeroizing};

/// The first keyring list of the session: whether the profile has a Passwords keyring.
pub(in crate::shell) fn keyrings_known(passwords: bool) {
    with_plugins(|p| {
        if p.keyring_at_start.is_none() {
            p.keyring_at_start = Some(passwords);
        }
    });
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
    let (file, records, had_keyring) = with_plugins(|p| {
        (
            p.loaded_file.clone(),
            p.loaded_records.clone(),
            p.keyring_at_start == Some(true),
        )
    });
    let list: Vec<&Record> = records.iter().collect();
    match plain {
        Some(plain) => match Seal::decode(&plain).and_then(|s| s.changed(&file, &list)) {
            Ok(changed) => flag(Some(changed)),
            Err(e) => {
                notice(format!(
                    "The plugin seal is not valid ({e}); every plugin is treated as changed"
                ));
                flag(None);
            }
        },
        // Nothing installed, or no keyring to seal with when the browser started.
        None if records.is_empty() || !had_keyring => flag(Some(Vec::new())),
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
        let name = with_plugins(|p| {
            let plugin = p.list.get_mut(id)?;
            plugin.record.enabled = false;
            let name = plugin
                .manifest
                .as_ref()
                .map_or_else(|| id.clone(), |m| m.name.clone());
            plugin.state = EntryState::Disabled(format!(
                "{name} was added or changed outside the browser and has been turned off"
            ));
            Some(name)
        });
        if let Some(name) = name {
            deactivate(id, UnloadReason::Disabled);
            notice(format!(
                "{name} was added or changed outside the browser and has been turned off"
            ));
        }
    }
    // Sealed by the save, whether anything was flagged or not: the records as the
    // browser keeps them are what the next start compares with.
    save();
    grants_after_check();
    push();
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
                        with_plugins(|p| {
                            if let Some(plugin) = p.list.get_mut(&for_id) {
                                plugin.sensitive = grants;
                            }
                        });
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
        Box::new(|result| {
            if let Err(e) = result {
                notice(format!("The plugin seal could not be written: {e}"));
                push();
            }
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
                push();
            }
        }),
    );
    if let Err(e) = sealed {
        with_plugins(|p| p.grants_dirty.insert(id.to_string()));
        notice(format!("The grants of {id} could not be sealed: {e}"));
    }
}
