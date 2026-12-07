//! Plugins with logic, from the UI thread (Linux): unpacked plugins read at startup
//! (`--load-plugin`, throwaway profiles only), installed plugins (`plugin_install`),
//! their grants, settings, stores and notices, and the event batches the bus hands
//! them through the `plugin-io` thread (`plugins::hosts`).
//!
//! The UI thread never touches a host: it hands batches, grants and answers to
//! `plugin-io` and gets back, through posted tasks, released batches, requests only
//! the browser can carry out (`Output::Carry`, answered exactly once with
//! `Command::Reply`) and plugins' state changes. Files (the plugin's own, its kept
//! settings and store) are read on a worker thread of their own and written on another
//! (`plugin-store`). An installed plugin's kept files are read on `plugin-store`, after
//! any write still on its way, and none is written once it is uninstalled.
//!
//! An unpacked plugin is granted nothing when it loads. On a throwaway profile the
//! developer grants it the capabilities its manifest lists with `plugin_grant`, one at a
//! time; sensitive ones are refused, as they need the consent of an installation.
//! Installed plugins get their grants only from `plugin_install`, which keeps what the
//! user consented to; `plugin_grant` refuses them.
//!
//! The protected containers the user allowed a plugin (`containers.protected`, ADR
//! 0065) are kept with the plugin: an installed plugin's in its install record, an
//! unpacked plugin's here, for the run. They exist for it only while it also holds the
//! grant (`scope::Reach::of`); revoking the grant forgets them.
//!
//! Kept on disk, in `<profile>/plugins/<id>/`: `config.json` (settings values marked
//! `persist: "plain"`, and every value of a plugin with a `local` store) and
//! `store.json` (a `local` store), both mode 0600 and written through a temporary file.

use super::*;
use crate::passwords::logins::store::write_private;
use crate::ui::manifests::BrowserVocabulary;
use ipc::delivery::{CommandContext, Theme};
use ipc::messages::UnloadReason;
use ipc::names::{Key, Locale};
use ipc::request::{CallResult, ErrorCode, NotifyAction};
use package::manifest::StorageMode;
use plugins::blocking::Blocking;
use plugins::broker::{self, Grants};
use plugins::capabilities::Grade;
use plugins::events::KindRules;
use plugins::hosts::{self, Command as HostCommand, Config, Handle, Output};
use plugins::net;
use plugins::pieces::{self, Piece};
use plugins::settings::{Kept, Kind, Schema};
use plugins::supervisor::{Appearance, PluginSpec, State, Timings};
use plugins::unpacked::{self, Unpacked, check_dev_grant};
use plugins::widgets::WidgetFile;
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc;

/// Not documented: plugin notices shown at once; the oldest goes first.
const MAX_NOTICES: usize = 3;

/// A plugin with logic, as the UI thread knows it.
struct Plugin {
    /// Installed (grants by consent only) rather than unpacked.
    installed: bool,
    name: String,
    /// Every capability its manifest lists, required or optional: the ones it may be
    /// granted.
    listed: BTreeSet<Capability>,
    /// The `net:<host>` hosts its manifest lists.
    listed_hosts: BTreeSet<String>,
    /// The event kinds it subscribed to, and the user's switches.
    events: BTreeSet<EventKind>,
    switches: BTreeMap<EventKind, bool>,
    grants: BTreeSet<Capability>,
    /// Granted `net:<host>` hosts.
    net_hosts: BTreeSet<String>,
    /// The protected containers the user allowed for it; they exist for it only while
    /// it holds `containers.protected` (`Plugin::reach`).
    containers: BTreeSet<ContainerId>,
    /// Hosts its `grants_host` settings name, as the user answered: `true` allowed,
    /// `false` refused; a host not here waits for an answer. Granted under `net:user`.
    user_hosts: BTreeMap<String, bool>,
    storage: StorageMode,
    settings: Option<Schema>,
    values: Map<String, Value>,
    /// Why its settings cannot be changed (a failed migration, unreadable values); the
    /// kept values are then left as they are.
    settings_error: Option<String>,
    state: Option<State>,
    /// Why the last change to its settings was refused.
    message: Option<String>,
    /// Where its files are kept.
    directory: PathBuf,
    /// Its context menu entries, from its manifest.
    menus: Vec<menus::PluginEntry>,
    /// Its filter lists and request rule files, and the user's switches for them
    /// (`settings::Settings::plugin_lists`), by `lists/<id>` and `rules/<id>`.
    blocking: Blocking,
    list_switches: BTreeMap<String, bool>,
    /// Its address-bar keyword and prefix, from its manifest.
    keyword: Option<String>,
    prefix: Option<char>,
    /// The shortcuts its manifest suggests for its commands.
    hotkeys: Vec<Hotkey>,
    /// The pieces of the interface its manifest says it replaces (ADR 0032); it draws
    /// one only once the user accepted it (`pieces::Consent::replaced`).
    replaces: Vec<Piece>,
}

/// A shortcut a plugin suggests for one of its commands (`contributes.hotkeys`).
#[derive(Clone)]
pub(super) struct Hotkey {
    pub(super) command: String,
    /// The command's title, as the settings show it.
    pub(super) title: String,
    /// The suggested chord, or why it cannot be read.
    pub(super) chord: Result<crate::input::keymap::Chord, String>,
}

impl Plugin {
    /// The tabs, groups and downloads that exist for it (`scope::Reach`).
    fn reach(&self) -> Reach {
        Reach::of(&self.grants, &self.containers)
    }

    fn grants(&self) -> Grants {
        let mut net_hosts = self.net_hosts.clone();
        if self.grants.contains(&Capability::NetUser) {
            let named = self
                .settings
                .as_ref()
                .map(|s| s.hosts(&self.values))
                .unwrap_or_default();
            net_hosts.extend(
                self.user_hosts
                    .iter()
                    .filter(|(host, allowed)| **allowed && named.contains(*host))
                    .map(|(host, _)| host.clone()),
            );
        }
        Grants {
            capabilities: self.grants.clone(),
            net_hosts,
        }
    }
}

/// A plugin's notice in the status area, attributed to it.
struct Notice {
    id: u32,
    plugin: String,
    text: String,
    actions: Vec<NotifyAction>,
}

thread_local! {
    /// The `plugin-io` thread, once plugins are loaded.
    static HOSTS: RefCell<Option<Handle>> = const { RefCell::new(None) };
    /// Plugins by id.
    static PLUGINS: RefCell<BTreeMap<String, Plugin>> = const { RefCell::new(BTreeMap::new()) };
    /// Notices on screen, oldest first.
    static NOTICES: RefCell<(u32, Vec<Notice>)> = const { RefCell::new((0, Vec::new())) };
}

/// A plugin read from its directory, with what was kept for it.
struct Read {
    plugin: Unpacked,
    /// The kept settings values, or why they cannot be used.
    config: Result<Option<Kept>, String>,
    /// The kept `local` store, or why it cannot be read.
    store: Result<Option<Vec<u8>>, String>,
    directory: PathBuf,
    /// Its themes, parsed.
    themes: Vec<theme::Theme>,
}

/// Reads the plugins in `dirs` on a worker thread and loads those with logic. Nothing
/// starts when `dirs` is empty.
pub(super) fn start(dirs: Vec<PathBuf>) {
    if dirs.is_empty() {
        return;
    }
    let data_dir = with_shell(|s| s.data_dir.clone());
    // Set once, before any plugin can have a store to keep.
    let _ = PLUGINS_DIR.set(data_dir.join("plugins"));
    let started = std::thread::Builder::new()
        .name("plugin-load".to_string())
        .spawn(move || {
            let mut read = Vec::new();
            for dir in dirs {
                match unpacked::read(&dir, &BrowserVocabulary) {
                    Ok(plugin) => {
                        let id = &plugin.manifest.id;
                        let themes: Result<Vec<theme::Theme>, String> = plugin
                            .theme_files
                            .iter()
                            .map(|(path, bytes)| crate::installed::theme_of(id, path, bytes))
                            .collect();
                        let themes = match themes {
                            Ok(themes) => themes,
                            Err(e) => {
                                eprintln!(
                                    "error: cannot load the plugin in {}: {e}",
                                    dir.display()
                                );
                                continue;
                            }
                        };
                        let directory = data_dir.join("plugins").join(&plugin.manifest.id);
                        let config = read_kept(&directory.join("config.json"))
                            .and_then(|b| b.map(|b| Kept::parse(&b)).transpose().map_err(|e| e.0));
                        let store = if plugin.manifest.storage.mode == StorageMode::Local {
                            read_kept(&directory.join("store.json"))
                        } else {
                            Ok(None)
                        };
                        read.push(Read {
                            plugin,
                            config,
                            store,
                            directory,
                            themes,
                        });
                    }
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

/// Not documented: the largest kept file read (a store's quota is at most 16 MiB in
/// the manifest; its JSON is larger than its values).
const MAX_KEPT: u64 = 64 * 1024 * 1024;

/// The file's bytes; `None` when there is none yet.
fn read_kept(file: &Path) -> Result<Option<Vec<u8>>, String> {
    use std::io::Read as _;
    match std::fs::File::open(file) {
        Ok(f) => {
            let mut bytes = Vec::new();
            f.take(MAX_KEPT + 1)
                .read_to_end(&mut bytes)
                .map_err(|e| format!("cannot read {}: {e}", file.display()))?;
            if bytes.len() as u64 > MAX_KEPT {
                return Err(format!(
                    "{} is larger than {MAX_KEPT} bytes",
                    file.display()
                ));
            }
            Ok(Some(bytes))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("cannot read {}: {e}", file.display())),
    }
}

/// Work for the `plugin-store` thread.
type StoreJob = Box<dyn FnOnce() + Send>;

/// Runs `job` on the `plugin-store` thread, after every job handed to it before.
fn on_store_thread(job: StoreJob) -> Result<(), String> {
    static WORKER: std::sync::OnceLock<Mutex<mpsc::Sender<StoreJob>>> = std::sync::OnceLock::new();
    let worker = WORKER.get_or_init(|| {
        let (sender, receiver) = mpsc::channel::<StoreJob>();
        let started = std::thread::Builder::new()
            .name("plugin-store".to_string())
            .spawn(move || {
                for job in receiver {
                    job();
                }
            });
        if let Err(e) = started {
            eprintln!("error: cannot start the thread that keeps plugins' files: {e}");
        }
        Mutex::new(sender)
    });
    worker
        .lock()
        .map_err(|_| "the writer's lock is poisoned".to_string())
        .and_then(|w| w.send(job).map_err(|e| e.to_string()))
}

/// Holds the `plugin-store` thread for a backup: once every write handed to it before
/// is done it answers on `held`, then writes nothing until `release` answers or is
/// dropped (at most `keys::HOLD_LIMIT`), so a backup reads plugins' kept files whole.
pub(super) fn hold_store_thread(
    held: mpsc::Sender<()>,
    release: mpsc::Receiver<()>,
) -> Result<(), String> {
    on_store_thread(Box::new(move || {
        if held.send(()).is_ok() {
            let _ = release.recv_timeout(crate::passwords::keys::HOLD_LIMIT);
        }
    }))
}

/// Plugins uninstalled this session whose files must not be written again: a store
/// write already on its way when the plugin stopped would bring its data back.
static UNINSTALLED: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

/// Held while a plugin's file is written or its files are deleted, so a deletion
/// never runs beside a write. Never taken on the UI thread.
static FILES: Mutex<()> = Mutex::new(());

/// Whether plugin `id` was uninstalled this session.
fn uninstalled(id: &str) -> bool {
    // A poisoned set is still a valid set: a panic cannot leave it half changed.
    UNINSTALLED
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .contains(id)
}

/// Marks plugin `id` uninstalled: none of its files is written from now on.
pub(super) fn forget_files(id: &str) {
    UNINSTALLED
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(id.to_string());
}

/// Runs `remove` (which deletes plugin files) while no plugin file is being written.
/// For worker threads only.
pub(super) fn while_no_writes<T>(remove: impl FnOnce() -> T) -> T {
    let _files = FILES.lock().unwrap_or_else(|e| e.into_inner());
    remove()
}

/// Writes `bytes` to plugin `plugin`'s `file` on the `plugin-store` thread, in the
/// order asked; nothing once the plugin was uninstalled.
fn keep(plugin: &str, file: PathBuf, bytes: Vec<u8>) {
    let id = plugin.to_string();
    let shown = file.display().to_string();
    let job: StoreJob = Box::new(move || {
        let _files = FILES.lock().unwrap_or_else(|e| e.into_inner());
        if uninstalled(&id) {
            return;
        }
        if let Err(e) = write_private(&file, &bytes) {
            eprintln!("error: cannot write {}: {e}", file.display());
        }
    });
    if let Err(e) = on_store_thread(job) {
        eprintln!("error: cannot keep {shown}: {e}");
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

/// The settings values to start with: the kept ones brought to the schema's version,
/// or the defaults and the reason the kept ones cannot be used.
fn starting_values(
    schema: &Schema,
    kept: Result<Option<Kept>, String>,
) -> (Map<String, Value>, Option<String>) {
    let kept = match kept {
        Ok(Some(kept)) => kept,
        Ok(None) => return (schema.defaults(), None),
        Err(e) => return (schema.defaults(), Some(e)),
    };
    match schema.migrate(kept.version, &kept.values) {
        Ok(values) => (values, None),
        Err(e) => (
            schema.defaults(),
            Some(format!(
                "its kept settings cannot be used, and are left as they are: {e}"
            )),
        ),
    }
}

/// The plugins read from their directories, on the UI thread: starts `plugin-io` and
/// adds each plugin with logic to it and to the bus.
fn add_plugins(mut read: Vec<Read>) {
    // Their themes join the gallery whether or not they have logic, as installed
    // plugins' do; not those of a plugin refused below as loaded already.
    let themes: Vec<theme::Theme> = read
        .iter_mut()
        .filter(|r| !PLUGINS.with(|p| p.borrow().contains_key(&r.plugin.manifest.id)))
        .flat_map(|r| std::mem::take(&mut r.themes))
        .collect();
    if !themes.is_empty() {
        with_shell(|s| {
            for theme in themes {
                if s.themes.iter().any(|t| t.id == theme.id) {
                    eprintln!("error: theme {} is in the gallery already", theme.id);
                } else {
                    s.themes.push(theme);
                }
            }
        });
        refresh_look();
    }
    let (with_logic, declarative): (Vec<Read>, Vec<Read>) =
        read.into_iter().partition(|r| r.plugin.spec.is_some());
    // A declarative plugin draws only its widgets, from their files.
    for read in declarative {
        let plugin = read.plugin;
        eprintln!(
            "plugin {}: loaded unpacked from {}, declarative only",
            plugin.manifest.id,
            plugin.directory.display()
        );
        plugin_widgets::plugin_loaded(
            &plugin.manifest.id,
            &plugin.manifest.name,
            plugin.widgets,
            true,
        );
    }
    if with_logic.is_empty() || !ensure_hosts() {
        return;
    }
    for read in with_logic {
        let Read {
            plugin:
                Unpacked {
                    directory: source,
                    manifest,
                    spec: Some(spec),
                    settings,
                    widgets,
                    blocking,
                    row_icons: (icons, left),
                    ..
                },
            config,
            store,
            directory,
            ..
        } = read
        else {
            continue;
        };
        let id = manifest.id.clone();
        if PLUGINS.with(|p| p.borrow().contains_key(&id)) {
            eprintln!(
                "error: plugin {id} in {} is loaded already from another directory or installed",
                source.display()
            );
            continue;
        }
        let plugin = plugin_of(&manifest, settings, blocking, config, directory, false);
        plugin_omnibox::icons_loaded(&id, icons, left, manifest.icon.as_str());
        if load(&id, spec, plugin, store) {
            eprintln!(
                "plugin {id}: loaded unpacked from {}, with no capability granted",
                source.display()
            );
        }
        // After `AddPlugin`: placing a copy of a logic widget loads the plugin to draw it.
        plugin_widgets::plugin_loaded(&id, &manifest.name, widgets, true);
    }
    pieces_changed();
    push_state();
}

/// The plugin as the UI thread keeps it: what `manifest` lists, its settings values
/// (the kept ones, or the defaults and why the kept ones are not used), no grants.
fn plugin_of(
    manifest: &package::manifest::Manifest,
    settings: Option<Schema>,
    blocking: Blocking,
    config: Result<Option<Kept>, String>,
    directory: PathBuf,
    installed: bool,
) -> Plugin {
    let (values, settings_error) = match &settings {
        Some(schema) => starting_values(schema, config),
        None => (Map::new(), None),
    };
    if let Some(e) = &settings_error {
        eprintln!("warning: plugin {}: {e}", manifest.id);
    }
    Plugin {
        installed,
        name: manifest.name.clone(),
        listed: listed_of(manifest),
        listed_hosts: manifest
            .required
            .iter()
            .chain(&manifest.optional)
            .filter_map(|c| match c {
                package::manifest::Capability::Net(host) => Some(host.clone()),
                package::manifest::Capability::Named(_) => None,
            })
            .collect(),
        events: events_of(manifest),
        switches: BTreeMap::new(),
        grants: BTreeSet::new(),
        net_hosts: BTreeSet::new(),
        containers: BTreeSet::new(),
        user_hosts: BTreeMap::new(),
        storage: manifest.storage.mode,
        settings,
        values,
        settings_error,
        state: None,
        message: None,
        directory,
        menus: menu_entries_of(manifest),
        list_switches: with_shell(|s| s.plugin_lists.get(&manifest.id).cloned())
            .unwrap_or_default(),
        blocking,
        keyword: manifest
            .contributes
            .omnibox
            .as_ref()
            .and_then(|o| o.keyword.clone()),
        prefix: manifest.contributes.omnibox.as_ref().and_then(|o| o.prefix),
        hotkeys: hotkeys_of(manifest),
        // The manifest's check refused unknown pieces.
        replaces: manifest
            .replaces
            .iter()
            .filter_map(|name| Piece::from_name(name))
            .collect(),
    }
}

/// The shortcuts `manifest` suggests, with their commands' titles.
fn hotkeys_of(manifest: &package::manifest::Manifest) -> Vec<Hotkey> {
    let c = &manifest.contributes;
    c.hotkeys
        .iter()
        .map(|h| Hotkey {
            command: h.command.clone(),
            title: c
                .commands
                .iter()
                .find(|command| command.id == h.command)
                .map_or_else(|| h.command.clone(), |command| command.title.clone()),
            chord: h.suggested.parse(),
        })
        .collect()
}

/// Every loaded plugin's suggested shortcuts, by plugin id.
pub(super) fn hotkeys() -> Vec<(String, Hotkey)> {
    PLUGINS.with(|p| {
        p.borrow()
            .iter()
            .flat_map(|(id, plugin)| plugin.hotkeys.iter().map(|h| (id.clone(), h.clone())))
            .collect()
    })
}

/// The context menu entries `manifest` contributes, their predicates parsed. The
/// manifest parser checked contexts and predicates with the same catalog, so an entry
/// left out here means the two disagree, which is reported.
fn menu_entries_of(manifest: &package::manifest::Manifest) -> Vec<menus::PluginEntry> {
    manifest
        .contributes
        .menus
        .iter()
        .filter_map(|m| {
            let context = Context::ALL.into_iter().find(|c| c.name() == m.context);
            let when = menus::parse(&m.when);
            match (context, when) {
                (Some(context), Ok(when)) => Some(menus::PluginEntry {
                    context,
                    command: m.command.clone(),
                    title: m.title.clone(),
                    when,
                    receives: m.receives.clone(),
                }),
                (None, _) => {
                    eprintln!(
                        "error: plugin {}: menu entry for an unknown context {:?} left out",
                        manifest.id, m.context
                    );
                    None
                }
                (_, Err(e)) => {
                    eprintln!(
                        "error: plugin {}: menu entry with a refused predicate left out: {e}",
                        manifest.id
                    );
                    None
                }
            }
        })
        .collect()
}

/// Whether `plugin` is loaded and every tab of `scopes` exists for it: private tabs
/// only while it holds `tabs.private` (ADR 0062), a protected container's only while
/// it holds `containers.protected` and the user allowed it that container (ADR 0065).
pub(super) fn sees(plugin: &str, scopes: &[Scope]) -> bool {
    reach_of(plugin).is_some_and(|reach| reach.sees_all(scopes.iter().copied()))
}

/// What exists for `plugin` now, if it is loaded: read for each request it makes, so a
/// revocation or a container turned off applies from its next request.
pub(super) fn reach_of(plugin: &str) -> Option<Reach> {
    PLUGINS.with(|p| p.borrow().get(plugin).map(Plugin::reach))
}

/// The menu entries of every running plugin, by plugin id; for a menu about tabs of
/// `scopes`, only those of plugins every one of them exists for (`sees`).
pub(super) fn menu_entries(scopes: &[Scope]) -> Vec<menus::PluginMenu> {
    PLUGINS.with(|p| {
        p.borrow()
            .iter()
            .filter(|(_, plugin)| !plugin.menus.is_empty())
            .filter(|(_, plugin)| plugin.reach().sees_all(scopes.iter().copied()))
            .map(|(id, plugin)| menus::PluginMenu {
                plugin: id.clone(),
                name: plugin.name.clone(),
                entries: plugin.menus.clone(),
            })
            .collect()
    })
}

/// The user chose one of `plugin`'s menu entries: its command, with the context fields
/// the entry receives.
pub(super) fn run_command(
    plugin: &str,
    command: &str,
    context: CommandContext,
) -> Result<(), String> {
    let declared = PLUGINS.with(|p| {
        p.borrow()
            .get(plugin)
            .map(|found| found.menus.iter().any(|m| m.command == command))
    });
    match declared {
        None => return Err(format!("plugin {plugin} is not running")),
        Some(false) => return Err(format!("plugin {plugin} has no menu entry for {command:?}")),
        Some(true) => {}
    }
    let command = Key::new(command).map_err(|e| format!("not a command: {e}"))?;
    if !send(HostCommand::RunCommand {
        plugin: plugin.to_string(),
        command,
        context,
    }) {
        return Err("the plugin hosts stopped".to_string());
    }
    Ok(())
}

/// Adds `plugin` to the bus and to `plugin-io`, with its settings values and grants,
/// and opens its kept `local` store; false when `plugin-io` stopped.
fn load(
    id: &str,
    mut spec: PluginSpec,
    plugin: Plugin,
    store: Result<Option<Vec<u8>>, String>,
) -> bool {
    match ipc::json::Json::new(Value::Object(plugin.values.clone())) {
        Ok(config) => spec.config = config,
        Err(e) => eprintln!("error: plugin {id}: its settings cannot be passed on: {e}"),
    }
    let grants = plugin.grants();
    let local = plugin.storage == StorageMode::Local;
    BUS.with(|bus| bus.borrow_mut().subscribe(subscription(id, &plugin)));
    PLUGINS.with(|p| p.borrow_mut().insert(id.to_string(), plugin));
    blocking_changed();
    plugin_hotkeys::sync();
    if !send(HostCommand::AddPlugin(spec, grants)) {
        return false;
    }
    if local {
        match store {
            Ok(kept) => {
                send(HostCommand::OpenStore(id.to_string(), kept));
            }
            // The store stays locked (its requests get 423) rather than start empty
            // and replace what is kept.
            Err(e) => eprintln!("error: plugin {id}: its store stays locked: {e}"),
        }
    }
    true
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
        net: net::Client::new(),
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

fn subscription(id: &str, plugin: &Plugin) -> Subscription {
    Subscription {
        receiver: id.to_string(),
        grants: plugin.grants.clone(),
        events: plugin.events.clone(),
        switches: plugin.switches.clone(),
        containers: plugin.containers.clone(),
    }
}

/// Tells the bus and `plugin-io` about the plugin's grants. Its lists and rules follow
/// once the plugins are no longer borrowed (`blocking_changed`, posted).
fn grants_changed(id: &str, plugin: &Plugin) {
    BUS.with(|bus| bus.borrow_mut().subscribe(subscription(id, plugin)));
    send(HostCommand::SetGrants(id.to_string(), plugin.grants()));
    post_blocking_changed();
}

/// Whether a plugin's list or rule file (`lists/<id>`, `rules/<id>`) is on: the
/// user's switch, or the manifest's default (filter lists are off).
fn list_on(plugin: &Plugin, key: &str) -> bool {
    if let Some(on) = plugin.list_switches.get(key) {
        return *on;
    }
    key.strip_prefix("rules/")
        .and_then(|id| plugin.blocking.rules.iter().find(|r| r.id == id))
        .is_some_and(|r| r.enabled)
}

/// Hands the shield the lists and rules of every plugin that apply: those turned on,
/// of plugins granted `shield.lists` (lists) or `page.rules` (rules); cross-site
/// redirects only from the sites of a granted `page.redirect`; the sites where the
/// user paused each plugin; and the plugins whose lists, rules and styles apply in
/// private tabs (granted `tabs.private`) and in each protected container's tabs
/// (allowed it under `containers.protected`).
fn blocking_changed() {
    let paused = with_shell(|s| s.paused.by_site());
    let (lists, rules, styles, admitted) = PLUGINS.with(|p| {
        let plugins = p.borrow();
        let mut lists = Vec::new();
        let mut rules = Vec::new();
        let mut styles = Vec::new();
        let mut admitted = shield::plugin_lists::Admitted::default();
        for (id, plugin) in plugins.iter() {
            let reach = plugin.reach();
            if reach.private {
                admitted.private.insert(id.clone());
            }
            for container in reach.containers {
                admitted
                    .protected
                    .entry(container)
                    .or_default()
                    .insert(id.clone());
            }
            if plugin.blocking.is_empty() {
                continue;
            }
            if plugin.grants.contains(&Capability::ShieldLists) {
                lists.push((
                    id.clone(),
                    plugin
                        .blocking
                        .lists
                        .iter()
                        .filter(|l| list_on(plugin, &format!("lists/{}", l.id)))
                        .map(|l| l.text.clone())
                        .collect(),
                ));
            }
            if plugin.grants.contains(&Capability::PageRules) {
                let sets: Vec<plugins::netrules::RuleSet> = plugin
                    .blocking
                    .rules
                    .iter()
                    .filter(|r| list_on(plugin, &format!("rules/{}", r.id)))
                    .map(|r| (*r.rules).clone())
                    .collect();
                if !sets.is_empty() {
                    let redirect = plugin.grants.contains(&Capability::PageRedirect);
                    rules.push(plugins::netrules::PluginRules {
                        plugin: id.clone(),
                        sites: plugin.blocking.rules_sites.clone(),
                        redirect_sites: if redirect {
                            plugin.blocking.redirect_sites.clone()
                        } else {
                            Vec::new()
                        },
                        sets,
                    });
                }
            }
            if plugin.grants.contains(&Capability::PageStyles) {
                styles.extend(
                    plugin
                        .blocking
                        .styles
                        .iter()
                        .map(|sheet| (id.clone(), sheet.clone())),
                );
            }
        }
        (lists, rules, styles, admitted)
    });
    shield::plugin_lists::configure(lists, rules, styles, paused, admitted);
    super::page_scripts::plugins_changed();
}

/// One plugin's content scripts as tabs get them ([`script_sets`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct PluginScripts {
    pub(super) plugin: String,
    pub(super) sets: Vec<plugins::scripts::ScriptSet>,
    /// The hosts where the user paused the plugin.
    pub(super) paused: Vec<String>,
    /// Where its scripts may run besides ordinary tabs: private tabs with
    /// `tabs.private`, the protected containers allowed for it.
    pub(super) reach: Reach,
}

/// The content scripts of each plugin holding `page.scripts`, by plugin id: those for
/// its isolated world, and those for the pages' own world while it also holds
/// `page.scripts.main`; with the hosts where the user paused the plugin.
pub(super) fn script_sets() -> Vec<PluginScripts> {
    let paused = with_shell(|s| s.paused.clone());
    PLUGINS.with(|p| {
        p.borrow()
            .iter()
            .filter_map(|(id, plugin)| {
                let sets: Vec<_> = granted_scripts(plugin).cloned().collect();
                (!sets.is_empty()).then(|| PluginScripts {
                    plugin: id.clone(),
                    sets,
                    paused: paused.sites_of(id),
                    reach: plugin.reach(),
                })
            })
            .collect()
    })
}

/// The content scripts `plugin` may run: none without `page.scripts`, and those for
/// the pages' own world only with `page.scripts.main` too.
fn granted_scripts(plugin: &Plugin) -> impl Iterator<Item = &plugins::scripts::ScriptSet> {
    let scripts = plugin.grants.contains(&Capability::PageScripts);
    let main = plugin.grants.contains(&Capability::PageScriptsMain);
    plugin
        .blocking
        .scripts
        .iter()
        .filter(move |s| scripts && (s.world == package::manifest::World::Isolated || main))
}

/// What each loaded plugin does in a page at `url` of a tab in `session`: whether its
/// scripts and style sheets apply to the top document, the page's requests it acted on
/// (`counts`), and whether the user paused it on the page's site. For the lock card
/// and the address bar's mark; only the plugins the tab exists for are listed (in a
/// private tab those granted `tabs.private`, in a protected container's those allowed
/// it), the others not knowing of it.
pub(super) fn facts_on_page(
    s: &Shell,
    url: &str,
    session: Session,
    counts: &std::collections::BTreeMap<String, u32>,
) -> Vec<crate::security::sitecard::PluginFacts> {
    let paused = shield::site(url)
        .map(|site| s.paused.plugins_at(&site))
        .unwrap_or_default();
    let scope = s.containers.plugin_scope(session);
    let styling = shield::plugin_lists::styling(url, shield::plugin_lists::Reach::of_tab(scope));
    PLUGINS.with(|p| {
        p.borrow()
            .iter()
            .filter(|(_, plugin)| plugin.reach().sees(scope))
            .map(|(id, plugin)| crate::security::sitecard::PluginFacts {
                plugin: id.clone(),
                name: plugin.name.clone(),
                scripts: granted_scripts(plugin).any(|set| set.runs_in_top(url)),
                styles: styling.contains(id),
                requests: counts.get(id).copied().unwrap_or(0),
                paused: paused.contains(id),
            })
            .collect()
    })
}

/// A message from `plugin`'s content scripts, for its logic; false when `plugin-io`
/// stopped.
pub(super) fn page_message(plugin: &str, message: plugins::supervisor::PageMessage) -> bool {
    send(HostCommand::PageMessage(plugin.to_string(), message))
}

/// The address-bar keywords of the plugins holding `omnibox.keyword`, with their ids.
pub(super) fn keywords() -> Vec<(String, String)> {
    PLUGINS.with(|p| {
        p.borrow()
            .iter()
            .filter(|(_, plugin)| plugin.grants.contains(&Capability::OmniboxKeyword))
            .filter_map(|(id, plugin)| Some((plugin.keyword.clone()?, id.clone())))
            .collect()
    })
}

/// The address-bar prefixes of the plugins holding `omnibox.keyword`, with their ids.
pub(super) fn prefixes() -> Vec<(char, String)> {
    PLUGINS.with(|p| {
        p.borrow()
            .iter()
            .filter(|(_, plugin)| plugin.grants.contains(&Capability::OmniboxKeyword))
            .filter_map(|(id, plugin)| Some((plugin.prefix?, id.clone())))
            .collect()
    })
}

/// The plugins holding `omnibox.suggest`, which get live address-bar input.
pub(super) fn live_plugins() -> Vec<String> {
    PLUGINS.with(|p| {
        p.borrow()
            .iter()
            .filter(|(_, plugin)| plugin.grants.contains(&Capability::OmniboxSuggest))
            .map(|(id, _)| id.clone())
            .collect()
    })
}

/// What the user typed in the address bar for `plugin`, numbered `input`, in `mode`;
/// false when `plugin-io` stopped.
pub(super) fn omnibox_input(
    plugin: &str,
    input: u32,
    text: ipc::text::Text<{ ipc::limits::MAX_OMNIBOX_TEXT }>,
    mode: ipc::delivery::OmniboxMode,
) -> bool {
    send(HostCommand::OmniboxInput {
        plugin: plugin.to_string(),
        input,
        text,
        mode,
    })
}

/// The user chose a row of `plugin`'s address-bar suggestions or pressed one of its
/// shortcuts: its command `key` runs, with no page data.
pub(super) fn run_plain_command(plugin: &str, key: Key) -> Result<(), String> {
    if !send(HostCommand::RunCommand {
        plugin: plugin.to_string(),
        command: key,
        context: CommandContext::default(),
    }) {
        return Err("the plugin hosts stopped".to_string());
    }
    Ok(())
}

/// The name of plugin `id`, if it is loaded.
pub(super) fn plugin_name(id: &str) -> Option<String> {
    PLUGINS.with(|p| p.borrow().get(id).map(|plugin| plugin.name.clone()))
}

/// [`blocking_changed`] in a task of its own, for callers that hold the plugins.
fn post_blocking_changed() {
    let mut task = BlockingChangedTask::new();
    if post_task(ThreadId::UI, Some(&mut task)) != 1 {
        eprintln!("error: cannot hand the plugins' lists and rules to the shield");
    }
}

wrap_task! {
    struct BlockingChangedTask;

    impl Task {
        fn execute(&self) {
            blocking_changed();
        }
    }
}

/// Turns one of the plugin's filter lists (`lists/<id>`) or rule files (`rules/<id>`)
/// on or off, and keeps the switch in the settings.
pub(super) fn switch_list(plugin: &str, key: &str, on: bool) -> Result<(), String> {
    let switches = PLUGINS.with(|p| {
        let mut plugins = p.borrow_mut();
        let found = plugins
            .get_mut(plugin)
            .ok_or_else(|| format!("no plugin {plugin:?} is loaded"))?;
        let known = match key.split_once('/') {
            Some(("lists", id)) => found.blocking.lists.iter().any(|l| l.id == id),
            Some(("rules", id)) => found.blocking.rules.iter().any(|r| r.id == id),
            _ => false,
        };
        if !known {
            return Err(format!(
                "plugin {plugin} offers no filter list or rule file {key:?}"
            ));
        }
        found.list_switches.insert(key.to_string(), on);
        Ok(found.list_switches.clone())
    })?;
    with_shell(|s| s.plugin_lists.insert(plugin.to_string(), switches));
    save_settings();
    blocking_changed();
    push_state();
    let verb = if on { "on" } else { "off" };
    eprintln!("plugin {plugin}: {key} turned {verb}");
    Ok(())
}

/// Grants or revokes one capability the unpacked plugin's manifest lists, or one of
/// its `net:<host>` hosts.
pub(super) fn grant(plugin: &str, capability: &str, granted: bool) -> Result<(), String> {
    let host = capability
        .strip_prefix("net:")
        .filter(|h| *h != "user")
        .map(str::to_string);
    let named = match &host {
        Some(_) => None,
        None => Some(
            Capability::from_name(capability)
                .ok_or_else(|| format!("{capability:?} is not a capability"))?,
        ),
    };
    PLUGINS.with(|p| {
        let mut plugins = p.borrow_mut();
        let found = plugins
            .get_mut(plugin)
            .ok_or_else(|| format!("no unpacked plugin {plugin:?} is loaded"))?;
        match (&host, named) {
            (Some(host), _) => {
                if found.installed {
                    return Err(format!(
                        "plugin {plugin} is installed; its grants change only in its settings, with the user's consent"
                    ));
                }
                if !found.listed_hosts.contains(host) {
                    return Err(format!(
                        "plugin {plugin} does not list net:{host} in its manifest"
                    ));
                }
                if granted {
                    found.net_hosts.insert(host.clone());
                } else {
                    found.net_hosts.remove(host);
                }
            }
            (None, Some(named)) => {
                check_dev_grant(plugin, found.installed, &found.listed, named)?;
                if granted {
                    found.grants.insert(named);
                } else {
                    found.grants.remove(&named);
                    // Granted again, it starts with no container allowed.
                    if named == Capability::ContainersProtected {
                        found.containers.clear();
                    }
                }
            }
            (None, None) => return Err(format!("{capability:?} is not a capability")),
        }
        grants_changed(plugin, found);
        Ok::<_, String>(())
    })?;
    let verb = if granted { "granted" } else { "revoked" };
    eprintln!("plugin {plugin}: {verb} {capability}");
    push_state();
    Ok(())
}

/// Turns one of the plugin's event kinds on or off.
pub(super) fn switch_event(plugin: &str, kind: &str, on: bool) -> Result<(), String> {
    let kind = EventKind::ALL
        .iter()
        .copied()
        .find(|k| k.name() == kind)
        .ok_or_else(|| format!("{kind:?} is not an event kind"))?;
    let unpacked = PLUGINS.with(|p| p.borrow().get(plugin).is_some_and(|p| !p.installed));
    if !unpacked && super::plugin_install::is_installed(plugin) {
        // Kept in its install record, which then switches it here (`set_switch`), also
        // while the plugin is off.
        return super::plugin_install::switch(plugin, kind.name(), on);
    }
    PLUGINS.with(|p| {
        let mut plugins = p.borrow_mut();
        let found = plugins
            .get_mut(plugin)
            .ok_or_else(|| format!("no plugin {plugin:?} is loaded"))?;
        if !found.events.contains(&kind) {
            return Err(format!(
                "plugin {plugin} does not subscribe to {}",
                kind.name()
            ));
        }
        found.switches.insert(kind, on);
        BUS.with(|bus| bus.borrow_mut().subscribe(subscription(plugin, found)));
        Ok(())
    })?;
    push_state();
    Ok(())
}

/// Changes one of the plugin's settings to `value` (JSON text), checked against its
/// schema; the plugin gets `config_changed`. A refusal is also shown in the plugin's
/// category until the next change.
pub(super) fn set_setting(plugin: &str, key: &str, value: &str) -> Result<(), String> {
    let result = change_setting(plugin, key, value);
    PLUGINS.with(|p| {
        if let Some(found) = p.borrow_mut().get_mut(plugin) {
            found.message = result.as_ref().err().cloned();
        }
    });
    push_state();
    result
}

fn change_setting(plugin: &str, key: &str, value: &str) -> Result<(), String> {
    let value: Value =
        serde_json::from_str(value).map_err(|e| format!("the value is not JSON: {e}"))?;
    let (config, file, bytes) = PLUGINS.with(|p| {
        let mut plugins = p.borrow_mut();
        let found = plugins
            .get_mut(plugin)
            .ok_or_else(|| format!("no plugin {plugin:?} is loaded"))?;
        if let Some(e) = &found.settings_error {
            return Err(format!(
                "the settings of plugin {plugin} cannot be changed: {e}"
            ));
        }
        let schema = found
            .settings
            .as_ref()
            .ok_or_else(|| format!("plugin {plugin} has no settings"))?;
        let values = schema
            .change(&found.values, key, value)
            .map_err(|e| format!("plugin {plugin}: {e}"))?;
        let kept = Kept::of(schema, &values, found.storage == StorageMode::Local);
        let bytes = serde_json::to_vec_pretty(&kept)
            .map_err(|e| format!("cannot serialize plugin {plugin}'s settings: {e}"))?;
        found.values = values;
        // Hosts no setting names any more lose their answer: a host is granted only
        // while a setting names it.
        let named = schema.hosts(&found.values);
        found.user_hosts.retain(|host, _| named.contains(host));
        let config = ipc::json::Json::new(Value::Object(found.values.clone()))
            .map_err(|e| format!("plugin {plugin}'s settings cannot be passed on: {e}"))?;
        grants_changed(plugin, found);
        Ok::<_, String>((config, found.directory.join("config.json"), bytes))
    })?;
    keep(plugin, file, bytes);
    send(HostCommand::SetConfig(plugin.to_string(), config));
    push_state();
    Ok(())
}

/// The user's answer for a host one of the plugin's settings names.
pub(super) fn answer_host(plugin: &str, host: &str, allow: bool) -> Result<(), String> {
    PLUGINS.with(|p| {
        let mut plugins = p.borrow_mut();
        let found = plugins
            .get_mut(plugin)
            .ok_or_else(|| format!("no plugin {plugin:?} is loaded"))?;
        let named = found
            .settings
            .as_ref()
            .map(|s| s.hosts(&found.values))
            .unwrap_or_default();
        if !named.contains(host) {
            return Err(format!("no setting of plugin {plugin} names {host}"));
        }
        found.user_hosts.insert(host.to_string(), allow);
        grants_changed(plugin, found);
        Ok(())
    })?;
    push_state();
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

/// Shows a notice from `plugin`, named after it.
pub(super) fn notify(plugin: &str, text: &str, actions: Vec<NotifyAction>) {
    NOTICES.with(|n| {
        let (next, notices) = &mut *n.borrow_mut();
        *next += 1;
        notices.push(Notice {
            id: *next,
            plugin: plugin.to_string(),
            text: text.to_string(),
            actions,
        });
        if notices.len() > MAX_NOTICES {
            notices.remove(0);
        }
    });
    push_state();
}

/// The user dismissed notice `id`, or chose its button for `command`.
pub(super) fn answer_notice(id: u32, command: Option<&str>) -> Result<(), String> {
    let notice = NOTICES.with(|n| {
        let notices = &mut n.borrow_mut().1;
        let at = notices.iter().position(|n| n.id == id)?;
        Some(notices.remove(at))
    });
    push_state();
    let Some(notice) = notice else {
        return Err(format!("no plugin notice {id}"));
    };
    let Some(command) = command else {
        return Ok(());
    };
    if !notice.actions.iter().any(|a| a.command.as_str() == command) {
        return Err(format!("notice {id} has no button for {command:?}"));
    }
    let command = Key::new(command).map_err(|e| format!("not a command: {e}"))?;
    send(HostCommand::RunCommand {
        plugin: notice.plugin,
        command,
        context: CommandContext::default(),
    });
    Ok(())
}

/// Asks the UI page to show the plugin's settings category.
pub(super) fn show_category(w: WindowId, plugin: &str) {
    send_to_ui(
        w,
        &UiShowCategory {
            kind: "settingsCategory",
            id: format!("plugin:{plugin}"),
        },
    );
}

#[derive(Serialize)]
struct UiShowCategory {
    #[serde(rename = "type")]
    kind: &'static str,
    id: String,
}

/// Shuts the plugin hosts down and waits for them (at most a few seconds: a host that
/// does not exit is killed). Called once the message loop has ended.
pub fn stop_plugins() {
    if let Some(handle) = HOSTS.with(|hosts| hosts.borrow_mut().take()) {
        handle.shutdown();
    }
}

/// The plugins and their notices as the UI page shows them.
pub(super) fn ui_plugins() -> (Vec<UiPlugin>, Vec<UiPluginNotice>) {
    let mut plugins: Vec<UiPlugin> = PLUGINS.with(|p| {
        p.borrow()
            .iter()
            .map(|(id, plugin)| ui_plugin(id, plugin))
            .collect()
    });
    // Installed plugins that are off or disabled keep their category.
    let loaded = plugins.iter().map(|p| p.id.clone()).collect();
    plugins.extend(super::plugin_install::categories_not_loaded(&loaded));
    let notices = NOTICES.with(|n| {
        n.borrow()
            .1
            .iter()
            .map(|notice| UiPluginNotice {
                id: notice.id,
                plugin: notice.plugin.clone(),
                name: PLUGINS
                    .with(|p| p.borrow().get(&notice.plugin).map(|p| p.name.clone()))
                    .unwrap_or_else(|| notice.plugin.clone()),
                text: notice.text.clone(),
                actions: notice
                    .actions
                    .iter()
                    .map(|a| UiNoticeAction {
                        command: a.command.as_str().to_string(),
                        title: a.title.as_str().to_string(),
                    })
                    .collect(),
            })
            .collect()
    });
    (plugins, notices)
}

fn ui_plugin(id: &str, plugin: &Plugin) -> UiPlugin {
    let (state, reason) = match &plugin.state {
        None | Some(State::Unloaded) => ("idle", None),
        Some(State::Loading) => ("starting", None),
        Some(State::Loaded) => ("running", None),
        Some(State::Disabled(reason)) => ("failed", Some(reason.clone())),
    };
    let named = plugin
        .settings
        .as_ref()
        .map(|s| s.hosts(&plugin.values))
        .unwrap_or_default();
    UiPlugin {
        id: id.to_string(),
        name: plugin.name.clone(),
        installed: plugin.installed,
        state,
        reason,
        storage: match plugin.storage {
            StorageMode::Session => "session",
            StorageMode::Local => "local",
            StorageMode::Sealed => "sealed",
        },
        settings: plugin
            .settings
            .as_ref()
            .map(|schema| {
                schema
                    .settings
                    .iter()
                    .map(|s| ui_setting(s, plugin.values.get(&s.key)))
                    .collect()
            })
            .unwrap_or_default(),
        categories: plugin
            .settings
            .iter()
            .flat_map(|schema| &schema.categories)
            .map(|c| UiPluginCategory {
                title: c.title.clone(),
                pages: c
                    .pages
                    .iter()
                    .map(|p| UiPluginPage {
                        id: p.id.clone(),
                        title: p.title.clone(),
                    })
                    .collect(),
            })
            .collect(),
        settings_error: plugin.settings_error.clone(),
        message: plugin.message.clone(),
        grants: plugin
            .listed
            .iter()
            .map(|c| UiPluginGrant {
                capability: c.name().to_string(),
                granted: plugin.grants.contains(c),
                sensitive: c.grade() == Grade::Sensitive,
            })
            .chain(plugin.listed_hosts.iter().map(|h| UiPluginGrant {
                capability: format!("net:{h}"),
                granted: plugin.net_hosts.contains(h),
                sensitive: false,
            }))
            .collect(),
        events: plugin
            .events
            .iter()
            .map(|k| UiPluginEvent {
                kind: k.name().to_string(),
                on: plugin
                    .switches
                    .get(k)
                    .copied()
                    .unwrap_or_else(|| k.on_by_default()),
            })
            .collect(),
        hosts: named
            .iter()
            .map(|h| UiPluginHost {
                host: h.clone(),
                allowed: plugin.user_hosts.get(h).copied(),
            })
            .collect(),
        lists: ui_lists(plugin),
        containers: plugin.reach().containers.into_iter().collect(),
        // Filled in by `plugin_hotkeys::fill`, which reads the keymap.
        hotkeys: Vec::new(),
        // Filled in by `fill_pieces`, which reads the user's consent.
        pieces: Vec::new(),
    }
}

/// The pieces the browser lets a plugin draw so far: only the new tab page has a
/// replacement runtime (`plugin_widgets::set_new_tab_page`).
const DRAWN_PIECES: [Piece; 1] = [Piece::NewTabPage];

/// Fills in each loaded plugin's pieces as its category shows them, from the user's
/// consent in `s`.
pub(super) fn fill_pieces(s: &Shell, plugins: &mut [UiPlugin]) {
    PLUGINS.with(|p| {
        let loaded = p.borrow();
        for ui in plugins.iter_mut() {
            let Some(plugin) = loaded.get(&ui.id) else {
                continue;
            };
            let drawn = s.consent.replaced(&ui.id, &plugin.replaces, s.safe_mode);
            ui.pieces = plugin
                .replaces
                .iter()
                .map(|piece| UiPluginPiece {
                    piece: piece.name(),
                    label: plugins::consent::card::piece_label(*piece),
                    trust: piece.grade() == pieces::Grade::Trust,
                    accepted: !s.consent.pending(&ui.id, &[*piece]).contains(piece),
                    drawn: drawn.contains(piece),
                    available: DRAWN_PIECES.contains(piece),
                })
                .collect();
        }
    });
}

/// Which plugin draws each piece the browser lets plugins draw, from the user's consent
/// and the loaded plugins' manifests; called after either changes. Several plugins
/// accepted for the new tab page cannot happen through the browser (accepting it for
/// one takes it from the others); from an edited settings file, the first by id wins.
pub(super) fn pieces_changed() {
    let (consent, safe_mode) = with_shell(|s| (s.consent.clone(), s.safe_mode));
    let new_tab = PLUGINS.with(|p| {
        let plugins = p.borrow();
        let chosen = plugins
            .iter()
            .find(|(id, plugin)| {
                consent
                    .replaced(id, &plugin.replaces, safe_mode)
                    .contains(&Piece::NewTabPage)
            })
            .map(|(id, _)| id.clone());
        // An installed plugin that is off keeps the page while still accepted, so
        // that new tabs say why they show the browser's.
        chosen.or_else(|| {
            plugin_widgets::new_tab_page_plugin().filter(|current| {
                !plugins.contains_key(current)
                    && consent
                        .replaced(current, &[Piece::NewTabPage], safe_mode)
                        .contains(&Piece::NewTabPage)
            })
        })
    });
    plugin_widgets::set_new_tab_page(new_tab.as_deref());
}

/// The user installed or updated `manifest`'s plugin through its card, which listed
/// every piece it replaces that the installed version (declaring `before`) did not:
/// those are accepted (each taken from any other plugin), pieces declared
/// before keep the user's choice, and pieces this version no longer declares are
/// forgotten. Who draws what is decided again once the plugin loads.
pub(super) fn accept_pieces(manifest: &package::manifest::Manifest, before: &[String]) {
    let declared: Vec<Piece> = manifest
        .replaces
        .iter()
        .filter_map(|name| Piece::from_name(name))
        .collect();
    let new: Vec<Piece> = declared
        .iter()
        .filter(|p| !before.iter().any(|b| b == p.name()))
        .copied()
        .collect();
    let id = manifest.id.clone();
    let accepted = with_shell(|s| {
        s.consent.keep_declared(&id, &declared);
        new.iter()
            .try_for_each(|piece| s.consent.accept(&id, *piece))
    });
    if let Err(e) = accepted {
        eprintln!("error: plugin {id}: {e}");
    }
    save_settings();
}

/// The user accepts (`accepted`) or takes back the piece `piece` for `plugin`, in its
/// settings category. Only pieces its manifest declares and the browser lets plugins
/// draw can be accepted; any can be taken back. Accepting a piece for one plugin takes
/// it from every other (`Consent::accept`).
pub(super) fn set_piece(plugin: &str, piece: &str, accepted: bool) -> Result<(), String> {
    let found = Piece::from_name(piece)
        .ok_or_else(|| format!("{piece:?} is not a piece of the interface"))?;
    let declares = PLUGINS.with(|p| p.borrow().get(plugin).map(|f| f.replaces.contains(&found)));
    match declares {
        None => return Err(format!("no plugin {plugin:?} is loaded")),
        Some(false) => return Err(format!("plugin {plugin} does not replace {found}")),
        Some(true) => {}
    }
    if accepted && !DRAWN_PIECES.contains(&found) {
        return Err(format!(
            "the browser does not let plugins draw {} yet",
            plugins::consent::card::piece_label(found)
        ));
    }
    with_shell(|s| {
        if accepted {
            s.consent.accept(plugin, found)?;
        } else {
            s.consent.revoke(plugin, found);
        }
        Ok::<(), String>(())
    })?;
    save_settings();
    pieces_changed();
    push_state();
    let verb = if accepted { "accepted" } else { "taken back" };
    eprintln!("plugin {plugin}: replacing {found} {verb}");
    Ok(())
}

/// Pauses `plugin` on `site` (`paused`), or lets it act there again ("Pause on this
/// site", ADR 0035): its lists, rules and styles stop or start applying at once in
/// requests and documents from then on, and its scripts from each page's next load. Only
/// a loaded plugin can be paused; any can be resumed.
pub(super) fn set_paused(plugin: &str, site: &str, paused: bool) -> Result<(), String> {
    if paused && !PLUGINS.with(|p| p.borrow().contains_key(plugin)) {
        return Err(format!("no plugin {plugin:?} is loaded"));
    }
    let key = plugins::pause::site_key(site).ok_or_else(|| format!("{site:?} is not a site"))?;
    with_shell(|s| {
        if paused {
            s.paused.pause(plugin, &key)
        } else {
            s.paused.resume(plugin, &key);
            Ok(())
        }
    })?;
    save_settings();
    blocking_changed();
    super::site_cards::refresh_lock_plugins();
    push_state();
    let verb = if paused { "paused" } else { "resumed" };
    eprintln!("plugin {plugin}: {verb} on {key}");
    Ok(())
}

/// The plugin's filter lists, then its rule files, as its category shows them.
fn ui_lists(plugin: &Plugin) -> Vec<UiPluginList> {
    let lists = plugin.blocking.lists.iter().map(|l| {
        (
            format!("lists/{}", l.id),
            l.title.clone(),
            Capability::ShieldLists,
        )
    });
    let rules = plugin.blocking.rules.iter().map(|r| {
        (
            format!("rules/{}", r.id),
            r.title.clone(),
            Capability::PageRules,
        )
    });
    lists
        .chain(rules)
        .map(|(key, title, capability)| UiPluginList {
            on: list_on(plugin, &key),
            key,
            title,
            capability: capability.name(),
            granted: plugin.grants.contains(&capability),
        })
        .collect()
}

fn ui_setting(setting: &plugins::settings::Setting, value: Option<&Value>) -> UiPluginSetting {
    let mut ui = UiPluginSetting {
        key: setting.key.clone(),
        label: setting.label.clone(),
        note: setting.note.clone(),
        section: setting.section.clone(),
        page: setting.page.clone(),
        kind: "",
        value: value.map(Value::to_string).unwrap_or_default(),
        default: setting.kind.default_value().to_string(),
        options: Vec::new(),
        min: None,
        max: None,
        step: None,
        unit: None,
        max_length: None,
        max_items: None,
        item: None,
        grants_host: false,
    };
    match &setting.kind {
        Kind::Bool { .. } => ui.kind = "bool",
        Kind::Enum { options, .. } => {
            ui.kind = "enum";
            ui.options = options
                .iter()
                .map(|(value, label)| UiSettingOption {
                    value: value.clone(),
                    label: label.clone(),
                })
                .collect();
        }
        Kind::Integer {
            min,
            max,
            step,
            unit,
            ..
        } => {
            ui.kind = "integer";
            // Within +-(2^53 - 1) by the schema's rules, exact as a JavaScript number.
            ui.min = Some(*min as f64);
            ui.max = Some(*max as f64);
            ui.step = Some(*step as f64);
            ui.unit = unit.clone();
        }
        Kind::String { max_length, .. } => {
            ui.kind = "string";
            ui.max_length = Some(*max_length as u32);
        }
        Kind::Url { grants_host, .. } => {
            ui.kind = "url";
            ui.grants_host = *grants_host;
        }
        Kind::Hotkey { .. } => ui.kind = "hotkey",
        Kind::List {
            item,
            max_items,
            grants_host,
            ..
        } => {
            ui.kind = "list";
            ui.max_items = Some(*max_items as u32);
            ui.item = Some(match item {
                plugins::settings::Item::String => "string",
                plugins::settings::Item::Url => "url",
            });
            ui.grants_host = *grants_host;
        }
    }
    ui
}

/// On the `plugin-io` thread: what concerns the browser. Released batches, what plugins
/// draw, requests to carry out and state changes go to the UI thread; stores are written
/// on the `plugin-store` thread; everything else is printed.
fn deliver_output(output: Output) {
    match output {
        Output::Release { plugin, batch } => {
            let mut task = ReleaseTask::new(plugin, batch);
            if post_task(ThreadId::UI, Some(&mut task)) != 1 {
                eprintln!("error: cannot post a plugin's acknowledgement to the UI thread");
            }
        }
        drawn @ (Output::Tree { .. } | Output::Modal(_) | Output::Menu { .. }) => {
            let mut task = InterfaceTask::new(Arc::new(Mutex::new(Some(drawn))));
            if post_task(ThreadId::UI, Some(&mut task)) != 1 {
                eprintln!("error: cannot post what a plugin draws to the UI thread");
            }
        }
        Output::Carry {
            plugin,
            instance,
            call,
            grants,
            request,
        } => {
            let carried = Carried {
                plugin,
                instance,
                call,
                grants,
                request,
            };
            let mut task = CarryTask::new(Arc::new(Mutex::new(Some(carried))));
            if post_task(ThreadId::UI, Some(&mut task)) != 1 {
                eprintln!("error: cannot post a plugin's request to the UI thread");
            }
        }
        Output::Persist {
            plugin,
            mode: StorageMode::Local,
            bytes,
        } => {
            let file = PLUGINS_DIR
                .get()
                .map(|dir| dir.join(&plugin).join("store.json"));
            match file {
                Some(file) => keep(&plugin, file, bytes),
                None => eprintln!("error: plugin {plugin}: no profile to keep its store in"),
            }
        }
        Output::Persist { plugin, mode, .. } => {
            eprintln!(
                "error: plugin {plugin}: its {mode:?} store cannot be kept: sealing plugin stores is not available yet"
            );
        }
        Output::State { plugin, state } => {
            let mut task = StateTask::new(Arc::new(Mutex::new(Some((plugin, state)))));
            if post_task(ThreadId::UI, Some(&mut task)) != 1 {
                eprintln!("error: cannot post a plugin's state to the UI thread");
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

/// `<profile>/plugins`, for `plugin-io`'s stores; set when plugins are added.
static PLUGINS_DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// A request carried out on the UI thread.
struct Carried {
    plugin: String,
    instance: ipc::InstanceId,
    call: ipc::CallId,
    grants: Grants,
    request: ipc::request::PluginRequest,
}

/// Carries out a request and answers it, exactly once: a plugin no longer loaded here
/// still gets its answer, which `plugin-io` drops if the instance is gone.
fn carry(carried: Carried) {
    let known = PLUGINS.with(|p| p.borrow().contains_key(&carried.plugin));
    let result = if known {
        // A plugin's request acts in the window the user last activated.
        let w = with_shell(|s| s.focused_window()).unwrap_or_default();
        super::dispatch::carry(w, &carried.plugin, &carried.grants, carried.request)
    } else {
        CallResult::Err(broker::error(ErrorCode::NotFound, "no such plugin"))
    };
    send(HostCommand::Reply {
        instance: carried.instance,
        call: carried.call,
        result,
    });
}

wrap_task! {
    struct PluginsReadTask {
        read: Arc<Mutex<Option<Vec<Read>>>>,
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
    struct CarryTask {
        // Taken when the task runs.
        carried: Arc<Mutex<Option<Carried>>>,
    }

    impl Task {
        fn execute(&self) {
            let carried = self.carried.lock().ok().and_then(|mut c| c.take());
            if let Some(carried) = carried {
                carry(carried);
            }
        }
    }
}

wrap_task! {
    struct StateTask {
        // Taken when the task runs.
        state: Arc<Mutex<Option<(String, State)>>>,
    }

    impl Task {
        fn execute(&self) {
            let changed = self.state.lock().ok().and_then(|mut s| s.take());
            if let Some((plugin, state)) = changed {
                let disabled = match &state {
                    State::Disabled(reason) => Some(reason.clone()),
                    _ => None,
                };
                PLUGINS.with(|p| {
                    if let Some(found) = p.borrow_mut().get_mut(&plugin) {
                        found.state = Some(state);
                    }
                });
                plugin_widgets::plugin_state(&plugin, disabled);
                push_state();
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

/// An installed plugin waiting for its kept files to be read.
struct Pending {
    generation: u64,
    grants: BTreeSet<Capability>,
    net_hosts: BTreeSet<String>,
    switches: BTreeMap<EventKind, bool>,
    containers: BTreeSet<ContainerId>,
}

thread_local! {
    /// Installed plugins whose kept files are being read, by id, and the last
    /// generation handed out: a read that comes back for an older generation (the
    /// plugin was stopped or added again meanwhile) is dropped.
    static PENDING: RefCell<(u64, BTreeMap<String, Pending>)> =
        const { RefCell::new((0, BTreeMap::new())) };
}

/// An installed plugin's kept files, read on the `plugin-store` thread.
struct InstalledRead {
    generation: u64,
    spec: PluginSpec,
    manifest: package::manifest::Manifest,
    settings: Option<Schema>,
    widgets: Vec<WidgetFile>,
    blocking: Blocking,
    config: Result<Option<Kept>, String>,
    store: Result<Option<Vec<u8>>, String>,
    directory: PathBuf,
}

/// Adds an installed plugin with logic that is on, with what the user granted it. Its
/// kept settings and store are read first on the `plugin-store` thread (after any
/// write still on its way); it runs once they are back.
#[allow(clippy::too_many_arguments)]
pub(super) fn add_installed(
    spec: PluginSpec,
    manifest: &package::manifest::Manifest,
    settings: Option<Schema>,
    widgets: Vec<WidgetFile>,
    blocking: Blocking,
    grants: BTreeSet<Capability>,
    net_hosts: BTreeSet<String>,
    switches: BTreeMap<EventKind, bool>,
    containers: BTreeSet<ContainerId>,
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
    let plugins_dir = with_shell(|s| s.data_dir.join("plugins"));
    // The same directory `start` sets; the first one set stays.
    let _ = PLUGINS_DIR.set(plugins_dir.clone());
    let directory = plugins_dir.join(&id);
    // Installed again after an uninstall in this session: its files are its own again.
    UNINSTALLED
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(&id);
    let generation = PENDING.with(|p| {
        let mut p = p.borrow_mut();
        p.0 += 1;
        let generation = p.0;
        p.1.insert(
            id.clone(),
            Pending {
                generation,
                grants,
                net_hosts,
                switches,
                containers,
            },
        );
        generation
    });
    let manifest = manifest.clone();
    let job: StoreJob = Box::new(move || {
        let config = read_kept(&directory.join("config.json"))
            .and_then(|b| b.map(|b| Kept::parse(&b)).transpose().map_err(|e| e.0));
        let store = if manifest.storage.mode == StorageMode::Local {
            read_kept(&directory.join("store.json"))
        } else {
            Ok(None)
        };
        let read = InstalledRead {
            generation,
            spec,
            manifest,
            settings,
            widgets,
            blocking,
            config,
            store,
            directory,
        };
        let mut task = InstalledReadTask::new(Arc::new(Mutex::new(Some(read))));
        if post_task(ThreadId::UI, Some(&mut task)) != 1 {
            eprintln!("error: cannot hand an installed plugin's kept files to the UI thread");
        }
    });
    on_store_thread(job).map_err(|e| format!("its kept files cannot be read: {e}"))
}

/// An installed plugin's kept files are back: it runs, unless it was stopped or added
/// again meanwhile.
fn add_installed_read(read: InstalledRead) {
    let id = read.manifest.id.clone();
    let pending = PENDING.with(|p| {
        let mut p = p.borrow_mut();
        match p.1.get(&id) {
            Some(pending) if pending.generation == read.generation => p.1.remove(&id),
            _ => None,
        }
    });
    let Some(pending) = pending else {
        return;
    };
    if PLUGINS.with(|p| p.borrow().get(&id).is_some_and(|p| !p.installed)) {
        eprintln!(
            "error: plugin {id} is loaded unpacked; the installed one does not run beside it"
        );
        return;
    }
    let mut plugin = plugin_of(
        &read.manifest,
        read.settings,
        read.blocking,
        read.config,
        read.directory,
        true,
    );
    plugin.grants = pending.grants;
    plugin.net_hosts = pending.net_hosts;
    plugin.switches = pending.switches;
    plugin.containers = pending.containers;
    if !load(&id, read.spec, plugin, read.store) {
        eprintln!("error: plugin {id}: the plugin hosts stopped");
    }
    // After `AddPlugin`: placing a copy of a logic widget loads the plugin to draw it.
    plugin_widgets::plugin_loaded(&id, &read.manifest.name, read.widgets, false);
    pieces_changed();
    push_state();
}

/// Sets what an installed plugin is granted, as the user consented, and the protected
/// containers the user allowed for it.
pub(super) fn set_installed_grants(
    plugin: &str,
    grants: BTreeSet<Capability>,
    net_hosts: BTreeSet<String>,
    containers: BTreeSet<ContainerId>,
) {
    let waiting = PENDING.with(|p| {
        let mut p = p.borrow_mut();
        let Some(pending) = p.1.get_mut(plugin) else {
            return false;
        };
        pending.grants = grants.clone();
        pending.net_hosts = net_hosts.clone();
        pending.containers = containers.clone();
        true
    });
    if waiting {
        return;
    }
    PLUGINS.with(|p| {
        let mut plugins = p.borrow_mut();
        if let Some(found) = plugins.get_mut(plugin).filter(|p| p.installed) {
            found.grants = grants;
            found.net_hosts = net_hosts;
            found.containers = containers;
            grants_changed(plugin, found);
        }
    });
    push_state();
}

/// Allows or stops protected container `container` for `plugin`: an installed plugin's
/// choice is kept in its install record (`plugin_install`), an unpacked plugin's here
/// for the run. Refused unless the plugin holds `containers.protected` and the
/// container is a protected one; stopping one never is, so a switch can always be
/// turned off.
pub(super) fn allow_container(
    plugin: &str,
    container: ContainerId,
    allowed: bool,
) -> Result<(), String> {
    if allowed {
        let protected = with_shell(|s| {
            s.containers
                .get(container)
                .is_some_and(|c| c.protection().is_some())
        });
        if !protected {
            return Err(format!(
                "container {container} is not a protected container"
            ));
        }
    }
    let unpacked = PLUGINS.with(|p| p.borrow().get(plugin).is_some_and(|p| !p.installed));
    if !unpacked && super::plugin_install::is_installed(plugin) {
        return super::plugin_install::allow_container(plugin, container, allowed);
    }
    PLUGINS.with(|p| {
        let mut plugins = p.borrow_mut();
        let found = plugins
            .get_mut(plugin)
            .ok_or_else(|| format!("no plugin {plugin:?} is loaded"))?;
        if allowed && !found.grants.contains(&Capability::ContainersProtected) {
            return Err(format!(
                "plugin {plugin} is not granted containers.protected"
            ));
        }
        if allowed {
            found.containers.insert(container);
        } else {
            found.containers.remove(&container);
        }
        grants_changed(plugin, found);
        Ok::<_, String>(())
    })?;
    let verb = if allowed { "allowed" } else { "stopped" };
    eprintln!("plugin {plugin}: {verb} in protected container {container}");
    push_state();
    Ok(())
}

/// Container `container` was deleted: no plugin keeps it allowed, so its id, which is
/// never given again, opens nothing for anyone whatever happens next.
pub(super) fn container_deleted(container: ContainerId) {
    let unpacked: Vec<String> = PLUGINS.with(|p| {
        p.borrow()
            .iter()
            .filter(|(_, plugin)| !plugin.installed && plugin.containers.contains(&container))
            .map(|(id, _)| id.clone())
            .collect()
    });
    for plugin in unpacked {
        if let Err(e) = allow_container(&plugin, container, false) {
            eprintln!("error: plugin {plugin}: deleted container {container} stays allowed: {e}");
        }
    }
    super::plugin_install::container_deleted(container);
}

/// Switches one event kind of an installed plugin on or off.
pub(super) fn set_switch(plugin: &str, kind: EventKind, on: bool) -> Result<(), String> {
    PENDING.with(|p| {
        if let Some(pending) = p.borrow_mut().1.get_mut(plugin) {
            pending.switches.insert(kind, on);
        }
    });
    PLUGINS.with(|p| {
        if let Some(found) = p.borrow_mut().get_mut(plugin).filter(|p| p.installed) {
            found.switches.insert(kind, on);
            BUS.with(|bus| bus.borrow_mut().subscribe(subscription(plugin, found)));
        }
    });
    push_state();
    Ok(())
}

/// Stops an installed plugin: no more events, its instance unloaded.
pub(super) fn stop(plugin: &str, reason: UnloadReason) {
    PENDING.with(|p| p.borrow_mut().1.remove(plugin));
    let removed = PLUGINS.with(|p| {
        let mut plugins = p.borrow_mut();
        match plugins.get(plugin) {
            Some(found) if found.installed => plugins.remove(plugin).is_some(),
            _ => false,
        }
    });
    if removed {
        BUS.with(|bus| bus.borrow_mut().unsubscribe(plugin));
        plugin_omnibox::icons_unloaded(plugin);
        send(HostCommand::StopPlugin(plugin.to_string(), reason));
        blocking_changed();
        plugin_hotkeys::sync();
        push_state();
    }
}

wrap_task! {
    struct InstalledReadTask {
        // Taken when the task runs.
        read: Arc<Mutex<Option<InstalledRead>>>,
    }

    impl Task {
        fn execute(&self) {
            let read = self.read.lock().ok().and_then(|mut r| r.take());
            if let Some(read) = read {
                add_installed_read(read);
            }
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
                }) => plugin_widgets::tree_drawn(instance_key, tree),
                Some(Output::Modal(action)) => plugin_widgets::modal_changed(action),
                Some(Output::Menu {
                    plugin,
                    instance_key,
                    anchor,
                    items,
                    ..
                }) => plugin_widgets::menu_asked(plugin, instance_key, anchor, items),
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCHEMA: &str = r#"{"settings": [
        {"key": "servers", "type": "list", "item": "url", "label": "Servers", "grants_host": true},
        {"key": "home", "type": "url", "label": "Home", "default": "https://home.example.org/"}
    ]}"#;

    /// A plugin whose settings name `api.example.org` and `other.example.org` for
    /// `net:user`, and whose manifest grants `listed.example.org` by name.
    fn plugin(granted: &[Capability], user_hosts: &[(&str, bool)]) -> Plugin {
        let schema = Schema::parse(SCHEMA.as_bytes(), 1).unwrap();
        let mut values = schema.defaults();
        values.insert(
            "servers".to_string(),
            serde_json::json!(["https://api.example.org/v1", "https://other.example.org/"]),
        );
        Plugin {
            installed: false,
            name: "Fixture".to_string(),
            listed: granted.iter().cloned().collect(),
            listed_hosts: ["listed.example.org".to_string()].into(),
            events: BTreeSet::new(),
            switches: BTreeMap::new(),
            grants: granted.iter().cloned().collect(),
            net_hosts: ["listed.example.org".to_string()].into(),
            containers: BTreeSet::new(),
            user_hosts: user_hosts
                .iter()
                .map(|(h, allowed)| (h.to_string(), *allowed))
                .collect(),
            storage: StorageMode::Session,
            settings: Some(schema),
            values,
            settings_error: None,
            state: None,
            message: None,
            directory: PathBuf::from("/nonexistent"),
            menus: Vec::new(),
            blocking: Blocking::default(),
            list_switches: BTreeMap::new(),
            keyword: None,
            prefix: None,
            hotkeys: Vec::new(),
            replaces: Vec::new(),
        }
    }

    fn hosts(plugin: &Plugin) -> Vec<String> {
        plugin.grants().net_hosts.into_iter().collect()
    }

    #[test]
    fn a_host_from_settings_is_granted_only_once_allowed_and_while_named() {
        let answers = [
            ("api.example.org", true),
            ("other.example.org", false),
            // Allowed once, but no setting names it any more.
            ("gone.example.org", true),
        ];
        assert_eq!(
            hosts(&plugin(&[Capability::NetUser], &answers)),
            ["api.example.org", "listed.example.org"]
        );
        // Nothing answered yet: only the host the manifest names.
        assert_eq!(
            hosts(&plugin(&[Capability::NetUser], &[])),
            ["listed.example.org"]
        );
    }

    #[test]
    fn hosts_from_settings_need_net_user() {
        assert_eq!(
            hosts(&plugin(&[], &[("api.example.org", true)])),
            ["listed.example.org"]
        );
    }

    #[test]
    fn an_uninstalled_plugins_files_are_not_written_again() {
        let dir = std::env::temp_dir().join(format!("plugin-files-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let file = dir.join("org.example.gone").join("store.json");
        forget_files("org.example.gone");
        keep("org.example.gone", file.clone(), b"{}".to_vec());
        let kept = dir.join("org.example.kept").join("store.json");
        keep("org.example.kept", kept.clone(), b"{}".to_vec());
        // Jobs run in order: once this one ran, both writes were done or dropped.
        let (done, wait) = mpsc::channel();
        on_store_thread(Box::new(move || done.send(()).unwrap())).unwrap();
        wait.recv().unwrap();
        assert!(!file.exists(), "a write after the uninstall is dropped");
        assert!(
            !file.parent().unwrap().exists(),
            "its directory is not made again"
        );
        assert_eq!(
            std::fs::read(&kept).unwrap(),
            b"{}",
            "other plugins are kept"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
