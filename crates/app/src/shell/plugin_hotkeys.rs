//! Plugins' suggested shortcuts (`contributes.hotkeys`) in the keymap.
//!
//! A plugin only suggests: its chord binds nothing until the user turns it on in the
//! plugin's settings, and the keymap (`input::keymap`) stays the one table every key
//! is looked up in, with built-in and user bindings first and reserved chords out of
//! plugins' reach. The user's answer is kept with the chord it was given for
//! (`Settings::plugin_hotkeys`), so a plugin that suggests another chord later binds
//! nothing until asked again. A pressed shortcut runs the plugin's command with no page
//! data, and never while a private tab is shown.

use super::*;
use crate::input::keymap::Chord;

/// Rebuilds the plugins' part of the keymap from the loaded plugins and the user's
/// answers. Called when a plugin is loaded or stopped and when an answer changes.
pub(super) fn sync() {
    let hotkeys = plugin_hosts::hotkeys();
    with_shell(|s| {
        let owners: Vec<String> = s
            .keymap
            .suggestions()
            .iter()
            .map(|h| h.owner.clone())
            .collect();
        for owner in owners {
            s.keymap.withdraw(&owner);
        }
        for (plugin, hotkey) in &hotkeys {
            if let Ok(chord) = hotkey.chord {
                s.keymap.suggest(plugin, &hotkey.command, chord);
            }
        }
        for (plugin, hotkey) in &hotkeys {
            let Ok(chord) = hotkey.chord else { continue };
            let answered = s
                .plugin_hotkeys
                .get(plugin)
                .and_then(|answers| answers.get(&hotkey.command))
                .is_some_and(|kept| kept.parse::<Chord>() == Ok(chord));
            if answered && let Err(e) = s.keymap.confirm(plugin, &hotkey.command) {
                eprintln!(
                    "warning: plugin {plugin}: its shortcut {chord} for {:?} stays off: {}",
                    hotkey.command, e
                );
            }
        }
    });
}

/// Turns `plugin`'s suggested shortcut for `command` on or off, and keeps the answer.
pub(super) fn switch(plugin: &str, command: &str, on: bool) -> Result<(), String> {
    let hotkey = plugin_hosts::hotkeys()
        .into_iter()
        .find(|(id, h)| id == plugin && h.command == command)
        .map(|(_, h)| h)
        .ok_or_else(|| format!("plugin {plugin} suggests no shortcut for {command:?}"))?;
    let chord = hotkey
        .chord
        .map_err(|e| format!("plugin {plugin}'s shortcut for {command:?} cannot be read: {e}"))?;
    if on {
        with_shell(|s| s.keymap.confirm(plugin, command))
            .map_err(|e| format!("{chord} cannot run {command:?}: {}", e))?;
    }
    with_shell(|s| {
        let answers = s.plugin_hotkeys.entry(plugin.to_string()).or_default();
        if on {
            answers.insert(command.to_string(), chord.to_string());
        } else {
            answers.remove(command);
        }
        if answers.is_empty() {
            s.plugin_hotkeys.remove(plugin);
        }
    });
    sync();
    save_settings();
    push_state();
    let verb = if on { "on" } else { "off" };
    eprintln!("plugin {plugin}: its shortcut {chord} for {command:?} turned {verb}");
    Ok(())
}

/// A pressed chord the keymap gave to `plugin`'s `command`, in window `w`: runs it
/// unless the tab shown does not exist for the plugin (a private tab without
/// `tabs.private`, a protected container's tab). True when the key was used.
pub(super) fn pressed(w: WindowId, plugin: &str, command: &str) -> bool {
    // A window without an active tab counts as showing a private one (fail closed).
    let scope = with_shell(|s| {
        s.win(w)
            .tabs
            .active()
            .and_then(|id| s.entries.get(&id))
            .map_or(Scope::Private, |e| s.containers.plugin_scope(e.session))
    });
    if !plugin_hosts::sees(plugin, &[scope]) {
        return false;
    }
    let ran = ipc::names::Key::new(command)
        .map_err(|e| format!("not a command: {e}"))
        .and_then(|key| plugin_hosts::run_plain_command(plugin, key));
    if let Err(e) = ran {
        eprintln!("warning: plugin {plugin}: its shortcut for {command:?} did not run: {e}");
    }
    true
}

/// `plugin`'s suggested shortcuts as its settings show them.
fn shown(s: &Shell, plugin: &str, hotkeys: &[plugin_hosts::Hotkey]) -> Vec<UiPluginHotkey> {
    hotkeys
        .iter()
        .map(|h| {
            let bound = s
                .keymap
                .suggestions()
                .iter()
                .any(|k| k.owner == plugin && k.command == h.command && k.confirmed);
            let problem = match &h.chord {
                Err(e) => Some(format!("cannot be turned on: {e}")),
                Ok(chord) if bound => {
                    // A binding the user made later wins over a confirmed plugin's.
                    let runs_it = matches!(
                        s.keymap.lookup(*chord),
                        Some(crate::input::keymap::Target::Plugin { owner, command })
                            if owner == plugin && command == h.command
                    );
                    (!runs_it).then(|| {
                        format!("does nothing: {chord} runs another shortcut of the browser's")
                    })
                }
                Ok(chord) => crate::input::keymap::plugin_may_bind(*chord)
                    .err()
                    .or_else(|| {
                        let mut probe = s.keymap.clone();
                        probe
                            .confirm(plugin, &h.command)
                            .err()
                            .map(|e| e.to_string())
                    })
                    .map(|why| format!("cannot be turned on: {why}")),
            };
            UiPluginHotkey {
                command: h.command.clone(),
                title: h.title.clone(),
                chord: h
                    .chord
                    .as_ref()
                    .map_or_else(|_| String::new(), Chord::to_string),
                on: bound,
                problem,
            }
        })
        .collect()
}

/// Gives each of `plugins` its suggested shortcuts as its settings show them. Called
/// with the shell borrowed, as the state is built.
pub(super) fn fill(s: &Shell, plugins: &mut [UiPlugin]) {
    let all = plugin_hosts::hotkeys();
    for plugin in plugins {
        let own: Vec<plugin_hosts::Hotkey> = all
            .iter()
            .filter(|(id, _)| *id == plugin.id)
            .map(|(_, h)| h.clone())
            .collect();
        plugin.hotkeys = shown(s, &plugin.id, &own);
    }
}
