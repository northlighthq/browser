use super::grid::ROWS;
use super::*;

fn counter(start: u32) -> impl FnMut() -> u32 {
    let mut last = start;
    move || {
        last += 1;
        last
    }
}

fn widget(id: u32, kind: Kind, cell: Cell) -> Widget {
    Widget {
        id,
        kind,
        plugin: None,
        cell,
    }
}

fn plugin(id: u32, key: &str, cell: Cell) -> Widget {
    Widget {
        id,
        kind: Kind::Plugin,
        plugin: Some(key.to_string()),
        cell,
    }
}

fn board(widgets: Vec<Widget>) -> Board {
    Board {
        widgets,
        background: Background::Theme,
        density: Density::Comfortable,
        align: Align::Centre,
        rejected: Vec::new(),
    }
}

fn kinds(board: &Board) -> Vec<Kind> {
    board.widgets.iter().map(|w| w.kind).collect()
}

fn image(blur: u8, dim: u8) -> Background {
    Background::Image {
        file: format!("{}.jpg", "a".repeat(64)),
        blur,
        dim,
    }
}

#[test]
fn a_profile_from_before_gets_the_old_pages_board() {
    // No `landing` in the settings: what the page showed before it could be arranged,
    // over its photo.
    let landing: Landing = serde_json::from_str("{}").unwrap();
    assert_eq!(landing, Landing::default());
    let board = &landing.board;
    assert_eq!(
        kinds(board),
        vec![Kind::Clock, Kind::Search, Kind::Favourites, Kind::Stats]
    );
    assert_eq!(board.background, Background::Photo);
    assert_eq!(board.ids().collect::<Vec<_>>(), vec![1, 2, 3, 4]);
    assert_eq!(landing.motion, Motion::OnMains);
}

#[test]
fn every_preset_fits_the_grid_without_overlaps_within_each_kinds_limits() {
    for preset in [
        Preset::Classic,
        Preset::Minimal,
        Preset::Focus,
        Preset::Dashboard,
    ] {
        let board = Board::preset(preset, Background::Theme, &mut counter(0));
        let mut repaired = board.clone();
        repaired.repair();
        assert_eq!(repaired, board, "{preset:?} needed repairing");
        for w in &board.widgets {
            assert!(w.cell.fits(), "{preset:?}: {w:?}");
            assert_eq!(
                w.kind.limits().clamp(w.cell.w, w.cell.h),
                (w.cell.w, w.cell.h),
                "{preset:?}: {w:?}"
            );
        }
    }
    // The dashboard shows every built-in widget.
    let dashboard = Board::preset(Preset::Dashboard, Background::Theme, &mut counter(0));
    for kind in Kind::BUILT_IN {
        assert!(kinds(&dashboard).contains(&kind), "{kind:?}");
    }
}

#[test]
fn every_kinds_default_size_is_within_its_limits() {
    for kind in Kind::BUILT_IN.into_iter().chain([Kind::Plugin]) {
        let (w, h) = kind.default_size();
        assert_eq!(kind.limits().clamp(w, h), (w, h), "{kind:?}");
    }
}

#[test]
fn moving_a_widget_onto_another_pushes_it_down() {
    let mut b = board(vec![
        widget(1, Kind::Clock, Cell::new(0, 0, 6, 2)),
        widget(2, Kind::Notes, Cell::new(6, 0, 4, 4)),
    ]);
    assert_eq!(
        b.apply(Change::Move { id: 2, x: 0, y: 1 }, &mut counter(9)),
        Ok(vec![])
    );
    assert_eq!(b.widgets[1].cell, Cell::new(0, 1, 4, 4));
    assert_eq!(b.widgets[0].cell, Cell::new(0, 5, 6, 2));
    // Off the grid: refused, nothing changed.
    let before = b.clone();
    assert!(
        b.apply(Change::Move { id: 2, x: 9, y: 0 }, &mut counter(9))
            .is_err()
    );
    assert!(
        b.apply(Change::Move { id: 7, x: 0, y: 0 }, &mut counter(9))
            .is_err()
    );
    assert_eq!(b, before);
}

#[test]
fn resizing_keeps_to_the_kinds_limits_and_the_grid() {
    let mut b = board(vec![
        widget(1, Kind::Search, Cell::new(0, 0, 8, 1)),
        widget(2, Kind::Notes, Cell::new(0, 1, 4, 4)),
    ]);
    // Search is one row high.
    assert!(
        b.apply(Change::Resize { id: 1, w: 8, h: 2 }, &mut counter(9))
            .is_err()
    );
    assert!(
        b.apply(Change::Resize { id: 1, w: 3, h: 1 }, &mut counter(9))
            .is_err()
    );
    // Wider: fine; past the right edge: refused.
    assert!(
        b.apply(Change::Resize { id: 1, w: 12, h: 1 }, &mut counter(9))
            .is_ok()
    );
    b.apply(Change::Move { id: 2, x: 8, y: 1 }, &mut counter(9))
        .unwrap();
    assert!(
        b.apply(Change::Resize { id: 2, w: 5, h: 4 }, &mut counter(9))
            .is_err()
    );
    // Taller pushes what is below.
    let mut b = board(vec![
        widget(1, Kind::Notes, Cell::new(0, 0, 4, 2)),
        widget(2, Kind::Todo, Cell::new(0, 2, 4, 3)),
    ]);
    b.apply(Change::Resize { id: 1, w: 4, h: 6 }, &mut counter(9))
        .unwrap();
    assert_eq!(b.widgets[1].cell, Cell::new(0, 6, 4, 3));
}

#[test]
fn a_resize_that_pushes_a_widget_off_the_last_row_is_refused() {
    // Three widgets fill a column of the grid to its last row.
    let mut b = board(vec![
        widget(1, Kind::Notes, Cell::new(0, 0, 4, 6)),
        widget(2, Kind::Todo, Cell::new(0, 6, 4, 10)),
        widget(3, Kind::Todo, Cell::new(0, 16, 4, 8)),
    ]);
    let before = b.clone();
    assert_eq!(
        b.apply(Change::Resize { id: 1, w: 4, h: 7 }, &mut counter(9)),
        Err(grid::Refused::NoRoom.to_string())
    );
    assert_eq!(b, before);
}

#[test]
fn a_plugins_widget_keeps_its_copys_size_and_is_not_added_by_the_page() {
    let mut b = board(vec![plugin(1, "k1", Cell::new(0, 0, 6, 2))]);
    assert!(
        b.apply(Change::Resize { id: 1, w: 6, h: 4 }, &mut counter(9))
            .is_err()
    );
    assert!(
        b.apply(
            Change::Add {
                kind: Kind::Plugin,
                at: None
            },
            &mut counter(9)
        )
        .is_err()
    );
    // Removing it hands its key to the shell, which removes the copy.
    assert_eq!(
        b.apply(Change::Remove { id: 1 }, &mut counter(9)),
        Ok(vec!["k1".to_string()])
    );
    assert!(b.widgets.is_empty());
}

#[test]
fn widgets_are_added_where_there_is_room_and_once_for_their_kind() {
    let mut b = board(vec![widget(1, Kind::Clock, Cell::new(0, 0, 12, 2))]);
    b.apply(
        Change::Add {
            kind: Kind::Notes,
            at: None,
        },
        &mut counter(9),
    )
    .unwrap();
    assert_eq!(b.widgets[1], widget(10, Kind::Notes, Cell::new(0, 2, 4, 4)));
    // A second clock says nothing more.
    assert!(
        b.apply(
            Change::Add {
                kind: Kind::Clock,
                at: None
            },
            &mut counter(10)
        )
        .is_err()
    );
    // A second notes widget is fine; put at the top, it pushes the others down.
    b.apply(
        Change::Add {
            kind: Kind::Notes,
            at: Some((0, 0)),
        },
        &mut counter(10),
    )
    .unwrap();
    assert_eq!(b.widgets[2].cell, Cell::new(0, 0, 4, 4));
    assert_eq!(b.widgets[0].cell, Cell::new(0, 4, 12, 2));
    assert_eq!(b.widgets[1].cell, Cell::new(0, 6, 4, 4));
}

#[test]
fn a_full_board_refuses_more_widgets() {
    let widgets = (0..MAX_WIDGETS as u32)
        .map(|i| {
            widget(
                i + 1,
                Kind::Notes,
                Cell::new((i % 6) as u8 * 2, (i / 6) as u8 * 2, 2, 2),
            )
        })
        .collect();
    let mut b = board(widgets);
    let before = b.clone();
    assert!(
        b.apply(
            Change::Add {
                kind: Kind::Todo,
                at: None
            },
            &mut counter(99)
        )
        .is_err()
    );
    assert_eq!(b, before);
    // A board with no free place refuses too.
    let mut full = board(vec![widget(1, Kind::Notes, Cell::new(0, 0, 12, 10))]);
    full.widgets[0].cell = Cell::new(0, 0, 12, ROWS);
    assert!(
        full.apply(
            Change::Add {
                kind: Kind::Todo,
                at: None
            },
            &mut counter(99)
        )
        .is_err()
    );
}

#[test]
fn a_preset_keeps_notes_lists_plugins_and_the_boards_look() {
    let mut b = board(vec![
        widget(4, Kind::Notes, Cell::new(0, 0, 4, 4)),
        widget(5, Kind::Todo, Cell::new(4, 0, 4, 4)),
        widget(6, Kind::Clock, Cell::new(8, 0, 4, 2)),
        plugin(7, "k1", Cell::new(0, 4, 6, 2)),
    ]);
    b.background = Background::Animated {
        style: Animation::Drift,
    };
    b.density = Density::Spacious;
    b.align = Align::Top;
    assert_eq!(
        b.apply(
            Change::Preset {
                preset: Preset::Focus
            },
            &mut counter(20)
        ),
        Ok(vec![])
    );
    let id_of = |kind| b.widgets.iter().find(|w| w.kind == kind).unwrap().id;
    assert_eq!(id_of(Kind::Notes), 4);
    assert_eq!(id_of(Kind::Todo), 5);
    // The clock is the preset's, with a new id.
    assert!(id_of(Kind::Clock) > 20);
    let copy = b.widgets.iter().find(|w| w.kind == Kind::Plugin).unwrap();
    assert_eq!((copy.id, copy.cell.w, copy.cell.h), (7, 6, 2));
    assert!(b.widgets.iter().all(|w| w.cell.fits()));
    assert_eq!(
        (b.background.clone(), b.density, b.align),
        (
            Background::Animated {
                style: Animation::Drift
            },
            Density::Spacious,
            Align::Top
        )
    );
    let mut repaired = b.clone();
    repaired.repair();
    assert_eq!(repaired, b);
}

#[test]
fn the_page_can_only_adjust_the_image_the_board_shows() {
    let mut b = board(vec![]);
    // A new image comes through the file chooser, never from the page.
    assert!(
        b.apply(
            Change::Background {
                background: image(0, 0)
            },
            &mut counter(0)
        )
        .is_err()
    );
    b.background = image(0, 0);
    b.apply(
        Change::Background {
            background: image(12, 30),
        },
        &mut counter(0),
    )
    .unwrap();
    assert_eq!(b.background, image(12, 30));
    for bad in [image(MAX_BLUR + 1, 0), image(0, MAX_DIM + 1)] {
        assert!(
            b.apply(Change::Background { background: bad }, &mut counter(0))
                .is_err()
        );
    }
    b.apply(
        Change::Background {
            background: Background::Gradient {
                style: Gradient::Mist,
            },
        },
        &mut counter(0),
    )
    .unwrap();
    assert_eq!(b.image(), None);
}

#[test]
fn image_names_are_a_hash_and_a_known_extension_only() {
    let hash = "0123456789abcdef".repeat(4);
    assert_eq!(image_file(&format!("{hash}.png")), Some(image::Format::Png));
    assert_eq!(
        image_file(&format!("{hash}.webp")),
        Some(image::Format::Webp)
    );
    for bad in [
        format!("../{hash}.png"),
        format!("{}.png", hash.to_uppercase()),
        format!("{}.png", &hash[1..]),
        format!("{hash}0.png"),
        format!("{hash}.svg"),
        format!("{hash}.png.png"),
        format!("{hash}/x.png"),
        hash.to_string(),
        ".png".to_string(),
        String::new(),
    ] {
        assert_eq!(image_file(&bad), None, "{bad}");
    }
}

#[test]
fn a_board_from_the_profile_drops_bad_widgets_alone() {
    let json = serde_json::json!({
        "widgets": [
            {"id": 1, "kind": "clock", "cell": {"x": 0, "y": 0, "w": 6, "h": 2}},
            {"id": 2, "kind": "weather", "cell": {"x": 0, "y": 2, "w": 2, "h": 2}},
            {"id": 3, "kind": "notes", "cell": {"x": 0, "y": 0, "w": 4, "h": 4}, "extra": 1},
            // Overlaps the clock: pushed below it.
            {"id": 4, "kind": "todo", "cell": {"x": 2, "y": 1, "w": 4, "h": 4}},
            // Same id twice, a second clock, a plugin key on a built-in widget.
            {"id": 4, "kind": "notes", "cell": {"x": 8, "y": 0, "w": 4, "h": 4}},
            {"id": 5, "kind": "clock", "cell": {"x": 8, "y": 8, "w": 4, "h": 2}},
            {"id": 6, "kind": "notes", "plugin": "k", "cell": {"x": 8, "y": 8, "w": 4, "h": 2}},
            {"id": 7, "kind": "plugin", "cell": {"x": 8, "y": 8, "w": 3, "h": 2}},
            // Too large for its kind: clamped.
            {"id": 8, "kind": "search", "cell": {"x": 0, "y": 12, "w": 12, "h": 5}},
        ],
        "background": {"kind": "image", "file": "../../etc/passwd", "blur": 0, "dim": 0},
        "density": "roomy",
        "align": "top",
    });
    let b: Board = serde_json::from_value(json).unwrap();
    assert_eq!(b.ids().collect::<Vec<_>>(), vec![1, 4, 8]);
    assert_eq!(b.widgets[1].cell, Cell::new(2, 2, 4, 4));
    assert_eq!(b.widgets[2].cell, Cell::new(0, 12, 12, 1));
    assert_eq!(b.background, Background::Theme);
    assert_eq!(b.density, Density::Comfortable);
    assert_eq!(b.align, Align::Top);
    // Each drop is a warning: two unreadable widgets, four broken rules, the
    // background and the density.
    assert_eq!(b.rejected.len(), 8, "{:#?}", b.rejected);
    // An unknown field of the board itself is an error, as for every setting.
    assert!(serde_json::from_str::<Board>(r#"{"widgets":[],"colour":"red"}"#).is_err());
}

#[test]
fn a_board_round_trips_in_its_written_shape() {
    let mut b = board(vec![
        widget(1, Kind::Clock, Cell::new(0, 0, 6, 2)),
        plugin(2, "k1", Cell::new(6, 0, 3, 2)),
    ]);
    b.background = image(4, 20);
    let json = serde_json::to_value(&b).unwrap();
    // Written by hand from the format: the plugin key only where there is one.
    let expected = serde_json::json!({
        "widgets": [
            {"id": 1, "kind": "clock", "cell": {"x": 0, "y": 0, "w": 6, "h": 2}},
            {"id": 2, "kind": "plugin", "plugin": "k1", "cell": {"x": 6, "y": 0, "w": 3, "h": 2}},
        ],
        "background": {"kind": "image", "file": format!("{}.jpg", "a".repeat(64)), "blur": 4, "dim": 20},
        "density": "comfortable",
        "align": "centre",
    });
    assert_eq!(json, expected);
    assert_eq!(serde_json::from_value::<Board>(json).unwrap(), b);
}

#[test]
fn plugin_widgets_follow_their_copies() {
    let mut b = board(vec![
        plugin(1, "gone", Cell::new(0, 0, 3, 2)),
        plugin(2, "grown", Cell::new(0, 2, 3, 2)),
        widget(3, Kind::Notes, Cell::new(0, 4, 4, 4)),
    ]);
    let copies = vec![("grown".to_string(), (6, 4))];
    assert!(b.reconcile(&copies));
    assert_eq!(b.ids().collect::<Vec<_>>(), vec![2, 3]);
    assert_eq!(b.widgets[0].cell, Cell::new(0, 2, 6, 4));
    // The notes below were pushed down.
    assert_eq!(b.widgets[1].cell, Cell::new(0, 6, 4, 4));
    assert!(!b.reconcile(&copies));
}

#[test]
fn a_workspaces_own_board_is_a_copy_with_new_ids_and_no_plugins() {
    let mut shared = board(vec![
        widget(1, Kind::Notes, Cell::new(0, 0, 4, 4)),
        plugin(2, "k1", Cell::new(4, 0, 3, 2)),
    ]);
    shared.background = Background::Photo;
    let (own, pairs) = shared.copied(&mut counter(10));
    assert_eq!(pairs, vec![(1, 11)]);
    assert_eq!(own.ids().collect::<Vec<_>>(), vec![11]);
    assert_eq!(own.background, Background::Photo);
    assert_eq!(next_id([&shared, &own]), 12);
}

#[test]
fn each_workspace_shows_its_own_board_or_else_the_shared_one() {
    let shared = Board::default();
    let own = board(vec![widget(9, Kind::Todo, Cell::new(0, 0, 4, 5))]);
    assert_eq!(board_for(&shared, None), &shared);
    assert_eq!(board_for(&shared, Some(&own)), &own);
    // Kept with the workspace: a workspace without a board writes nothing for it.
    assert_eq!(next_id(std::iter::empty::<&Board>()), 1);
}

#[test]
fn private_tabs_and_containers_get_a_quiet_board_without_the_users_image() {
    let mut b = Board::preset(Preset::Dashboard, image(10, 10), &mut counter(0));
    b.density = Density::Compact;
    let quiet = b.quiet();
    assert_eq!(kinds(&quiet), vec![Kind::Clock, Kind::Search]);
    assert_eq!(quiet.image(), None);
    assert_eq!(quiet.density, Density::Compact);
    b.background = Background::Animated {
        style: Animation::Tide,
    };
    assert_eq!(b.quiet().background, b.background);
}

#[test]
fn settings_of_an_unknown_format_start_over_with_a_warning() {
    let landing: Landing =
        serde_json::from_str(r#"{"version":7,"board":{"widgets":[]},"motion":"never"}"#).unwrap();
    let (landing, rejected) = landing.sanitized();
    assert_eq!(landing, Landing::default());
    assert_eq!(rejected.len(), 1);
    let kept: Landing =
        serde_json::from_str(r#"{"version":1,"board":{"widgets":[]},"motion":"never"}"#).unwrap();
    let (kept, rejected) = kept.sanitized();
    assert_eq!(kept.motion, Motion::Never);
    assert!(kept.board.widgets.is_empty());
    assert!(rejected.is_empty());
}

#[test]
fn changes_from_the_page_are_read_strictly() {
    let ok: Change = serde_json::from_str(r#"{"op":"move","id":3,"x":1,"y":2}"#).unwrap();
    assert_eq!(ok, Change::Move { id: 3, x: 1, y: 2 });
    for bad in [
        r#"{"op":"move","id":3,"x":1,"y":2,"w":4}"#,
        r#"{"op":"move","id":3,"x":-1,"y":2}"#,
        r#"{"op":"move","id":3,"x":300,"y":2}"#,
        r#"{"op":"delete_everything"}"#,
        r#"{"op":"add","kind":"iframe"}"#,
        r#"{"op":"background","background":{"kind":"url","url":"https://x"}}"#,
    ] {
        assert!(serde_json::from_str::<Change>(bad).is_err(), "{bad}");
    }
}
