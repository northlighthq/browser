//! The privacy choices at work (see `crate::security::privacy` for what they decide): Chromium
//! preferences on every request context, and tracking parameters removed from
//! cross-site navigations on the IO thread.
//!
//! Preferences go through [`set_preference`], never the cef crate's method alone: the
//! crate (158.0.0) passes a null pointer for an empty error buffer, CEF rejects the call,
//! and nothing is set (`docs/privacy.md`).

use super::*;
use crate::security::privacy::{self, Choices, Pref};
use std::sync::RwLock;

/// The error buffer handed to CEF. Any non-empty text works; CEF's message does not come
/// back through the cef crate.
const ERROR_BUFFER: &str = "no reason given";

/// Whether tracking parameters are removed, and campaign parameters with them, read on
/// the IO thread. Written on the UI thread when the choices change.
static STRIP_TRACKING: AtomicBool = AtomicBool::new(true);
static STRIP_CAMPAIGN: AtomicBool = AtomicBool::new(true);
/// Sites (host names) whose addresses keep their tracking parameters, for this session
/// only: a list of sites is browsing data (`docs/adr/0003-*`).
static KEEP_PARAMETERS: RwLock<Option<HashSet<String>>> = RwLock::new(None);

/// Why a preference could not be set, for the log.
pub(super) fn preference_failure(name: &str, value: Pref, modifiable: bool) -> String {
    let why = if modifiable {
        "CEF refused the value"
    } else {
        "it is not modifiable (unknown, or managed by policy)"
    };
    format!("cannot set the Chromium preference {name} to {value:?}: {why}")
}

/// Sets one preference of `context`. Must run on the UI thread.
pub(super) fn set_preference(
    context: &RequestContext,
    name: &str,
    value: Pref,
) -> Result<(), String> {
    let key = CefString::from(name);
    let mut cef_value =
        value_create().ok_or_else(|| format!("cannot create a value for the preference {name}"))?;
    let typed = match value {
        Pref::Bool(b) => cef_value.set_bool(i32::from(b)),
        Pref::Int(i) => cef_value.set_int(i),
        Pref::Str(s) => cef_value.set_string(Some(&CefString::from(s))),
    };
    if typed != 1 {
        return Err(format!("cannot create a value for the preference {name}"));
    }
    let mut error = CefString::from(ERROR_BUFFER);
    if context.set_preference(Some(&key), Some(&mut cef_value), Some(&mut error)) == 1 {
        Ok(())
    } else {
        Err(preference_failure(
            name,
            value,
            context.can_set_preference(Some(&key)) == 1,
        ))
    }
}

/// Restores one preference of `context` to its default value. Must run on the UI thread.
pub(super) fn reset_preference(context: &RequestContext, name: &str) -> Result<(), String> {
    let key = CefString::from(name);
    let mut error = CefString::from(ERROR_BUFFER);
    // No value restores the default (`cef_preference_manager_t::set_preference`).
    if context.set_preference(Some(&key), None, Some(&mut error)) == 1 {
        Ok(())
    } else {
        Err(format!("cannot reset the Chromium preference {name}"))
    }
}

/// Applies the privacy preferences of `session` to its request context and empties
/// Chromium's per-site records there. A preference that cannot be set is reported and
/// the others are still set.
pub(super) fn apply_privacy(context: &RequestContext, session: Session, choices: &Choices) {
    for (name, value) in privacy::context_preferences(choices, session) {
        if let Err(e) = set_preference(context, name, value) {
            eprintln!("warning: {e}");
        }
    }
    clear_site_records(context);
}

/// Empties Chromium's per-site records of `context` (`privacy::CHROMIUM_SITE_RECORDS`):
/// when the context is ready, so none left by a crash or an older version is kept, and
/// before CEF shuts down, so none is written to the profile at exit. Must run on the UI
/// thread.
pub(super) fn clear_site_records(context: &RequestContext) {
    for name in privacy::CHROMIUM_SITE_RECORDS {
        if let Err(e) = clear_preference(context, name) {
            eprintln!("warning: {e}; Chromium's record of visited sites stays in the profile");
        }
    }
}

/// Applies the choices everywhere: the IO thread's copy, the default session (CEF's
/// global context) and every open private or container session.
pub(super) fn apply_privacy_everywhere(choices: &Choices) {
    STRIP_TRACKING.store(choices.strip_tracking, Ordering::Relaxed);
    STRIP_CAMPAIGN.store(choices.strip_campaign, Ordering::Relaxed);
    crate::navigation::fetch::set_gpc(choices.gpc);
    match request_context_get_global_context() {
        Some(global) => apply_privacy(&global, Session::Default, choices),
        None => eprintln!(
            "warning: no global request context; privacy preferences of the default session are not set"
        ),
    }
    // Contexts still being initialized get the choices when they are ready.
    let contexts: Vec<_> = with_shell(|s| {
        s.contexts
            .iter()
            .filter(|(k, _)| s.ready.contains(k))
            .map(|(k, v)| (*k, v.clone()))
            .collect()
    });
    for (session, context) in contexts {
        apply_privacy(&context, session, choices);
    }
}

/// Replaces the privacy choices (Settings, Privacy).
pub(super) fn set_privacy(choices: Choices) -> Result<(), String> {
    let previous = with_shell(|s| std::mem::replace(&mut s.privacy, choices));
    apply_privacy_everywhere(&choices);
    if previous.component_updates != choices.component_updates {
        eprintln!("warning: component updates change at the next start");
    }
    settings_changed(Setting::Privacy)
}

/// Keeps tracking parameters in addresses of `site` for this session, or removes them
/// there again.
pub(super) fn set_keep_parameters(site: &str, keep: bool) {
    match KEEP_PARAMETERS.write() {
        Ok(mut sites) => {
            let sites = sites.get_or_insert_with(HashSet::new);
            if keep {
                sites.insert(site.to_string());
            } else {
                sites.remove(site);
            }
        }
        Err(_) => eprintln!("error: the kept-parameters sites lock is poisoned"),
    }
}

pub(super) fn keeps_parameters(site: &str) -> bool {
    KEEP_PARAMETERS
        .read()
        .is_ok_and(|s| s.as_ref().is_some_and(|s| s.contains(site)))
}

/// Removes tracking parameters from a main-frame navigation's address. Called on the IO
/// thread from `on_before_resource_load`; changing the URL there makes CEF redirect.
pub(super) fn strip_navigation(request: &mut Request, initiator: &str) {
    if !STRIP_TRACKING.load(Ordering::Relaxed) {
        return;
    }
    if CefString::from(&request.method()).to_string() != "GET" {
        return;
    }
    let url = CefString::from(&request.url()).to_string();
    let Some(site) = shield::site(&url) else {
        return;
    };
    if keeps_parameters(&site) {
        return;
    }
    // CEF reports the initiator of a navigation as "null"; the referrer then names the
    // page the link was on (its origin at least, under any referrer policy but
    // `no-referrer`). Neither: typed, pasted, a bookmark or another program. The
    // registrable domains decide (the adblock crate's public suffix rules).
    let source = if initiator.is_empty() || initiator == "null" {
        CefString::from(&request.referrer_url()).to_string()
    } else {
        initiator.to_string()
    };
    let cross_site = source.is_empty() || !shield::same_site(&url, &source);
    let navigation = privacy::Navigation {
        top_level: true,
        cross_site,
    };
    if !privacy::strips(true, navigation) {
        return;
    }
    if let Some(clean) =
        privacy::strip_tracking_parameters(&url, STRIP_CAMPAIGN.load(Ordering::Relaxed))
    {
        request.set_url(Some(&CefString::from(clean.as_str())));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failures_name_the_preference_value_and_reason() {
        let m = preference_failure("enable_do_not_track", Pref::Bool(true), true);
        assert!(m.contains("enable_do_not_track") && m.contains("true"));
        assert!(m.contains("refused"));
        let m = preference_failure("x.y", Pref::Int(2), false);
        assert!(m.contains("x.y") && m.contains("not modifiable"));
    }

    #[test]
    fn the_error_buffer_is_never_empty() {
        // An empty buffer becomes a null pointer, which CEF rejects.
        assert!(!ERROR_BUFFER.is_empty());
    }

    #[test]
    fn kept_sites_are_remembered_and_forgotten() {
        set_keep_parameters("shop.test", true);
        assert!(keeps_parameters("shop.test"));
        assert!(!keeps_parameters("other.test"));
        set_keep_parameters("shop.test", false);
        assert!(!keeps_parameters("shop.test"));
    }
}
