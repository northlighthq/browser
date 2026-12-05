//! The session's format, what is kept and how it comes back, its files and the thread
//! that writes them, with hostile and damaged input.

use super::files::{self, RestoreMode};
use super::writer::{Message, Status, Writer};
use super::*;
use std::path::{Path, PathBuf};
use vault::{MemoryStore, OsRandom, Password, UnlockedKeyring, Vault};

/// A throwaway profile directory, removed on drop.
struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Scratch {
        let dir = std::env::temp_dir().join(format!(
            "saved-session-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        Scratch(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn tab(workspace: usize, url: &str) -> SavedTab {
    SavedTab {
        workspace,
        container: None,
        url: url.into(),
        title: String::new(),
        pinned: false,
        group: None,
        window: 0,
    }
}

/// A session saved before windows were kept: its tabs are those of one window.
fn sample() -> SavedSession {
    SavedSession {
        saved_at: 1_744_155_648,
        workspaces: vec!["Main".into(), "Work".into()],
        groups: vec![SavedGroup {
            workspace: 1,
            name: "Docs".into(),
            color: Color::Green,
            collapsed: true,
        }],
        tabs: vec![
            SavedTab {
                pinned: true,
                title: "Mail".into(),
                ..tab(0, "https://mail.test/")
            },
            SavedTab {
                group: Some(0),
                container: Some(7),
                title: "Spec \u{e9}".into(),
                ..tab(1, "https://docs.test/a")
            },
        ],
        active: Some(1),
        windows: Vec::new(),
    }
}

/// `sample()` in two windows: the first placed, the second with its bounds not kept.
fn sample_windows() -> SavedSession {
    let mut s = sample();
    s.tabs[1].window = 1;
    s.windows = vec![
        SavedWindow {
            bounds: Some((10, 20, 1280, 800)),
            workspace: Some(0),
            active: Some(0),
        },
        SavedWindow {
            bounds: None,
            workspace: Some(1),
            active: Some(1),
        },
    ];
    s
}

/// Pads a plaintext as the format says.
fn padded(mut b: Vec<u8>) -> Vec<u8> {
    let padding = BUCKET - b.len() - 4;
    b.extend((padding as u32).to_le_bytes());
    b.resize(BUCKET, 0);
    b
}

/// The plaintext of `sample()` in format version 1, written byte by byte from the format
/// description in the module documentation.
fn golden_plain_v1() -> Vec<u8> {
    padded(golden_body(1))
}

/// Where the window section starts in `golden_plain()`.
fn window_section() -> usize {
    golden_body(2).len()
}

/// The plaintext of `sample_windows()`, written byte by byte from the format description
/// in the module documentation.
fn golden_plain() -> Vec<u8> {
    let mut b = golden_body(2);
    b.extend([2, 0]); // two windows
    b.extend([
        1, 10, 0, 0, 0, 20, 0, 0, 0, 0x00, 0x05, 0, 0, 0x20, 0x03, 0, 0,
    ]); // 10, 20, 1280 x 800
    b.extend([0, 0, 0, 0]); // workspace 0, shows tab 0
    b.extend([0; 17]); // bounds not kept
    b.extend([1, 0, 1, 0]); // workspace 1, shows tab 1
    b.extend([0, 1]); // the tabs' windows
    padded(b)
}

/// What every version has, up to the shown tab.
fn golden_body(version: u8) -> Vec<u8> {
    let mut b = Vec::new();
    b.extend(b"NLSESSN\0");
    b.extend([version, 0]);
    b.extend([0x00, 0xb4, 0xf5, 0x67, 0, 0, 0, 0]);
    b.extend([2, 0, 4, 0]);
    b.extend(b"Main");
    b.extend([4, 0]);
    b.extend(b"Work");
    b.extend([1, 0, 1, 0, 4, 0]);
    b.extend(b"Docs");
    b.extend([1, 1]); // green, collapsed
    b.extend([2, 0]);
    b.extend([0, 0, 0, 0, 0, 0, 0]); // workspace 0, default session
    b.extend([18, 0]);
    b.extend(b"https://mail.test/");
    b.extend([4, 0]);
    b.extend(b"Mail");
    b.extend([1, 0xff, 0xff]); // pinned, no group
    b.extend([1, 0, 1, 7, 0, 0, 0]); // workspace 1, container 7
    b.extend([19, 0]);
    b.extend(b"https://docs.test/a");
    b.extend([7, 0]);
    b.extend("Spec \u{e9}".as_bytes());
    b.extend([0, 0, 0]); // not pinned, group 0
    b.extend([1, 0]); // active tab 1
    b
}

#[test]
fn the_format_is_written_as_documented_and_read_back() {
    let plain = sample_windows().encode().unwrap();
    assert_eq!(plain.as_slice(), golden_plain().as_slice());
    assert_eq!(SavedSession::decode(&plain).unwrap(), sample_windows());
    assert_eq!(
        SavedSession::decode(&SavedSession::default().encode().unwrap()).unwrap(),
        SavedSession::default()
    );
}

#[test]
fn a_session_saved_before_windows_were_kept_opens_as_one_window() {
    let old = SavedSession::decode(&golden_plain_v1()).unwrap();
    assert_eq!(old, sample());
    assert!(old.windows.is_empty());
    assert!(old.tabs.iter().all(|t| t.window == 0));
    // Saved again, it is written in the current version and reads back the same.
    let again = old.encode().unwrap();
    assert_eq!(again[8..10], [2, 0]);
    assert_eq!(SavedSession::decode(&again).unwrap(), sample());
}

#[test]
fn every_truncation_and_trailing_byte_is_refused() {
    let plain = sample_windows().encode().unwrap();
    for len in 0..plain.len() {
        assert!(SavedSession::decode(&plain[..len]).is_err(), "{len}");
    }
    let mut longer = plain.to_vec();
    longer.extend([0u8; BUCKET]);
    assert!(SavedSession::decode(&longer).is_err());
}

#[test]
fn damaged_or_hostile_plaintexts_are_refused() {
    let plain = golden_plain_v1();
    let patch = |at: usize, bytes: &[u8]| {
        let mut p = plain.clone();
        p[at..at + bytes.len()].copy_from_slice(bytes);
        p
    };
    let windows = golden_plain();
    let w = window_section();
    let patch_windows = |at: usize, bytes: &[u8]| {
        let mut p = windows.clone();
        p[w + at..w + at + bytes.len()].copy_from_slice(bytes);
        p
    };
    let cases: Vec<(&str, Vec<u8>)> = vec![
        ("magic", patch(0, b"NLCSTATE")),
        ("version 3", patch(8, &[3, 0])),
        ("version 0", patch(8, &[0, 0])),
        ("33 workspaces", patch(18, &[33, 0])),
        ("a group in workspace 2", patch(34, &[2, 0])),
        ("colour 8", patch(42, &[8])),
        ("collapsed 2", patch(43, &[2])),
        ("a tab in workspace 5", patch(46, &[5, 0])),
        ("session kind 2", patch(48, &[2])),
        ("default session with an id", patch(49, &[1])),
        ("pinned 2", patch(79, &[2])),
        ("65 windows", patch_windows(0, &[65, 0])),
        ("bounds kind 2", patch_windows(2, &[2])),
        ("bounds left out but not zero", patch_windows(24, &[1])),
        ("a window 0 wide", patch_windows(11, &[0, 0, 0, 0])),
        (
            "a window too tall",
            patch_windows(15, &[0xff, 0xff, 0xff, 0x7f]),
        ),
        ("a window in workspace 2", patch_windows(19, &[2, 0])),
        ("a window showing another's tab", patch_windows(21, &[1, 0])),
        ("a tab in window 2", patch_windows(44, &[2])),
        ("padding not zero", {
            let mut p = plain.clone();
            *p.last_mut().unwrap() = 1;
            p
        }),
    ];
    for (what, bytes) in cases {
        assert!(SavedSession::decode(&bytes).is_err(), "{what}");
    }
    // Indexes and rules that only the whole session can check.
    let bad = |change: fn(&mut SavedSession)| {
        let mut s = sample();
        change(&mut s);
        s
    };
    for (what, session) in [
        (
            "group of another workspace",
            bad(|s| s.tabs[1].workspace = 0),
        ),
        ("missing group", bad(|s| s.tabs[1].group = Some(3))),
        ("pinned in a group", bad(|s| s.tabs[1].pinned = true)),
        ("active out of range", bad(|s| s.active = Some(2))),
        ("empty address", bad(|s| s.tabs[0].url.clear())),
        ("empty workspace name", bad(|s| s.workspaces[0].clear())),
        ("a tab in a window not kept", bad(|s| s.tabs[0].window = 1)),
        (
            "too many windows",
            bad(|s| {
                s.windows = vec![
                    SavedWindow {
                        bounds: None,
                        workspace: None,
                        active: None,
                    };
                    MAX_WINDOWS + 1
                ]
            }),
        ),
        (
            "address too long",
            bad(|s| s.tabs[0].url = "x".repeat(MAX_URL_LEN + 1)),
        ),
    ] {
        assert!(session.encode().is_err(), "{what} was encoded");
        // Encoded around the check, the parser refuses it too.
        let mut unchecked = Zeroizing::new(Vec::new());
        assert!(
            SavedSession::decode(unchecked_encode(&session, &mut unchecked)).is_err(),
            "{what} was read"
        );
    }
}

/// Encodes `session` without its checks, as a hostile writer would.
fn unchecked_encode<'a>(session: &SavedSession, out: &'a mut Zeroizing<Vec<u8>>) -> &'a [u8] {
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&VERSION.to_le_bytes());
    out.extend_from_slice(&session.saved_at.to_le_bytes());
    out.extend_from_slice(&(session.workspaces.len() as u16).to_le_bytes());
    for name in &session.workspaces {
        put_text(out, name);
    }
    out.extend_from_slice(&(session.groups.len() as u16).to_le_bytes());
    for g in &session.groups {
        out.extend_from_slice(&(g.workspace as u16).to_le_bytes());
        put_text(out, &g.name);
        out.push(color_index(g.color));
        out.push(u8::from(g.collapsed));
    }
    out.extend_from_slice(&(session.tabs.len() as u16).to_le_bytes());
    for t in &session.tabs {
        out.extend_from_slice(&(t.workspace as u16).to_le_bytes());
        match t.container {
            None => out.extend_from_slice(&[0; 5]),
            Some(id) => {
                out.push(1);
                out.extend_from_slice(&id.to_le_bytes());
            }
        }
        // A text over the u16 range is cut to it: still too long for the format.
        let url = &t.url[..t.url.len().min(u16::MAX as usize)];
        put_text(out, url);
        put_text(out, &t.title);
        out.push(u8::from(t.pinned));
        out.extend_from_slice(&t.group.map_or(NONE, |g| g as u16).to_le_bytes());
    }
    out.extend_from_slice(&session.active.map_or(NONE, |a| a as u16).to_le_bytes());
    out.extend_from_slice(&(session.windows.len() as u16).to_le_bytes());
    for window in &session.windows {
        match window.bounds {
            None => out.extend_from_slice(&[0; 17]),
            Some((x, y, width, height)) => {
                out.push(1);
                for v in [x, y, width, height] {
                    out.extend_from_slice(&v.to_le_bytes());
                }
            }
        }
        out.extend_from_slice(&window.workspace.map_or(NONE, |w| w as u16).to_le_bytes());
        out.extend_from_slice(&window.active.map_or(NONE, |a| a as u16).to_le_bytes());
    }
    out.extend(session.tabs.iter().map(|t| t.window as u8));
    let unpadded = out.len() + 4;
    let padding = unpadded.div_ceil(BUCKET) * BUCKET - unpadded;
    out.extend_from_slice(&(padding as u32).to_le_bytes());
    let padded = out.len() + padding;
    out.resize(padded, 0);
    out
}

#[test]
fn the_size_shows_only_buckets() {
    let one = SavedSession {
        workspaces: vec!["Main".into()],
        tabs: vec![tab(0, "https://a.test/")],
        ..SavedSession::default()
    };
    let more = SavedSession {
        workspaces: vec!["Main".into()],
        tabs: (0..20)
            .map(|i| tab(0, &format!("https://site{i}.test/page")))
            .collect(),
        ..SavedSession::default()
    };
    assert_eq!(one.encode().unwrap().len(), BUCKET);
    assert_eq!(more.encode().unwrap().len(), BUCKET);
}

// ---------------------------------------------------------------------------
// What is kept
// ---------------------------------------------------------------------------

fn facts(workspace: WorkspaceId, session: Session, url: &str) -> TabFacts {
    TabFacts {
        workspace,
        session,
        protected: false,
        url: url.into(),
        title: "t".into(),
        pinned: false,
        group: None,
        active: false,
        window: 0,
    }
}

/// One window, focused, showing workspace 1, its bounds unknown.
fn one_window() -> Vec<WindowFacts> {
    vec![WindowFacts {
        bounds: None,
        workspace: 1,
        focused: true,
    }]
}

fn workspaces() -> Vec<WorkspaceFacts> {
    vec![
        WorkspaceFacts {
            id: 1,
            name: "Main".into(),
        },
        WorkspaceFacts {
            id: 4,
            name: "Work".into(),
        },
    ]
}

#[test]
fn private_protected_and_blank_tabs_are_never_kept() {
    let groups = vec![
        GroupFacts {
            id: 10,
            workspace: 1,
            name: "Private".into(),
            color: Color::Purple,
            collapsed: false,
            private: true,
        },
        GroupFacts {
            id: 11,
            workspace: 4,
            name: "Docs".into(),
            color: Color::Red,
            collapsed: true,
            private: false,
        },
    ];
    let tabs = vec![
        facts(1, Session::Private { id: 3 }, "https://private.test/"),
        TabFacts {
            group: Some(10),
            ..facts(1, Session::Default, "https://in-private-group.test/")
        },
        TabFacts {
            protected: true,
            ..facts(1, Session::Container { id: 2 }, "https://protected.test/")
        },
        facts(1, Session::Default, BLANK),
        facts(1, Session::Default, ""),
        facts(4, Session::Container { id: 5 }, "https://container.test/"),
        TabFacts {
            group: Some(11),
            active: true,
            ..facts(4, Session::Default, "https://docs.test/")
        },
        TabFacts {
            pinned: true,
            ..facts(1, Session::Default, "https://pinned.test/")
        },
    ];
    let (session, left_out) = capture(9, &one_window(), &workspaces(), &groups, &tabs);
    let urls: Vec<&str> = session.tabs.iter().map(|t| t.url.as_str()).collect();
    assert_eq!(
        urls,
        [
            "https://container.test/",
            "https://docs.test/",
            "https://pinned.test/"
        ]
    );
    assert_eq!(left_out, LeftOut::default());
    assert_eq!(session.saved_at, 9);
    // Workspaces in the order their tabs come; only groups of kept tabs.
    assert_eq!(session.workspaces, ["Work", "Main"]);
    assert_eq!(session.groups.len(), 1);
    assert_eq!(session.groups[0].name, "Docs");
    assert!(session.groups[0].collapsed);
    assert_eq!(session.tabs[0].container, Some(5));
    assert_eq!(session.tabs[1].group, Some(0));
    assert_eq!(session.active, Some(1));
    assert!(session.tabs[2].pinned);
    assert!(session.encode().is_ok());
}

#[test]
fn too_many_or_too_long_tabs_are_counted_not_kept() {
    let mut tabs: Vec<TabFacts> = (0..MAX_TABS + 3)
        .map(|i| facts(1, Session::Default, &format!("https://t{i}.test/")))
        .collect();
    tabs.insert(0, facts(1, Session::Default, &"x".repeat(MAX_URL_LEN + 1)));
    tabs.insert(1, facts(99, Session::Default, "https://no-workspace.test/"));
    let (session, left_out) = capture(0, &one_window(), &workspaces(), &[], &tabs);
    assert_eq!(session.tabs.len(), MAX_TABS);
    assert_eq!(left_out.tabs, 5);
    assert!(session.encode().is_ok());
}

#[test]
fn long_titles_and_names_are_cut_on_a_character() {
    let long = "\u{e9}".repeat(MAX_TITLE_LEN);
    let tabs = vec![TabFacts {
        title: long.clone(),
        ..facts(1, Session::Default, "https://a.test/")
    }];
    let (session, _) = capture(0, &one_window(), &workspaces(), &[], &tabs);
    assert!(session.tabs[0].title.len() <= MAX_TITLE_LEN);
    assert!(long.starts_with(&session.tabs[0].title));
    assert!(session.encode().is_ok());
}

#[test]
fn each_window_is_kept_with_its_bounds_workspace_and_shown_tab() {
    let windows = vec![
        WindowFacts {
            bounds: Some((0, 0, 1280, 800)),
            workspace: 1,
            focused: false,
        },
        // Only private tabs: not kept, and the windows after it move up.
        WindowFacts {
            bounds: Some((50, 50, 900, 700)),
            workspace: 1,
            focused: false,
        },
        WindowFacts {
            bounds: Some((1300, 10, 640, 480)),
            workspace: 4,
            focused: true,
        },
        // Bounds no window has: kept without them.
        WindowFacts {
            bounds: Some((0, 0, 0, 0)),
            workspace: 1,
            focused: false,
        },
    ];
    let tabs = vec![
        TabFacts {
            active: true,
            ..facts(1, Session::Default, "https://one.test/")
        },
        TabFacts {
            window: 1,
            active: true,
            ..facts(1, Session::Private { id: 2 }, "https://private.test/")
        },
        TabFacts {
            window: 2,
            ..facts(1, Session::Default, "https://three-a.test/")
        },
        TabFacts {
            window: 2,
            active: true,
            ..facts(4, Session::Default, "https://three-b.test/")
        },
        TabFacts {
            window: 3,
            ..facts(1, Session::Default, "https://four.test/")
        },
    ];
    let (session, _) = capture(0, &windows, &workspaces(), &[], &tabs);
    let placed: Vec<(&str, usize)> = session
        .tabs
        .iter()
        .map(|t| (t.url.as_str(), t.window))
        .collect();
    assert_eq!(
        placed,
        [
            ("https://one.test/", 0),
            ("https://three-a.test/", 1),
            ("https://three-b.test/", 1),
            ("https://four.test/", 2),
        ]
    );
    assert_eq!(
        session.windows,
        [
            SavedWindow {
                bounds: Some((0, 0, 1280, 800)),
                workspace: Some(0),
                active: Some(0),
            },
            SavedWindow {
                bounds: Some((1300, 10, 640, 480)),
                workspace: Some(1),
                active: Some(2),
            },
            SavedWindow {
                bounds: None,
                workspace: Some(0),
                active: None,
            },
        ]
    );
    assert_eq!(session.workspaces, ["Main", "Work"]);
    // The focused window's shown tab, though another window's comes first.
    assert_eq!(session.active, Some(2));
    let read = SavedSession::decode(&session.encode().unwrap()).unwrap();
    assert_eq!(read, session);
}

#[test]
fn tabs_of_windows_past_the_limit_join_the_last_kept_window() {
    let windows: Vec<WindowFacts> = (0..MAX_WINDOWS + 2)
        .map(|i| WindowFacts {
            bounds: Some((i as i32, 0, 800, 600)),
            workspace: 1,
            focused: false,
        })
        .collect();
    let tabs: Vec<TabFacts> = (0..MAX_WINDOWS + 2)
        .map(|i| TabFacts {
            window: i,
            active: true,
            ..facts(1, Session::Default, &format!("https://w{i}.test/"))
        })
        .collect();
    let (session, _) = capture(0, &windows, &workspaces(), &[], &tabs);
    assert_eq!(session.windows.len(), MAX_WINDOWS);
    assert_eq!(session.tabs.len(), MAX_WINDOWS + 2);
    assert!(
        session.tabs[MAX_WINDOWS..]
            .iter()
            .all(|t| t.window == MAX_WINDOWS - 1)
    );
    // The last kept window shows its own tab, not one that joined it.
    assert_eq!(
        session.windows[MAX_WINDOWS - 1].active,
        Some(MAX_WINDOWS - 1)
    );
    assert!(session.encode().is_ok());
}

// ---------------------------------------------------------------------------
// Several waiting sessions, and bringing one back
// ---------------------------------------------------------------------------

#[test]
fn merging_keeps_the_newest_first_and_adds_what_older_ones_lack() {
    let newer = SavedSession {
        saved_at: 20,
        workspaces: vec!["Main".into()],
        tabs: vec![tab(0, "https://a.test/"), tab(0, "https://b.test/")],
        active: Some(1),
        ..SavedSession::default()
    };
    let older = SavedSession {
        saved_at: 10,
        workspaces: vec!["Other".into(), "Main".into()],
        groups: vec![SavedGroup {
            workspace: 0,
            name: "G".into(),
            color: Color::Blue,
            collapsed: false,
        }],
        tabs: vec![
            tab(1, "https://a.test/"),
            SavedTab {
                group: Some(0),
                ..tab(0, "https://c.test/")
            },
            tab(0, "https://a.test/"),
        ],
        active: Some(0),
        windows: Vec::new(),
    };
    let merged = merge(vec![older, newer]);
    let urls: Vec<(&str, &str)> = merged
        .tabs
        .iter()
        .map(|t| (merged.workspaces[t.workspace].as_str(), t.url.as_str()))
        .collect();
    assert_eq!(
        urls,
        [
            ("Main", "https://a.test/"),
            ("Main", "https://b.test/"),
            ("Other", "https://c.test/"),
            ("Other", "https://a.test/"),
        ]
    );
    assert_eq!(merged.active, Some(1), "the newest session's shown tab");
    assert_eq!(merged.groups.len(), 1);
    assert_eq!(merged.groups[0].workspace, 1);
    assert_eq!(merged.tabs[2].group, Some(0));
    assert!(merged.encode().is_ok());
    assert_eq!(merge(Vec::new()), SavedSession::default());
}

#[test]
fn restoring_maps_workspaces_by_name_and_drops_closed_containers() {
    let session = SavedSession {
        saved_at: 0,
        workspaces: vec!["Work".into(), "Gone".into()],
        groups: vec![SavedGroup {
            workspace: 1,
            name: "G".into(),
            color: Color::Red,
            collapsed: true,
        }],
        tabs: vec![
            tab(0, "https://work.test/"),
            SavedTab {
                group: Some(0),
                ..tab(1, "https://gone.test/")
            },
            SavedTab {
                container: Some(5),
                ..tab(0, "https://open-container.test/")
            },
            SavedTab {
                container: Some(6),
                ..tab(0, "https://deleted-container.test/")
            },
        ],
        active: Some(3),
        windows: Vec::new(),
    };
    let plan = plan(&session, &workspaces(), 1, |id| id == 5);
    let placed: Vec<(WorkspaceId, Session, &str)> = plan
        .tabs
        .iter()
        .map(|t| (t.workspace, t.session, t.url.as_str()))
        .collect();
    assert_eq!(
        placed,
        [
            (4, Session::Default, "https://work.test/"),
            (1, Session::Default, "https://gone.test/"),
            (
                4,
                Session::Container { id: 5 },
                "https://open-container.test/"
            ),
        ]
    );
    assert_eq!(plan.dropped, 1, "never moved to the default session");
    assert_eq!(plan.active, None, "the shown tab was dropped");
    assert_eq!(
        plan.groups,
        [PlannedGroup {
            workspace: 1,
            name: "G".into(),
            color: Color::Red,
            collapsed: true,
        }]
    );
    assert_eq!(plan.tabs[1].group, Some(0));
}

#[test]
fn merging_puts_older_tabs_in_the_window_at_their_place() {
    let window = |x: i32, active: Option<usize>| SavedWindow {
        bounds: Some((x, 0, 800, 600)),
        workspace: Some(0),
        active,
    };
    let newer = SavedSession {
        saved_at: 20,
        workspaces: vec!["Main".into()],
        tabs: vec![tab(0, "https://a.test/")],
        active: Some(0),
        windows: vec![window(0, Some(0))],
        ..SavedSession::default()
    };
    let older = SavedSession {
        saved_at: 10,
        workspaces: vec!["Main".into()],
        tabs: vec![
            tab(0, "https://b.test/"),
            SavedTab {
                window: 1,
                ..tab(0, "https://c.test/")
            },
            SavedTab {
                window: 2,
                ..tab(0, "https://d.test/")
            },
        ],
        active: Some(1),
        windows: vec![window(0, None), window(900, Some(1)), window(1800, Some(2))],
        ..SavedSession::default()
    };
    let merged = merge(vec![older.clone(), newer.clone()]);
    let placed: Vec<(&str, usize)> = merged
        .tabs
        .iter()
        .map(|t| (t.url.as_str(), t.window))
        .collect();
    assert_eq!(
        placed,
        [
            ("https://a.test/", 0),
            ("https://b.test/", 0),
            ("https://c.test/", 1),
            ("https://d.test/", 2),
        ]
    );
    // Windows the newest lacks come with their bounds and show nothing yet.
    assert_eq!(merged.windows.len(), 3);
    assert_eq!(merged.windows[1].bounds, Some((900, 0, 800, 600)));
    assert_eq!(merged.windows[1].active, None);
    assert_eq!(merged.active, Some(0));
    assert!(merged.encode().is_ok());

    // The newest saved before windows were kept: its window is made explicit first.
    let one = SavedSession {
        windows: Vec::new(),
        ..newer
    };
    let merged = merge(vec![older, one]);
    assert_eq!(merged.windows.len(), 3);
    assert_eq!(merged.windows[0].active, Some(0));
    assert_eq!(merged.windows[0].bounds, None);
    assert!(merged.encode().is_ok());
}

#[test]
fn restoring_opens_each_window_that_kept_a_tab() {
    let session = SavedSession {
        saved_at: 0,
        workspaces: vec!["Work".into(), "Gone".into()],
        groups: vec![SavedGroup {
            workspace: 0,
            name: "G".into(),
            color: Color::Red,
            collapsed: false,
        }],
        tabs: vec![
            SavedTab {
                group: Some(0),
                ..tab(0, "https://one-a.test/")
            },
            SavedTab {
                window: 1,
                container: Some(6),
                ..tab(0, "https://deleted-container.test/")
            },
            SavedTab {
                window: 2,
                ..tab(1, "https://three.test/")
            },
            SavedTab {
                window: 2,
                group: Some(0),
                ..tab(0, "https://three-grouped.test/")
            },
        ],
        active: Some(2),
        windows: vec![
            SavedWindow {
                bounds: Some((0, 0, 1000, 700)),
                workspace: Some(0),
                active: Some(0),
            },
            SavedWindow {
                bounds: Some((5, 5, 500, 500)),
                workspace: Some(0),
                active: Some(1),
            },
            SavedWindow {
                bounds: None,
                workspace: Some(1),
                active: Some(2),
            },
        ],
    };
    let plan = plan(&session, &workspaces(), 1, |_| false);
    // The second window kept only a tab of a deleted container: it is not opened.
    assert_eq!(
        plan.windows,
        [
            PlannedWindow {
                bounds: Some((0, 0, 1000, 700)),
                workspace: Some(4),
                active: Some(0),
            },
            PlannedWindow {
                bounds: None,
                workspace: None,
                active: Some(1),
            },
        ]
    );
    let windows: Vec<usize> = plan.tabs.iter().map(|t| t.window).collect();
    assert_eq!(windows, [0, 1, 1]);
    assert_eq!(
        plan.main_window(),
        1,
        "the window that showed the shown tab"
    );
    let first = plan.part(0);
    assert_eq!(first.tabs.len(), 1);
    assert_eq!(first.active, Some(0));
    assert_eq!(first.groups.len(), 1);
    let third = plan.part(1);
    let urls: Vec<&str> = third.tabs.iter().map(|t| t.url.as_str()).collect();
    assert_eq!(urls, ["https://three.test/", "https://three-grouped.test/"]);
    assert_eq!(third.active, Some(0));
    // Each part creates the groups its own tabs are in.
    assert_eq!(third.groups.len(), 1);
    assert_eq!(third.tabs[1].group, Some(0));
    assert_eq!(third.tabs[0].group, None);
    assert!(third.tabs.iter().all(|t| t.window == 0));

    // Without windows, everything is one window, shown as before.
    let one = SavedSession {
        windows: Vec::new(),
        tabs: session
            .tabs
            .iter()
            .map(|t| SavedTab {
                window: 0,
                ..t.clone()
            })
            .collect(),
        ..session
    };
    let plan = super::plan(&one, &workspaces(), 1, |_| false);
    assert!(plan.windows.is_empty());
    assert_eq!(plan.main_window(), 0);
    assert_eq!(plan.part(0).tabs.len(), 3);
    assert_eq!(plan.part(0).active, plan.active);
}

// ---------------------------------------------------------------------------
// Files
// ---------------------------------------------------------------------------

fn keyring() -> UnlockedKeyring {
    // The production KDF cost; few keyrings per test.
    Vault::new(MemoryStore::default(), OsRandom)
        .create(&mut Password::new(vault::Zeroizing::new(
            "session test".into(),
        )))
        .unwrap()
}

#[test]
fn a_sealed_session_opens_only_with_its_keyring_and_holds_no_address_in_plain_form() {
    let keyring = keyring();
    let other = keyring_other();
    let plain = sample().encode().unwrap();
    let sealed = files::seal(&keyring.inbox_key(), &mut OsRandom, &plain).unwrap();
    for needle in ["mail.test", "docs.test", "Spec", "Work"] {
        assert!(
            !sealed.windows(needle.len()).any(|w| w == needle.as_bytes()),
            "{needle} is readable"
        );
    }
    assert_eq!(files::open(&sealed, &keyring).unwrap(), sample());
    // Another keyring: refused by its id, and by its key when the id is forged.
    assert!(files::open(&sealed, &other).is_err());
    let mut forged = sealed.clone();
    forged[10..26].copy_from_slice(other.id().as_bytes());
    assert!(files::open(&forged, &other).is_err());
    // Sealed to another key under this keyring's id (a replaced key file).
    let swapped = vault::InboxKey::from_bytes(keyring.id(), *other.inbox_key().as_bytes());
    let wrong = files::seal(&swapped, &mut OsRandom, &plain).unwrap();
    assert!(
        files::open(&wrong, &keyring)
            .unwrap_err()
            .contains("does not open")
    );
    // Truncated or changed anywhere, it is refused.
    // Every header and HPKE boundary, and a spread of lengths in between: each try is an
    // X25519 operation, slow in a debug build.
    let lens = (0..80)
        .chain((80..sealed.len()).step_by(97))
        .chain([sealed.len() - 1]);
    for len in lens {
        assert!(files::open(&sealed[..len], &keyring).is_err(), "{len}");
    }
    for i in (0..80)
        .chain((80..sealed.len()).step_by(97))
        .chain([sealed.len() - 1])
    {
        let mut bad = sealed.clone();
        bad[i] ^= 0x01;
        assert!(files::open(&bad, &keyring).is_err(), "byte {i}");
    }
    let mut version = sealed.clone();
    version[8] = 2;
    assert!(
        files::open(&version, &keyring)
            .unwrap_err()
            .contains("version")
    );
    // A plaintext that opens but does not parse is refused too.
    let garbage = files::seal(&keyring.inbox_key(), &mut OsRandom, b"not a session").unwrap();
    assert!(files::open(&garbage, &keyring).is_err());
}

fn keyring_other() -> UnlockedKeyring {
    Vault::new(MemoryStore::default(), OsRandom)
        .create(&mut Password::new(vault::Zeroizing::new("other".into())))
        .unwrap()
}

#[test]
fn the_key_file_names_its_keyring() {
    let keyring = keyring();
    let key = keyring.inbox_key();
    let bytes = files::encode_key(&key);
    assert_eq!(bytes.len(), files::KEY_FILE_LEN);
    assert_eq!(files::decode_key(&bytes, keyring.id()).unwrap(), key);
    let other = vault::KeyringId::from_hex(&"09".repeat(16)).unwrap();
    assert!(files::decode_key(&bytes, other).is_err());
    for len in [0, 1, files::KEY_FILE_LEN - 1, files::KEY_FILE_LEN + 1] {
        let mut b = bytes.clone();
        b.resize(len, 0);
        assert!(files::decode_key(&b, keyring.id()).is_err(), "{len}");
    }
    let mut magic = bytes.clone();
    magic[0] = b'X';
    assert!(files::decode_key(&magic, keyring.id()).is_err());
    let mut version = bytes;
    version[8] = 9;
    assert!(files::decode_key(&version, keyring.id()).is_err());
}

#[test]
fn only_plain_waiting_names_count() {
    assert_eq!(files::waiting_number("waiting-1"), Some(1));
    assert_eq!(files::waiting_number("waiting-12"), Some(12));
    for name in [
        "waiting-",
        "waiting-0",
        "waiting-01",
        "waiting--1",
        "waiting-1.tmp",
        "waiting-+1",
        "Waiting-1",
        "current",
        "waiting-99999999999999999999999",
    ] {
        assert_eq!(files::waiting_number(name), None, "{name}");
    }
}

fn put(root: &Path, name: &str) {
    files::write(&files::dir(root).join(name), name.as_bytes()).unwrap();
}

fn names(root: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(files::dir(root))
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

#[test]
fn the_last_session_waits_or_goes_as_the_setting_and_the_exit_say() {
    let cases = [
        (RestoreMode::EveryStart, false, true),
        (RestoreMode::EveryStart, true, true),
        (RestoreMode::AfterCrash, false, false),
        (RestoreMode::AfterCrash, true, true),
        (RestoreMode::Never, false, false),
        (RestoreMode::Never, true, false),
    ];
    for (mode, unclean, kept) in cases {
        assert_eq!(files::keep_last(mode, unclean), kept, "{mode:?} {unclean}");
        let dir = Scratch::new("prepare");
        put(dir.path(), "waiting-2");
        put(dir.path(), "current");
        let prepared = files::prepare(dir.path(), mode, unclean);
        let expected: Vec<&str> = match (mode, kept) {
            (RestoreMode::Never, _) => vec![],
            (_, true) => vec!["waiting-2", "waiting-3"],
            (_, false) => vec!["waiting-2"],
        };
        assert_eq!(names(dir.path()), expected, "{mode:?} {unclean}");
        assert_eq!(prepared.waiting, expected.len());
        assert_eq!(prepared.dropped, 0);
        // What was the current session is the newest waiting one, unchanged.
        if kept && mode != RestoreMode::Never {
            assert_eq!(
                std::fs::read(files::dir(dir.path()).join("waiting-3")).unwrap(),
                b"current"
            );
        }
    }
}

#[test]
fn beyond_the_limit_the_oldest_waiting_sessions_go_and_it_is_said() {
    let dir = Scratch::new("limit");
    for n in 1..=files::MAX_WAITING {
        put(dir.path(), &format!("waiting-{}", n * 10));
    }
    put(dir.path(), "current");
    put(dir.path(), "unrelated");
    let prepared = files::prepare(dir.path(), RestoreMode::EveryStart, true);
    assert_eq!(prepared.waiting, files::MAX_WAITING);
    assert_eq!(prepared.dropped, 1);
    assert!(prepared.warnings.iter().any(|w| w.contains("removed")));
    let left = names(dir.path());
    assert!(!left.contains(&"waiting-10".to_string()), "the oldest went");
    assert!(
        left.contains(&"waiting-81".to_string()),
        "the last run's was kept"
    );
    assert!(
        left.contains(&"unrelated".to_string()),
        "other files are left alone"
    );
    // Numeric order, not text order: waiting-80 is newer than waiting-10.
    let waiting = files::waiting(dir.path()).unwrap();
    assert!(waiting.last().unwrap().ends_with("waiting-81"));
}

#[test]
fn a_profile_without_session_files_prepares_nothing() {
    let dir = Scratch::new("empty");
    assert_eq!(
        files::prepare(dir.path(), RestoreMode::EveryStart, true),
        files::Prepared::default()
    );
}

// ---------------------------------------------------------------------------
// The writer
// ---------------------------------------------------------------------------

fn write(writer: &mut Writer, keyring: &UnlockedKeyring, session: &SavedSession) -> Option<Status> {
    writer.handle(Message::Write {
        keyring: keyring.id(),
        plain: session.encode().unwrap(),
    })
}

#[test]
fn nothing_is_written_without_a_key_of_the_keyring() {
    let dir = Scratch::new("no-key");
    let keyring = keyring();
    let mut writer = Writer::new(dir.path().to_path_buf(), Box::new(OsRandom));
    assert!(matches!(
        write(&mut writer, &keyring, &sample()),
        Some(Status::NotSaved(_))
    ));
    assert!(!files::current_path(dir.path()).exists());
    // A key file of another keyring is not used either.
    let other = keyring_other();
    files::write(
        &files::key_path(dir.path()),
        &files::encode_key(&other.inbox_key()),
    )
    .unwrap();
    assert!(matches!(
        write(&mut writer, &keyring, &sample()),
        Some(Status::NotSaved(_))
    ));
    assert!(!files::current_path(dir.path()).exists());
    // The key the vault's thread derives at an unlock seals what waited.
    assert_eq!(
        writer.handle(Message::Key(keyring.inbox_key())),
        Some(Status::Saved)
    );
    let sealed = std::fs::read(files::current_path(dir.path())).unwrap();
    assert_eq!(files::open(&sealed, &keyring).unwrap(), sample());
}

#[test]
fn the_key_is_pinned_for_the_run_and_a_new_one_seals_again() {
    let dir = Scratch::new("pinned");
    let keyring = keyring();
    let other = keyring_other();
    let key_file = files::key_path(dir.path());
    files::write(&key_file, &files::encode_key(&keyring.inbox_key())).unwrap();
    let mut writer = Writer::new(dir.path().to_path_buf(), Box::new(OsRandom));
    assert_eq!(write(&mut writer, &keyring, &sample()), Some(Status::Saved));
    assert_eq!(writer.key(), Some(keyring.inbox_key()));
    // A key file replaced during the run is not read again.
    let swapped = vault::InboxKey::from_bytes(keyring.id(), *other.inbox_key().as_bytes());
    files::write(&key_file, &files::encode_key(&swapped)).unwrap();
    assert_eq!(write(&mut writer, &keyring, &sample()), Some(Status::Saved));
    let sealed = std::fs::read(files::current_path(dir.path())).unwrap();
    assert!(files::open(&sealed, &keyring).is_ok());
    // A rotation's new key: the last session is sealed again to it at once.
    let rotated = keyring_other();
    let next = vault::InboxKey::from_bytes(keyring.id(), *rotated.inbox_key().as_bytes());
    assert_eq!(writer.handle(Message::Key(next)), Some(Status::Saved));
    let sealed = std::fs::read(files::current_path(dir.path())).unwrap();
    assert!(
        files::open(&sealed, &keyring).is_err(),
        "sealed to the new key"
    );
    // The same key again changes nothing on disk.
    assert_eq!(writer.handle(Message::Key(next)), None);
}

#[test]
fn removing_and_forgetting_leave_no_session() {
    let dir = Scratch::new("forget");
    let keyring = keyring();
    files::write(
        &files::key_path(dir.path()),
        &files::encode_key(&keyring.inbox_key()),
    )
    .unwrap();
    put(dir.path(), "waiting-1");
    put(dir.path(), "waiting-2");
    let mut writer = Writer::new(dir.path().to_path_buf(), Box::new(OsRandom));
    write(&mut writer, &keyring, &sample());
    assert_eq!(writer.handle(Message::Remove), Some(Status::Idle));
    assert!(!files::current_path(dir.path()).exists());
    // Removed, the last session is not sealed again by a new key.
    assert_eq!(
        writer.handle(Message::Key(keyring_other().inbox_key())),
        None
    );
    assert!(!files::current_path(dir.path()).exists());
    assert_eq!(
        writer.handle(Message::Discard(vec![
            files::dir(dir.path()).join("waiting-1")
        ])),
        None
    );
    assert_eq!(names(dir.path()), ["key", "waiting-2"]);
    write(&mut writer, &keyring, &sample());
    assert_eq!(writer.handle(Message::Forget), Some(Status::Idle));
    assert_eq!(names(dir.path()), ["key"]);
}
