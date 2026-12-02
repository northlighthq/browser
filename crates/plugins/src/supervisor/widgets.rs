//! What the supervisor does with a plugin's interface: the trees of its logic widgets,
//! its modal and menus, and the controls the user uses in them
//! (`docs/plugins/components.md`, sections 1.2 and 6; `docs/plugins/widgets.md`).
//!
//! Every tree a plugin sends, whole or as a patch, is checked here before anything
//! draws it: a patch is applied to a copy of the last accepted tree, the result is read
//! as a `WidgetNode` and validated whole. A refused update is answered 400 and changes
//! nothing; the plugin's SDK then sends its next tree whole. A control used in the
//! interface reaches the plugin with a fresh gesture token, which is the only way to open
//! a modal or a menu: within [`GESTURE_LIFETIME`], once.

use super::*;
use crate::layout::{self, WidgetNode};
use ipc::delivery::{ComponentValue, ModalClosed, WidgetEvent};
use ipc::names::{InstanceKey, Key, Token, WidgetId};
use ipc::request::{MenuAnchor, ModalSize};
use serde_json::Value;
use std::collections::HashSet;

/// How long a gesture token opens a modal or a menu.
pub const GESTURE_LIFETIME: Duration = Duration::from_secs(2);
/// Gesture tokens kept per plugin; older ones are forgotten.
const MAX_GESTURES: usize = 16;
/// Widget trees, patches and modal updates per plugin per second (widgets, section 7).
pub const MAX_UPDATES_PER_SECOND: usize = 50;

/// Makes gesture tokens: at least 128 random bits each, base64url. Fails when the
/// system has no randomness to give.
pub type TokenSource = Box<dyn FnMut() -> Result<Token, String> + Send>;

/// What happens to the plugin modal on screen.
#[derive(Debug, Clone, PartialEq)]
pub enum ModalAction {
    Open {
        plugin: String,
        modal: String,
        size: ModalSize,
        tree: Arc<WidgetNode>,
    },
    Update {
        plugin: String,
        modal: String,
        tree: Arc<WidgetNode>,
    },
    Close {
        plugin: String,
        modal: String,
    },
}

/// Where a control the user used is: a placed copy of a widget, the plugin's modal, or
/// the menu the plugin opened from a copy (the key is the chosen item's).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActionPlace {
    Widget {
        widget: WidgetId,
        instance_key: InstanceKey,
    },
    Modal(Key),
    Menu {
        widget: WidgetId,
        instance_key: InstanceKey,
    },
}

/// A tree the browser accepted: as JSON, which patches apply to, and the keys of its
/// controls, the only keys a use of a control in it may name.
#[derive(Debug, Clone)]
pub(super) struct Drawn {
    json: Value,
    controls: HashSet<String>,
}

/// A tree, or a patch of the last one.
enum Update<'a> {
    Tree(&'a Value),
    Patch(&'a Value),
}

impl Supervisor {
    /// The placed copies of the plugin's logic widgets now. A loaded instance is told
    /// what changed (`widget` deliveries: `resized` carries a new copy's size, so its
    /// SDK renders it); trees of removed copies are dropped; and an unloaded plugin
    /// with a copy that has no tree is loaded to render it.
    pub fn set_placements(
        &mut self,
        plugin: &str,
        placed: Vec<PlacedWidget>,
        now: Instant,
    ) -> Vec<Action> {
        let mut out = Vec::new();
        let Some(p) = self.plugins.get_mut(plugin) else {
            return out;
        };
        let placed: Vec<PlacedWidget> = placed
            .into_iter()
            .filter(|c| p.spec.logic_widgets.contains(c.widget.as_str()))
            .collect();
        let old = std::mem::replace(&mut p.placed, placed);
        let same = |a: &PlacedWidget, b: &PlacedWidget| {
            a.widget == b.widget && a.instance_key == b.instance_key
        };
        let mut deliveries = Vec::new();
        let event = |c: &PlacedWidget, event| Delivery::Widget {
            widget: c.widget.clone(),
            instance_key: c.instance_key.clone(),
            event,
        };
        for gone in old.iter().filter(|o| !p.placed.iter().any(|n| same(o, n))) {
            p.trees
                .remove(&(gone.widget.to_string(), gone.instance_key.to_string()));
            deliveries.push(event(gone, WidgetEvent::Removed {}));
        }
        for copy in &p.placed {
            match old.iter().find(|o| same(o, copy)) {
                None => {
                    deliveries.push(event(copy, WidgetEvent::Placed {}));
                    deliveries.push(event(copy, WidgetEvent::Resized { size: copy.size }));
                }
                Some(o) if o.size != copy.size => {
                    deliveries.push(event(copy, WidgetEvent::Resized { size: copy.size }));
                }
                Some(_) => {}
            }
        }
        match p.run {
            Run::Loaded { .. } => {
                for delivery in deliveries {
                    self.send_delivery(plugin, delivery, now, &mut out);
                }
            }
            // `start` already went out with the copies placed then.
            Run::Loading { .. } => p.pending.extend(deliveries),
            Run::Unloaded => {
                let missing = p.placed.iter().any(|c| {
                    !p.trees
                        .contains_key(&(c.widget.to_string(), c.instance_key.to_string()))
                });
                if missing {
                    self.wake(plugin, WakeReason::Widget, now, &mut out);
                }
            }
        }
        out
    }

    /// The user used control `key` in the plugin's interface. The plugin gets a
    /// `component_action` with a new gesture token, loaded first when it is not.
    pub fn action(
        &mut self,
        plugin: &str,
        place: ActionPlace,
        key: Key,
        value: ComponentValue,
        now: Instant,
    ) -> Vec<Action> {
        let mut out = Vec::new();
        let shown = match &place {
            ActionPlace::Widget {
                widget,
                instance_key,
            } => self.plugins.get(plugin).is_some_and(|p| {
                p.placed
                    .iter()
                    .any(|c| c.widget == *widget && c.instance_key == *instance_key)
                    && p.trees
                        .get(&(widget.to_string(), instance_key.to_string()))
                        .is_some_and(|d| d.controls.contains(key.as_str()))
            }),
            ActionPlace::Modal(modal) => {
                self.modal
                    .as_ref()
                    .is_some_and(|(p, m)| p == plugin && m == modal.as_str())
                    && self.modal_controls.contains(key.as_str())
            }
            // A menu's choice is taken once.
            ActionPlace::Menu {
                widget,
                instance_key,
            } => self
                .menu
                .take_if(|(p, w, i, keys)| {
                    p == plugin
                        && w == widget.as_str()
                        && i == instance_key.as_str()
                        && keys.contains(key.as_str())
                })
                .is_some(),
        };
        if !shown {
            out.push(report(
                Some(plugin),
                Severity::Warning,
                "a control's use was dropped: the plugin's interface no longer shows it".into(),
            ));
            return out;
        }
        let token = match self.tokens.as_mut().map(|mint| mint()) {
            Some(Ok(token)) => token,
            Some(Err(e)) => {
                out.push(report(
                    Some(plugin),
                    Severity::Error,
                    format!("cannot hand it a control's use: no gesture token: {e}"),
                ));
                return out;
            }
            None => {
                out.push(report(
                    Some(plugin),
                    Severity::Error,
                    "cannot hand it a control's use: the browser has no source of gesture tokens"
                        .into(),
                ));
                return out;
            }
        };
        let Some(p) = self.plugins.get_mut(plugin) else {
            return out;
        };
        if p.disabled.is_some() {
            return out;
        }
        p.gestures.push_back((token.as_str().to_string(), now));
        while p.gestures.len() > MAX_GESTURES {
            p.gestures.pop_front();
        }
        let (widget, instance_key, modal) = match place {
            ActionPlace::Widget {
                widget,
                instance_key,
            } => (Some(widget), Some(instance_key), None),
            ActionPlace::Modal(modal) => (None, None, Some(modal)),
            ActionPlace::Menu {
                widget,
                instance_key,
            } => (Some(widget), Some(instance_key), None),
        };
        let delivery = Delivery::ComponentAction {
            widget,
            instance_key,
            modal,
            key,
            value,
            clipboard: None,
            gesture: token,
        };
        self.send_delivery_waking(plugin, delivery, WakeReason::ComponentAction, now, &mut out);
        out
    }

    /// The user closed the plugin's modal (Escape, its close button, a click outside it,
    /// a tab switch), or the browser took it down for something that takes precedence.
    pub fn modal_closed(&mut self, plugin: &str, modal: &str, now: Instant) -> Vec<Action> {
        let mut out = Vec::new();
        if self
            .modal
            .take_if(|(p, m)| p == plugin && m == modal)
            .is_none()
        {
            return out;
        }
        if let Ok(modal) = Key::new(modal.to_string()) {
            let delivery = Delivery::ModalClosed {
                modal,
                reason: ModalClosed::Dismissed,
            };
            self.send_delivery(plugin, delivery, now, &mut out);
        }
        out
    }

    /// The last tree the browser accepted for a placed copy, as JSON.
    pub fn tree(&self, plugin: &str, widget: &str, instance_key: &str) -> Option<&Value> {
        self.plugins
            .get(plugin)?
            .trees
            .get(&(widget.to_string(), instance_key.to_string()))
            .map(|d| &d.json)
    }

    /// Carries out a granted request other than `ack`.
    pub(super) fn carry_out(
        &mut self,
        plugin: &str,
        request: PluginRequest,
        now: Instant,
        out: &mut Vec<Action>,
    ) -> CallResult {
        let result = match request {
            PluginRequest::WidgetRender {
                widget,
                instance_key,
                tree,
            } => self.update(
                plugin,
                &widget,
                instance_key.as_ref(),
                Update::Tree(tree.value()),
                now,
                out,
            ),
            PluginRequest::WidgetPatch {
                widget,
                instance_key,
                patch,
            } => self.update(
                plugin,
                &widget,
                instance_key.as_ref(),
                Update::Patch(patch.value()),
                now,
                out,
            ),
            PluginRequest::ModalOpen {
                modal,
                tree,
                size,
                gesture,
            } => self.open_modal(plugin, &modal, tree.value(), size, &gesture, now, out),
            PluginRequest::ModalUpdate { modal, tree } => {
                self.update_modal(plugin, &modal, tree.value(), now, out)
            }
            PluginRequest::ModalClose { modal } => self.close_modal(plugin, &modal, now, out),
            PluginRequest::MenuOpen {
                anchor,
                items,
                gesture,
            } => self.open_menu(plugin, &anchor, items.to_vec(), &gesture, now, out),
            other => Err(broker::not_available(&other)),
        };
        match result {
            Ok(()) => CallResult::Ok(Response::Done {}),
            Err(e) => CallResult::Err(e),
        }
    }

    fn update(
        &mut self,
        plugin: &str,
        widget: &WidgetId,
        instance_key: Option<&InstanceKey>,
        update: Update,
        now: Instant,
        out: &mut Vec<Action>,
    ) -> Result<(), ipc::request::Error> {
        self.count_update(plugin, now)?;
        let p = self.plugins.get_mut(plugin).ok_or_else(gone)?;
        if !p.spec.logic_widgets.contains(widget.as_str()) {
            return Err(broker::error(
                ErrorCode::NotFound,
                "the plugin has no logic widget of that id",
            ));
        }
        let copies: Vec<(String, String)> = p
            .placed
            .iter()
            .filter(|c| c.widget == *widget && instance_key.is_none_or(|k| c.instance_key == *k))
            .map(|c| (c.widget.to_string(), c.instance_key.to_string()))
            .collect();
        if copies.is_empty() {
            return Err(broker::error(
                ErrorCode::NotFound,
                "no placed copy of the widget has that key",
            ));
        }
        // Every copy's new tree first; nothing is kept unless all are valid.
        let mut accepted = Vec::new();
        for copy in &copies {
            let next = match update {
                Update::Tree(tree) => tree.clone(),
                Update::Patch(patch) => {
                    let last = p.trees.get(copy).ok_or_else(|| {
                        broker::error(
                            ErrorCode::Invalid,
                            "the copy has no tree to patch; send it whole",
                        )
                    })?;
                    crate::patch::apply(&last.json, patch).map_err(|e| {
                        refused(plugin, copy, &format!("the patch does not apply: {e}"), out)
                    })?
                }
            };
            let (node, controls) = checked(&next).map_err(|e| refused(plugin, copy, &e, out))?;
            accepted.push((copy.clone(), next, node, controls));
        }
        for ((widget, instance_key), json, node, controls) in accepted {
            p.trees.insert(
                (widget.clone(), instance_key.clone()),
                Drawn { json, controls },
            );
            out.push(Action::Tree {
                plugin: plugin.to_string(),
                widget,
                instance_key,
                tree: node,
            });
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn open_modal(
        &mut self,
        plugin: &str,
        modal: &Key,
        tree: &Value,
        size: ModalSize,
        gesture: &Token,
        now: Instant,
        out: &mut Vec<Action>,
    ) -> Result<(), ipc::request::Error> {
        if let Some((other, _)) = &self.modal
            && other != plugin
        {
            return Err(broker::error(
                ErrorCode::Conflict,
                "another plugin's modal is on screen",
            ));
        }
        self.use_gesture(plugin, gesture, now)?;
        let (node, controls) = checked(tree)
            .map_err(|e| broker::error(ErrorCode::Invalid, &format!("modal tree refused: {e}")))?;
        if let Some((_, old)) = self.modal.take()
            && let Ok(old) = Key::new(old)
        {
            let delivery = Delivery::ModalClosed {
                modal: old,
                reason: ModalClosed::Replaced,
            };
            self.send_delivery(plugin, delivery, now, out);
        }
        self.modal = Some((plugin.to_string(), modal.to_string()));
        self.modal_controls = controls;
        out.push(Action::Modal(ModalAction::Open {
            plugin: plugin.to_string(),
            modal: modal.to_string(),
            size,
            tree: node,
        }));
        Ok(())
    }

    fn update_modal(
        &mut self,
        plugin: &str,
        modal: &Key,
        tree: &Value,
        now: Instant,
        out: &mut Vec<Action>,
    ) -> Result<(), ipc::request::Error> {
        self.own_modal(plugin, modal)?;
        self.count_update(plugin, now)?;
        let (node, controls) = checked(tree)
            .map_err(|e| broker::error(ErrorCode::Invalid, &format!("modal tree refused: {e}")))?;
        self.modal_controls = controls;
        out.push(Action::Modal(ModalAction::Update {
            plugin: plugin.to_string(),
            modal: modal.to_string(),
            tree: node,
        }));
        Ok(())
    }

    fn close_modal(
        &mut self,
        plugin: &str,
        modal: &Key,
        now: Instant,
        out: &mut Vec<Action>,
    ) -> Result<(), ipc::request::Error> {
        self.own_modal(plugin, modal)?;
        self.modal = None;
        out.push(Action::Modal(ModalAction::Close {
            plugin: plugin.to_string(),
            modal: modal.to_string(),
        }));
        let delivery = Delivery::ModalClosed {
            modal: modal.clone(),
            reason: ModalClosed::Action,
        };
        self.send_delivery(plugin, delivery, now, out);
        Ok(())
    }

    fn open_menu(
        &mut self,
        plugin: &str,
        anchor: &MenuAnchor,
        items: Vec<MenuItem>,
        gesture: &Token,
        now: Instant,
        out: &mut Vec<Action>,
    ) -> Result<(), ipc::request::Error> {
        let p = self.plugins.get(plugin).ok_or_else(gone)?;
        let copies: Vec<&PlacedWidget> = p
            .placed
            .iter()
            .filter(|c| {
                c.widget == anchor.widget
                    && anchor
                        .instance_key
                        .as_ref()
                        .is_none_or(|k| c.instance_key == *k)
            })
            .collect();
        let [copy] = copies[..] else {
            return Err(broker::error(
                ErrorCode::NotFound,
                "the anchor names no single placed copy of the widget",
            ));
        };
        let shown = p
            .trees
            .get(&(copy.widget.to_string(), copy.instance_key.to_string()))
            .is_some_and(|d| d.controls.contains(anchor.key.as_str()));
        if !shown {
            return Err(broker::error(
                ErrorCode::NotFound,
                "the anchor is not a control the copy shows",
            ));
        }
        let (widget, instance_key) = (copy.widget.to_string(), copy.instance_key.to_string());
        self.use_gesture(plugin, gesture, now)?;
        let mut keys = HashSet::new();
        for item in &items {
            keys.insert(item.key.to_string());
            for sub in item.submenu.iter().flat_map(|s| s.iter()) {
                keys.insert(sub.key.to_string());
            }
        }
        self.menu = Some((
            plugin.to_string(),
            widget.clone(),
            instance_key.clone(),
            keys,
        ));
        out.push(Action::Menu {
            plugin: plugin.to_string(),
            widget,
            instance_key,
            anchor: anchor.key.to_string(),
            items,
        });
        Ok(())
    }

    fn own_modal(&self, plugin: &str, modal: &Key) -> Result<(), ipc::request::Error> {
        match &self.modal {
            Some((p, m)) if p == plugin && m == modal.as_str() => Ok(()),
            _ => Err(broker::error(
                ErrorCode::NotFound,
                "the plugin shows no modal of that key",
            )),
        }
    }

    /// Takes a gesture token the plugin was given within [`GESTURE_LIFETIME`]; it is
    /// used up. A token of another plugin, an old one or one used before is refused.
    fn use_gesture(
        &mut self,
        plugin: &str,
        gesture: &Token,
        now: Instant,
    ) -> Result<(), ipc::request::Error> {
        let p = self.plugins.get_mut(plugin).ok_or_else(gone)?;
        let found = p
            .gestures
            .iter()
            .position(|(t, _)| t == gesture.as_str())
            .and_then(|i| p.gestures.remove(i));
        match found {
            Some((_, at)) if now.duration_since(at) <= GESTURE_LIFETIME => Ok(()),
            _ => Err(broker::error(
                ErrorCode::Denied,
                "needs a gesture on the plugin's own interface within 2 s, used once",
            )),
        }
    }

    fn count_update(&mut self, plugin: &str, now: Instant) -> Result<(), ipc::request::Error> {
        let p = self.plugins.get_mut(plugin).ok_or_else(gone)?;
        while p
            .updates
            .front()
            .is_some_and(|at| now.duration_since(*at) >= Duration::from_secs(1))
        {
            p.updates.pop_front();
        }
        if p.updates.len() >= MAX_UPDATES_PER_SECOND {
            return Err(broker::error(
                ErrorCode::RateLimited,
                "more than 50 interface updates within a second",
            ));
        }
        p.updates.push_back(now);
        Ok(())
    }

    /// Hands a delivery to the loaded instance; while it loads, keeps it for after.
    fn send_delivery(
        &mut self,
        plugin: &str,
        delivery: Delivery,
        now: Instant,
        out: &mut Vec<Action>,
    ) {
        let Some(p) = self.plugins.get_mut(plugin) else {
            return;
        };
        match &mut p.run {
            Run::Loaded {
                instance,
                host,
                last_active,
            } => {
                *last_active = now;
                out.push(Action::Send {
                    host: *host,
                    message: BrowserMessage::Deliver {
                        instance: *instance,
                        delivery,
                        attachment: None,
                    },
                    attachment: None,
                });
            }
            Run::Loading { .. } => p.pending.push(delivery),
            Run::Unloaded => {}
        }
    }

    /// As `send_delivery`, loading the plugin first when it is not loaded.
    fn send_delivery_waking(
        &mut self,
        plugin: &str,
        delivery: Delivery,
        reason: WakeReason,
        now: Instant,
        out: &mut Vec<Action>,
    ) {
        let unloaded = self
            .plugins
            .get(plugin)
            .is_some_and(|p| matches!(p.run, Run::Unloaded));
        if unloaded && !self.wake(plugin, reason, now, out) {
            out.push(report(
                Some(plugin),
                Severity::Warning,
                "cannot be loaded now; the use of its control is dropped".into(),
            ));
            return;
        }
        self.send_delivery(plugin, delivery, now, out);
    }

    /// Hands the instance that just loaded what waited for it.
    pub(super) fn deliver_pending(&mut self, plugin: &str, out: &mut Vec<Action>) {
        let Some(p) = self.plugins.get_mut(plugin) else {
            return;
        };
        let Run::Loaded { instance, host, .. } = p.run else {
            return;
        };
        for delivery in std::mem::take(&mut p.pending) {
            out.push(Action::Send {
                host,
                message: BrowserMessage::Deliver {
                    instance,
                    delivery,
                    attachment: None,
                },
                attachment: None,
            });
        }
    }
}

/// A tree as JSON, read and validated, and the keys of its controls. The error never
/// repeats text of the tree: the JSON reader's own messages quote what it could not
/// read, and the answer and the log line would carry the plugin's text.
fn checked(tree: &Value) -> Result<(Arc<WidgetNode>, HashSet<String>), String> {
    let node: WidgetNode = serde_json::from_value(tree.clone())
        .map_err(|_| "not a tree of the component vocabulary".to_string())?;
    let controls = layout::validate(&node).map_err(|e| e.to_string())?;
    Ok((Arc::new(node), controls))
}

/// The answer to a refused tree, with a line for the developer: the plugin keeps
/// showing its last tree.
fn refused(
    plugin: &str,
    (widget, instance_key): &(String, String),
    why: &str,
    out: &mut Vec<Action>,
) -> ipc::request::Error {
    out.push(report(
        Some(plugin),
        Severity::Warning,
        format!("widget {widget} copy {instance_key}: update refused, the last tree stays: {why}"),
    ));
    broker::error(ErrorCode::Invalid, &format!("tree refused: {why}"))
}

fn gone() -> ipc::request::Error {
    broker::error(ErrorCode::NotFound, "the plugin is gone")
}
