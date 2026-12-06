//! The renderer side of SponsorBlock: the page script in YouTube documents, and the
//! decisions it asks for while a video plays.
//!
//! CEF's renderer API has no isolated world (`passwords::logins::inject` explains the
//! same constraint), so the script (`player.js`) runs in the page's own world. It is
//! installed in two steps:
//! - At document start of a YouTube page, in a renderer that knows the feature is on
//!   (the browser adds [`RENDERER_SWITCH`] to renderers launched while it is on and
//!   tells running ones with [`MSG_ARM`]), the script only takes the built-ins it needs,
//!   before the page's scripts can replace them, and returns its `activate` function
//!   to this module. Nothing is listened to and nothing is drawn: the page cannot tell.
//!   Every YouTube page gets it, not only watch pages, because YouTube reaches a watch
//!   page from its home page without loading a document.
//! - When the browser sends segments for the video the frame shows ([`MSG_SEGMENTS`]),
//!   `activate` starts listening to media events and drawing; a document created
//!   before the feature was on gets the whole script then, late.
//!
//! What keeps the page from using it:
//! - The native function the script calls and the functions it returns live in
//!   closures and in this module, never on an object the page can reach.
//! - Every decision is made here (`media::playback`), against the segments the browser
//!   sent and the frame's own address: a page that feeds the script false times can at
//!   most make its own video seek or mute within those segments.
//! - Reports to the browser (skips and undos, for the time-saved count; a missing
//!   player, for one warning) are rate-limited, and the browser checks each one.

use super::playback::{Moment, Moved, Playback, Reaction};
use super::sponsorblock::{
    self, Action, Category, MSG_ARM, MSG_NO_PLAYER, MSG_SEGMENTS, MSG_SKIPPED, MSG_UNSKIPPED, Mode,
    Planned, RENDERER_SWITCH, Segment, Span,
};
use cef::*;
use serde::Serialize;
use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// Most frames with a record; beyond it the records are cleared, which only means
/// those frames do nothing until the browser sends their segments again.
const MAX_FRAMES: usize = 64;
/// Most reports a frame sends the browser within [`REPORT_WINDOW`]; more are dropped. A
/// page that replaced the built-ins before a late install can call the script's
/// listeners with made-up events; this bounds the messages it can make the renderer
/// send, while a user's quick Undo right after a skip still counts.
const MAX_REPORTS: usize = 8;
const REPORT_WINDOW: Duration = Duration::from_secs(1);

/// The page script; see its own header.
const PAGE_SCRIPT: &str = include_str!("player.js");

/// Whether this renderer installs the early part in new YouTube documents.
static ARMED: AtomicBool = AtomicBool::new(false);
/// The test host that counts as YouTube (`--sponsorblock-video-host`), if any.
static TEST_HOST: Mutex<Option<String>> = Mutex::new(None);
static FROM_SWITCH: std::sync::Once = std::sync::Once::new();

/// A frame's document: its script and, once the browser sent them, its segments.
struct Record {
    /// The document the script was installed in.
    context: V8Context,
    /// `activate` until the script was started, then its `control` function.
    entry: V8Value,
    active: bool,
    /// The video the segments are for, as the browser checked it.
    video: String,
    playback: Playback,
    /// When the last reports were sent, for [`may_report`].
    reported: VecDeque<Instant>,
    no_player: bool,
}

/// Whether a frame that sent reports at `sent` may send one more at `now`; records it
/// if so.
fn may_report(sent: &mut VecDeque<Instant>, now: Instant) -> bool {
    while sent
        .front()
        .is_some_and(|at| now.saturating_duration_since(*at) >= REPORT_WINDOW)
    {
        sent.pop_front();
    }
    if sent.len() >= MAX_REPORTS {
        return false;
    }
    sent.push_back(now);
    true
}

thread_local! {
    /// Renderer: records by frame identifier.
    static RECORDS: RefCell<HashMap<String, Record>> = RefCell::new(HashMap::new());
}

fn frame_id(frame: &Frame) -> String {
    CefString::from(&frame.identifier()).to_string()
}

/// The video id of the frame's current address, by its path and query only (the
/// browser checked the host).
fn frame_video(frame: &Frame) -> Option<String> {
    sponsorblock::watch_id(&CefString::from(&frame.url()).to_string())
}

/// Reads [`RENDERER_SWITCH`] from this renderer's command line, once.
fn read_switch() {
    FROM_SWITCH.call_once(|| {
        let Some(line) = command_line_get_global() else {
            return;
        };
        let name = CefString::from(RENDERER_SWITCH);
        if line.has_switch(Some(&name)) == 1 {
            let host = CefString::from(&line.switch_value(Some(&name))).to_string();
            arm(true, &host);
        }
    });
}

fn arm(on: bool, test_host: &str) {
    ARMED.store(on, Ordering::Relaxed);
    if let Ok(mut host) = TEST_HOST.lock() {
        *host = (on && !test_host.is_empty()).then(|| test_host.to_string());
    }
}

/// Whether `url` is a page of YouTube (or of the test host) that gets the early part.
fn early_page(url: &str) -> bool {
    let test = TEST_HOST.lock().ok().and_then(|h| h.clone());
    sponsorblock::youtube_page(url, test.as_deref())
}

/// Renderer: a tab's main frame created the main world of a new document. Installs the
/// script's early part when this renderer is armed and the document is a YouTube page.
pub fn prepare(frame: &Frame, context: &V8Context) {
    read_switch();
    if frame.is_main() != 1 || !ARMED.load(Ordering::Relaxed) {
        return;
    }
    if !early_page(&CefString::from(&frame.url()).to_string()) {
        return;
    }
    if let Some(entry) = evaluate(context) {
        keep(frame, context.clone(), entry);
    }
}

/// Evaluates the page script in `context`; returns its `activate` function.
fn evaluate(context: &V8Context) -> Option<V8Value> {
    if context.enter() != 1 {
        return None;
    }
    let mut value = None;
    let mut exception = None;
    let ok = context.eval(
        Some(&CefString::from(PAGE_SCRIPT)),
        None,
        0,
        Some(&mut value),
        Some(&mut exception),
    );
    context.exit();
    let entry = value.filter(|v| ok == 1 && v.is_function() == 1);
    if entry.is_none() {
        eprintln!("warning: sponsorblock: cannot install the page script in a page");
    }
    entry
}

fn keep(frame: &Frame, context: V8Context, entry: V8Value) {
    let id = frame_id(frame);
    RECORDS.with(|records| {
        let mut records = records.borrow_mut();
        if !records.contains_key(&id) && records.len() >= MAX_FRAMES {
            records.clear();
        }
        records.insert(
            id,
            Record {
                context,
                entry,
                active: false,
                video: String::new(),
                playback: Playback::new(Vec::new()),
                reported: VecDeque::new(),
                no_player: false,
            },
        );
    });
}

/// Renderer: handles the browser's [`MSG_ARM`] and [`MSG_SEGMENTS`]. Returns whether the
/// message was one of them.
pub fn on_renderer_message(frame: Option<&Frame>, message: &ProcessMessage) -> bool {
    let name = CefString::from(&message.name()).to_string();
    if name == MSG_ARM {
        read_switch();
        if let Some(args) = message.argument_list() {
            arm(
                args.bool(0) == 1,
                &CefString::from(&args.string(1)).to_string(),
            );
        }
        return true;
    }
    if name != MSG_SEGMENTS {
        return false;
    }
    let (Some(frame), Some(args)) = (frame, message.argument_list()) else {
        return true;
    };
    let video = CefString::from(&args.string(0)).to_string();
    let items = read_items(&args);
    // Segments only for the video the frame shows now: a message for an address the
    // frame has left (or not reached yet) is dropped, and the browser sends again at
    // load end. Taking segments away is always allowed.
    let shows = frame_video(frame).as_deref() == Some(video.as_str());
    if frame.is_main() != 1 || !sponsorblock::is_video_id(&video) || (!items.is_empty() && !shows) {
        return true;
    }
    segments_arrived(frame, video, items, args.bool(2) == 1);
    true
}

/// The segments of a [`MSG_SEGMENTS`] message. Reports name segments by their index in
/// this list, so a list with any malformed entry is refused whole rather than
/// renumbered; the browser checked every entry with the same rules before sending it.
fn read_items(args: &ListValue) -> Vec<Planned> {
    let index = |list: &ListValue, i: usize| usize::try_from(list.int(i)).ok();
    args.list(1)
        .filter(|list| list.size() <= sponsorblock::MAX_SEGMENTS)
        .and_then(|list| {
            (0..list.size())
                .map(|i| {
                    let item = list.list(i).filter(|item| item.size() == 6)?;
                    let category = *Category::ALL.get(index(&item, 3)?)?;
                    let action = *Action::ALL.get(index(&item, 4)?)?;
                    let mode = *Mode::ALL.get(index(&item, 5)?)?;
                    if !category.allows(action) {
                        return None;
                    }
                    let span =
                        Span::checked(action, item.double(0), item.double(1), item.double(2))?;
                    Some(Planned {
                        segment: Segment {
                            category,
                            action,
                            span,
                        },
                        mode,
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// A segment as the page script draws and names it.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PageSegment {
    start: f64,
    end: f64,
    action: &'static str,
    mode: &'static str,
    label: &'static str,
    /// What a full-video label says ("Sponsored video").
    full_label: &'static str,
    colour: &'static str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PageData {
    segments: Vec<PageSegment>,
    reduced_motion: bool,
}

/// The data the page script gets: built here from the renderer's own tables, never
/// from text of the answer.
fn page_data(items: &[Planned], reduced_motion: bool) -> String {
    let segments = items
        .iter()
        .map(|p| PageSegment {
            start: p.segment.span.start,
            end: p.segment.span.end,
            action: p.segment.action.api_name(),
            mode: match p.mode {
                Mode::Auto => "auto",
                Mode::Manual => "manual",
                Mode::Bar => "bar",
            },
            label: p.segment.category.label(),
            full_label: p.segment.category.full_label(),
            colour: p.segment.category.colour(),
        })
        .collect();
    serde_json::to_string(&PageData {
        segments,
        reduced_motion,
    })
    .unwrap_or_else(|_| r#"{"segments":[],"reducedMotion":false}"#.to_string())
}

fn segments_arrived(frame: &Frame, video: String, items: Vec<Planned>, reduced_motion: bool) {
    let id = frame_id(frame);
    let wanted = !items.is_empty();
    // A document without the early part gets the whole script now, late.
    let current = frame.v8_context();
    let has_script = RECORDS.with(|records| {
        records.borrow().get(&id).is_some_and(|r| {
            current
                .as_ref()
                .is_some_and(|c| r.context.is_same(Some(&mut c.clone())) == 1)
        })
    });
    if !has_script {
        if !wanted {
            return;
        }
        let Some(context) = current else { return };
        let Some(entry) = evaluate(&context) else {
            return;
        };
        keep(frame, context, entry);
    }
    let data = page_data(&items, reduced_motion);
    // Decide what to call outside the borrow: the script can call back into this module.
    let step = RECORDS.with(|records| {
        let mut records = records.borrow_mut();
        let record = records.get_mut(&id)?;
        let same = record.video == video && record.playback.items() == items.as_slice();
        if same && record.active {
            return None;
        }
        let undo = record.playback.finish();
        record.video = video;
        record.playback = Playback::new(items);
        let first = !record.active;
        if first && !wanted {
            return None;
        }
        record.active = true;
        Some((record.context.clone(), record.entry.clone(), first, undo))
    });
    let Some((context, entry, first, undo)) = step else {
        return;
    };
    if context.enter() != 1 {
        return;
    }
    if first {
        let native = v8_value_create_function(
            Some(&CefString::from("sponsorblock")),
            Some(&mut Native::new()),
        );
        let control = entry.execute_function(
            None,
            Some(&[
                native,
                v8_value_create_string(Some(&CefString::from(data.as_str()))),
            ]),
        );
        context.exit();
        match control.filter(|c| c.is_function() == 1) {
            Some(control) => RECORDS.with(|records| {
                if let Some(record) = records.borrow_mut().get_mut(&id) {
                    record.entry = control;
                }
            }),
            None => {
                eprintln!("warning: sponsorblock: the page script did not start in a page");
                RECORDS.with(|records| records.borrow_mut().remove(&id));
            }
        }
        return;
    }
    let string = |s: &str| v8_value_create_string(Some(&CefString::from(s)));
    if undo != Reaction::default() {
        let json = serde_json::to_string(&undo).unwrap_or_default();
        let _ = entry.execute_function(None, Some(&[string("apply"), string(&json)]));
    }
    let _ = entry.execute_function(None, Some(&[string("segments"), string(&data)]));
    context.exit();
}

/// Renderer: drops the record of a frame whose document (the one the script was
/// installed in) goes away.
pub fn forget(frame: &Frame, context: &V8Context) {
    let id = frame_id(frame);
    RECORDS.with(|records| {
        let mut records = records.borrow_mut();
        let gone = records
            .get(&id)
            .is_some_and(|r| r.context.is_same(Some(&mut context.clone())) == 1);
        if gone {
            records.remove(&id);
        }
    });
}

fn number_arg(args: &[Option<V8Value>], index: usize) -> Option<f64> {
    let value = args.get(index)?.as_ref()?;
    (value.is_double() == 1 || value.is_int() == 1 || value.is_uint() == 1)
        .then(|| value.double_value())
}

fn bool_arg(args: &[Option<V8Value>], index: usize) -> bool {
    args.get(index)
        .and_then(|v| v.as_ref())
        .is_some_and(|v| v.is_bool() == 1 && v.bool_value() == 1)
}

fn index_arg(args: &[Option<V8Value>], index: usize) -> Option<usize> {
    let n = number_arg(args, index)?;
    (n.fract() == 0.0 && (0.0..sponsorblock::MAX_SEGMENTS as f64).contains(&n))
        .then_some(n as usize)
}

/// The media element's state as the script reports it: time, duration and muted
/// at `first`, `first + 1`, `first + 2`.
fn moment_arg(args: &[Option<V8Value>], first: usize, moved: Moved, ad: bool) -> Option<Moment> {
    Some(Moment {
        t: number_arg(args, first)?,
        duration: number_arg(args, first + 1)?,
        muted: bool_arg(args, first + 2),
        moved,
        ad,
    })
}

fn send(frame: &Frame, name: &str, video: &str, index: Option<usize>) {
    if let Some(mut message) = process_message_create(Some(&CefString::from(name))) {
        if let Some(list) = message.argument_list() {
            list.set_string(0, Some(&CefString::from(video)));
            if let Some(index) = index {
                list.set_int(1, i32::try_from(index).unwrap_or(i32::MAX));
            }
        }
        frame.send_process_message(ProcessId::BROWSER, Some(&mut message));
    }
}

wrap_v8_handler! {
    struct Native {}

    impl V8Handler {
        fn execute(
            &self,
            _name: Option<&CefString>,
            _object: Option<&mut V8Value>,
            arguments: Option<&[Option<V8Value>]>,
            retval: Option<&mut Option<V8Value>>,
            _exception: Option<&mut CefString>,
        ) -> i32 {
            let Some(args) = arguments else { return 1 };
            let Some(frame) = v8_context_get_current_context().and_then(|c| c.frame()) else {
                return 1;
            };
            let Some(kind) = args
                .first()
                .and_then(|v| v.as_ref())
                .filter(|v| v.is_string() == 1)
                .map(|v| CefString::from(&v.string_value()).to_string())
            else {
                return 1;
            };
            let shown = frame_video(&frame);
            let id = frame_id(&frame);
            let mut reports: Vec<(&'static str, Option<usize>)> = Vec::new();
            let mut video = String::new();
            let reaction = RECORDS.with(|records| {
                let mut records = records.borrow_mut();
                let record = records.get_mut(&id)?;
                if kind == "noplayer" {
                    if !record.no_player && !record.video.is_empty() {
                        record.no_player = true;
                        reports.push((MSG_NO_PLAYER, None));
                        video = record.video.clone();
                    }
                    return None;
                }
                // Only for the video the frame shows now (YouTube changes videos without
                // loading a document; the browser sends the new segments).
                if shown.as_deref() != Some(record.video.as_str()) {
                    return None;
                }
                video = record.video.clone();
                let p = &mut record.playback;
                let r = match kind.as_str() {
                    "tick" => {
                        let moved = match number_arg(args, 4).map(|n| n as i64) {
                            Some(0) => Moved::No,
                            Some(1) => Moved::Seek,
                            _ => Moved::Start,
                        };
                        p.tick(moment_arg(args, 1, moved, bool_arg(args, 5))?)
                    }
                    "act" => p.act(index_arg(args, 1)?, moment_arg(args, 2, Moved::No, false)?),
                    "undo" => p.undo(index_arg(args, 1)?, moment_arg(args, 2, Moved::No, false)?),
                    "dismiss" => {
                        p.dismiss(index_arg(args, 1)?);
                        return None;
                    }
                    "unmuted" => p.unmuted_by_user(),
                    "ours" => Reaction {
                        ours: p.ours(number_arg(args, 1)?),
                        ..Reaction::default()
                    },
                    _ => return None,
                };
                let due = r.skipped.is_some() || r.unskipped.is_some();
                if due && may_report(&mut record.reported, Instant::now()) {
                    if let Some(i) = r.skipped {
                        reports.push((MSG_SKIPPED, Some(i)));
                    }
                    if let Some(i) = r.unskipped {
                        reports.push((MSG_UNSKIPPED, Some(i)));
                    }
                }
                Some(r)
            });
            for (name, index) in reports {
                send(&frame, name, &video, index);
            }
            if let (Some(r), Some(retval)) = (reaction, retval) {
                let json = serde_json::to_string(&r).unwrap_or_default();
                *retval = v8_value_create_string(Some(&CefString::from(json.as_str())));
            }
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_page_gets_names_and_colours_from_the_tables_not_the_answer() {
        let items = [Planned {
            segment: Segment {
                category: Category::Sponsor,
                action: Action::Skip,
                span: Span {
                    start: 2.0,
                    end: 12.0,
                    video_duration: 30.0,
                },
            },
            mode: Mode::Auto,
        }];
        assert_eq!(
            page_data(&items, true),
            r##"{"segments":[{"start":2.0,"end":12.0,"action":"skip","mode":"auto","label":"Sponsor","fullLabel":"Sponsored video","colour":"#00d400"}],"reducedMotion":true}"##
        );
    }

    #[test]
    fn reports_are_bounded_per_second_without_dropping_a_quick_undo() {
        let start = Instant::now();
        let mut sent = VecDeque::new();
        // A skip and its Undo a moment later both go.
        assert!(may_report(&mut sent, start));
        assert!(may_report(&mut sent, start + Duration::from_millis(50)));
        for i in 2..MAX_REPORTS {
            assert!(may_report(
                &mut sent,
                start + Duration::from_millis(100 + i as u64)
            ));
        }
        // A page making up events gets no more within the second.
        assert!(!may_report(&mut sent, start + Duration::from_millis(500)));
        assert!(!may_report(&mut sent, start + Duration::from_millis(999)));
        // A second after the first, there is room for one again.
        assert!(may_report(&mut sent, start + Duration::from_millis(1000)));
        assert!(!may_report(&mut sent, start + Duration::from_millis(1001)));
    }

    #[test]
    fn the_page_script_is_one_expression_without_html_strings() {
        // Evaluated for its value (the `activate` function), and YouTube enforces
        // Trusted Types, which make any `innerHTML` throw.
        let script = PAGE_SCRIPT.trim_end();
        assert!(script.ends_with("})()"));
        for forbidden in [
            "innerHTML",
            "outerHTML",
            "insertAdjacentHTML",
            "document.write",
            "eval(",
        ] {
            assert!(!script.contains(forbidden), "{forbidden}");
        }
    }
}
