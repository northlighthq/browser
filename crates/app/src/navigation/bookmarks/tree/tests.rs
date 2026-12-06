use super::*;
use crate::navigation::bookmarks::Rule;

fn folder(id: &str, parent: Option<&str>, order: &str) -> Folder {
    Folder {
        id: id.to_string(),
        name: id.to_string(),
        parent: parent.map(str::to_string),
        order: order.to_string(),
        ..Folder::default()
    }
}

fn mark(url: &str, folder: Option<&str>, order: &str) -> Bookmark {
    Bookmark {
        url: url.to_string(),
        title: url.to_string(),
        folder: folder.map(str::to_string),
        order: order.to_string(),
        ..Bookmark::default()
    }
}

/// Folder ids of the tests: `f` and 16 digits, the last ones naming them.
fn id(n: u8) -> String {
    format!("f{n:016x}")
}

fn ids(nodes: &[Node]) -> Vec<String> {
    nodes
        .iter()
        .map(|n| match n {
            Node::Bookmark(u) | Node::Folder(u) => u.clone(),
        })
        .collect()
}

/// A chain of `n` folders, each inside the one before.
fn chain(n: u8) -> Vec<Folder> {
    (1..=n)
        .map(|i| folder(&id(i), (i > 1).then(|| id(i - 1)).as_deref(), "i"))
        .collect()
}

fn parent(folders: &[Folder], n: u8) -> Option<String> {
    folders
        .iter()
        .find(|f| f.id == id(n))
        .unwrap()
        .parent
        .clone()
}

#[test]
fn children_are_ordered_by_key_then_identity_with_folders_and_bookmarks_mixed() {
    let folders = vec![folder(&id(1), None, "m")];
    let marks = vec![
        mark("https://b.test/", None, "a"),
        mark("https://a.test/", None, "m"),
        mark("https://c.test/", None, "z"),
        mark("https://in.test/", Some(&id(1)), "i"),
    ];
    // At the same key `f…` sorts before `https…`, by identity.
    assert_eq!(
        ids(&children(&marks, &folders, None)),
        [
            "https://b.test/".to_string(),
            id(1),
            "https://a.test/".to_string(),
            "https://c.test/".to_string()
        ]
    );
    assert_eq!(
        ids(&children(&marks, &folders, Some(&id(1)))),
        ["https://in.test/"]
    );
}

#[test]
fn moving_into_itself_or_a_folder_inside_it_is_refused() {
    let mut folders = chain(3);
    let mut marks = Vec::new();
    for target in [1, 2, 3] {
        let moved = move_nodes(
            &mut marks,
            &mut folders,
            &[Node::Folder(id(1))],
            Some(&id(target)),
            None,
        );
        assert!(moved.is_err(), "into {target}");
    }
    // Nothing moved.
    assert_eq!(folders, chain(3));
}

#[test]
fn moving_deeper_than_the_limit_is_refused_and_up_to_it_allowed() {
    // A chain as deep as allowed, and a folder with one folder inside.
    let mut folders = chain(MAX_DEPTH as u8);
    folders.push(folder(&id(100), None, "a"));
    folders.push(folder(&id(101), Some(&id(100)), "a"));
    let mut marks = Vec::new();
    let deepest = id(MAX_DEPTH as u8);
    let second_deepest = id(MAX_DEPTH as u8 - 1);
    // Two levels into the deepest folder would make it MAX_DEPTH + 2 deep.
    assert!(
        move_nodes(
            &mut marks,
            &mut folders,
            &[Node::Folder(id(100))],
            Some(&deepest),
            None
        )
        .is_err()
    );
    // Into the one above: exactly MAX_DEPTH + 1 at the bottom, still too deep.
    assert!(
        move_nodes(
            &mut marks,
            &mut folders,
            &[Node::Folder(id(100))],
            Some(&second_deepest),
            None
        )
        .is_err()
    );
    // The inner folder alone fits into the one above the deepest.
    move_nodes(
        &mut marks,
        &mut folders,
        &[Node::Folder(id(101))],
        Some(&second_deepest),
        None,
    )
    .unwrap();
    assert_eq!(depth(&folders, &id(101)), MAX_DEPTH);
}

#[test]
fn a_smart_folder_or_a_missing_one_cannot_be_moved_into() {
    let mut smart = folder(&id(1), None, "a");
    smart.rule = Some(Rule {
        tag: Some("t".to_string()),
        site: None,
    });
    let mut folders = vec![smart, folder(&id(2), None, "b")];
    let mut marks = vec![mark("https://a.test/", None, "c")];
    let node = Node::Bookmark("https://a.test/".to_string());
    assert!(
        move_nodes(
            &mut marks,
            &mut folders,
            std::slice::from_ref(&node),
            Some(&id(1)),
            None
        )
        .is_err()
    );
    assert!(
        move_nodes(
            &mut marks,
            &mut folders,
            std::slice::from_ref(&node),
            Some(&id(9)),
            None
        )
        .is_err()
    );
    assert!(
        move_nodes(
            &mut marks,
            &mut folders,
            &[Node::Bookmark("https://none.test/".to_string())],
            None,
            None
        )
        .is_err()
    );
}

#[test]
fn a_move_changes_the_moved_items_alone_and_lands_before_the_given_item() {
    let mut folders = vec![folder(&id(1), None, "a")];
    let mut marks: Vec<Bookmark> = ["b", "c", "d", "e"]
        .iter()
        .map(|k| mark(&format!("https://{k}.test/"), None, k))
        .collect();
    let before = marks.clone();
    let e = Node::Bookmark("https://e.test/".to_string());
    let c = Node::Bookmark("https://c.test/".to_string());
    move_nodes(
        &mut marks,
        &mut folders,
        std::slice::from_ref(&e),
        None,
        Some(&c),
    )
    .unwrap();
    assert_eq!(
        ids(&children(&marks, &folders, None)),
        [
            id(1),
            "https://b.test/".into(),
            "https://e.test/".into(),
            "https://c.test/".into(),
            "https://d.test/".into()
        ]
    );
    // Only the moved bookmark's key changed.
    for (old, new) in before.iter().zip(&marks) {
        assert_eq!(
            old.order == new.order,
            old.url != "https://e.test/",
            "{}",
            old.url
        );
    }
}

#[test]
fn several_items_move_together_in_their_order_into_a_folder() {
    let mut folders = vec![folder(&id(1), None, "a")];
    let mut marks = vec![
        mark("https://x.test/", Some(&id(1)), "i"),
        mark("https://b.test/", None, "b"),
        mark("https://c.test/", None, "c"),
    ];
    let nodes = [
        Node::Bookmark("https://c.test/".into()),
        Node::Bookmark("https://b.test/".into()),
    ];
    move_nodes(&mut marks, &mut folders, &nodes, Some(&id(1)), None).unwrap();
    assert_eq!(
        ids(&children(&marks, &folders, Some(&id(1)))),
        ["https://x.test/", "https://c.test/", "https://b.test/"]
    );
    assert_eq!(ids(&children(&marks, &folders, None)), [id(1)]);
}

#[test]
fn a_folder_without_room_between_keys_gets_fresh_keys_in_the_same_order() {
    let mut folders = Vec::new();
    // Keys with no room between them: "a" and "a" followed by the longest key below "b".
    let full = format!("a{}", "z".repeat(order::MAX_KEY_LEN - 1));
    let mut marks = vec![
        mark("https://a.test/", None, "a"),
        mark("https://b.test/", None, &full),
        mark("https://c.test/", None, "c"),
    ];
    let c = Node::Bookmark("https://c.test/".into());
    let b = Node::Bookmark("https://b.test/".into());
    move_nodes(
        &mut marks,
        &mut folders,
        std::slice::from_ref(&c),
        None,
        Some(&b),
    )
    .unwrap();
    assert_eq!(
        ids(&children(&marks, &folders, None)),
        ["https://a.test/", "https://c.test/", "https://b.test/"]
    );
    assert!(marks.iter().all(|m| order::valid(&m.order)));
}

#[test]
fn the_subtree_of_a_folder_holds_its_folders_and_their_bookmarks() {
    let mut folders = chain(3);
    folders.push(folder(&id(9), None, "z"));
    let marks = vec![
        mark("https://1.test/", Some(&id(1)), "a"),
        mark("https://3.test/", Some(&id(3)), "a"),
        mark("https://9.test/", Some(&id(9)), "a"),
        mark("https://top.test/", None, "a"),
    ];
    let (inside, held) = subtree(&marks, &folders, &id(2));
    assert_eq!(inside, [id(2), id(3)]);
    assert_eq!(held, ["https://3.test/"]);
}

// The merge rules of ADR 0068: what two devices' records merged field by field can
// make, and the one tree every device repairs it to.

#[test]
fn a_cycle_from_two_devices_moving_folders_into_each_other_is_broken_at_the_smallest_id() {
    // Device one moved 1 into 2, device two moved 2 into 1; both moves survived.
    let mut folders = vec![
        folder(&id(2), Some(&id(1)), "a"),
        folder(&id(1), Some(&id(2)), "a"),
    ];
    let mut marks = vec![mark("https://in.test/", Some(&id(2)), "a")];
    let warnings = repair(&mut marks, &mut folders);
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert_eq!(parent(&folders, 1), None);
    assert_eq!(parent(&folders, 2), Some(id(1)));
    // Listed in the other order, the same tree: every device agrees.
    let mut swapped = vec![
        folder(&id(1), Some(&id(2)), "a"),
        folder(&id(2), Some(&id(1)), "a"),
    ];
    repair(&mut [], &mut swapped);
    assert_eq!(parent(&swapped, 1), None);
    assert_eq!(parent(&swapped, 2), Some(id(1)));
}

#[test]
fn a_longer_cycle_and_a_folder_that_is_its_own_parent_are_broken() {
    let mut folders = vec![
        folder(&id(3), Some(&id(1)), "a"),
        folder(&id(1), Some(&id(2)), "a"),
        folder(&id(2), Some(&id(3)), "a"),
        folder(&id(7), Some(&id(7)), "a"),
    ];
    repair(&mut [], &mut folders);
    assert_eq!(parent(&folders, 1), None);
    assert_eq!(parent(&folders, 7), None);
    for f in &folders {
        assert!(depth(&folders, &f.id) <= 3);
    }
}

#[test]
fn bookmarks_moved_into_a_folder_another_device_deleted_go_to_the_top() {
    let mut folders = vec![folder(&id(1), None, "a")];
    let mut marks = vec![
        mark("https://kept.test/", Some(&id(1)), "a"),
        mark("https://orphan.test/", Some(&id(5)), "a"),
    ];
    folders.push(folder(&id(6), Some(&id(5)), "b"));
    let warnings = repair(&mut marks, &mut folders);
    assert!(!warnings.is_empty());
    assert_eq!(marks[0].folder, Some(id(1)));
    assert_eq!(marks[1].folder, None);
    assert_eq!(parent(&folders, 6), None);
}

#[test]
fn a_merge_that_nests_too_deep_moves_the_shallowest_folder_past_the_limit_to_the_top() {
    // Two chains of five, one moved under the other on another device: ten deep.
    let mut folders = chain(5);
    for i in 6..=10u8 {
        folders.push(folder(&id(i), Some(&id(i - 1)), "i"));
    }
    repair(&mut [], &mut folders);
    assert_eq!(parent(&folders, (MAX_DEPTH + 1) as u8), None);
    assert!(folders.iter().all(|f| depth(&folders, &f.id) <= MAX_DEPTH));
}

#[test]
fn bookmarks_in_a_smart_folder_go_to_the_top() {
    let mut smart = folder(&id(1), None, "a");
    smart.rule = Some(Rule {
        tag: Some("t".into()),
        site: None,
    });
    let mut folders = vec![smart, folder(&id(2), Some(&id(1)), "a")];
    let mut marks = vec![mark("https://a.test/", Some(&id(1)), "a")];
    repair(&mut marks, &mut folders);
    assert_eq!(marks[0].folder, None);
    assert_eq!(parent(&folders, 2), None);
}

#[test]
fn folders_past_the_limit_are_dropped_and_their_bookmarks_kept_at_the_top() {
    let mut folders: Vec<Folder> = (0..=MAX_FOLDERS)
        .map(|i| folder(&format!("f{i:016x}"), None, "i"))
        .collect();
    let last = folders.last().unwrap().id.clone();
    let mut marks = vec![mark("https://a.test/", Some(&last), "a")];
    repair(&mut marks, &mut folders);
    assert_eq!(folders.len(), MAX_FOLDERS);
    assert_eq!(marks[0].folder, None);
}

#[test]
fn a_repaired_tree_is_left_alone_by_another_repair() {
    let mut folders = vec![
        folder(&id(2), Some(&id(1)), ""),
        folder(&id(1), Some(&id(2)), "zz0"),
    ];
    let mut marks = vec![mark("https://a.test/", Some(&id(9)), "")];
    repair(&mut marks, &mut folders);
    let (once_marks, once_folders) = (marks.clone(), folders.clone());
    assert!(repair(&mut marks, &mut folders).is_empty());
    assert_eq!((marks, folders), (once_marks, once_folders));
}

#[test]
fn key_for_new_is_before_the_first_or_after_the_last() {
    let mut marks = vec![mark("https://a.test/", None, "m")];
    let first = key_for_new(&mut marks, &mut [], None, false);
    let last = key_for_new(&mut marks, &mut [], None, true);
    assert!(first.as_str() < "m" && "m" < last.as_str());
}
