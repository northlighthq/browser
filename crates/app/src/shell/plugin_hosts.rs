//! Plugins with logic, from the UI thread (Linux): unpacked plugins read at startup
//! (`--load-plugin`, throwaway profiles only), installed plugins (`plugin_install`),
//! their grants, and the event batches the bus hands them through the `plugin-io`
//! thread (`plugins::hosts`).
//!
//! The UI thread never touches a host: it hands batches and grants to `plugin-io` and
//! gets a batch back (`Output::Release`) when the plugin acknowledged or dropped it,
//! through a posted task. Reading a plugin's files happens on a worker thread of its own.
//!
//! An unpacked plugin is granted nothing when it loads. On a throwaway profile the
//! developer grants it the capabilities its manifest lists with `plugin_grant`, one at a
//! time; sensitive ones are refused, as they need the consent of an installation.
//! Installed plugins get their grants only from `plugin_install`, which keeps what the
//! user consented to; `plugin_grant` refuses them.

use super::*;
use crate::ui::manifests::BrowserVocabulary;
use ipc::delivery::Theme;
use ipc::messages::UnloadReason;
use ipc::names::Locale;
use plugins::broker::Grants;
use plugins::hosts::{self, Command as HostCommand, Config, Handle, Output};
use plugins::supervisor::{Appearance, PluginSpec, Timings};
use plugins::unpacked::{self, Unpacked, check_dev_grant};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

/// A plugin with logic, as the UI thread knows it.
struct Plugin {
    /// Installed (grants by consent only) rather than unpacked.
    installed: bool,
    /// Every capability its manifest lists, required or optional: the ones it may be
    /// granted.
    listed: BTreeSet<Capability>,
    /// The event kinds it subscribed to.
    events: BTreeSet<EventKind>,
    grants: BTreeSet<Capability>,
    net_hosts: BTreeSet<String>,
    /// The user's event switches.
    switches: BTreeMap<EventKind, bool>,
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
fn send(command: HostCommand) -> bool {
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
    let with_logic: Vec<Unpacked> = read
        .into_iter()
        .filter(|plugin| {
            if plugin.spec.is_none() {
                eprintln!(
                    "warning: plugin {} in {} has no logic; only plugins with logic are loaded so far",
                    plugin.manifest.id,
                    plugin.directory.display()
                );
            }
            plugin.spec.is_some()
        })
        .collect();
    if with_logic.is_empty() || !ensure_hosts() {
        return;
    }
    for plugin in with_logic {
        let Unpacked {
            directory,
            manifest,
            spec: Some(spec),
        } = plugin
        else {
            continue;
        };
        let id = manifest.id.clone();
        if PLUGINS.with(|p| p.borrow().contains_key(&id)) {
            eprintln!(
                "error: plugin {id} in {} is loaded already from another directory or installed",
                directory.display()
            );
            continue;
        }
        let plugin = Plugin {
            installed: false,
            listed: listed_of(&manifest),
            events: events_of(&manifest),
            grants: BTreeSet::new(),
            net_hosts: BTreeSet::new(),
            switches: BTreeMap::new(),
        };
        BUS.with(|bus| bus.borrow_mut().subscribe(subscription(&id, &plugin)));
        PLUGINS.with(|p| p.borrow_mut().insert(id.clone(), plugin));
        if send(HostCommand::AddPlugin(spec, Grants::default())) {
            eprintln!(
                "plugin {id}: loaded unpacked from {}, with no capability granted",
                directory.display()
            );
        }
    }
}

/// The catalog capabilities `manifest` lists, required or optional.
fn listed_of(manifest: &package::manifest::Manifest) -> BTreeSet<Capability> {
    manifest
        .required
        .iter()
        .chain(&manifest.optional)
        .filter_map(|c| match c {
            package::manifest::Capability::Named(name) => Capability::from_name(name),
            package::manifest::Capability::Net(_) => None,
        })
        .collect()
}

/// The event kinds `manifest` subscribes to.
fn events_of(manifest: &package::manifest::Manifest) -> BTreeSet<EventKind> {
    manifest
        .events
        .iter()
        .filter_map(|e| EventKind::ALL.iter().copied().find(|k| k.name() == e.kind))
        .collect()
}

/// Starts `plugin-io` unless it runs already; false when it cannot start.
fn ensure_hosts() -> bool {
    if HOSTS.with(|hosts| hosts.borrow().is_some()) {
        return true;
    }
    let directory = match std::env::current_exe() {
        Ok(exe) => match exe.parent() {
            Some(dir) => dir.to_path_buf(),
            None => {
                eprintln!(
                    "error: cannot find the plugin host next to {}",
                    exe.display()
                );
                return false;
            }
        },
        Err(e) => {
            eprintln!("error: cannot find the browser's executable to start plugin hosts: {e}");
            return false;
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
            return false;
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
            return false;
        }
    };
    HOSTS.with(|hosts| *hosts.borrow_mut() = Some(handle));
    true
}

/// Adds an installed plugin with logic that is on, with what the user granted it.
pub(super) fn add_installed(
    spec: PluginSpec,
    manifest: &package::manifest::Manifest,
    grants: BTreeSet<Capability>,
    net_hosts: BTreeSet<String>,
    switches: BTreeMap<EventKind, bool>,
) -> Result<(), String> {
    let id = manifest.id.clone();
    if PLUGINS.with(|p| p.borrow().get(&id).is_some_and(|p| !p.installed)) {
        return Err(format!(
            "plugin {id} is loaded unpacked; the installed one does not run beside it"
        ));
    }
    if !ensure_hosts() {
        return Err("the plugin hosts could not start".to_string());
    }
    let plugin = Plugin {
        installed: true,
        listed: listed_of(manifest),
        events: events_of(manifest),
        grants,
        net_hosts,
        switches,
    };
    let host_grants = Grants {
        capabilities: plugin.grants.clone(),
        net_hosts: plugin.net_hosts.clone(),
    };
    BUS.with(|bus| bus.borrow_mut().subscribe(subscription(&id, &plugin)));
    PLUGINS.with(|p| p.borrow_mut().insert(id.clone(), plugin));
    if send(HostCommand::AddPlugin(spec, host_grants)) {
        Ok(())
    } else {
        Err("the plugin hosts stopped".to_string())
    }
}

/// Sets what an installed plugin is granted, as the user consented.
pub(super) fn set_installed_grants(
    plugin: &str,
    grants: BTreeSet<Capability>,
    net_hosts: BTreeSet<String>,
) {
    let changed = PLUGINS.with(|p| {
        let mut plugins = p.borrow_mut();
        let found = plugins.get_mut(plugin).filter(|p| p.installed)?;
        found.grants = grants;
        found.net_hosts = net_hosts;
        BUS.with(|bus| bus.borrow_mut().subscribe(subscription(plugin, found)));
        Some(Grants {
            capabilities: found.grants.clone(),
            net_hosts: found.net_hosts.clone(),
        })
    });
    if let Some(grants) = changed {
        send(HostCommand::SetGrants(plugin.to_string(), grants));
    }
}

/// Switches one event kind of an installed plugin on or off.
pub(super) fn set_switch(plugin: &str, kind: EventKind, on: bool) -> Result<(), String> {
    PLUGINS.with(|p| {
        if let Some(found) = p.borrow_mut().get_mut(plugin).filter(|p| p.installed) {
            found.switches.insert(kind, on);
        }
    });
    if PLUGINS.with(|p| p.borrow().contains_key(plugin)) {
        BUS.with(|bus| bus.borrow_mut().set_switch(plugin, kind, on))
    } else {
        Ok(())
    }
}

/// Stops an installed plugin: no more events, its instance unloaded.
pub(super) fn stop(plugin: &str, reason: UnloadReason) {
    let removed = PLUGINS.with(|p| {
        let mut plugins = p.borrow_mut();
        match plugins.get(plugin) {
            Some(found) if found.installed => plugins.remove(plugin).is_some(),
            _ => false,
        }
    });
    if removed {
        BUS.with(|bus| bus.borrow_mut().unsubscribe(plugin));
        send(HostCommand::StopPlugin(plugin.to_string(), reason));
    }
}

fn subscription(id: &str, plugin: &Plugin) -> Subscription {
    Subscription {
        receiver: id.to_string(),
        grants: plugin.grants.clone(),
        events: plugin.events.clone(),
        switches: plugin.switches.clone(),
    }
}

/// Grants or revokes one capability the unpacked plugin's manifest lists.
pub(super) fn grant(plugin: &str, capability: &str, granted: bool) -> Result<(), String> {
    let capability = Capability::from_name(capability)
        .ok_or_else(|| format!("{capability:?} is not a capability"))?;
    let grants = PLUGINS.with(|p| {
        let mut plugins = p.borrow_mut();
        let found = plugins
            .get_mut(plugin)
            .ok_or_else(|| format!("no unpacked plugin {plugin:?} is loaded"))?;
        check_dev_grant(plugin, found.installed, &found.listed, capability)?;
        if granted {
            found.grants.insert(capability);
        } else {
            found.grants.remove(&capability);
        }
        BUS.with(|bus| bus.borrow_mut().subscribe(subscription(plugin, found)));
        Ok::<_, String>(found.grants.clone())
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
    let installed = match PLUGINS.with(|p| p.borrow().get(receiver).map(|p| p.installed)) {
        Some(installed) => installed,
        None => return false,
    };
    if installed {
        super::plugin_install::audit_delivery(receiver, &events);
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

/// On the `plugin-io` thread: what concerns the browser. Released batches go to the UI
/// thread; everything else is printed.
fn deliver_output(output: Output) {
    match output {
        Output::Release { plugin, batch } => {
            let mut task = ReleaseTask::new(plugin, batch);
            if post_task(ThreadId::UI, Some(&mut task)) != 1 {
                eprintln!("error: cannot post a plugin's acknowledgement to the UI thread");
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
