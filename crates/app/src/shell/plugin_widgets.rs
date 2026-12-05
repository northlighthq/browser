//! Plugins' widgets, modals and menus in the interface (`docs/plugins/widgets.md`,
//! `docs/plugins/components.md`, section 6), on the UI thread.
//!
//! The UI page draws only trees the browser checked: a logic widget's trees come from
//! the supervisor, which validated them (`plugins::supervisor`), and a declarative
//! widget's layout was checked when its file was read (`plugins::widgets`). Either is
//! resolved here into a literal tree (`plugins::resolve`) before it is sent, so the
//! page never evaluates a binding. Every plugin piece is drawn inside a frame that
//! names the plugin, which the plugin cannot draw over or leave out.
//!
//! Where copies are placed is kept in `settings.json` (`plugin_widgets`), as written:
//! entries of plugins that are not loaded stay as they are, and those of a loaded
//! plugin are checked against its widget files when it loads (`widgets::restore`).

// Plugin hosts run only on Linux (`shell::plugin_hosts`), which places widgets, modals
// and menus; elsewhere part of this code is built but not called.
#![cfg_attr(not(target_os = "linux"), allow(dead_code, unused_imports))]

use super::*;
use crate::ui::commands::PluginInput;
use ipc::delivery::{ComponentValue, PlacedWidget, SizeClass};
use ipc::names::{InstanceKey, Key, Placement, WidgetId};
use ipc::request::ModalSize;
use plugins::layout::WidgetNode;
use plugins::resolve::{self, Context};
use plugins::widgets::{self, Placed, WidgetFile};
#[cfg(target_os = "linux")]
use plugins::{
    hosts::Command as HostCommand,
    supervisor::{ActionPlace, ModalAction},
};
use std::collections::BTreeMap;

/// A loaded plugin's widgets.
struct Loaded {
    name: String,
    files: Vec<WidgetFile>,
    /// Loaded unpacked (`--load-plugin`): its frames say "development".
    unpacked: bool,
}

/// The plugin modal on screen, as the UI thread knows it.
struct OpenModal {
    /// The window whose surface shows it.
    window: WindowId,
    token: u32,
    plugin: String,
    modal: String,
    size: ModalSize,
    open: bool,
}

/// A menu a plugin opened, waiting for the UI page to say where its control is.
struct PendingMenu {
    token: u32,
    plugin: String,
    instance_key: String,
    items: Vec<ipc::request::MenuItem>,
}

thread_local! {
    static LOADED: RefCell<BTreeMap<String, Loaded>> = const { RefCell::new(BTreeMap::new()) };
    /// Copies of loaded plugins' widgets, in the order they were placed.
    static PLACED: RefCell<Vec<Placed>> = const { RefCell::new(Vec::new()) };
    /// Stored entries of plugins that are not loaded, kept as they were read.
    static STORED: RefCell<Vec<serde_json::Value>> = const { RefCell::new(Vec::new()) };
    /// Per copy (instance key), the last tree a logic widget's plugin drew.
    static TREES: RefCell<BTreeMap<String, Arc<WidgetNode>>> = const { RefCell::new(BTreeMap::new()) };
    /// Plugins disabled now, and why.
    static DISABLED: RefCell<BTreeMap<String, String>> = const { RefCell::new(BTreeMap::new()) };
    static MODAL: RefCell<Option<OpenModal>> = const { RefCell::new(None) };
    static MENU: RefCell<Option<PendingMenu>> = const { RefCell::new(None) };
}

/// A placed copy as the state lists it; its tree comes in `UiPluginTree`.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "camelCase")]
pub(super) struct UiPluginWidget {
    plugin: String,
    /// The plugin's name from its manifest, shown in the frame.
    plugin_name: String,
    widget: String,
    title: String,
    instance_key: String,
    placement: String,
    size: String,
    /// The sizes the widget offers in its placement.
    sizes: Vec<String>,
    /// Why the plugin was disabled, shown in place of its content.
    disabled: Option<String>,
    /// An unpacked plugin under development: the frame says so.
    development: bool,
}

/// A widget the user can place: in the widget library.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "camelCase")]
pub(super) struct UiWidgetOffer {
    plugin: String,
    plugin_name: String,
    widget: String,
    title: String,
    /// Placements the browser draws, with the sizes the widget offers there.
    placements: Vec<(String, Vec<String>)>,
    /// Whether another copy can be placed.
    available: bool,
}

/// Plugins' pieces of the interface, in the state.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "camelCase")]
pub(super) struct UiPluginWidgets {
    widgets: Vec<UiPluginWidget>,
    library: Vec<UiWidgetOffer>,
    /// The surface use of the plugin modal on screen.
    modal: Option<u32>,
}

/// The literal tree of one placed copy, or `None` while it has none.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "camelCase")]
struct UiPluginTree<'a> {
    #[serde(rename = "type")]
    #[cfg_attr(test, ts(type = "\"plugin_tree\""))]
    kind: &'static str,
    instance_key: &'a str,
    tree: Option<&'a WidgetNode>,
}

/// The plugin modal to draw on the surface, at `width`.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "camelCase")]
struct UiPluginModal<'a> {
    #[serde(rename = "type")]
    #[cfg_attr(test, ts(type = "\"plugin_modal\""))]
    kind: &'static str,
    token: u32,
    plugin: &'a str,
    plugin_name: &'a str,
    development: bool,
    width: i32,
    max_height: i32,
    tree: &'a WidgetNode,
}

/// A plugin asks for a menu at control `anchor` of copy `instance_key`: the UI page
/// answers with the control's place (`OpenPluginMenu`).
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "camelCase")]
struct UiPluginMenu<'a> {
    #[serde(rename = "type")]
    #[cfg_attr(test, ts(type = "\"plugin_menu\""))]
    kind: &'static str,
    token: u32,
    instance_key: &'a str,
    anchor: &'a str,
}

/// Takes the stored placements at startup; they are checked when their plugin loads.
pub(super) fn restore_placements(stored: &[serde_json::Value]) {
    STORED.with(|s| *s.borrow_mut() = stored.to_vec());
}

/// The placements to store: the loaded plugins' copies, then the entries of plugins
/// that are not loaded, as they were read.
pub(super) fn saved_placements() -> Vec<serde_json::Value> {
    let mut saved: Vec<serde_json::Value> = PLACED.with(|p| {
        p.borrow()
            .iter()
            .filter_map(|c| serde_json::to_value(c).ok())
            .collect()
    });
    STORED.with(|s| saved.extend(s.borrow().iter().cloned()));
    saved
}

/// Whether a loaded plugin offers widgets to place.
pub(super) fn offers_widgets() -> bool {
    LOADED.with(|l| l.borrow().values().any(|p| !p.files.is_empty()))
}

/// The plugins' pieces for the state.
pub(super) fn ui_plugin_widgets() -> UiPluginWidgets {
    LOADED.with(|loaded| {
        let loaded = loaded.borrow();
        let placed = PLACED.with(|p| p.borrow().clone());
        let disabled = DISABLED.with(|d| d.borrow().clone());
        let widgets = placed
            .iter()
            .filter_map(|c| {
                let plugin = loaded.get(&c.plugin)?;
                let file = plugin.files.iter().find(|f| f.id == c.widget)?;
                Some(UiPluginWidget {
                    plugin: c.plugin.clone(),
                    plugin_name: plugin.name.clone(),
                    widget: c.widget.clone(),
                    title: file.title.clone(),
                    instance_key: c.instance_key.clone(),
                    placement: c.placement.clone(),
                    size: widgets::size_name(c.size).to_string(),
                    sizes: file
                        .sizes_in(&c.placement)
                        .iter()
                        .map(|s| widgets::size_name(*s).to_string())
                        .collect(),
                    disabled: disabled.get(&c.plugin).cloned(),
                    development: plugin.unpacked,
                })
            })
            .collect();
        let library = loaded
            .iter()
            .flat_map(|(id, plugin)| {
                plugin.files.iter().map(|file| UiWidgetOffer {
                    plugin: id.clone(),
                    plugin_name: plugin.name.clone(),
                    widget: file.id.clone(),
                    title: file.title.clone(),
                    placements: file
                        .placements
                        .iter()
                        .filter(|(name, _)| widgets::placement(name).is_some_and(|p| p.drawn))
                        .map(|(name, sizes)| {
                            (
                                name.clone(),
                                sizes
                                    .iter()
                                    .map(|s| widgets::size_name(*s).to_string())
                                    .collect(),
                            )
                        })
                        .collect(),
                    available: file.multiple
                        || !placed
                            .iter()
                            .any(|c| c.plugin == *id && c.widget == file.id),
                })
            })
            .collect();
        UiPluginWidgets {
            widgets,
            library,
            modal: MODAL.with(|m| m.borrow().as_ref().filter(|m| m.open).map(|m| m.token)),
        }
    })
}

/// A plugin was loaded with `files`: its stored copies are checked against them, and
/// an unpacked plugin with nothing stored gets each widget's default placement.
pub(super) fn plugin_loaded(plugin: &str, name: &str, files: Vec<WidgetFile>, unpacked: bool) {
    let (mine, others): (Vec<serde_json::Value>, Vec<serde_json::Value>) = STORED
        .with(|s| std::mem::take(&mut *s.borrow_mut()))
        .into_iter()
        .partition(|v| v.get("plugin").and_then(|p| p.as_str()) == Some(plugin));
    STORED.with(|s| *s.borrow_mut() = others);
    let mut stored = Vec::new();
    for value in &mine {
        match serde_json::from_value::<Placed>(value.clone()) {
            Ok(copy) => stored.push(copy),
            Err(e) => eprintln!("warning: a stored placement of plugin {plugin} is dropped: {e}"),
        }
    }
    let map = BTreeMap::from([(plugin.to_string(), files.clone())]);
    let (mut kept, warnings) = widgets::restore(&stored, &map);
    for warning in warnings {
        eprintln!("warning: plugin {plugin}: {warning}");
    }
    if mine.is_empty() && unpacked {
        for file in &files {
            let Some((placement, size)) = file.default_placement.clone() else {
                continue;
            };
            let Some(instance_key) = new_instance_key() else {
                break;
            };
            let copy = Placed {
                plugin: plugin.to_string(),
                widget: file.id.clone(),
                instance_key,
                placement,
                size,
            };
            let all: Vec<Placed> =
                PLACED.with(|p| p.borrow().iter().chain(&kept).cloned().collect());
            match widgets::check_place(&all, &copy, file) {
                Ok(()) => kept.push(copy),
                Err(e) => eprintln!(
                    "warning: plugin {plugin}: widget {} is not placed by default: {e}",
                    file.id
                ),
            }
        }
    }
    LOADED.with(|l| {
        l.borrow_mut().insert(
            plugin.to_string(),
            Loaded {
                name: name.to_string(),
                files,
                unpacked,
            },
        )
    });
    PLACED.with(|p| p.borrow_mut().extend(kept));
    placements_changed(plugin);
}

/// After a change of `plugin`'s copies: the state, the stored settings, the trees of
/// its declarative copies, the copies its logic draws and whether one of its widgets
/// is visible (a placed copy, which allows its timers to be as short as 1 s).
fn placements_changed(plugin: &str) {
    push_state();
    save_settings();
    let copies: Vec<Placed> = PLACED.with(|p| {
        p.borrow()
            .iter()
            .filter(|c| c.plugin == plugin)
            .cloned()
            .collect()
    });
    for copy in &copies {
        if !is_logic(copy) {
            send_tree(&copy.instance_key);
        }
    }
    #[cfg(target_os = "linux")]
    {
        let placed = copies
            .iter()
            .filter(|c| is_logic(c))
            .filter_map(placed_widget)
            .collect();
        plugin_hosts::send(HostCommand::SetVisible(
            plugin.to_string(),
            !copies.is_empty(),
        ));
        plugin_hosts::send(HostCommand::SetPlacements {
            plugin: plugin.to_string(),
            placed,
        });
    }
}

fn is_logic(copy: &Placed) -> bool {
    file_of(copy).is_some_and(|f| f.logic)
}

fn file_of(copy: &Placed) -> Option<WidgetFile> {
    LOADED.with(|l| {
        l.borrow()
            .get(&copy.plugin)?
            .files
            .iter()
            .find(|f| f.id == copy.widget)
            .cloned()
    })
}

#[cfg(target_os = "linux")]
fn placed_widget(copy: &Placed) -> Option<PlacedWidget> {
    Some(PlacedWidget {
        widget: WidgetId::new(copy.widget.clone()).ok()?,
        instance_key: InstanceKey::new(copy.instance_key.clone()).ok()?,
        placement: Placement::new(copy.placement.clone()).ok()?,
        size: copy.size,
    })
}

/// A random instance key: 96 bits, base64url. `None` (reported) without randomness.
fn new_instance_key() -> Option<String> {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut bytes = [0u8; 12];
    if let Err(e) = getrandom::fill(&mut bytes) {
        eprintln!("error: cannot place a widget: no randomness for its key: {e}");
        return None;
    }
    let mut key = String::with_capacity(16);
    for chunk in bytes.chunks(3) {
        let n = (u32::from(chunk[0]) << 16) | (u32::from(chunk[1]) << 8) | u32::from(chunk[2]);
        for shift in [18, 12, 6, 0] {
            key.push(char::from(ALPHABET[((n >> shift) & 63) as usize]));
        }
    }
    Some(key)
}

/// The wall clock in Unix milliseconds, for relative times. A clock before 1970 reads
/// as 1970, so relative times then say "in the future" rather than failing.
fn now_ms() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0.0, |d| d.as_millis() as f64)
}

/// The resolved tree of copy `instance_key`: a logic widget's last tree, or the
/// declarative layout for its size. Bindings are resolved with no data source (data
/// sources are not fetched yet) and an empty configuration; times are UTC.
fn resolved_tree(copy: &Placed) -> Option<WidgetNode> {
    let config = serde_json::json!({});
    let context = Context {
        data: None,
        config: &config,
        now_ms: now_ms(),
        utc_offset_minutes: 0,
    };
    let file = file_of(copy)?;
    if file.logic {
        let tree = TREES.with(|t| t.borrow().get(&copy.instance_key).cloned())?;
        Some(resolve::resolve(&tree, &context))
    } else {
        Some(resolve::resolve(file.layout(copy.size)?, &context))
    }
}

/// Sends copy `instance_key`'s tree to every window's UI page.
fn send_tree(instance_key: &str) {
    let copy = PLACED.with(|p| {
        p.borrow()
            .iter()
            .find(|c| c.instance_key == instance_key)
            .cloned()
    });
    let Some(copy) = copy else {
        return;
    };
    let tree = resolved_tree(&copy);
    broadcast(&UiPluginTree {
        kind: "plugin_tree",
        instance_key,
        tree: tree.as_ref(),
    });
}

/// The UI page subscribed again: it gets every copy's tree.
pub(super) fn send_all_trees() {
    let keys: Vec<String> =
        PLACED.with(|p| p.borrow().iter().map(|c| c.instance_key.clone()).collect());
    for key in keys {
        send_tree(&key);
    }
}

/// Places a copy of `plugin`'s widget `widget` in `placement` at `size`.
pub(super) fn place(plugin: &str, widget: &str, placement: &str, size: &str) -> Result<(), String> {
    let size = size_class(size)?;
    let file = LOADED
        .with(|l| {
            l.borrow()
                .get(plugin)
                .and_then(|p| p.files.iter().find(|f| f.id == widget).cloned())
        })
        .ok_or_else(|| format!("plugin {plugin:?} has no widget {widget:?}"))?;
    let instance_key = new_instance_key().ok_or("cannot place a widget: no randomness")?;
    let copy = Placed {
        plugin: plugin.to_string(),
        widget: widget.to_string(),
        instance_key,
        placement: placement.to_string(),
        size,
    };
    let all = PLACED.with(|p| p.borrow().clone());
    widgets::check_place(&all, &copy, &file)?;
    PLACED.with(|p| p.borrow_mut().push(copy));
    placements_changed(plugin);
    Ok(())
}

/// Moves copy `instance_key` to `placement` at `size`.
pub(super) fn change(instance_key: &str, placement: &str, size: &str) -> Result<(), String> {
    let size = size_class(size)?;
    let (index, mut copy) = PLACED
        .with(|p| {
            p.borrow()
                .iter()
                .enumerate()
                .find(|(_, c)| c.instance_key == instance_key)
                .map(|(i, c)| (i, c.clone()))
        })
        .ok_or_else(|| format!("no widget copy {instance_key:?} is placed"))?;
    let file = file_of(&copy).ok_or("the widget's plugin is not loaded")?;
    copy.placement = placement.to_string();
    copy.size = size;
    let others: Vec<Placed> = PLACED.with(|p| {
        p.borrow()
            .iter()
            .filter(|c| c.instance_key != instance_key)
            .cloned()
            .collect()
    });
    widgets::check_place(&others, &copy, &file)?;
    let plugin = copy.plugin.clone();
    PLACED.with(|p| p.borrow_mut()[index] = copy);
    placements_changed(&plugin);
    Ok(())
}

/// Removes copy `instance_key`.
pub(super) fn remove(instance_key: &str) -> Result<(), String> {
    let copy = PLACED
        .with(|p| {
            let mut placed = p.borrow_mut();
            let i = placed.iter().position(|c| c.instance_key == instance_key)?;
            Some(placed.remove(i))
        })
        .ok_or_else(|| format!("no widget copy {instance_key:?} is placed"))?;
    TREES.with(|t| t.borrow_mut().remove(instance_key));
    placements_changed(&copy.plugin);
    Ok(())
}

fn size_class(name: &str) -> Result<SizeClass, String> {
    serde_json::from_value(serde_json::Value::String(name.to_string()))
        .map_err(|_| format!("{name:?} is not a widget size"))
}

/// The value a control sent, for the plugin.
fn component_value(input: PluginInput) -> Result<ComponentValue, String> {
    Ok(match input {
        PluginInput::Press {} => ComponentValue::Press,
        PluginInput::Toggle { on } => ComponentValue::Toggle(on),
        PluginInput::Select { option } => {
            ComponentValue::Select(Key::new(option).map_err(|e| format!("invalid option: {e}"))?)
        }
        PluginInput::Text { text } => ComponentValue::Text(
            ipc::text::Text::new(text).map_err(|e| format!("invalid text: {e}"))?,
        ),
    })
}

/// The user used control `key` of copy `instance_key`, or of the modal on surface use
/// `modal`. The supervisor accepts only controls the copy or modal last drew.
pub(super) fn action(
    instance_key: Option<String>,
    modal: Option<u32>,
    key: String,
    value: PluginInput,
) -> Result<(), String> {
    let key = Key::new(key).map_err(|e| format!("invalid control key: {e}"))?;
    let value = component_value(value)?;
    #[cfg(target_os = "linux")]
    {
        let (plugin, place) = match (instance_key, modal) {
            (Some(instance_key), None) => {
                let copy = PLACED
                    .with(|p| {
                        p.borrow()
                            .iter()
                            .find(|c| c.instance_key == instance_key)
                            .cloned()
                    })
                    .ok_or_else(|| format!("no widget copy {instance_key:?} is placed"))?;
                if !is_logic(&copy) {
                    return Err(format!(
                        "widget {} of plugin {} has no logic to act on its controls",
                        copy.widget, copy.plugin
                    ));
                }
                let place = ActionPlace::Widget {
                    widget: WidgetId::new(copy.widget.clone()).map_err(|e| e.to_string())?,
                    instance_key: InstanceKey::new(instance_key).map_err(|e| e.to_string())?,
                };
                (copy.plugin, place)
            }
            (None, Some(token)) => {
                let (plugin, modal) = MODAL
                    .with(|m| {
                        m.borrow()
                            .as_ref()
                            .filter(|m| m.open && m.token == token)
                            .map(|m| (m.plugin.clone(), m.modal.clone()))
                    })
                    .ok_or_else(|| format!("plugin modal {token} is not open"))?;
                let place = ActionPlace::Modal(Key::new(modal).map_err(|e| e.to_string())?);
                (plugin, place)
            }
            _ => return Err("a control is in one widget copy or the modal".to_string()),
        };
        plugin_hosts::send(HostCommand::Action {
            plugin,
            place,
            key,
            value,
        });
        Ok(())
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (instance_key, modal, key, value);
        Err(format!(
            "plugins are not supported on {}",
            std::env::consts::OS
        ))
    }
}

/// What the plugin hosts tell the interface, on the UI thread.
#[cfg(target_os = "linux")]
pub(super) fn tree_drawn(instance_key: String, tree: Arc<WidgetNode>) {
    let placed = PLACED.with(|p| p.borrow().iter().any(|c| c.instance_key == instance_key));
    if !placed {
        return;
    }
    TREES.with(|t| t.borrow_mut().insert(instance_key.clone(), tree));
    send_tree(&instance_key);
}

/// An installed plugin stopped for this session (turned off, disabled, uninstalled):
/// its widgets leave the library and its copies the interface. The copies of a plugin
/// that is kept are stored as entries for when it loads again; an uninstalled
/// plugin's copies and stored entries are dropped. The caller pushes the state.
#[cfg(target_os = "linux")]
pub(super) fn plugin_unloaded(plugin: &str, kept: bool) {
    if LOADED.with(|l| l.borrow_mut().remove(plugin)).is_none() && kept {
        return;
    }
    let (mine, others): (Vec<Placed>, Vec<Placed>) = PLACED
        .with(|p| std::mem::take(&mut *p.borrow_mut()))
        .into_iter()
        .partition(|c| c.plugin == plugin);
    PLACED.with(|p| *p.borrow_mut() = others);
    TREES.with(|t| {
        let mut trees = t.borrow_mut();
        for copy in &mine {
            trees.remove(&copy.instance_key);
        }
    });
    DISABLED.with(|d| d.borrow_mut().remove(plugin));
    let modal_window = MODAL.with(|m| {
        m.borrow()
            .as_ref()
            .filter(|m| m.open && m.plugin == plugin)
            .map(|m| m.window)
    });
    if let Some(w) = modal_window {
        dismiss_modal(w);
    }
    STORED.with(|s| {
        let mut stored = s.borrow_mut();
        if kept {
            stored.extend(mine.iter().filter_map(|c| serde_json::to_value(c).ok()));
        } else {
            stored.retain(|v| v.get("plugin").and_then(|p| p.as_str()) != Some(plugin));
        }
    });
}

/// A plugin's state changed: while it is disabled (`disabled` says why) its copies
/// show the reason in place of their content. The caller pushes the state.
#[cfg(target_os = "linux")]
pub(super) fn plugin_state(plugin: &str, disabled: Option<String>) {
    DISABLED.with(|d| match disabled {
        Some(reason) => d.borrow_mut().insert(plugin.to_string(), reason),
        None => d.borrow_mut().remove(plugin),
    });
}

/// The plugin opens, changes or closes its modal.
#[cfg(target_os = "linux")]
pub(super) fn modal_changed(action: ModalAction) {
    match action {
        // On the window the user last activated.
        ModalAction::Open {
            plugin,
            modal,
            size,
            tree,
        } => match with_shell(|s| s.focused_window()) {
            Some(w) => open_modal(w, plugin, modal, size, &tree),
            None => {
                plugin_hosts::send(HostCommand::ModalClosed { plugin, modal });
            }
        },
        ModalAction::Update {
            plugin,
            modal,
            tree,
        } => {
            let token = MODAL.with(|m| {
                m.borrow()
                    .as_ref()
                    .filter(|m| m.open && m.plugin == plugin && m.modal == modal)
                    .map(|m| (m.window, m.token))
            });
            if let Some((w, token)) = token {
                send_modal(w, token, &tree);
            }
        }
        ModalAction::Close { plugin, modal } => {
            let token = MODAL.with(|m| {
                m.borrow()
                    .as_ref()
                    .filter(|m| m.open && m.plugin == plugin && m.modal == modal)
                    .map(|m| (m.window, m.token))
            });
            if let Some((w, token)) = token {
                end_modal(w, token, false);
                send_to_ui(
                    w,
                    &serde_json::json!({ "type": "plugin_modal_closed", "token": token }),
                );
            }
        }
    }
}

#[cfg(target_os = "linux")]
fn open_modal(w: WindowId, plugin: String, modal: String, size: ModalSize, tree: &WidgetNode) {
    // An earlier modal was replaced by the supervisor already: taken first, so that
    // the menu, suggestions or card making way do not report it dismissed.
    let old = MODAL.with(|m| m.borrow_mut().take());
    if let Some(old) = old.filter(|m| m.open) {
        surface_closing(old.window, old.token);
    }
    dismiss_menu(w);
    dismiss_card(w);
    if with_shell(|s| s.win(w).surface_use.as_ref().is_some_and(|u| u.dropdown)) {
        end_surface(w);
    }
    let found = with_shell(|s| {
        s.next_menu = s.next_menu.wrapping_add(1);
        Some((s.next_menu, window_size(s, w)?))
    });
    let Some((token, window)) = found else {
        return eprintln!("error: cannot open a plugin modal: the window is not ready");
    };
    let reach = surface::Area {
        x: 0,
        y: 0,
        width: window.0,
        height: window.1,
    };
    if !begin_surface(w, token, false, false, reach) {
        eprintln!("error: cannot open the modal of plugin {plugin}: the surface is not available");
        #[cfg(target_os = "linux")]
        plugin_hosts::send(HostCommand::ModalClosed { plugin, modal });
        return;
    }
    MODAL.with(|m| {
        *m.borrow_mut() = Some(OpenModal {
            window: w,
            token,
            plugin,
            modal,
            size,
            open: true,
        })
    });
    push_state();
    send_modal(w, token, tree);
}

#[cfg(target_os = "linux")]
fn send_modal(w: WindowId, token: u32, tree: &WidgetNode) {
    let found = MODAL.with(|m| {
        m.borrow()
            .as_ref()
            .filter(|m| m.open && m.token == token)
            .map(|m| (m.plugin.clone(), m.size))
    });
    let Some((plugin, size)) = found else {
        return;
    };
    let (name, development) = LOADED.with(|l| {
        l.borrow()
            .get(&plugin)
            .map_or((None, false), |p| (Some(p.name.clone()), p.unpacked))
    });
    let window = with_shell(|s| window_size(s, w)).unwrap_or_default();
    let config = serde_json::json!({});
    let context = Context {
        data: None,
        config: &config,
        now_ms: now_ms(),
        utc_offset_minutes: 0,
    };
    let tree = resolve::resolve(tree, &context);
    send_to_ui(
        w,
        &UiPluginModal {
            kind: "plugin_modal",
            token,
            plugin: &plugin,
            plugin_name: name.as_deref().unwrap_or(&plugin),
            development,
            width: surface::modal_width(size, window),
            max_height: surface::modal_bounds(size)
                .1
                .min(window.1 - 2 * surface::MODAL_MARGIN),
            tree: &tree,
        },
    );
}

/// Whether surface use `token` is the open plugin modal's, which the surface shows once
/// the UI page drew it.
pub(super) fn owns_surface(token: u32) -> bool {
    MODAL.with(|m| {
        m.borrow()
            .as_ref()
            .is_some_and(|m| m.open && m.token == token)
    })
}

/// Places plugin modal `token` from the height the UI page measured.
pub(super) fn layout_modal(w: WindowId, token: u32, height: i32) -> Result<(), String> {
    if !(0..100_000).contains(&height) {
        return Err("modal height out of range".to_string());
    }
    let size = MODAL
        .with(|m| {
            m.borrow()
                .as_ref()
                .filter(|m| m.open && m.token == token)
                .map(|m| m.size)
        })
        .ok_or_else(|| format!("plugin modal {token} is not open"))?;
    let window = with_shell(|s| window_size(s, w)).ok_or("the window is not ready")?;
    let area = surface::place_modal(size, height, window);
    let panel = UiPanel {
        path: Vec::new(),
        x: 0,
        y: 0,
        width: area.width,
        height: area.height,
        from_right: false,
        from_bottom: false,
    };
    place_surface(w, token, area, vec![panel]);
    Ok(())
}

/// The user closed plugin modal `token` (Escape, its close button, a click outside it,
/// the focus leaving it): the plugin is told it was dismissed.
pub(super) fn close_modal(w: WindowId, token: u32, refocus: bool) {
    let closed = end_modal(w, token, refocus);
    #[cfg(target_os = "linux")]
    if let Some((plugin, modal)) = closed {
        plugin_hosts::send(HostCommand::ModalClosed { plugin, modal });
    }
    #[cfg(not(target_os = "linux"))]
    drop(closed);
}

/// Window `w` is gone: a plugin modal it showed is closed, and the plugin told.
pub(super) fn window_gone(w: WindowId) {
    let gone = MODAL.with(|m| {
        let mut modal = m.borrow_mut();
        if modal.as_ref().is_some_and(|m| m.window == w) {
            modal.take()
        } else {
            None
        }
    });
    #[cfg(target_os = "linux")]
    if let Some(OpenModal {
        plugin,
        modal,
        open: true,
        ..
    }) = gone
    {
        plugin_hosts::send(HostCommand::ModalClosed { plugin, modal });
    }
    #[cfg(not(target_os = "linux"))]
    drop(gone);
}

/// Closes the plugin modal on screen, if any, for the reasons a menu closes (a tab
/// switch, a navigation, the pages moving under the surface) or because another use
/// takes the surface; the plugin is told it was dismissed.
pub(super) fn dismiss_modal(w: WindowId) {
    let token = MODAL.with(|m| {
        m.borrow()
            .as_ref()
            .filter(|m| m.open && m.window == w)
            .map(|m| m.token)
    });
    if let Some(token) = token {
        close_modal(w, token, false);
        send_to_ui(
            w,
            &serde_json::json!({ "type": "plugin_modal_closed", "token": token }),
        );
    }
}

/// Marks modal `token` closed and puts the surface away after its closing animation.
fn end_modal(w: WindowId, token: u32, refocus: bool) -> Option<(String, String)> {
    let closed = MODAL.with(|m| {
        let mut modal = m.borrow_mut();
        let open = modal.as_mut().filter(|m| m.open && m.token == token)?;
        open.open = false;
        Some((open.plugin.clone(), open.modal.clone()))
    })?;
    if refocus {
        focus_opener(w, Opener::Ui);
    } else {
        surface_closing(w, token);
    }
    schedule(ReleaseSurfaceTask::new(w, token), SURFACE_RELEASE_MS);
    push_state();
    Some(closed)
}

/// A plugin opens a menu at a control of one of its copies: the UI page is asked where
/// the control is.
#[cfg(target_os = "linux")]
pub(super) fn menu_asked(
    plugin: String,
    instance_key: String,
    anchor: String,
    items: Vec<ipc::request::MenuItem>,
) {
    // The window the user last activated shows the menu; every window shows the copy.
    let Some((w, token)) = with_shell(|s| {
        s.next_menu = s.next_menu.wrapping_add(1);
        Some((s.focused_window()?, s.next_menu))
    }) else {
        return;
    };
    send_to_ui(
        w,
        &UiPluginMenu {
            kind: "plugin_menu",
            token,
            instance_key: &instance_key,
            anchor: &anchor,
        },
    );
    MENU.with(|m| {
        *m.borrow_mut() = Some(PendingMenu {
            token,
            plugin,
            instance_key,
            items,
        })
    });
}

/// The UI page found the control of plugin menu `token` at `anchor` (in its document,
/// or the top bar's): the menu opens there, headed by the plugin's name.
pub(super) fn open_menu_at(
    w: WindowId,
    token: u32,
    anchor: (i32, i32, i32, i32),
    top_bar: bool,
) -> Result<(), String> {
    let anchor = ui_area(anchor).map_err(|e| format!("cannot open a plugin menu: {e}"))?;
    let menu = MENU
        .with(|m| m.borrow_mut().take_if(|m| m.token == token))
        .ok_or_else(|| format!("plugin menu {token} is not waiting"))?;
    let name = LOADED
        .with(|l| l.borrow().get(&menu.plugin).map(|p| p.name.clone()))
        .unwrap_or_else(|| menu.plugin.clone());
    let view = with_shell(|s| {
        if top_bar {
            s.win(w).top_bar.clone().map(|v| View::from(&v))
        } else {
            s.win(w).ui_view.clone().map(|v| View::from(&v))
        }
    })
    .ok_or("cannot open a plugin menu: the interface is not ready")?;
    let built = plugin_menu(&name, &menu.items);
    show_menu(
        w,
        MenuSubject::Plugin {
            plugin: menu.plugin,
            instance_key: menu.instance_key,
        },
        built,
        menus::Context::Sidebar,
        Anchor {
            view,
            x: anchor.x,
            y: anchor.bottom(),
            opener: if top_bar { Opener::TopBar } else { Opener::Ui },
            keep_focus: false,
        },
    );
    Ok(())
}

/// A plugin menu as the browser draws menus: a disabled first row naming the plugin, a
/// separator, then the plugin's items (one submenu level).
fn plugin_menu(name: &str, items: &[ipc::request::MenuItem]) -> menus::Built {
    let mut built = menus::Built {
        items: Vec::new(),
        actions: Vec::new(),
    };
    built.items.push(menus::MenuItem::Action {
        id: 0,
        label: format!("From {name}"),
        shortcut: None,
        chord: None,
        icon: None,
        color: None,
        checked: None,
        radio: false,
        enabled: false,
    });
    built
        .actions
        .push((MenuAction::PluginItem, menus::Param::None));
    built.items.push(menus::MenuItem::Separator);
    fn add(built: &mut menus::Built, item: &ipc::request::MenuItem) -> menus::MenuItem {
        if let Some(sub) = &item.submenu {
            let items = sub.iter().map(|i| add(built, i)).collect();
            return menus::MenuItem::Submenu {
                label: item.title.as_str().to_string(),
                icon: None,
                color: None,
                items,
            };
        }
        let id = built.actions.len() as u32;
        built.actions.push((
            MenuAction::PluginItem,
            menus::Param::Text(item.key.to_string()),
        ));
        menus::MenuItem::Action {
            id,
            label: item.title.as_str().to_string(),
            shortcut: None,
            chord: None,
            icon: None,
            color: None,
            checked: item.checked,
            radio: false,
            enabled: item.disabled != Some(true),
        }
    }
    for item in items {
        let row = add(&mut built, item);
        built.items.push(row);
    }
    built
}

/// The user chose item `key` of the menu plugin `plugin` opened from copy
/// `instance_key`.
pub(super) fn menu_chosen(plugin: &str, instance_key: &str, key: &str) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    {
        let copy = PLACED
            .with(|p| {
                p.borrow()
                    .iter()
                    .find(|c| c.instance_key == instance_key)
                    .cloned()
            })
            .filter(|c| c.plugin == plugin)
            .ok_or("the menu's widget copy is gone")?;
        let place = ActionPlace::Menu {
            widget: WidgetId::new(copy.widget).map_err(|e| e.to_string())?,
            instance_key: InstanceKey::new(copy.instance_key).map_err(|e| e.to_string())?,
        };
        plugin_hosts::send(HostCommand::Action {
            plugin: plugin.to_string(),
            place,
            key: Key::new(key.to_string()).map_err(|e| e.to_string())?,
            value: ComponentValue::Press,
        });
        Ok(())
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (plugin, instance_key, key);
        Err(format!(
            "plugins are not supported on {}",
            std::env::consts::OS
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(key: &str, title: &str, disabled: Option<bool>) -> ipc::request::MenuItem {
        ipc::request::MenuItem {
            key: Key::new(key.to_string()).unwrap(),
            title: ipc::text::Text::new(title).unwrap(),
            icon: None,
            checked: None,
            disabled,
            submenu: None,
        }
    }

    #[test]
    fn a_plugin_menu_is_headed_by_the_plugins_name_which_cannot_be_chosen() {
        let built = plugin_menu(
            "Counter",
            &[item("reset", "Reset", None), item("off", "Off", Some(true))],
        );
        let labels: Vec<(String, bool)> = built
            .items
            .iter()
            .filter_map(|i| match i {
                menus::MenuItem::Action { label, enabled, .. } => Some((label.clone(), *enabled)),
                _ => None,
            })
            .collect();
        assert_eq!(
            labels,
            [
                ("From Counter".to_string(), false),
                ("Reset".to_string(), true),
                ("Off".to_string(), false)
            ]
        );
        assert!(matches!(built.items[1], menus::MenuItem::Separator));
        // Each row's id is its action's position; the header's runs nothing.
        assert_eq!(built.actions[1].1, menus::Param::Text("reset".into()));
        assert!(!menus::is_enabled(&built.items, 0));
    }

    #[test]
    fn instance_keys_are_sixteen_base64url_characters_and_differ() {
        let a = new_instance_key().unwrap();
        let b = new_instance_key().unwrap();
        assert_eq!(a.len(), 16);
        assert!(InstanceKey::new(a.clone()).is_ok());
        assert_ne!(a, b);
    }
}
