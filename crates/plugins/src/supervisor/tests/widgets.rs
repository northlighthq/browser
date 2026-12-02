//! Logic widgets' trees, the modal, menus and gesture tokens.

use super::*;
use crate::supervisor::widgets::{ActionPlace, GESTURE_LIFETIME, MAX_UPDATES_PER_SECOND};
use ipc::delivery::{ComponentValue, ModalClosed, SizeClass, WidgetEvent};
use ipc::names::{InstanceKey, Key, Placement, Token, WidgetId};
use ipc::request::{MenuAnchor, ModalSize};
use serde_json::{Value, json};

fn copy(key: &str) -> PlacedWidget {
    PlacedWidget {
        widget: WidgetId::new("counter".to_string()).unwrap(),
        instance_key: InstanceKey::new(key.to_string()).unwrap(),
        placement: Placement::new("sidebar.top".to_string()).unwrap(),
        size: SizeClass::Small,
    }
}

fn tree(count: &str) -> Value {
    json!({ "kind": "stack", "direction": "column", "gap": "small", "children": [
        { "kind": "text", "text": count, "tone": "neutral", "size": "body" },
        { "kind": "button", "key": "inc", "label": "+1", "tone": "accent" }
    ]})
}

fn key(k: &str) -> Key {
    Key::new(k.to_string()).unwrap()
}

/// Tokens counted up, so a test knows the next one.
fn counting_tokens(w: &mut World) {
    let mut n = 0u64;
    w.sup.set_token_source(Box::new(move || {
        n += 1;
        Token::new(format!("{n:0>24}")).map_err(|e| e.to_string())
    }));
}

/// `plugin` with one placed copy `k1` of `counter`, loaded to draw it.
fn placed_and_loaded(w: &mut World, plugin: &str) -> (HostId, InstanceId) {
    let out = w.sup.set_placements(plugin, vec![copy("k1")], w.now);
    w.run(out);
    (w.sup.host_of(plugin).unwrap(), w.instance_of(plugin))
}

/// As `placed_and_loaded`, with tree("0") drawn in the copy.
fn drawn(w: &mut World, plugin: &str) -> (HostId, InstanceId) {
    let at = placed_and_loaded(w, plugin);
    render(w, plugin, tree("0"));
    at
}

fn request(w: &mut World, plugin: &str, request: PluginRequest) -> Vec<Action> {
    let host = w.sup.host_of(plugin).unwrap();
    let instance = w.instance_of(plugin);
    w.msg(
        host,
        HostMessage::Request {
            instance,
            call: 1,
            request,
            attachment: None,
        },
    )
}

fn render(w: &mut World, plugin: &str, tree: Value) -> Vec<Action> {
    request(
        w,
        plugin,
        PluginRequest::WidgetRender {
            widget: WidgetId::new("counter".to_string()).unwrap(),
            instance_key: None,
            tree: Json::new(tree).unwrap(),
        },
    )
}

fn patch(w: &mut World, plugin: &str, patch: Value) -> Vec<Action> {
    request(
        w,
        plugin,
        PluginRequest::WidgetPatch {
            widget: WidgetId::new("counter".to_string()).unwrap(),
            instance_key: None,
            patch: Json::new(patch).unwrap(),
        },
    )
}

fn error(actions: &[Action]) -> Option<ErrorCode> {
    match reply(actions) {
        Some(CallResult::Err(e)) => Some(e.code),
        _ => None,
    }
}

fn trees(actions: &[Action]) -> Vec<Value> {
    actions
        .iter()
        .filter_map(|a| match a {
            Action::Tree { tree, .. } => Some(serde_json::to_value(&**tree).unwrap()),
            _ => None,
        })
        .collect()
}

fn deliveries(actions: &[Action]) -> Vec<Delivery> {
    actions
        .iter()
        .filter_map(|a| match a {
            Action::Send {
                message: BrowserMessage::Deliver { delivery, .. },
                ..
            } => Some(delivery.clone()),
            _ => None,
        })
        .collect()
}

/// The gesture token of the last `component_action` among `actions`.
fn gesture(actions: &[Action]) -> Token {
    deliveries(actions)
        .into_iter()
        .rev()
        .find_map(|d| match d {
            Delivery::ComponentAction { gesture, .. } => Some(gesture),
            _ => None,
        })
        .unwrap()
}

fn click(w: &mut World, plugin: &str) -> Vec<Action> {
    let place = ActionPlace::Widget {
        widget: WidgetId::new("counter".to_string()).unwrap(),
        instance_key: InstanceKey::new("k1".to_string()).unwrap(),
    };
    let out = w
        .sup
        .action(plugin, place, key("inc"), ComponentValue::Press, w.now);
    w.run(out)
}

fn open_modal(w: &mut World, plugin: &str, modal: &str, gesture: Token) -> Vec<Action> {
    request(
        w,
        plugin,
        PluginRequest::ModalOpen {
            modal: key(modal),
            tree: Json::new(tree("in a modal")).unwrap(),
            size: ModalSize::Small,
            gesture,
        },
    )
}

#[test]
fn the_start_of_a_plugin_lists_its_placed_copies() {
    let mut w = World::new();
    placed_and_loaded(&mut w, A);
    let start = w
        .log
        .iter()
        .find_map(|a| match a {
            Action::Send {
                message: BrowserMessage::Load { start, .. },
                ..
            } => Some(start.clone()),
            _ => None,
        })
        .unwrap();
    assert_eq!(start.widgets.to_vec(), [copy("k1")]);
}

#[test]
fn placing_a_copy_of_an_unloaded_plugin_loads_it_to_draw_the_copy() {
    let mut w = World::new();
    let out = w.sup.set_placements(A, vec![copy("k1")], w.now);
    let out = w.run(out);
    let reason = out.iter().find_map(|a| match a {
        Action::Send {
            message: BrowserMessage::Load { start, .. },
            ..
        } => Some(start.reason),
        _ => None,
    });
    assert_eq!(reason, Some(WakeReason::Widget));
}

#[test]
fn copies_of_widgets_without_logic_are_not_the_plugins_to_draw() {
    let mut w = World::new();
    let mut declarative = copy("k1");
    declarative.widget = WidgetId::new("clock".to_string()).unwrap();
    let out = w.sup.set_placements(A, vec![declarative], w.now);
    assert!(w.run(out).is_empty());
}

#[test]
fn a_valid_tree_is_drawn_and_a_valid_patch_changes_it() {
    let mut w = World::new();
    placed_and_loaded(&mut w, A);
    let out = render(&mut w, A, tree("0"));
    assert_eq!(reply(&out), Some(CallResult::Ok(Response::Done {})));
    assert_eq!(trees(&out), [tree("0")]);
    let out = patch(
        &mut w,
        A,
        json!([{ "op": "replace", "path": "/children/0/text", "value": "1" }]),
    );
    assert_eq!(reply(&out), Some(CallResult::Ok(Response::Done {})));
    assert_eq!(trees(&out), [tree("1")]);
    assert_eq!(w.sup.tree(A, "counter", "k1"), Some(&tree("1")));
}

#[test]
fn a_refused_patch_keeps_the_last_tree_and_tells_the_plugin_and_the_developer() {
    let mut w = World::new();
    placed_and_loaded(&mut w, A);
    render(&mut w, A, tree("0"));
    let refused = [
        // Right-to-left override: text that could disguise itself.
        json!([{ "op": "replace", "path": "/children/0/text", "value": "1\u{202e}" }]),
        // A node kind outside the vocabulary.
        json!([{ "op": "add", "path": "/children/-", "value": { "kind": "script" } }]),
        // A second control with the same key.
        json!([{ "op": "add", "path": "/children/-",
                 "value": { "kind": "button", "key": "inc", "label": "x", "tone": "neutral" } }]),
        // A path that is not there.
        json!([{ "op": "replace", "path": "/children/9/text", "value": "1" }]),
        // A good operation followed by a bad one: nothing of it applies.
        json!([{ "op": "replace", "path": "/children/0/text", "value": "5" },
               { "op": "remove", "path": "" }]),
    ];
    for bad in refused {
        let out = patch(&mut w, A, bad.clone());
        assert_eq!(error(&out), Some(ErrorCode::Invalid), "{bad}");
        assert!(trees(&out).is_empty(), "{bad}");
        assert!(
            out.iter().any(|a| matches!(
                a,
                Action::Report { severity: Severity::Warning, text, .. }
                    if text.contains("the last tree stays")
            )),
            "{bad}"
        );
        assert_eq!(w.sup.tree(A, "counter", "k1"), Some(&tree("0")), "{bad}");
    }
    // A whole tree that is refused changes nothing either.
    let out = render(&mut w, A, json!({ "kind": "text", "text": 5 }));
    assert_eq!(error(&out), Some(ErrorCode::Invalid));
    assert_eq!(w.sup.tree(A, "counter", "k1"), Some(&tree("0")));
}

#[test]
fn a_patch_needs_a_tree_and_trees_need_a_placed_logic_widget() {
    let mut w = World::new();
    placed_and_loaded(&mut w, A);
    let out = patch(
        &mut w,
        A,
        json!([{ "op": "replace", "path": "/children/0/text", "value": "1" }]),
    );
    assert_eq!(error(&out), Some(ErrorCode::Invalid));
    let out = request(
        &mut w,
        A,
        PluginRequest::WidgetRender {
            widget: WidgetId::new("other".to_string()).unwrap(),
            instance_key: None,
            tree: Json::new(tree("0")).unwrap(),
        },
    );
    assert_eq!(error(&out), Some(ErrorCode::NotFound));
    let out = request(
        &mut w,
        A,
        PluginRequest::WidgetRender {
            widget: WidgetId::new("counter".to_string()).unwrap(),
            instance_key: Some(InstanceKey::new("k2".to_string()).unwrap()),
            tree: Json::new(tree("0")).unwrap(),
        },
    );
    assert_eq!(error(&out), Some(ErrorCode::NotFound));
    assert!(trees(&w.log).is_empty());
}

#[test]
fn more_than_fifty_updates_within_a_second_are_refused() {
    let mut w = World::new();
    placed_and_loaded(&mut w, A);
    for i in 0..MAX_UPDATES_PER_SECOND {
        let out = render(&mut w, A, tree(&i.to_string()));
        assert_eq!(error(&out), None, "update {i}");
    }
    let out = render(&mut w, A, tree("late"));
    assert_eq!(error(&out), Some(ErrorCode::RateLimited));
    assert!(trees(&out).is_empty());
    w.now += Duration::from_secs(1);
    let out = render(&mut w, A, tree("next second"));
    assert_eq!(error(&out), None);
}

#[test]
fn removing_a_copy_drops_its_tree_and_tells_the_plugin() {
    let mut w = World::new();
    placed_and_loaded(&mut w, A);
    render(&mut w, A, tree("0"));
    let out = w.sup.set_placements(A, Vec::new(), w.now);
    let out = w.run(out);
    assert!(deliveries(&out).iter().any(|d| matches!(
        d,
        Delivery::Widget {
            event: WidgetEvent::Removed {},
            ..
        }
    )));
    assert_eq!(w.sup.tree(A, "counter", "k1"), None);
}

#[test]
fn a_new_copy_of_a_loaded_plugin_is_announced_with_its_size() {
    let mut w = World::new();
    placed_and_loaded(&mut w, A);
    let out = w.sup.set_placements(A, vec![copy("k1"), copy("k2")], w.now);
    let events: Vec<(String, WidgetEvent)> = deliveries(&w.run(out))
        .into_iter()
        .filter_map(|d| match d {
            Delivery::Widget {
                instance_key,
                event,
                ..
            } => Some((instance_key.to_string(), event)),
            _ => None,
        })
        .collect();
    assert_eq!(
        events,
        [
            ("k2".to_string(), WidgetEvent::Placed {}),
            (
                "k2".to_string(),
                WidgetEvent::Resized {
                    size: SizeClass::Small
                }
            ),
        ]
    );
}

#[test]
fn a_control_used_while_unloaded_reaches_the_plugin_once_it_has_loaded() {
    let mut w = World::new();
    counting_tokens(&mut w);
    placed_and_loaded(&mut w, A);
    render(&mut w, A, tree("0"));
    // Idle: the plugin is unloaded and its copy keeps its tree.
    w.advance(Duration::from_secs(120));
    assert_eq!(w.sup.host_of(A), None);
    assert_eq!(w.sup.tree(A, "counter", "k1"), Some(&tree("0")));
    w.auto = false;
    let out = click(&mut w, A);
    assert!(
        deliveries(&out).is_empty(),
        "nothing goes out before the load"
    );
    // The idle host is still there: the load goes to it, and the host confirms it.
    assert!(spawns(&out).is_empty());
    w.auto = true;
    let host = w.sup.host_of(A).unwrap();
    let instance = w.instance_of(A);
    let out = w.msg(host, HostMessage::Loaded { instance });
    let reasons: Vec<WakeReason> = w
        .log
        .iter()
        .filter_map(|a| match a {
            Action::Send {
                message: BrowserMessage::Load { start, .. },
                ..
            } => Some(start.reason),
            _ => None,
        })
        .collect();
    assert_eq!(reasons.last(), Some(&WakeReason::ComponentAction));
    assert!(deliveries(&out).iter().any(|d| matches!(
        d,
        Delivery::ComponentAction { key, value: ComponentValue::Press, .. }
            if key.as_str() == "inc"
    )));
}

#[test]
fn a_gesture_token_opens_one_modal_once_and_only_in_time() {
    let mut w = World::new();
    counting_tokens(&mut w);
    drawn(&mut w, A);
    let token = gesture(&click(&mut w, A));
    let out = open_modal(&mut w, A, "m", token.clone());
    assert_eq!(reply(&out), Some(CallResult::Ok(Response::Done {})));
    assert!(out.iter().any(|a| matches!(
        a,
        Action::Modal(ModalAction::Open { plugin, modal, .. }) if plugin == A && modal == "m"
    )));
    // Used once.
    let out = open_modal(&mut w, A, "m2", token);
    assert_eq!(error(&out), Some(ErrorCode::Denied));
    // Too old.
    let token = gesture(&click(&mut w, A));
    w.now += GESTURE_LIFETIME + Duration::from_millis(1);
    let out = open_modal(&mut w, A, "m2", token);
    assert_eq!(error(&out), Some(ErrorCode::Denied));
    // Never handed out.
    let out = open_modal(&mut w, A, "m2", Token::new("9".repeat(24)).unwrap());
    assert_eq!(error(&out), Some(ErrorCode::Denied));
}

#[test]
fn a_gesture_token_of_another_plugin_opens_nothing() {
    let mut w = World::new();
    counting_tokens(&mut w);
    drawn(&mut w, A);
    drawn(&mut w, B);
    let token = gesture(&click(&mut w, A));
    let out = open_modal(&mut w, B, "m", token.clone());
    assert_eq!(error(&out), Some(ErrorCode::Denied));
    // B's attempt did not use it up.
    let out = open_modal(&mut w, A, "m", token);
    assert_eq!(reply(&out), Some(CallResult::Ok(Response::Done {})));
}

#[test]
fn another_plugins_modal_blocks_a_new_one_and_an_own_one_is_replaced() {
    let mut w = World::new();
    counting_tokens(&mut w);
    drawn(&mut w, A);
    drawn(&mut w, B);
    let token = gesture(&click(&mut w, A));
    open_modal(&mut w, A, "first", token);
    let token = gesture(&click(&mut w, B));
    let out = open_modal(&mut w, B, "m", token);
    assert_eq!(error(&out), Some(ErrorCode::Conflict));
    let token = gesture(&click(&mut w, A));
    let out = open_modal(&mut w, A, "second", token);
    assert!(deliveries(&out).iter().any(|d| matches!(
        d,
        Delivery::ModalClosed { modal, reason: ModalClosed::Replaced } if modal.as_str() == "first"
    )));
    assert!(out.iter().any(|a| matches!(
        a,
        Action::Modal(ModalAction::Open { modal, .. }) if modal == "second"
    )));
}

#[test]
fn a_modal_the_user_closes_is_reported_and_its_updates_are_refused() {
    let mut w = World::new();
    counting_tokens(&mut w);
    drawn(&mut w, A);
    let token = gesture(&click(&mut w, A));
    open_modal(&mut w, A, "m", token);
    let update = |w: &mut World| {
        request(
            w,
            A,
            PluginRequest::ModalUpdate {
                modal: key("m"),
                tree: Json::new(tree("2")).unwrap(),
            },
        )
    };
    let out = update(&mut w);
    assert!(
        out.iter()
            .any(|a| matches!(a, Action::Modal(ModalAction::Update { .. })))
    );
    let out = w.sup.modal_closed(A, "m", w.now);
    let out = w.run(out);
    assert!(deliveries(&out).iter().any(|d| matches!(
        d,
        Delivery::ModalClosed {
            reason: ModalClosed::Dismissed,
            ..
        }
    )));
    assert_eq!(error(&update(&mut w)), Some(ErrorCode::NotFound));
}

#[test]
fn a_plugin_that_crashes_takes_its_modal_down() {
    let mut w = World::new();
    counting_tokens(&mut w);
    let (host, _) = drawn(&mut w, A);
    let token = gesture(&click(&mut w, A));
    open_modal(&mut w, A, "m", token);
    let out = w.exit(host, Exit::Signal(9));
    assert!(out.iter().any(|a| matches!(
        a,
        Action::Modal(ModalAction::Close { plugin, modal }) if plugin == A && modal == "m"
    )));
}

#[test]
fn a_menu_opens_only_from_a_control_the_copy_shows() {
    let mut w = World::new();
    counting_tokens(&mut w);
    placed_and_loaded(&mut w, A);
    render(&mut w, A, tree("0"));
    let item = MenuItem {
        key: key("reset"),
        title: ipc::text::Text::new("Reset").unwrap(),
        icon: None,
        checked: None,
        disabled: None,
        submenu: None,
    };
    let menu = |w: &mut World, anchor: &str, gesture: Token| {
        request(
            w,
            A,
            PluginRequest::MenuOpen {
                anchor: MenuAnchor {
                    widget: WidgetId::new("counter".to_string()).unwrap(),
                    instance_key: None,
                    key: key(anchor),
                },
                items: List::new(vec![item.clone()]).unwrap(),
                gesture,
            },
        )
    };
    let token = gesture(&click(&mut w, A));
    let out = menu(&mut w, "elsewhere", token.clone());
    assert_eq!(error(&out), Some(ErrorCode::NotFound));
    let out = menu(&mut w, "inc", token);
    assert_eq!(reply(&out), Some(CallResult::Ok(Response::Done {})));
    assert!(out.iter().any(|a| matches!(
        a,
        Action::Menu { anchor, instance_key, items, .. }
            if anchor == "inc" && instance_key == "k1" && items.len() == 1
    )));
}

#[test]
fn without_a_source_of_tokens_a_control_fails_visibly() {
    let mut w = World::new();
    drawn(&mut w, A);
    let out = click(&mut w, A);
    assert!(deliveries(&out).is_empty());
    assert!(out.iter().any(|a| matches!(
        a,
        Action::Report { severity: Severity::Error, text, .. } if text.contains("gesture tokens")
    )));
}

#[test]
fn a_control_the_interface_no_longer_shows_reaches_nothing() {
    let mut w = World::new();
    counting_tokens(&mut w);
    drawn(&mut w, A);
    // A key the copy does not show.
    let place = ActionPlace::Widget {
        widget: WidgetId::new("counter".to_string()).unwrap(),
        instance_key: InstanceKey::new("k1".to_string()).unwrap(),
    };
    let out = w
        .sup
        .action(A, place, key("reset"), ComponentValue::Press, w.now);
    assert!(deliveries(&w.run(out)).is_empty());
    // A copy that was removed.
    let out = w.sup.set_placements(A, Vec::new(), w.now);
    w.run(out);
    assert!(deliveries(&click(&mut w, A)).is_empty());
    // A modal that is not open.
    let out = w.sup.action(
        A,
        ActionPlace::Modal(key("m")),
        key("inc"),
        ComponentValue::Press,
        w.now,
    );
    assert!(deliveries(&w.run(out)).is_empty());
}

#[test]
fn a_refusal_never_repeats_the_plugins_text() {
    let mut w = World::new();
    placed_and_loaded(&mut w, A);
    let out = render(&mut w, A, json!({ "kind": "x\u{202e}evil" }));
    let Some(CallResult::Err(e)) = reply(&out) else {
        panic!("not refused");
    };
    assert!(!e.detail.as_str().contains("evil"), "{}", e.detail.as_str());
    for action in &out {
        if let Action::Report { text, .. } = action {
            assert!(!text.contains("evil"), "{text}");
        }
    }
}

#[test]
fn a_menu_choice_reaches_the_plugin_once_and_only_for_its_items() {
    let mut w = World::new();
    counting_tokens(&mut w);
    drawn(&mut w, A);
    let item = MenuItem {
        key: key("reset"),
        title: ipc::text::Text::new("Reset").unwrap(),
        icon: None,
        checked: None,
        disabled: None,
        submenu: None,
    };
    let token = gesture(&click(&mut w, A));
    request(
        &mut w,
        A,
        PluginRequest::MenuOpen {
            anchor: MenuAnchor {
                widget: WidgetId::new("counter".to_string()).unwrap(),
                instance_key: None,
                key: key("inc"),
            },
            items: List::new(vec![item]).unwrap(),
            gesture: token,
        },
    );
    let choose = |w: &mut World, item: &str| {
        let place = ActionPlace::Menu {
            widget: WidgetId::new("counter".to_string()).unwrap(),
            instance_key: InstanceKey::new("k1".to_string()).unwrap(),
        };
        let out = w
            .sup
            .action(A, place, key(item), ComponentValue::Press, w.now);
        w.run(out)
    };
    let chosen = |out: &[Action]| {
        deliveries(out).iter().any(|d| {
            matches!(
                d,
                Delivery::ComponentAction { key, modal: None, .. } if key.as_str() == "reset"
            )
        })
    };
    assert!(deliveries(&choose(&mut w, "other")).is_empty());
    let out = choose(&mut w, "reset");
    assert!(chosen(&out), "{out:?}");
    assert!(!chosen(&choose(&mut w, "reset")));
}
