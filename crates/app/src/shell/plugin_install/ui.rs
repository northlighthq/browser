//! What the UI page shows of installed plugins: the list with each plugin's grants,
//! event switches and audit counts, the install card and the hold-to-confirm sheet. Sent
//! as one message whenever any of it changes, and when the page asks.

use super::*;
use plugins::consent::audit::AuditCount;
use plugins::consent::card::{HoldSheet, InstallCard};

/// Everything the Plugins category and its sheets draw.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
pub(super) struct UiPlugins {
    #[serde(rename = "type")]
    #[cfg_attr(test, ts(type = "\"plugins\""))]
    kind: &'static str,
    plugins: Vec<UiInstalledPlugin>,
    /// The install card on screen.
    card: Option<UiInstallCard>,
    /// The hold-to-confirm sheet on screen.
    hold: Option<UiHold>,
    /// What the user should know: plugins disabled at start-up or by the seal, errors.
    notices: Vec<String>,
    /// Why the browser refused the last command of the category, if it did.
    refusal: Option<String>,
    /// No keyring exists: changes other programs make cannot be detected.
    undetectable: bool,
    marketplaces: market::UiMarketplaces,
}

/// One installed plugin, as its page shows it.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
pub(super) struct UiInstalledPlugin {
    id: String,
    name: String,
    version: String,
    publisher: String,
    /// The pinned key's short fingerprint.
    fingerprint: String,
    /// `on`, `off`, `disabled`, or `waiting`: on, but held back by what it holds
    /// until the plugin-set seal was checked or Passwords & keys is set up.
    state: &'static str,
    /// Why the browser disabled it or holds it back.
    reason: Option<String>,
    auto_update: bool,
    /// The version "Roll back" goes back to.
    previous: Option<String>,
    grants: Vec<UiGrant>,
    events: Vec<UiSwitch>,
    audit: Vec<AuditCount>,
}

/// A capability the plugin's manifest lists.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
pub(super) struct UiGrant {
    capability: String,
    text: String,
    grade: &'static str,
    granted: bool,
    required: bool,
    /// Granting it takes a hold-to-confirm sheet.
    sensitive: bool,
}

/// An event kind the plugin subscribed to, and whether it gets it.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
pub(super) struct UiSwitch {
    kind: String,
    on: bool,
}

/// The install card and what answering it means.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
pub(super) struct UiInstallCard {
    token: u32,
    card: InstallCard,
    /// The version it replaces, for an update or a rollback.
    replaces: Option<String>,
    /// What the update asks for that the installed version did not have.
    changes: Vec<String>,
    /// Install is armed this long after the card is shown, in ms.
    arming_ms: u32,
    /// The marketplace the package comes from; `None` for a package file.
    source: Option<market::UiCardSource>,
}

/// A hold-to-confirm sheet.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
pub(super) struct UiHold {
    token: u32,
    sheet: HoldSheet,
    /// The plugin's name, which typing confirms as well as holding.
    name: String,
    /// Which sheet of how many.
    index: u32,
    count: u32,
    arming_ms: u32,
    hold_ms: u32,
}

/// Sends the plugins' state to the UI page. Before the page listens there is no one to
/// send it to: the installed plugins load while the page starts, and the page gets the
/// state when it subscribes (`ui_page`).
pub(in crate::shell) fn push() {
    let now = Instant::now();
    let message = with_plugins(|p| UiPlugins {
        kind: "plugins",
        plugins: p
            .list
            .values_mut()
            .map(|i| {
                let held = p.held.get(&i.record.id).copied();
                ui_plugin(i, held, &mut p.audit, now)
            })
            .collect(),
        card: p
            .pending
            .as_ref()
            .and_then(|pending| match &pending.purpose {
                Purpose::Install {
                    candidate,
                    replaces,
                    origin,
                    ..
                } if pending.hold.is_none() => Some(UiInstallCard {
                    token: pending.token,
                    card: candidate.card.clone(),
                    replaces: replaces.clone(),
                    changes: candidate
                        .update
                        .as_ref()
                        .map(|u| u.diff.lines())
                        .unwrap_or_default(),
                    arming_ms: ARMING.as_millis() as u32,
                    source: origin.as_ref().map(market::UiCardSource::from),
                }),
                _ => None,
            }),
        hold: p.pending.as_ref().and_then(|pending| {
            let index = pending.hold.as_ref().map(|(i, _)| *i)?;
            let item = pending.holds.get(index)?;
            Some(UiHold {
                token: pending.token,
                sheet: item.sheet(&pending.name, pending.sites.as_ref(), &pending.hosts),
                name: pending.name.clone(),
                index: (index + 1) as u32,
                count: pending.holds.len() as u32,
                arming_ms: hold::ARMING.as_millis() as u32,
                hold_ms: hold::HOLD.as_millis() as u32,
            })
        }),
        notices: p.notices.clone(),
        refusal: p.refusal.clone(),
        undetectable: p.keyring_at_start == Some(false) && passwords_keyring().is_none(),
        marketplaces: market::ui(p),
    });
    broadcast(&message);
}

/// Why a plugin that is on does not run, when `held` holds it back.
fn held_reason(held: Start) -> Option<String> {
    match held {
        Start::Now => None,
        Start::AfterSealCheck => Some(
            "Waits for saved passwords to be unlocked: it holds permissions that start only once the browser has checked that no other program installed or changed it".to_string(),
        ),
        Start::NeedsKeyring => Some(
            "It holds permissions that need Passwords & keys, which checks that no other program granted them. Set up Passwords & keys first".to_string(),
        ),
    }
}

/// The names of the plugins waiting for the plugin-set seal's check, for the notice
/// that offers to unlock; none once the user hid it.
pub(in crate::shell) fn waiting_names() -> Vec<String> {
    with_plugins(|p| {
        if p.waiting_dismissed {
            return Vec::new();
        }
        p.held
            .iter()
            .filter(|(_, held)| **held == Start::AfterSealCheck)
            .filter_map(|(id, _)| {
                let plugin = p.list.get(id)?;
                Some(
                    plugin
                        .manifest
                        .as_ref()
                        .map_or_else(|| id.clone(), |m| m.name.clone()),
                )
            })
            .collect()
    })
}

fn ui_plugin(
    i: &mut Plugin,
    held: Option<Start>,
    audit: &mut Audit,
    now: Instant,
) -> UiInstalledPlugin {
    let (state, reason) = match &i.state {
        EntryState::On => match held.and_then(held_reason) {
            Some(why) => ("waiting", Some(why)),
            None => ("on", None),
        },
        EntryState::Off => ("off", None),
        EntryState::Disabled(why) => ("disabled", Some(why.clone())),
    };
    let manifest = i.manifest.as_ref();
    let mut grants = Vec::new();
    let mut events = Vec::new();
    if let Some(m) = manifest {
        let listed = m
            .required
            .iter()
            .map(|c| (c, true))
            .chain(m.optional.iter().map(|c| (c, false)));
        for (listed, required) in listed {
            let name = listed.to_string();
            let (text, grade, sensitive) = match Capability::from_name(&name) {
                Some(c) => (
                    card::text(c).to_string(),
                    card::grade_name(c.grade()),
                    card::asks_with_hold(c, m),
                ),
                // `net:<host>`: a host it connects to.
                None => (
                    format!("Connect to {}", name.trim_start_matches("net:")),
                    "medium",
                    false,
                ),
            };
            let granted = i.record.grants.contains(&name)
                || Capability::from_name(&name).is_some_and(|c| i.sensitive.contains(&c));
            grants.push(UiGrant {
                capability: name,
                text,
                grade,
                granted,
                required,
                sensitive,
            });
        }
        for event in &m.events {
            let on = i
                .record
                .event_switches
                .get(&event.kind)
                .copied()
                .unwrap_or_else(|| {
                    EventKind::ALL
                        .iter()
                        .find(|k| k.name() == event.kind)
                        .is_some_and(|k| k.on_by_default())
                });
            events.push(UiSwitch {
                kind: event.kind.clone(),
                on,
            });
        }
    }
    UiInstalledPlugin {
        id: i.record.id.clone(),
        name: manifest.map_or_else(|| i.record.id.clone(), |m| m.name.clone()),
        version: i.record.version.clone(),
        publisher: manifest.map_or_else(String::new, |m| m.publisher.name.clone()),
        fingerprint: i.key.fingerprint().to_string(),
        state,
        reason,
        auto_update: i.record.auto_update,
        previous: i.record.previous.as_ref().map(|p| p.version.clone()),
        grants,
        events,
        audit: audit.of(&i.record.id, now),
    }
}

/// Settings categories for the installed plugins with logic that are not loaded (off,
/// disabled, or still starting), built from their install records: their grants and
/// event switches stay editable there (the consent in the category's browser area),
/// while their own settings need the plugin on, since their values are read when it
/// loads. `loaded` names the plugins the hosts have.
pub(in crate::shell) fn categories_not_loaded(
    loaded: &BTreeSet<String>,
) -> Vec<crate::shell::plugin_ui::UiPlugin> {
    use crate::shell::plugin_ui::{UiPlugin, UiPluginEvent, UiPluginGrant};
    with_plugins(|p| {
        p.list
            .values()
            .filter(|i| !loaded.contains(&i.record.id))
            .filter_map(|i| {
                let m = i.manifest.as_ref().filter(|m| m.logic.is_some())?;
                let (state, reason) = match &i.state {
                    EntryState::On => match p.held.get(&i.record.id).copied().and_then(held_reason)
                    {
                        Some(why) => ("waiting", Some(why)),
                        None => ("starting", None),
                    },
                    EntryState::Off => ("off", None),
                    EntryState::Disabled(why) => ("disabled", Some(why.clone())),
                };
                let grants = m
                    .required
                    .iter()
                    .chain(&m.optional)
                    .map(|listed| {
                        let name = listed.to_string();
                        let capability = Capability::from_name(&name);
                        UiPluginGrant {
                            granted: i.record.grants.contains(&name)
                                || capability.is_some_and(|c| i.sensitive.contains(&c)),
                            sensitive: capability.is_some_and(|c| c.grade() == Grade::Sensitive),
                            capability: name,
                        }
                    })
                    .collect();
                let events = m
                    .events
                    .iter()
                    .map(|event| UiPluginEvent {
                        kind: event.kind.clone(),
                        on: i
                            .record
                            .event_switches
                            .get(&event.kind)
                            .copied()
                            .unwrap_or_else(|| {
                                EventKind::ALL
                                    .iter()
                                    .find(|k| k.name() == event.kind)
                                    .is_some_and(|k| k.on_by_default())
                            }),
                    })
                    .collect();
                Some(UiPlugin {
                    id: i.record.id.clone(),
                    name: m.name.clone(),
                    installed: true,
                    state,
                    reason,
                    storage: match m.storage.mode {
                        package::manifest::StorageMode::Session => "session",
                        package::manifest::StorageMode::Local => "local",
                        package::manifest::StorageMode::Sealed => "sealed",
                    },
                    settings: Vec::new(),
                    categories: Vec::new(),
                    settings_error: m
                        .contributes
                        .settings
                        .as_ref()
                        .map(|_| "Its settings can be changed while it is on".to_string()),
                    message: None,
                    grants,
                    events,
                    hosts: Vec::new(),
                    // Shown once it runs, with the switches (`plugin_hosts::ui_lists`).
                    lists: Vec::new(),
                    // Editable while it is off, as its grants are.
                    containers: if i
                        .record
                        .grants
                        .contains(Capability::ContainersProtected.name())
                    {
                        i.record.containers.iter().copied().collect()
                    } else {
                        Vec::new()
                    },
                    // Shown once it runs (`plugin_hotkeys::fill`).
                    hotkeys: Vec::new(),
                    pieces: Vec::new(),
                })
            })
            .collect()
    })
}
