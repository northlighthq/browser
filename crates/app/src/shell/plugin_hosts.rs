//! Plugins with logic, from the UI thread (Linux): unpacked plugins read at startup
//! (`--load-plugin`, throwaway profiles only), their grants, and the event batches the
//! bus hands them through the `plugin-io` thread (`plugins::hosts`).
//!
//! The UI thread never touches a host: it hands batches and grants to `plugin-io` and
//! gets a batch back (`Output::Release`) when the plugin acknowledged or dropped it,
//! through a posted task. Reading a plugin's files happens on a worker thread of its own.
//!
//! An unpacked plugin is granted nothing when it loads. On a throwaway profile the
//! developer grants it the capabilities its manifest lists with `plugin_grant`, one at a
//! time; sensitive ones are refused, as they need the consent of an installation.

use super::*;
use crate::ui::manifests::BrowserVocabulary;
use ipc::delivery::Theme;
use ipc::names::Locale;
use plugins::broker::Grants;
use plugins::capabilities::Grade;
use plugins::hosts::{self, Command as HostCommand, Config, Handle, Output};
use plugins::supervisor::{Appearance, Timings};
use plugins::unpacked::{self, Unpacked};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

/// An unpacked plugin with logic, as the UI thread knows it.
struct Plugin {
    /// Every capability its manifest lists, required or optional: the ones it may be
    /// granted.
    listed: BTreeSet<Capability>,
    /// The event kinds it subscribed to.
    events: BTreeSet<EventKind>,
    grants: BTreeSet<Capability>,
}

thread_local! {
    /// The `plugin-io` thread, once plugins are loaded.
    static HOSTS: RefCell<Option<Handle>> = const { RefCell::new(None) };
    /// Plugins by id.
    static PLUGINS: RefCell<BTreeMap<String, Plugin>> = const { RefCell::new(BTreeMap::new()) };
}

/// Reads the plugins in `dirs` on a worker thread and loads those with logic. Nothing
/// starts when `dirs` is empty.
pub(super) fn start(dirs: Vec<PathBuf>) {
    if dirs.is_empty() {
        return;
    }
    let started = std::thread::Builder::new()
        .name("plugin-load".to_string())
        .spawn(move || {
            let mut read = Vec::new();
            for dir in dirs {
                match unpacked::read(&dir, &BrowserVocabulary) {
                    Ok(plugin) => read.push(plugin),
                    Err(e) => eprintln!("error: cannot load the plugin in {e}"),
                }
            }
            let mut task = PluginsReadTask::new(Arc::new(Mutex::new(Some(read))));
            if post_task(ThreadId::UI, Some(&mut task)) != 1 {
                eprintln!("error: cannot hand the unpacked plugins to the UI thread");
            }
        });
    if let Err(e) = started {
        eprintln!("error: cannot start a thread to read the unpacked plugins: {e}");
    }
}

/// The browser's appearance as `start` tells it to plugins.
fn appearance() -> Result<Appearance, String> {
    Ok(Appearance {
        theme: if LIGHT_THEME.load(Ordering::Relaxed) {
            Theme::Light
        } else {
            Theme::Dark
        },
        reduced_motion: REDUCED_MOTION.load(Ordering::Relaxed),
        // The browser's interface is in English only.
        locale: Locale::new("en").map_err(|e| format!("invalid locale: {e}"))?,
    })
}

/// Tells the plugin hosts the appearance changed, for instances loaded from now on.
pub(super) fn appearance_changed() {
    let Ok(appearance) = appearance() else {
        return;
    };
    send(HostCommand::Appearance(appearance));
}

/// Hands `command` to `plugin-io`; false when there is no such thread or it stopped.
pub(super) fn send(command: HostCommand) -> bool {
    HOSTS.with(|hosts| match hosts.borrow().as_ref() {
        Some(handle) => match handle.send(command) {
            Ok(()) => true,
            Err(e) => {
                eprintln!("error: {e}");
                false
            }
        },
        None => false,
    })
}

/// The plugins read from their directories, on the UI thread: starts `plugin-io` and
/// adds each plugin with logic to it and to the bus.
fn add_plugins(read: Vec<Unpacked>) {
    let (with_logic, declarative): (Vec<Unpacked>, Vec<Unpacked>) =
        read.into_iter().partition(|plugin| plugin.spec.is_some());
    // A declarative plugin draws only its widgets, from their files.
    for plugin in declarative {
        eprintln!(
            "plugin {}: loaded unpacked from {}, declarative only",
            plugin.manifest.id,
            plugin.directory.display()
        );
        plugin_ui::plugin_loaded(
            &plugin.manifest.id,
            &plugin.manifest.name,
            plugin.widgets,
            true,
        );
    }
    if with_logic.is_empty() {
        return;
    }
    let directory = match std::env::current_exe() {
        Ok(exe) => match exe.parent() {
            Some(dir) => dir.to_path_buf(),
            None => {
                eprintln!(
                    "error: cannot find the plugin host next to {}",
                    exe.display()
                );
                return;
            }
        },
        Err(e) => {
            eprintln!("error: cannot find the browser's executable to start plugin hosts: {e}");
            return;
        }
    };
    // Asked before each start on the `plugin-io` thread (it reads `/proc`): another
    // program can move the browser out of its scope at any time (`Scope::still_inside`).
    let cgroups: hosts::Cgroups = Arc::new(|| {
        scope::current()
            .filter(|scope| scope.still_inside())
            .map(|scope| scope.root().join("plugins"))
            .ok_or_else(|| "the browser has no systemd scope of its own".to_string())
    });
    let appearance = match appearance() {
        Ok(appearance) => appearance,
        Err(e) => {
            eprintln!("error: cannot start plugin hosts: {e}");
            return;
        }
    };
    let config = Config {
        directory,
        cgroups,
        timings: Timings::default(),
        appearance,
    };
    let handle = match hosts::start(config, deliver_output) {
        Ok(handle) => handle,
        Err(e) => {
            eprintln!("error: cannot start plugin hosts: {e}");
            return;
        }
    };
    HOSTS.with(|hosts| *hosts.borrow_mut() = Some(handle));
    for plugin in with_logic {
        let Unpacked {
            directory,
            manifest,
            spec: Some(spec),
            widgets,
        } = plugin
        else {
            continue;
        };
        let id = manifest.id.clone();
        if PLUGINS.with(|p| p.borrow().contains_key(&id)) {
            eprintln!(
                "error: plugin {id} in {} is loaded already from another directory",
                directory.display()
            );
            continue;
        }
        let listed = manifest
            .required
            .iter()
            .chain(&manifest.optional)
            .filter_map(|c| match c {
                package::manifest::Capability::Named(name) => Capability::from_name(name),
                package::manifest::Capability::Net(_) => None,
            })
            .collect();
        let events = manifest
            .events
            .iter()
            .filter_map(|e| EventKind::ALL.iter().copied().find(|k| k.name() == e.kind))
            .collect();
        let plugin = Plugin {
            listed,
            events,
            grants: BTreeSet::new(),
        };
        BUS.with(|bus| bus.borrow_mut().subscribe(subscription(&id, &plugin)));
        PLUGINS.with(|p| p.borrow_mut().insert(id.clone(), plugin));
        if send(HostCommand::AddPlugin(spec, Grants::default())) {
            eprintln!(
                "plugin {id}: loaded unpacked from {}, with no capability granted",
                directory.display()
            );
        }
        // After `AddPlugin`: placing a copy of a logic widget loads the plugin to draw it.
        plugin_ui::plugin_loaded(&id, &manifest.name, widgets, true);
    }
}

fn subscription(id: &str, plugin: &Plugin) -> Subscription {
    Subscription {
        receiver: id.to_string(),
        grants: plugin.grants.clone(),
        events: plugin.events.clone(),
        switches: Default::default(),
    }
}

/// Grants or revokes one capability the unpacked plugin's manifest lists.
pub(super) fn grant(plugin: &str, capability: &str, granted: bool) -> Result<(), String> {
    let capability = Capability::from_name(capability)
        .ok_or_else(|| format!("{capability:?} is not a capability"))?;
    if capability.grade() == Grade::Sensitive {
        return Err(format!(
            "{} is sensitive and needs the consent of an installation; unpacked plugins cannot have it",
            capability.name()
        ));
    }
    let grants = PLUGINS.with(|p| {
        let mut plugins = p.borrow_mut();
        let found = plugins
            .get_mut(plugin)
            .ok_or_else(|| format!("no unpacked plugin {plugin:?} is loaded"))?;
        if !found.listed.contains(&capability) {
            return Err(format!(
                "plugin {plugin} does not list {} in its manifest",
                capability.name()
            ));
        }
        if granted {
            found.grants.insert(capability);
        } else {
            found.grants.remove(&capability);
        }
        BUS.with(|bus| bus.borrow_mut().subscribe(subscription(plugin, found)));
        Ok(found.grants.clone())
    })?;
    send(HostCommand::SetGrants(
        plugin.to_string(),
        Grants {
            capabilities: grants,
            net_hosts: BTreeSet::new(),
        },
    ));
    let verb = if granted { "granted" } else { "revoked" };
    eprintln!("plugin {plugin}: {verb} {}", capability.name());
    Ok(())
}

/// Hands a batch of the bus to `plugin-io` when `receiver` is a plugin. Returns false
/// when it is not, or when the batch could not be handed over; the caller then
/// acknowledges it itself.
pub(super) fn deliver(receiver: &str, batch: u64, events: Vec<Event>) -> bool {
    if !PLUGINS.with(|p| p.borrow().contains_key(receiver)) {
        return false;
    }
    send(HostCommand::Events {
        plugin: receiver.to_string(),
        batch,
        events,
    })
}

/// Shuts the plugin hosts down and waits for them (at most a few seconds: a host that
/// does not exit is killed). Called once the message loop has ended.
pub fn stop_plugins() {
    if let Some(handle) = HOSTS.with(|hosts| hosts.borrow_mut().take()) {
        handle.shutdown();
    }
}

/// On the `plugin-io` thread: what concerns the browser. Released batches and what
/// plugins draw go to the UI thread; everything else is printed.
fn deliver_output(output: Output) {
    match output {
        Output::Release { plugin, batch } => {
            let mut task = ReleaseTask::new(plugin, batch);
            if post_task(ThreadId::UI, Some(&mut task)) != 1 {
                eprintln!("error: cannot post a plugin's acknowledgement to the UI thread");
            }
        }
        drawn @ (Output::Tree { .. }
        | Output::Modal(_)
        | Output::Menu { .. }
        | Output::Disabled { .. }) => {
            let mut task = InterfaceTask::new(Arc::new(Mutex::new(Some(drawn))));
            if post_task(ThreadId::UI, Some(&mut task)) != 1 {
                eprintln!("error: cannot post what a plugin draws to the UI thread");
            }
        }
        // Plugins are only ever unpacked ones under development so far: their log is
        // printed.
        other => {
            if let Some(line) = other.line(true) {
                eprintln!("{line}");
            }
        }
    }
}

wrap_task! {
    struct PluginsReadTask {
        read: Arc<Mutex<Option<Vec<Unpacked>>>>,
    }

    impl Task {
        fn execute(&self) {
            let read = self.read.lock().ok().and_then(|mut r| r.take());
            if let Some(read) = read {
                add_plugins(read);
            }
        }
    }
}

wrap_task! {
    struct ReleaseTask {
        plugin: String,
        batch: u64,
    }

    impl Task {
        fn execute(&self) {
            release(&self.plugin, self.batch);
        }
    }
}

wrap_task! {
    struct InterfaceTask {
        output: Arc<Mutex<Option<Output>>>,
    }

    impl Task {
        fn execute(&self) {
            let output = self.output.lock().ok().and_then(|mut o| o.take());
            match output {
                Some(Output::Tree {
                    instance_key, tree, ..
                }) => plugin_ui::tree_drawn(instance_key, tree),
                Some(Output::Modal(action)) => plugin_ui::modal_changed(action),
                Some(Output::Menu {
                    plugin,
                    instance_key,
                    anchor,
                    items,
                    ..
                }) => plugin_ui::menu_asked(plugin, instance_key, anchor, items),
                Some(Output::Disabled { plugin, reason }) => {
                    plugin_ui::plugin_disabled(plugin, reason)
                }
                _ => {}
            }
        }
    }
}
