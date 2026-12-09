//! Chromium's last session: the newest `Sessions/Session_<time>` file, a log of
//! commands in the SNSS format (`components/sessions/core/command_storage_backend.cc`,
//! `session_service_commands.cc`).
//!
//! The file is a header (`SNSS`, version) and a sequence of commands, each a 16-bit
//! little-endian size, a one-byte id and `size - 1` bytes of payload: either a fixed
//! structure or a `base::Pickle` (a 32-bit payload size, then 4-byte-aligned fields).
//! Replaying the commands that place tabs in windows, record their pages and close
//! them gives the windows and tabs open when the browser was closed. Every other
//! command is skipped. A command that is too short ends the replay, as in Chromium,
//! with what was read so far kept.

use crate::{Error, Read, Tab, Window, web_url};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

const SIGNATURE: i32 = 0x5353_4E53;
/// `kFileVersionWithMarker`: unencrypted commands.
const VERSION_PLAIN: i32 = 3;
/// `kFileVersionEncryptedWithOSCrypt`.
const VERSION_ENCRYPTED: i32 = 5;

const SET_TAB_WINDOW: u8 = 0;
const SET_TAB_INDEX_IN_WINDOW: u8 = 2;
const PRUNED_FROM_BACK: u8 = 5;
const UPDATE_TAB_NAVIGATION: u8 = 6;
const SET_SELECTED_NAVIGATION_INDEX: u8 = 7;
const SET_WINDOW_TYPE: u8 = 9;
const PRUNED_FROM_FRONT: u8 = 11;
const TAB_CLOSED: u8 = 16;
const WINDOW_CLOSED: u8 = 17;
const PRUNED: u8 = 24;
/// `SessionWindow::TYPE_NORMAL`; popups, app and DevTools windows are left out.
const WINDOW_TYPE_NORMAL: i32 = 0;

/// Most tabs read from one session.
pub const MAX_TABS: usize = 5_000;

/// The newest session file of `profile` (largest timestamp in its name).
pub fn latest_file(profile: &Path) -> Option<PathBuf> {
    let dir = profile.join("Sessions");
    let entries = std::fs::read_dir(&dir).ok()?;
    entries
        .filter_map(Result::ok)
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            let stamp: u64 = name.strip_prefix("Session_")?.parse().ok()?;
            e.file_type().ok()?.is_file().then_some((stamp, e.path()))
        })
        .max_by_key(|(stamp, _)| *stamp)
        .map(|(_, path)| path)
}

/// Fields of a pickled command, read in order.
struct Pickle<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Pickle<'a> {
    fn new(contents: &'a [u8]) -> Option<Self> {
        let size = u32::from_le_bytes(contents.get(..4)?.try_into().ok()?) as usize;
        let data = contents.get(4..4usize.checked_add(size)?)?;
        Some(Pickle { data, pos: 0 })
    }

    fn take(&mut self, len: usize) -> Option<&'a [u8]> {
        let end = self.pos.checked_add(len)?;
        let bytes = self.data.get(self.pos..end)?;
        // Fields are padded to 4 bytes.
        self.pos = end.checked_add(3)? & !3;
        Some(bytes)
    }

    fn int(&mut self) -> Option<i32> {
        Some(i32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }

    fn string(&mut self) -> Option<String> {
        let len = usize::try_from(self.int()?).ok()?;
        Some(String::from_utf8_lossy(self.take(len)?).into_owned())
    }

    fn string16(&mut self) -> Option<String> {
        let len = usize::try_from(self.int()?).ok()?;
        let bytes = self.take(len.checked_mul(2)?)?;
        let units: Vec<u16> = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes(*c))
            .collect();
        Some(String::from_utf16_lossy(&units))
    }
}

fn ints<const N: usize>(contents: &[u8]) -> Option<[i32; N]> {
    let mut out = [0i32; N];
    for (i, v) in out.iter_mut().enumerate() {
        *v = i32::from_le_bytes(contents.get(i * 4..i * 4 + 4)?.try_into().ok()?);
    }
    Some(out)
}

#[derive(Default)]
struct TabState {
    window: Option<i32>,
    visual_index: i32,
    current: i32,
    /// Navigation index to (address, title).
    navigations: BTreeMap<i32, (String, String)>,
}

#[derive(Default)]
struct WindowState {
    kind: i32,
}

/// The windows and tabs of a session file's bytes.
///
/// # Errors
/// The file is not a session file, or is encrypted.
pub fn parse(bytes: &[u8]) -> Result<Read<Window>, Error> {
    let header = ints::<2>(bytes).ok_or_else(|| Error("the session file is empty".into()))?;
    if header[0] != SIGNATURE {
        return Err(Error(
            "the session file is not in Chromium's session format".into(),
        ));
    }
    match header[1] {
        VERSION_PLAIN => {}
        VERSION_ENCRYPTED => {
            return Err(Error(
                "the session file is encrypted, which the importer cannot read yet".into(),
            ));
        }
        v => return Err(Error(format!("the session file has unknown version {v}"))),
    }
    let mut tabs: HashMap<i32, TabState> = HashMap::new();
    let mut windows: HashMap<i32, WindowState> = HashMap::new();
    let mut closed_windows: HashSet<i32> = HashSet::new();
    let mut read = Read::default();
    let mut rest = bytes
        .get(8..)
        .ok_or_else(|| Error("the session file is empty".into()))?;
    while let [low, high, after @ ..] = rest {
        let size = u16::from_le_bytes([*low, *high]) as usize;
        let Some(((&id, contents), next)) = after
            .split_at_checked(size)
            .and_then(|(command, next)| Some((command.split_first()?, next)))
        else {
            read.skip("an incomplete record at the end of the session");
            break;
        };
        rest = next;
        if apply(id, contents, &mut tabs, &mut windows, &mut closed_windows).is_none() {
            read.skip("a damaged record in the session");
            break;
        }
        if tabs.len() > MAX_TABS {
            return Err(Error(format!("the session has more than {MAX_TABS} tabs")));
        }
    }
    let mut by_window: BTreeMap<i32, Vec<(i32, i32, Tab)>> = BTreeMap::new();
    for (tab_id, tab) in tabs {
        let Some(window) = tab.window else { continue };
        if closed_windows.contains(&window)
            || windows
                .get(&window)
                .is_some_and(|w| w.kind != WINDOW_TYPE_NORMAL)
        {
            continue;
        }
        let shown = tab
            .navigations
            .range(..=tab.current)
            .next_back()
            .or_else(|| tab.navigations.iter().next())
            .map(|(_, nav)| nav.clone());
        let Some((url, title)) = shown else { continue };
        if !web_url(&url) {
            read.skip("tabs that did not show a web page");
            continue;
        }
        by_window
            .entry(window)
            .or_default()
            .push((tab.visual_index, tab_id, Tab { url, title }));
    }
    for (_, mut list) in by_window {
        list.sort_by_key(|(index, id, _)| (*index, *id));
        read.items.push(Window {
            tabs: list.into_iter().map(|(_, _, tab)| tab).collect(),
        });
    }
    Ok(read)
}

/// Applies one command; `None` when its payload is malformed.
fn apply(
    id: u8,
    contents: &[u8],
    tabs: &mut HashMap<i32, TabState>,
    windows: &mut HashMap<i32, WindowState>,
    closed_windows: &mut HashSet<i32>,
) -> Option<()> {
    let exact = |len: usize| (contents.len() == len).then_some(());
    match id {
        SET_TAB_WINDOW => {
            exact(8)?;
            let [window, tab] = ints::<2>(contents)?;
            tabs.entry(tab).or_default().window = Some(window);
            windows.entry(window).or_default();
        }
        SET_TAB_INDEX_IN_WINDOW => {
            exact(8)?;
            let [tab, index] = ints::<2>(contents)?;
            tabs.entry(tab).or_default().visual_index = index;
        }
        SET_SELECTED_NAVIGATION_INDEX => {
            exact(8)?;
            let [tab, index] = ints::<2>(contents)?;
            tabs.entry(tab).or_default().current = index;
        }
        SET_WINDOW_TYPE => {
            exact(8)?;
            let [window, kind] = ints::<2>(contents)?;
            windows.entry(window).or_default().kind = kind;
        }
        TAB_CLOSED | WINDOW_CLOSED => {
            exact(16)?;
            let [closed] = ints::<1>(contents)?;
            if id == TAB_CLOSED {
                tabs.remove(&closed);
            } else {
                windows.remove(&closed);
                closed_windows.insert(closed);
            }
        }
        PRUNED_FROM_BACK => {
            exact(8)?;
            let [tab, index] = ints::<2>(contents)?;
            let navs = &mut tabs.entry(tab).or_default().navigations;
            navs.retain(|i, _| *i < index);
        }
        PRUNED_FROM_FRONT => {
            exact(8)?;
            let [tab, count] = ints::<2>(contents)?;
            if count <= 0 {
                return None;
            }
            prune(tabs.entry(tab).or_default(), 0, count);
        }
        PRUNED => {
            exact(12)?;
            let [tab, index, count] = ints::<3>(contents)?;
            if index < 0 || count <= 0 {
                return None;
            }
            prune(tabs.entry(tab).or_default(), index, count);
        }
        UPDATE_TAB_NAVIGATION => {
            let mut p = Pickle::new(contents)?;
            let tab = p.int()?;
            let index = p.int()?;
            let url = p.string()?;
            let title = p.string16()?;
            tabs.entry(tab)
                .or_default()
                .navigations
                .insert(index, (url, title));
        }
        // The rest (bounds, groups, user agents, the marker ...) carry nothing imported.
        _ => {}
    }
    Some(())
}

/// Removes navigations `index..index + count` and moves the later ones down, as
/// `ProcessTabNavigationPathPrunedCommand` does.
fn prune(tab: &mut TabState, index: i32, count: i32) {
    let end = index.saturating_add(count);
    let old = std::mem::take(&mut tab.navigations);
    for (i, nav) in old {
        if i < index {
            tab.navigations.insert(i, nav);
        } else if i >= end {
            tab.navigations.insert(i - count, nav);
        }
    }
    if tab.current >= end {
        tab.current -= count;
    } else if tab.current >= index {
        tab.current = index.saturating_sub(1).max(0);
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Builds a session file as Chromium writes one.
    #[derive(Default)]
    pub(crate) struct Writer(pub(crate) Vec<u8>);

    impl Writer {
        pub(crate) fn new() -> Self {
            let mut w = Writer(Vec::new());
            w.0.extend(SIGNATURE.to_le_bytes());
            w.0.extend(VERSION_PLAIN.to_le_bytes());
            w
        }

        pub(crate) fn command(&mut self, id: u8, contents: &[u8]) -> &mut Self {
            self.0.extend(((contents.len() + 1) as u16).to_le_bytes());
            self.0.push(id);
            self.0.extend(contents);
            self
        }

        pub(crate) fn ints(&mut self, id: u8, values: &[i32]) -> &mut Self {
            let bytes: Vec<u8> = values.iter().flat_map(|v| v.to_le_bytes()).collect();
            self.command(id, &bytes)
        }

        pub(crate) fn closed(&mut self, id: u8, closed: i32) -> &mut Self {
            let mut bytes = closed.to_le_bytes().to_vec();
            bytes.extend([0u8; 4]);
            bytes.extend(1_i64.to_le_bytes());
            self.command(id, &bytes)
        }

        pub(crate) fn navigation(
            &mut self,
            tab: i32,
            index: i32,
            url: &str,
            title: &str,
        ) -> &mut Self {
            let mut payload = Vec::new();
            let pad = |p: &mut Vec<u8>| p.resize(p.len().div_ceil(4) * 4, 0);
            payload.extend(tab.to_le_bytes());
            payload.extend(index.to_le_bytes());
            payload.extend((url.len() as i32).to_le_bytes());
            payload.extend(url.as_bytes());
            pad(&mut payload);
            let units: Vec<u16> = title.encode_utf16().collect();
            payload.extend((units.len() as i32).to_le_bytes());
            payload.extend(units.iter().flat_map(|u| u.to_le_bytes()));
            pad(&mut payload);
            // Page state and transition, which the importer does not read.
            payload.extend(0_i32.to_le_bytes());
            payload.extend(0_i32.to_le_bytes());
            let mut contents = (payload.len() as u32).to_le_bytes().to_vec();
            contents.extend(payload);
            self.command(UPDATE_TAB_NAVIGATION, &contents)
        }
    }

    /// Two windows; the first has two tabs (the second shown out of order and moved
    /// back in its history), a closed tab and a tab of the browser's own page; the
    /// second window is a popup; a third window was closed.
    pub(crate) fn sample() -> Vec<u8> {
        let mut w = Writer::new();
        w.ints(SET_WINDOW_TYPE, &[1, 0])
            .ints(SET_TAB_WINDOW, &[1, 10])
            .ints(SET_TAB_INDEX_IN_WINDOW, &[10, 1])
            .navigation(10, 0, "https://first.test/", "First")
            .navigation(10, 1, "https://second.test/", "Second ✓")
            .ints(SET_SELECTED_NAVIGATION_INDEX, &[10, 0])
            .ints(SET_TAB_WINDOW, &[1, 11])
            .ints(SET_TAB_INDEX_IN_WINDOW, &[11, 0])
            .navigation(11, 0, "https://zero.test/a?b=c", "Zero")
            .ints(SET_TAB_WINDOW, &[1, 12])
            .navigation(12, 0, "https://closed.test/", "Closed")
            .closed(TAB_CLOSED, 12)
            .ints(SET_TAB_WINDOW, &[1, 13])
            .ints(SET_TAB_INDEX_IN_WINDOW, &[13, 2])
            .navigation(13, 0, "chrome://settings/", "Settings")
            .ints(SET_WINDOW_TYPE, &[2, 1])
            .ints(SET_TAB_WINDOW, &[2, 20])
            .navigation(20, 0, "https://popup.test/", "Popup")
            .ints(SET_TAB_WINDOW, &[3, 30])
            .navigation(30, 0, "https://gone.test/", "Gone")
            .closed(WINDOW_CLOSED, 3)
            .command(255, &[]);
        w.0
    }

    #[test]
    fn the_open_tabs_of_normal_windows_are_replayed() {
        let read = parse(&sample()).unwrap();
        let tabs: Vec<(&str, &str)> = read.items[0]
            .tabs
            .iter()
            .map(|t| (t.url.as_str(), t.title.as_str()))
            .collect();
        assert_eq!(read.items.len(), 1);
        assert_eq!(
            tabs,
            [
                ("https://zero.test/a?b=c", "Zero"),
                ("https://first.test/", "First")
            ]
        );
        assert_eq!(
            read.skipped.get("tabs that did not show a web page"),
            Some(&1)
        );
    }

    #[test]
    fn pruning_moves_the_current_entry() {
        let mut w = Writer::new();
        w.ints(SET_TAB_WINDOW, &[1, 5])
            .navigation(5, 0, "https://a.test/", "a")
            .navigation(5, 1, "https://b.test/", "b")
            .navigation(5, 2, "https://c.test/", "c")
            .ints(SET_SELECTED_NAVIGATION_INDEX, &[5, 2])
            .ints(PRUNED, &[5, 0, 2]);
        assert_eq!(parse(&w.0).unwrap().items[0].tabs[0].url, "https://c.test/");
        let mut w = Writer::new();
        w.ints(SET_TAB_WINDOW, &[1, 5])
            .navigation(5, 0, "https://a.test/", "a")
            .navigation(5, 1, "https://b.test/", "b")
            .ints(SET_SELECTED_NAVIGATION_INDEX, &[5, 1])
            .ints(PRUNED_FROM_BACK, &[5, 1]);
        assert_eq!(parse(&w.0).unwrap().items[0].tabs[0].url, "https://a.test/");
    }

    #[test]
    fn headers_and_versions_are_checked() {
        assert!(parse(b"").is_err());
        assert!(parse(b"SNSS").is_err());
        let mut bad = sample();
        bad[0] = b'X';
        assert!(parse(&bad).is_err());
        for version in [1, 2, 4, 5, 6, -1] {
            let mut v = sample();
            v[4..8].copy_from_slice(&i32::to_le_bytes(version));
            assert!(parse(&v).is_err(), "{version}");
        }
        assert!(parse(&sample()[..8]).unwrap().items.is_empty());
    }

    #[test]
    fn truncated_and_damaged_files_keep_what_was_read() {
        let whole = sample();
        for cut in 8..whole.len() {
            // Never panics, whatever the cut.
            let _ = parse(&whole[..cut]);
        }
        let mut w = Writer::new();
        w.ints(SET_TAB_WINDOW, &[1, 5])
            .navigation(5, 0, "https://kept.test/", "k")
            .ints(SET_TAB_WINDOW, &[1]) // too short
            .navigation(5, 0, "https://never.test/", "n");
        let read = parse(&w.0).unwrap();
        assert_eq!(read.items[0].tabs[0].url, "https://kept.test/");
        assert_eq!(
            read.skipped.get("a damaged record in the session"),
            Some(&1)
        );
        // A pickle claiming more than its command holds, or a negative length.
        let mut w = Writer::new();
        w.ints(SET_TAB_WINDOW, &[1, 5])
            .command(UPDATE_TAB_NAVIGATION, &[255, 255, 255, 255, 0, 0, 0, 0]);
        assert!(parse(&w.0).unwrap().items.is_empty());
        let mut w = Writer::new();
        let mut contents = 12u32.to_le_bytes().to_vec();
        contents.extend(5i32.to_le_bytes());
        contents.extend(0i32.to_le_bytes());
        contents.extend((-8i32).to_le_bytes());
        w.ints(SET_TAB_WINDOW, &[1, 5])
            .command(UPDATE_TAB_NAVIGATION, &contents);
        assert!(parse(&w.0).unwrap().items.is_empty());
        // A zero-length command.
        let mut zero = Writer::new().0;
        zero.extend([0, 0, 0, 0]);
        assert!(parse(&zero).unwrap().items.is_empty());
    }

    #[test]
    fn the_newest_session_file_is_chosen() {
        let dir = crate::db::tests::temp_dir("sessions");
        std::fs::create_dir_all(dir.join("Sessions")).unwrap();
        for name in [
            "Session_13300000000000000",
            "Session_13400000000000000",
            "Tabs_13500000000000000",
            "Session_x",
        ] {
            std::fs::write(dir.join("Sessions").join(name), b"").unwrap();
        }
        assert_eq!(
            latest_file(&dir),
            Some(dir.join("Sessions/Session_13400000000000000"))
        );
        assert_eq!(latest_file(&dir.join("none")), None);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
