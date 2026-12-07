//! Plugins' address-bar keyword and prefix modes (`omnibox.keyword`,
//! `navigation::keyword`).
//!
//! When what the user typed is a granted plugin's keyword, a space and more, or starts
//! with its prefix character, the text after them goes to that plugin only
//! (`omnibox_input`, numbered, mode `keyword` or `prefix`), the browser asks no search
//! engine for it, and the plugin's answer (`omnibox_suggestions`, at most six rows)
//! replaces the list, attributed to it. An answer to older input is dropped. Choosing a
//! row runs the plugin's command with the row's key, with no page data, or opens the
//! row's `https` address. Nothing typed in a private tab or a protected container's tab
//! enters either mode.
//!
//! Anything else typed reaches only plugins granted `omnibox.suggest`, as live input
//! (ADR 0075, `navigation::live`): the whole input, numbered, mode `live`, to each of
//! them, under the rules `live::live_text` decides. One input is outstanding at a time;
//! each plugin's first answer to it is placed by `live::placement` (the region right
//! below the browser's first row, or the end of the list) and any other answer is
//! dropped. Enter never chooses a live row: the UI page's first row, the typed text,
//! stays first, and only the arrows or the pointer reach a plugin's row.

use super::*;
use crate::navigation::keyword;
use crate::navigation::live;
use ipc::delivery::OmniboxMode;
use ipc::request::SuggestionRow;
use std::collections::{BTreeMap, BTreeSet};

/// Most rows of a plugin's answer shown (widgets, section 3.4).
const MAX_ROWS: usize = 6;

/// The address bar in a plugin's keyword or prefix mode.
struct Mode {
    window: WindowId,
    plugin: String,
    /// The plugin's name, for the field's chip and the rows' attribution.
    name: String,
    /// The number of the input last sent to the plugin.
    input: u32,
    /// The rows of its answer to that input, as shown.
    rows: Vec<SuggestionRow>,
}

/// Live input sent to the plugins granted `omnibox.suggest`, and their rows shown.
struct Live {
    window: WindowId,
    /// The number of the input, the same for every plugin.
    input: u32,
    sent: Instant,
    /// The plugins it went to that have not answered yet.
    waiting: BTreeSet<String>,
    /// Rows in the region right below the browser's first row, at the start of
    /// `Shell::suggestions`, then rows appended at its end, in the list's order.
    region: Vec<live::Shown>,
    late: Vec<live::Shown>,
}

thread_local! {
    static MODE: RefCell<Option<Mode>> = const { RefCell::new(None) };
    static LIVE: RefCell<Option<Live>> = const { RefCell::new(None) };
    static NEXT_INPUT: Cell<u32> = const { Cell::new(0) };
    /// Plugins already told that their keyword or prefix is taken, with it.
    static TAKEN_TOLD: RefCell<BTreeSet<(String, String)>> = const { RefCell::new(BTreeSet::new()) };
    /// The icons each plugin's rows may name, by package path, as PNG `data:` URLs
    /// (`icons_loaded`).
    static ICONS: RefCell<BTreeMap<String, BTreeMap<String, String>>> = const { RefCell::new(BTreeMap::new()) };
    /// Each plugin's mark, its manifest's icon, by its package path and as a PNG `data:`
    /// URL (`icons_loaded`).
    static MARKS: RefCell<BTreeMap<String, (String, String)>> = const { RefCell::new(BTreeMap::new()) };
    /// Plugins already told that a row named an icon that is not shown, with the icon.
    static ICON_TOLD: RefCell<BTreeSet<(String, String)>> = const { RefCell::new(BTreeSet::new()) };
}

/// Largest side of a row's package icon, in pixels, read from its header before it is
/// decoded (ADR 0075).
const MAX_ICON_SIDE: u32 = 64;

/// Largest side of a plugin's mark, its manifest's icon, in pixels, read from its
/// header before it is decoded. The package rules bound only the icon's bytes (256
/// KiB), and a small PNG can say it is thousands of pixels a side; this bounds what is
/// decoded in the browser process. 256 holds a 128-pixel icon drawn at twice the scale.
const MAX_MARK_SIDE: u32 = 256;

/// Plugin `plugin` loaded with `icons`, the package files its rows may name as icons
/// (`plugins::row_icons`), `mark` (its manifest's icon, among them when it was taken)
/// and `left`, why others were left out. Each is checked (a PNG whose header says at
/// most [`MAX_ICON_SIDE`] pixels a side, [`MAX_MARK_SIDE`] for the mark), then decoded
/// and re-encoded by CEF in this process, as favicons are, and kept as a `data:` URL;
/// the UI page never gets the package's bytes. Those refused are reported in the log.
pub(super) fn icons_loaded(
    plugin: &str,
    icons: Vec<(String, Vec<u8>)>,
    left: Vec<String>,
    mark: &str,
) {
    for why in left {
        eprintln!("warning: plugin {plugin}: row icon left out: {why}");
    }
    // A mark of an earlier version is never kept for this one.
    MARKS.with(|m| m.borrow_mut().remove(plugin));
    let mut encoded = BTreeMap::new();
    for (path, bytes) in icons {
        if path == mark {
            match encode_icon(&bytes, MAX_MARK_SIDE) {
                Ok(url) => {
                    MARKS.with(|m| m.borrow_mut().insert(plugin.to_string(), (path, url)));
                }
                Err(e) => eprintln!(
                    "warning: plugin {plugin}: its icon {path} is not shown as its rows' mark: {e}"
                ),
            }
            continue;
        }
        match encode_icon(&bytes, MAX_ICON_SIDE) {
            Ok(url) => {
                encoded.insert(path, url);
            }
            Err(e) => eprintln!("warning: plugin {plugin}: row icon {path} left out: {e}"),
        }
    }
    ICONS.with(|i| i.borrow_mut().insert(plugin.to_string(), encoded));
}

/// Plugin `plugin` stopped: its icons and its mark are dropped.
pub(super) fn icons_unloaded(plugin: &str) {
    ICONS.with(|i| i.borrow_mut().remove(plugin));
    MARKS.with(|m| m.borrow_mut().remove(plugin));
}

/// Refuses `bytes` unless its header (`landing::image::check`) says it is a PNG of at
/// most `max_side` pixels a side; read before anything is decoded.
fn check_icon(bytes: &[u8], max_side: u32) -> Result<(), String> {
    let header = crate::landing::image::check(bytes).map_err(|e| e.to_string())?;
    if header.format != crate::landing::image::Format::Png {
        return Err("it is not a PNG".to_string());
    }
    if header.width > max_side || header.height > max_side {
        return Err(format!(
            "it is {} by {} pixels; at most {max_side} a side are shown",
            header.width, header.height
        ));
    }
    Ok(())
}

/// `bytes`, a PNG of at most `max_side` pixels a side by its header (`check_icon`),
/// decoded and encoded again by CEF as a PNG `data:` URL.
fn encode_icon(bytes: &[u8], max_side: u32) -> Result<String, String> {
    check_icon(bytes, max_side)?;
    let image = image_create().ok_or("cannot create an image")?;
    if image.add_png(1.0, Some(bytes)) != 1 {
        return Err("it cannot be decoded".to_string());
    }
    // CEF returns nothing unless both size out-parameters are provided.
    let (mut width, mut height) = (0, 0);
    let png = image
        .as_png(1.0, 1, Some(&mut width), Some(&mut height))
        .ok_or("it cannot be encoded again")?;
    let mut encoded = vec![0u8; png.size()];
    png.data(Some(&mut encoded), 0);
    let base64 = CefString::from(&base64_encode(Some(&encoded))).to_string();
    Ok(format!("data:image/png;base64,{base64}"))
}

/// The icon `plugin`'s `row` names, when it names a package file kept for it
/// (`icons_loaded`), otherwise the plugin's mark, its manifest's icon, when that was
/// kept; `None` leaves the UI page's generic plugin mark. An icon of the browser's set
/// is not drawn: the row shows the mark instead. A package icon that is not kept is
/// reported once per plugin and path, unless it is the mark's own file.
fn icon_of(plugin: &str, row: &SuggestionRow) -> Option<String> {
    let mark = MARKS.with(|m| m.borrow().get(plugin).cloned());
    let Some(path) = row.icon.as_ref().and_then(|icon| icon.package_path()) else {
        return mark.map(|(_, url)| url);
    };
    let found = ICONS.with(|i| {
        i.borrow()
            .get(plugin)
            .and_then(|icons| icons.get(path).cloned())
    });
    if found.is_some() {
        return found;
    }
    if mark.as_ref().is_some_and(|(file, _)| file == path) {
        return mark.map(|(_, url)| url);
    }
    if ICON_TOLD.with(|told| {
        told.borrow_mut()
            .insert((plugin.to_string(), path.to_string()))
    }) {
        eprintln!(
            "warning: plugin {plugin}: its row names the icon {path}, which is not in its package or was left out; the row shows the plugin mark"
        );
    }
    mark.map(|(_, url)| url)
}

/// The keywords and prefixes in use, those of plugins holding `omnibox.keyword` (a
/// keyword a search engine of the user has is left out), and the user's search engine
/// keywords. A plugin that loses its keyword or prefix is told once, in the log and with
/// a notice of its own.
fn assigned() -> (Vec<keyword::Keyword>, Vec<keyword::Keyword>, Vec<String>) {
    let plugins = plugin_hosts::keywords();
    let prefixes: Vec<(String, String)> = plugin_hosts::prefixes()
        .into_iter()
        .map(|(prefix, id)| (prefix.to_string(), id))
        .collect();
    let engines: Vec<String> = with_shell(|s| {
        s.custom_engines
            .iter()
            .filter_map(|e| e.keyword.clone())
            .collect()
    });
    let engine_refs: Vec<&str> = engines.iter().map(String::as_str).collect();
    let (keywords, taken_keywords) = keyword::assign(&as_refs(&plugins), &engine_refs);
    // An engine keyword never shadows a prefix: `keyword::route` gives input that
    // starts with an engine keyword and a space to the engine.
    let (prefixes, taken_prefixes) = keyword::assign(&as_refs(&prefixes), &[]);
    for (what, t) in taken_keywords
        .iter()
        .map(|t| ("keyword", t))
        .chain(taken_prefixes.iter().map(|t| ("prefix", t)))
    {
        let first = TAKEN_TOLD.with(|told| {
            told.borrow_mut()
                .insert((t.plugin.clone(), t.keyword.clone()))
        });
        if first {
            eprintln!(
                "warning: plugin {}: its address-bar {what} {:?} is taken by {}; typing it does not reach the plugin",
                t.plugin, t.keyword, t.by
            );
            plugin_hosts::notify(
                &t.plugin,
                &format!(
                    "Its address-bar {what} \"{}\" is taken by {}, so typing it does not reach this plugin.",
                    t.keyword,
                    if t.by == "a search engine" {
                        "one of your search engines".to_string()
                    } else {
                        plugin_hosts::plugin_name(&t.by).unwrap_or(t.by.clone())
                    }
                ),
                Vec::new(),
            );
        }
    }
    (keywords, prefixes, engines)
}

/// `list`'s pairs as `keyword::assign` takes them.
fn as_refs(list: &[(String, String)]) -> Vec<(&str, &str)> {
    list.iter()
        .map(|(k, id)| (k.as_str(), id.as_str()))
        .collect()
}

/// Where input goes (`keyword::Route`), owned.
enum Routed {
    Plugin {
        plugin: String,
        text: String,
        mode: OmniboxMode,
    },
    Engine,
    Plain,
}

impl Routed {
    fn route(&self) -> keyword::Route<'_, '_> {
        match self {
            Routed::Plugin { plugin, text, mode } => keyword::Route::Plugin {
                plugin,
                text,
                mode: *mode,
            },
            Routed::Engine => keyword::Route::Engine,
            Routed::Plain => keyword::Route::Plain,
        }
    }
}

/// Where `input` goes, with the keywords and prefixes in use (`keyword::route`).
fn route_of(input: &str) -> Routed {
    let (keywords, prefixes, engines) = assigned();
    let engines: Vec<&str> = engines.iter().map(String::as_str).collect();
    match keyword::route(input, &keywords, &prefixes, &engines) {
        keyword::Route::Plugin { plugin, text, mode } => Routed::Plugin {
            plugin: plugin.to_string(),
            text: text.to_string(),
            mode,
        },
        keyword::Route::Engine => Routed::Engine,
        keyword::Route::Plain => Routed::Plain,
    }
}

/// The next input number.
fn next_input() -> u32 {
    NEXT_INPUT.with(|n| {
        let next = n.get().wrapping_add(1);
        n.set(next);
        next
    })
}

/// Whether nothing typed in window `w` may reach a plugin: its active tab is private
/// or a protected container's, or there is none.
pub(super) fn typing_is_hidden(s: &Shell, w: WindowId) -> bool {
    s.win(w)
        .tabs
        .active()
        .and_then(|id| s.entries.get(&id))
        .is_none_or(|e| s.containers.plugin_scope(e.session) != Scope::Open)
}

/// Called with each address-bar input of window `w`, typed or pasted by the user (the
/// UI page sends nothing for the address it shows on focus). True when it is in a
/// plugin's keyword or prefix mode: the text after the keyword or prefix went to that
/// plugin (when it is text a message may carry), and the caller asks nobody else.
/// False otherwise, which ends the mode: the input then goes to the plugins granted
/// `omnibox.suggest` when `live::live_text` lets it (`send_live`), and the caller
/// lists its own rows. Nothing goes to any plugin while typing is `hidden`
/// (`typing_is_hidden`).
pub(super) fn typed(w: WindowId, input: &str, hidden: bool) -> bool {
    // Older live input is superseded, whatever this one is.
    LIVE.with(|l| l.borrow_mut().take());
    let routed = if hidden {
        Routed::Plain
    } else {
        route_of(input)
    };
    let Routed::Plugin { plugin, text, mode } = routed else {
        MODE.with(|m| m.borrow_mut().take());
        send_live(w, input, &routed, hidden);
        return false;
    };
    let input = next_input();
    let name = plugin_hosts::plugin_name(&plugin).unwrap_or_else(|| plugin.clone());
    MODE.with(|m| {
        *m.borrow_mut() = Some(Mode {
            window: w,
            plugin: plugin.clone(),
            name,
            input,
            rows: Vec::new(),
        })
    });
    match ipc::text::Text::new(&text) {
        Ok(text) => {
            if !plugin_hosts::omnibox_input(&plugin, input, text, mode) {
                eprintln!(
                    "warning: address-bar input for plugin {plugin} not sent: the plugin hosts stopped"
                );
            }
        }
        // Too long or with control characters: nothing is sent, and no row is shown.
        Err(e) => eprintln!("warning: address-bar input for plugin {plugin} not sent: {e}"),
    }
    true
}

/// Sends `input`, routed as `routed`, to every plugin granted `omnibox.suggest` as
/// live input, when `live::live_text` lets it go; window `w`'s list then waits for
/// their answers.
fn send_live(w: WindowId, input: &str, routed: &Routed, hidden: bool) {
    let plugins = plugin_hosts::live_plugins();
    if plugins.is_empty() {
        return;
    }
    // The address the field shows on focus: the active tab's.
    let shown = with_shell(|s| {
        s.win(w)
            .tabs
            .active()
            .and_then(|id| s.entries.get(&id))
            .map(|e| e.url.clone())
            .unwrap_or_default()
    });
    let Some(text) = live::live_text(input, &routed.route(), hidden, &shown) else {
        return;
    };
    let text = match ipc::text::Text::new(text) {
        Ok(text) => text,
        // Too long or with control characters: nothing is sent.
        Err(e) => {
            eprintln!("warning: live address-bar input not sent: {e}");
            return;
        }
    };
    let input = next_input();
    let mut waiting = BTreeSet::new();
    for plugin in plugins {
        if plugin_hosts::omnibox_input(&plugin, input, text.clone(), OmniboxMode::Live) {
            waiting.insert(plugin);
        } else {
            eprintln!(
                "warning: live address-bar input for plugin {plugin} not sent: the plugin hosts stopped"
            );
        }
    }
    LIVE.with(|l| {
        *l.borrow_mut() = Some(Live {
            window: w,
            input,
            sent: Instant::now(),
            waiting,
            region: Vec::new(),
            late: Vec::new(),
        })
    });
}

/// Enter on address-bar input `input` in window `w`, with no row selected: `None` when
/// it is not a plugin's keyword or prefix input (`live::enter_chooses_plugin_row`), and
/// the caller opens or searches it, also when plugins answered it as live input.
/// Otherwise the typed text is never opened or searched: the plugin's first row is
/// chosen (see `choose`), or nothing happens while it has not answered. Always `None`
/// while typing is `hidden` (`typing_is_hidden`).
pub(super) fn enter(
    w: WindowId,
    input: &str,
    hidden: bool,
) -> Option<Result<Option<String>, String>> {
    if hidden || !live::enter_chooses_plugin_row(&route_of(input).route()) {
        return None;
    }
    let answered = MODE.with(|m| {
        m.borrow()
            .as_ref()
            .is_some_and(|mode| mode.window == w && !mode.rows.is_empty())
    });
    Some(if answered { choose(w, 0) } else { Ok(None) })
}

/// Ends window `w`'s keyword or prefix mode or its live input, if it has one, and
/// clears the plugins' rows.
pub(super) fn end(w: WindowId) {
    let ended = MODE.with(|m| {
        let mut m = m.borrow_mut();
        let ours = m.as_ref().is_some_and(|mode| mode.window == w);
        if ours {
            m.take();
        }
        ours
    });
    let live_ended = LIVE.with(|l| {
        let mut l = l.borrow_mut();
        let ours = l.as_ref().is_some_and(|live| live.window == w);
        if ours {
            l.take();
        }
        ours
    });
    if ended || live_ended {
        with_shell(|s| s.suggestions.clear());
        push_state();
    }
}

/// The name of the plugin whose keyword or prefix mode window `w`'s address bar is in.
pub(super) fn keyword_name(w: WindowId) -> Option<String> {
    MODE.with(|m| {
        m.borrow()
            .as_ref()
            .filter(|mode| mode.window == w)
            .map(|mode| mode.name.clone())
    })
}

/// Row `row` of `plugin`, named `name`, as the list shows it.
fn ui_row(plugin: &str, row: &SuggestionRow, name: &str) -> UiSuggestion {
    UiSuggestion {
        icon: icon_of(plugin, row),
        kind: SuggestionKind::Plugin,
        url: row
            .url
            .as_ref()
            .map(|u| u.as_str().to_string())
            .unwrap_or_default(),
        title: row.title.as_str().to_string(),
        tab: None,
        detail: row.detail.as_ref().map(|d| d.as_str().to_string()),
        from: Some(name.to_string()),
    }
}

/// `plugin`'s rows for its input `input`. In keyword or prefix mode: shown, in place of
/// the list, ordered by score (`keyword::ordered`), when they answer the input last
/// sent to it. For live input: placed by `live_answer`. Dropped otherwise.
pub(super) fn answer(plugin: &str, input: u32, mut rows: Vec<SuggestionRow>) {
    let shown = MODE.with(|m| {
        let mut m = m.borrow_mut();
        let mode = m
            .as_mut()
            .filter(|mode| mode.plugin == plugin && mode.input == input)?;
        mode.rows = keyword::ordered(std::mem::take(&mut rows), MAX_ROWS);
        Some(
            mode.rows
                .iter()
                .map(|row| ui_row(plugin, row, &mode.name))
                .collect::<Vec<_>>(),
        )
    });
    match shown {
        Some(suggestions) => {
            with_shell(|s| s.suggestions = suggestions);
            push_state();
        }
        None => live_answer(plugin, input, rows),
    }
}

/// What a live answer changes in the list.
enum LiveChange {
    /// The region's rows, which replace the `before` plugin rows at the list's start.
    Region {
        before: usize,
        rows: Vec<live::Shown>,
    },
    /// Rows added at the end of the list.
    End(Vec<live::Shown>),
}

/// `plugin`'s answer `rows` to live input `input`: its first answer to the outstanding
/// input goes in the region or at the end of the list, as `live::placement` says for
/// the time since the input was sent, within the limits of `live::region` and
/// `live::appended`. An answer to older input, a second answer, one too late, or one
/// for a tab where typing is hidden by now is dropped.
fn live_answer(plugin: &str, input: u32, rows: Vec<SuggestionRow>) {
    let now = Instant::now();
    let Some(window) = LIVE.with(|l| {
        l.borrow()
            .as_ref()
            .filter(|live| live.input == input)
            .map(|live| live.window)
    }) else {
        return;
    };
    // The active tab may have become a private or protected one since.
    if with_shell(|s| typing_is_hidden(s, window)) {
        LIVE.with(|l| l.borrow_mut().take());
        return;
    }
    let change = LIVE.with(|l| {
        let mut l = l.borrow_mut();
        let live = l.as_mut().filter(|live| live.input == input)?;
        if !live.waiting.remove(plugin) {
            return None;
        }
        match live::placement(now.saturating_duration_since(live.sent)) {
            live::Placement::Region => {
                let before = live.region.len();
                live.region = live::region(&live.region, plugin, rows);
                Some(LiveChange::Region {
                    before,
                    rows: live.region.clone(),
                })
            }
            live::Placement::End => {
                let shown: Vec<live::Shown> =
                    live.region.iter().chain(&live.late).cloned().collect();
                let added = live::appended(&shown, plugin, rows);
                live.late.extend(added.iter().cloned());
                (!added.is_empty()).then_some(LiveChange::End(added))
            }
            live::Placement::Dropped => None,
        }
    });
    let Some(change) = change else { return };
    let ui = |shown: &[live::Shown]| -> Vec<UiSuggestion> {
        shown
            .iter()
            .map(|s| {
                let name = plugin_hosts::plugin_name(&s.plugin).unwrap_or_else(|| s.plugin.clone());
                ui_row(&s.plugin, &s.row, &name)
            })
            .collect()
    };
    match change {
        LiveChange::Region { before, rows } => {
            let rows = ui(&rows);
            with_shell(|s| {
                // The region is the list's first rows: the browser's own rows were
                // listed after the input was sent, and only live rows are inserted.
                let leading = s
                    .suggestions
                    .iter()
                    .take(before)
                    .take_while(|r| r.kind == SuggestionKind::Plugin)
                    .count();
                s.suggestions.splice(..leading, rows);
            });
        }
        LiveChange::End(rows) => {
            let rows = ui(&rows);
            with_shell(|s| s.suggestions.extend(rows));
        }
    }
    push_state();
}

/// The user chose row `index` of the list in window `w`, a plugin's: in keyword or
/// prefix mode the plugin's row `index`, for live input the row at `index` of the
/// whole list. Runs the row's command, or returns its address, to be opened, when that
/// is `https`. The mode or the live input ends either way.
pub(super) fn choose(w: WindowId, index: usize) -> Result<Option<String>, String> {
    let mode = MODE.with(|m| m.borrow_mut().take());
    if let Some(mode) = mode.filter(|mode| mode.window == w) {
        LIVE.with(|l| l.borrow_mut().take());
        with_shell(|s| s.suggestions.clear());
        push_state();
        let row = mode
            .rows
            .get(index)
            .ok_or_else(|| format!("plugin {} has no suggestion {index}", mode.plugin))?;
        return run_row(&mode.plugin, row);
    }
    let live = LIVE.with(|l| l.borrow_mut().take());
    let Some(live) = live.filter(|live| live.window == w) else {
        return Err("the address bar shows no plugin's rows".to_string());
    };
    // Live rows are the list's plugin rows, in the same order (`Live::region` and
    // `Live::late`): the row's place among them names it.
    let place = with_shell(|s| {
        let chosen = s.suggestions.get(index)?;
        (chosen.kind == SuggestionKind::Plugin).then(|| {
            s.suggestions[..index]
                .iter()
                .filter(|r| r.kind == SuggestionKind::Plugin)
                .count()
        })
    });
    with_shell(|s| s.suggestions.clear());
    push_state();
    let place = place.ok_or_else(|| format!("row {index} of the list is no plugin's"))?;
    let shown = live
        .region
        .iter()
        .chain(&live.late)
        .nth(place)
        .ok_or_else(|| format!("row {index} of the list is no plugin's"))?;
    run_row(&shown.plugin, &shown.row)
}

/// Runs `plugin`'s chosen `row`: its command, or its address, returned to be opened,
/// when that is `https`.
fn run_row(plugin: &str, row: &SuggestionRow) -> Result<Option<String>, String> {
    match (&row.key, &row.url) {
        (Some(key), _) => plugin_hosts::run_plain_command(plugin, key.clone()).map(|()| None),
        (None, Some(url)) if url.as_str().starts_with("https://") => {
            Ok(Some(url.as_str().to_string()))
        }
        (None, Some(_)) => Err(format!(
            "plugin {plugin} suggested an address that is not https"
        )),
        (None, None) => Err(format!("plugin {plugin}'s suggestion has no action")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png_of(width: u32, height: u32) -> Vec<u8> {
        let mut b = b"\x89PNG\r\n\x1a\n".to_vec();
        b.extend_from_slice(&13u32.to_be_bytes());
        b.extend_from_slice(b"IHDR");
        b.extend_from_slice(&width.to_be_bytes());
        b.extend_from_slice(&height.to_be_bytes());
        b.extend_from_slice(&[8, 6, 0, 0, 0, 0, 0, 0, 0]);
        b
    }

    #[test]
    fn a_plugins_icon_of_128_pixels_is_its_mark_but_not_a_row_icon() {
        let icon = png_of(128, 128);
        assert!(check_icon(&icon, MAX_MARK_SIDE).is_ok());
        assert!(check_icon(&icon, MAX_ICON_SIDE).is_err());
        assert!(check_icon(&png_of(MAX_MARK_SIDE, 1), MAX_MARK_SIDE).is_ok());
    }

    #[test]
    fn hostile_icons_are_refused_before_decoding() {
        // A few bytes that say the image is huge: never decoded.
        for (width, height) in [
            (MAX_MARK_SIDE + 1, 1),
            (1, MAX_MARK_SIDE + 1),
            (u32::MAX, u32::MAX),
            (0, 16),
        ] {
            let e = check_icon(&png_of(width, height), MAX_MARK_SIDE).unwrap_err();
            assert!(!e.is_empty(), "{width}x{height}");
        }
        // Not a PNG, whatever the file is called.
        let mut jpeg = vec![0xff, 0xd8, 0xff, 0xe0, 0x00, 0x04, 0, 0];
        jpeg.extend_from_slice(&[0xff, 0xc0, 0x00, 0x11, 0x08, 0, 16, 0, 16, 3, 1, 0x22, 0]);
        assert_eq!(
            check_icon(&jpeg, MAX_MARK_SIDE).unwrap_err(),
            "it is not a PNG"
        );
        assert!(check_icon(b"GIF89a\x10\x00\x10\x00", MAX_MARK_SIDE).is_err());
        // Cut short inside its header.
        for len in [0, 8, 16, 20, 23] {
            assert!(
                check_icon(&png_of(16, 16)[..len], MAX_MARK_SIDE).is_err(),
                "{len}"
            );
        }
    }
}
