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
    plugins: Vec<UiPlugin>,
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
}

/// One installed plugin, as its page shows it.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
pub(super) struct UiPlugin {
    id: String,
    name: String,
    version: String,
    publisher: String,
    /// The pinned key's short fingerprint.
    fingerprint: String,
    /// `on`, `off` or `disabled`.
    state: &'static str,
    /// Why the browser disabled it.
    reason: Option<String>,
    theme_only: bool,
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

/// Sends the plugins' state to the UI page.
pub(super) fn push() {
    let now = Instant::now();
    let message = with_plugins(|p| UiPlugins {
        kind: "plugins",
        plugins: p
            .list
            .values_mut()
            .map(|i| ui_plugin(i, &mut p.audit, now))
            .collect(),
        card: p
            .pending
            .as_ref()
            .and_then(|pending| match &pending.purpose {
                Purpose::Install {
                    candidate,
                    replaces,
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
                }),
                _ => None,
            }),
        hold: p.pending.as_ref().and_then(|pending| {
            let index = pending.hold.as_ref().map(|(i, _)| *i)?;
            let item = pending.holds.get(index)?;
            Some(UiHold {
                token: pending.token,
                sheet: item.sheet(&pending.name, pending.sites.as_ref()),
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
    });
    send_to_ui(&message);
}

fn ui_plugin(i: &mut Plugin, audit: &mut Audit, now: Instant) -> UiPlugin {
    let (state, reason) = match &i.state {
        EntryState::On => ("on", None),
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
                    c.grade() == Grade::Sensitive,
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
    UiPlugin {
        id: i.record.id.clone(),
        name: manifest.map_or_else(|| i.record.id.clone(), |m| m.name.clone()),
        version: i.record.version.clone(),
        publisher: manifest.map_or_else(String::new, |m| m.publisher.name.clone()),
        fingerprint: i.key.fingerprint().to_string(),
        state,
        reason,
        theme_only: manifest.is_some_and(|m| m.is_theme_only()),
        auto_update: i.record.auto_update,
        previous: i.record.previous.as_ref().map(|p| p.version.clone()),
        grants,
        events,
        audit: audit.of(&i.record.id, now),
    }
}
