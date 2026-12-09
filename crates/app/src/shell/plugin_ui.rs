//! Plugins as the UI page shows them: each plugin's settings category (its own
//! settings, then the browser's area with its grants, event switches, hosts and
//! state) and the notices plugins show in the status area. Plugins run on Linux only
//! so far; elsewhere both lists are empty.

use super::*;

/// A plugin's settings category.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "camelCase")]
pub(super) struct UiPlugin {
    pub(super) id: String,
    pub(super) name: String,
    /// Installed rather than unpacked: its grants change through consent
    /// (`plugin_install`), and its event switches are kept in its install record.
    pub(super) installed: bool,
    /// `idle`, `starting`, `running` or `failed`; an installed plugin that is not
    /// loaded is `off`, `disabled`, or `waiting` while what it holds keeps it from
    /// starting before the plugin-set seal's check (`plugin_install`).
    pub(super) state: &'static str,
    /// Why it failed.
    pub(super) reason: Option<String>,
    /// Its store's mode: `session`, `local` or `sealed`.
    pub(super) storage: &'static str,
    pub(super) settings: Vec<UiPluginSetting>,
    /// The headings its settings' pages are grouped under; empty when its settings form
    /// one page.
    pub(super) categories: Vec<UiPluginCategory>,
    /// Why its settings cannot be changed.
    pub(super) settings_error: Option<String>,
    /// Why the last change to its settings was refused.
    pub(super) message: Option<String>,
    /// Every capability and `net:<host>` its manifest lists.
    pub(super) grants: Vec<UiPluginGrant>,
    /// Every event kind it subscribed to, with the user's switch.
    pub(super) events: Vec<UiPluginEvent>,
    /// Hosts its settings name, and the user's answer (`null`: none yet).
    pub(super) hosts: Vec<UiPluginHost>,
    /// Its filter lists and request rule files, with the user's switches.
    pub(super) lists: Vec<UiPluginList>,
    /// The protected containers that exist for it: those the user allowed, while it
    /// holds `containers.protected` (ADR 0065); empty without the grant.
    pub(super) containers: Vec<ContainerId>,
    /// The shortcuts it suggests for its commands, with the user's switches.
    pub(super) hotkeys: Vec<UiPluginHotkey>,
    /// The pieces of the interface it replaces, with the user's consent to each.
    pub(super) pieces: Vec<UiPluginPiece>,
}

/// A piece of the interface a plugin's manifest says it replaces (ADR 0032).
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
pub(super) struct UiPluginPiece {
    /// Its name, as `Command::PluginPiece` names it.
    pub(super) piece: &'static str,
    pub(super) label: &'static str,
    /// A piece showing facts the user relies on for safety.
    pub(super) trust: bool,
    /// The user accepted it.
    pub(super) accepted: bool,
    /// The plugin draws it now: accepted, replacements on and not in safe mode.
    pub(super) drawn: bool,
    /// The browser lets plugins draw it so far; others cannot be accepted yet.
    pub(super) available: bool,
}

/// One of a plugin's suggested shortcuts as its settings show it.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
pub(super) struct UiPluginHotkey {
    pub(super) command: String,
    pub(super) title: String,
    /// The suggested chord as the browser writes it.
    pub(super) chord: String,
    /// The user turned it on and it is bound.
    pub(super) on: bool,
    /// Why it cannot be turned on (its chord is reserved, unreadable or taken), or why
    /// it does nothing while on (a binding made later has its chord).
    pub(super) problem: Option<String>,
}

/// One of a plugin's filter lists or request rule files (ADR 0035).
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
pub(super) struct UiPluginList {
    /// `lists/<id>` or `rules/<id>`, as `Command::PluginList` names it.
    pub(super) key: String,
    pub(super) title: String,
    /// The capability it needs: `shield.lists` or `page.rules`.
    pub(super) capability: &'static str,
    /// The user's switch, or the manifest's default.
    pub(super) on: bool,
    /// Whether the plugin holds the capability; without it nothing applies.
    pub(super) granted: bool,
}

/// A heading over some of a plugin's settings pages.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
pub(super) struct UiPluginCategory {
    pub(super) title: String,
    pub(super) pages: Vec<UiPluginPage>,
}

/// A page of a plugin's settings; its settings name it by `id`.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
pub(super) struct UiPluginPage {
    pub(super) id: String,
    pub(super) title: String,
}

/// One of a plugin's settings, checked again in the browser when it changes.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "camelCase")]
pub(super) struct UiPluginSetting {
    pub(super) key: String,
    pub(super) label: String,
    pub(super) note: Option<String>,
    pub(super) section: Option<String>,
    /// The page it is on, in a schema with categories.
    pub(super) page: Option<String>,
    /// `bool`, `enum`, `integer`, `string`, `url`, `hotkey` or `list`.
    pub(super) kind: &'static str,
    /// The value as JSON text.
    pub(super) value: String,
    /// The schema's default as JSON text.
    pub(super) default: String,
    pub(super) options: Vec<UiSettingOption>,
    pub(super) min: Option<f64>,
    pub(super) max: Option<f64>,
    pub(super) step: Option<f64>,
    pub(super) unit: Option<String>,
    pub(super) max_length: Option<u32>,
    pub(super) max_items: Option<u32>,
    /// A list's items: `string` or `url`.
    pub(super) item: Option<&'static str>,
    /// Saving a host here asks the user whether the plugin may reach it.
    pub(super) grants_host: bool,
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
pub(super) struct UiSettingOption {
    pub(super) value: String,
    pub(super) label: String,
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
pub(super) struct UiPluginGrant {
    pub(super) capability: String,
    pub(super) granted: bool,
    /// Needs the consent of an installation: cannot be switched here.
    pub(super) sensitive: bool,
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
pub(super) struct UiPluginEvent {
    pub(super) kind: String,
    pub(super) on: bool,
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
pub(super) struct UiPluginHost {
    pub(super) host: String,
    pub(super) allowed: Option<bool>,
}

/// A notice from a plugin, shown with its name; the text is the plugin's, shown as
/// plain text.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
pub(super) struct UiPluginNotice {
    pub(super) id: u32,
    pub(super) plugin: String,
    pub(super) name: String,
    pub(super) text: String,
    pub(super) actions: Vec<UiNoticeAction>,
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
pub(super) struct UiNoticeAction {
    pub(super) command: String,
    pub(super) title: String,
}

/// The plugins and their notices.
pub(super) fn plugins_for_ui() -> (Vec<UiPlugin>, Vec<UiPluginNotice>) {
    #[cfg(target_os = "linux")]
    return plugin_hosts::ui_plugins();
    #[cfg(not(target_os = "linux"))]
    (Vec::new(), Vec::new())
}
