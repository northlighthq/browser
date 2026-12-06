//! What syncs out of the settings, as records, and how synced records go back in.
//!
//! Every synced value is a field of `settings::Settings`. Only the fields named here
//! sync, each under one of the four choices (bookmarks; settings; themes; shortcuts).
//! Left out on purpose:
//! - what belongs to one computer: the download folder, memory budget, the dock's
//!   size, containers and their keyrings, workspaces, the first-run flag, the system's
//!   reduced motion and contrast, statistics;
//! - what changes the browser's protections or sends data to a third party, so that a
//!   device holding the sync key cannot weaken another one: privacy and scam choices,
//!   blocked permissions, ad blocking and filter lists, scriptlets, remote suggestions,
//!   SponsorBlock, the update check, the auto-lock time, Chromium options and
//!   everything about plugins.
//!
//! Values that come back from other devices are another device's input: they go
//! through `settings::parse` and `Settings::sanitized` like the settings file, so a
//! value this build cannot use is dropped (and stays out of what is written back).

use std::collections::{BTreeMap, BTreeSet};

use ::sync::{Key, Kind, Local, Register};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::navigation::bookmarks::Bookmark;
use crate::settings::{self, Settings};

/// What the user chose to sync. Not itself synced.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS, rename = "SyncChoices"))]
#[serde(default, deny_unknown_fields)]
pub struct Choices {
    pub bookmarks: bool,
    pub settings: bool,
    pub themes: bool,
    pub shortcuts: bool,
    /// This device's open tabs of the default session go to the others, and theirs show
    /// here ("Tabs on other devices"; `syncing::tabs`). Off until the user turns it on:
    /// open tabs say where the user is browsing now, which the other choices do not.
    pub tabs: bool,
}

impl Default for Choices {
    fn default() -> Self {
        Choices {
            bookmarks: true,
            settings: true,
            themes: true,
            shortcuts: true,
            tabs: false,
        }
    }
}

impl Choices {
    /// The record kinds these choices sync; device records always do.
    pub fn kinds(&self) -> BTreeSet<Kind> {
        let mut kinds = BTreeSet::from([Kind::Device]);
        if self.bookmarks {
            kinds.insert(Kind::Bookmark);
        }
        if self.settings {
            kinds.insert(Kind::Setting);
        }
        if self.themes {
            kinds.insert(Kind::Theme);
        }
        if self.shortcuts {
            kinds.insert(Kind::Shortcut);
            kinds.insert(Kind::Gesture);
        }
        if self.tabs {
            kinds.insert(Kind::Tabs);
        }
        kinds
    }
}

/// Settings fields under "Settings".
pub const SETTINGS: &[&str] = &[
    "compact",
    "search",
    "custom_engines",
    "address_bar",
    "sidebar_side",
    "new_tab_position",
    "link_tabs",
    "address_colours",
    "restore_session",
    "caret_browsing",
];

/// Settings fields under "Themes".
pub const THEMES: &[&str] = &[
    "theme",
    "theme_overrides",
    "light",
    "follow_system",
    "follow_system_contrast",
];

/// The shortcut records' id of the Vim mode switch; the others are `keys:` and `vim:`
/// followed by an action name.
const VIM_MODE: &str = "vim_mode";
const KEYS: &str = "keys:";
const VIM: &str = "vim:";

/// The field every record but a bookmark holds its value in.
const VALUE: &str = "v";

fn fields_of(settings: &Settings) -> Map<String, Value> {
    match serde_json::to_value(settings) {
        Ok(Value::Object(map)) => map,
        // The settings always encode as an object: a struct of plain fields.
        _ => Map::new(),
    }
}

fn one(value: Value) -> BTreeMap<String, Value> {
    BTreeMap::from([(VALUE.to_string(), value)])
}

/// The records `settings` holds, oldest first for bookmarks (so that newer bookmarks
/// get later stamps), for the kinds in `kinds`. This device's own record is added by
/// the `sync` thread, which knows the device.
pub fn local(settings: &Settings, kinds: &BTreeSet<Kind>) -> Local {
    let fields = fields_of(settings);
    let mut out: Local = Vec::new();
    if kinds.contains(&Kind::Bookmark) {
        for bookmark in settings.bookmarks.iter().rev() {
            out.push((
                Key::new(Kind::Bookmark, bookmark.url.clone()),
                BTreeMap::from([
                    ("u".to_string(), json!(bookmark.url)),
                    ("title".to_string(), json!(bookmark.title)),
                    ("favicon".to_string(), json!(bookmark.favicon)),
                ]),
            ));
        }
    }
    for (kind, names) in [(Kind::Setting, SETTINGS), (Kind::Theme, THEMES)] {
        if kinds.contains(&kind) {
            for name in names {
                if let Some(value) = fields.get(*name) {
                    out.push((Key::new(kind, *name), one(value.clone())));
                }
            }
        }
    }
    if kinds.contains(&Kind::Shortcut) {
        for (action, chords) in &settings.shortcuts {
            out.push((
                Key::new(Kind::Shortcut, format!("{KEYS}{action}")),
                one(json!(chords)),
            ));
        }
        for (action, keys) in &settings.vim_keys {
            out.push((
                Key::new(Kind::Shortcut, format!("{VIM}{action}")),
                one(json!(keys)),
            ));
        }
        out.push((
            Key::new(Kind::Shortcut, VIM_MODE),
            one(json!(settings.vim_mode)),
        ));
    }
    if kinds.contains(&Kind::Gesture) {
        for (gesture, action) in &settings.gestures {
            out.push((Key::new(Kind::Gesture, gesture.clone()), one(json!(action))));
        }
    }
    out
}

fn value_of(fields: &BTreeMap<String, Register>) -> Option<&Value> {
    fields.get(VALUE).map(|r| &r.value)
}

/// `settings` with the synced records of the kinds in `kinds` applied, checked like the
/// settings file, and a warning for each value that could not be used. Records of a
/// kind replace everything of that kind: a bookmark or shortcut no device holds any
/// longer is removed.
pub fn apply(
    settings: &Settings,
    projection: &BTreeMap<Key, BTreeMap<String, Register>>,
    kinds: &BTreeSet<Kind>,
) -> (Settings, Vec<String>) {
    let mut fields = fields_of(settings);
    let mut warnings = Vec::new();
    let mut changes: Vec<(&str, Value)> = Vec::new();

    if kinds.contains(&Kind::Bookmark) {
        let mut bookmarks: Vec<(&Register, Bookmark)> = projection
            .iter()
            .filter(|(key, _)| key.kind == Kind::Bookmark)
            .filter_map(|(key, f)| {
                let added = f.get("u")?;
                let title = f.get("title").and_then(|r| r.value.as_str()).unwrap_or("");
                let favicon = f.get("favicon").and_then(|r| r.value.as_str());
                Some((
                    added,
                    Bookmark {
                        url: key.id.clone(),
                        title: title.to_string(),
                        favicon: favicon.map(str::to_string),
                        ..Bookmark::default()
                    },
                ))
            })
            .collect();
        // Newest first, by when each was added.
        bookmarks.sort_by_key(|(added, _)| std::cmp::Reverse(added.stamp));
        let list: Vec<Bookmark> = bookmarks.into_iter().map(|(_, b)| b).collect();
        changes.push(("bookmarks", json!(list)));
    }
    for (kind, names) in [(Kind::Setting, SETTINGS), (Kind::Theme, THEMES)] {
        if kinds.contains(&kind) {
            for name in names {
                if let Some(value) = projection.get(&Key::new(kind, *name)).and_then(value_of) {
                    changes.push((name, value.clone()));
                }
            }
        }
    }
    if kinds.contains(&Kind::Shortcut) {
        let mut keys = Map::new();
        let mut vim = Map::new();
        let mut mode = None;
        for (key, f) in projection.iter().filter(|(k, _)| k.kind == Kind::Shortcut) {
            let Some(value) = value_of(f) else { continue };
            if let Some(action) = key.id.strip_prefix(KEYS) {
                keys.insert(action.to_string(), value.clone());
            } else if let Some(action) = key.id.strip_prefix(VIM) {
                vim.insert(action.to_string(), value.clone());
            } else if key.id == VIM_MODE {
                mode = Some(value.clone());
            }
        }
        changes.push(("shortcuts", Value::Object(keys)));
        changes.push(("vim_keys", Value::Object(vim)));
        if let Some(mode) = mode {
            changes.push(("vim_mode", mode));
        }
    }
    if kinds.contains(&Kind::Gesture) {
        let gestures: Map<String, Value> = projection
            .iter()
            .filter(|(k, _)| k.kind == Kind::Gesture)
            .filter_map(|(k, f)| Some((k.id.clone(), value_of(f)?.clone())))
            .collect();
        changes.push(("gestures", Value::Object(gestures)));
    }

    // One field at a time, so a value of the wrong type is dropped alone.
    let mut current = settings.clone();
    for (name, value) in changes {
        if fields.get(name) == Some(&value) {
            continue;
        }
        let before = fields.insert(name.to_string(), value);
        match settings::parse(&Value::Object(fields.clone()).to_string()) {
            Ok(parsed) => current = parsed,
            Err(_) => {
                warnings.push(format!(
                    "a synced value of {name} cannot be used; it was ignored"
                ));
                match before {
                    Some(old) => fields.insert(name.to_string(), old),
                    None => fields.remove(name),
                };
            }
        }
    }
    let (sanitized, more) = current.sanitized();
    warnings.extend(more);
    (sanitized, warnings)
}

#[cfg(test)]
mod tests;
