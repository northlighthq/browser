//! Chromium options at work (see `crate::system::flags` for what they are): the
//! catalog's preferences on every request context, changes from Settings, Chromium, and
//! what that category shows. Features reach Chromium at startup only (`system::app`).

use super::*;
use crate::system::flags::{self, Baseline, Category, Control};

/// Sets the catalog's preferences on `context`: the user's choice, or the default value,
/// so a choice put back to its default is undone. A preference that cannot be set is
/// reported and the others are still set. Must run on the UI thread.
pub(super) fn apply_chromium(context: &RequestContext) {
    let choices = with_shell(|s| s.chromium.clone());
    for (name, value) in flags::preferences(&choices) {
        if let Err(e) = set_preference(context, name, value) {
            eprintln!("warning: {e}");
        }
    }
}

/// Applies the catalog's preferences to the default session and every open private or
/// container session; those still being initialized get them when they are ready.
pub(super) fn apply_chromium_everywhere() {
    match request_context_get_global_context() {
        Some(global) => apply_chromium(&global),
        None => eprintln!(
            "warning: no global request context; Chromium options of the default session are not set"
        ),
    }
    let contexts: Vec<_> = with_shell(|s| {
        s.contexts
            .iter()
            .filter(|(k, _)| s.ready.contains(k))
            .map(|(_, v)| v.clone())
            .collect()
    });
    for context in contexts {
        apply_chromium(&context);
    }
}

/// The catalog entry `id` names; an error saying why it cannot be changed when it names
/// none. The UI page's query is refused with this error before the command runs.
pub(super) fn chromium_option(id: &str) -> Result<&'static flags::Entry, String> {
    flags::entry(id).ok_or_else(|| {
        let shown: String = id.chars().take(64).collect();
        match flags::refusal(id) {
            Some(group) => format!("{shown} cannot be changed: {}", group.reason),
            None => format!("no Chromium option {shown}"),
        }
    })
}

/// Turns the option `id` on or off, or back to its default (`None`).
pub(super) fn set_chromium_option(id: &str, on: Option<bool>) -> Result<(), String> {
    let entry = chromium_option(id)?;
    with_shell(|s| match on {
        Some(on) => s.chromium.insert(entry.id.to_string(), on),
        None => s.chromium.remove(entry.id),
    });
    if matches!(entry.control, Control::Preference { .. }) {
        apply_chromium_everywhere();
    }
    settings_changed(Setting::Chromium)
}

/// Puts every option back to its default.
pub(super) fn reset_chromium_options() -> Result<(), String> {
    let had_preferences = with_shell(|s| {
        let had = s.chromium.keys().any(|id| {
            flags::entry(id).is_some_and(|e| matches!(e.control, Control::Preference { .. }))
        });
        s.chromium.clear();
        had
    });
    if had_preferences {
        apply_chromium_everywhere();
    }
    settings_changed(Setting::Chromium)
}

/// Settings, Chromium, as the UI shows it: sent only while the settings are open.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "camelCase")]
pub(super) struct UiChromium {
    options: Vec<UiChromiumOption>,
    refused: &'static [flags::Refused],
    /// Started in safe mode: no feature choice was applied at this start.
    safe_mode: bool,
}

/// One option of the catalog.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "camelCase")]
struct UiChromiumOption {
    id: &'static str,
    label: &'static str,
    description: &'static str,
    category: Category,
    /// A feature: a change applies at the next start.
    restart: bool,
    baseline: Baseline,
    /// The user's choice; `None`: the default.
    choice: Option<bool>,
    /// The choice differs from what this start applied.
    pending: bool,
    /// What choosing otherwise undoes of the browser's own tuning.
    overrides: Option<&'static str>,
}

/// Settings, Chromium for the UI page: every catalog option with the user's choice and
/// whether it waits for a restart, and the refused list.
pub(super) fn ui_chromium(s: &Shell) -> UiChromium {
    UiChromium {
        options: flags::CATALOG
            .iter()
            .map(|e| {
                let restart = matches!(e.control, Control::Feature(_));
                let choice = s.chromium.get(e.id).copied();
                UiChromiumOption {
                    id: e.id,
                    label: e.label,
                    description: e.description,
                    category: e.category,
                    restart,
                    baseline: e.baseline,
                    choice,
                    // Effective states: an explicit choice equal to the default changes
                    // nothing at the next start.
                    pending: restart
                        && flags::state(e, &s.chromium) != flags::state(e, &s.chromium_started),
                    overrides: e.overrides,
                }
            })
            .collect(),
        refused: flags::REFUSED,
        safe_mode: s.safe_mode,
    }
}
