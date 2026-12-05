//! The renderer side of SponsorBlock: seeking a tab's video past the segments the
//! browser sent.
//!
//! Nothing runs in a page until the browser sends segments for the video its main
//! frame shows ([`MSG_SEGMENTS`]), which it does only while the feature is on. Then a
//! small script is installed in the page's own JavaScript world (CEF's renderer API
//! has no isolated world; `passwords::logins::inject` explains the same constraint).
//! It reports the time updates of trusted media events to a native function and seeks
//! to the time that function returns. What keeps the page from using it:
//! - The native function and the seek function the script returns are kept in closures
//!   and in this module, never on any object the page can reach.
//! - The skip decision is made here, in Rust, against the segments the browser sent and
//!   the frame's own address: a page that feeds it false times or fake events can at
//!   most make its own video seek to the end of a segment of the video it shows, and
//!   the browser checks every skip it is told about before showing a notice.
//! - The script is installed after the page's scripts may have run, so a page could
//!   replace the built-ins it uses. That only lets the page break or fake its own
//!   skipping, which it could do anyway; the script holds no other power.

use super::sponsorblock::{self, MSG_SEGMENTS, MSG_SKIPPED, MSG_UNDO, Span};
use cef::*;
use std::cell::RefCell;
use std::collections::HashMap;
use std::time::{Duration, Instant};

/// Most frames with a record; beyond it the records are cleared, which only means
/// those frames skip nothing until the browser sends their segments again.
const MAX_FRAMES: usize = 64;
/// Shortest time between two skip reports of a frame. A page that replaced the
/// built-ins before the script was installed can call its listener with made-up
/// events; this bounds the messages it can make the renderer send.
const REPORT_GAP: Duration = Duration::from_secs(1);

/// Installs the skip script in a document; returns the function that seeks the media
/// element it last saw. Built-ins are taken once, when it is installed.
const INSTALL_SCRIPT: &str = r#"(function (native) {
  "use strict";
  const W = window, FP = Function.prototype;
  const call = FP.call.bind(FP.call);
  const desc = Object.getOwnPropertyDescriptor;
  const ME = HTMLMediaElement.prototype;
  const time = desc(ME, "currentTime"), durationOf = desc(ME, "duration").get;
  const listen = EventTarget.prototype.addEventListener;
  const targetOf = desc(Event.prototype, "target").get;
  const isMedia = (el) => { try { call(durationOf, el); return true; } catch (e) { return false; } };
  let last = null, moved = true;
  call(listen, W, "seeking", (e) => {
    if (e.isTrusted === true && call(targetOf, e) === last) moved = true;
  }, true);
  call(listen, W, "timeupdate", (e) => {
    if (e.isTrusted !== true) return;
    const el = call(targetOf, e);
    if (!isMedia(el)) return;
    if (el !== last) { last = el; moved = true; }
    const to = native(call(time.get, el), call(durationOf, el), moved);
    moved = false;
    if (typeof to === "number") call(time.set, el, to);
  }, true);
  return function (to) { if (last !== null) call(time.set, last, to); };
})"#;

/// A frame's segments and script.
struct Record {
    /// The video the segments are for, as the browser checked it.
    video: String,
    spans: Vec<Span>,
    /// Segments the user chose to play after all (the notice's Undo).
    undone: Vec<bool>,
    /// The time of the last update since the last seek.
    previous: Option<f64>,
    /// The document the script was installed in, and its seek function.
    script: Option<(V8Context, V8Value)>,
    /// When the last skip was reported to the browser.
    reported: Option<Instant>,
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

/// Renderer: handles the browser's [`MSG_SEGMENTS`] and [`MSG_UNDO`]. Returns whether
/// the message was one of them.
pub fn on_renderer_message(frame: Option<&Frame>, message: &ProcessMessage) -> bool {
    let name = CefString::from(&message.name()).to_string();
    if name != MSG_SEGMENTS && name != MSG_UNDO {
        return false;
    }
    let (Some(frame), Some(args)) = (frame, message.argument_list()) else {
        return true;
    };
    // Only for the video the frame shows now; a message for an address the frame has
    // left (or not reached yet) is dropped, and the browser sends again at load end.
    let video = CefString::from(&args.string(0)).to_string();
    if frame.is_main() != 1
        || !sponsorblock::is_video_id(&video)
        || frame_video(frame).as_deref() != Some(video.as_str())
    {
        return true;
    }
    if name == MSG_SEGMENTS {
        segments_arrived(frame, video, &args);
    } else {
        undo(frame, &video, args.int(1));
    }
    true
}

fn segments_arrived(frame: &Frame, video: String, args: &ListValue) {
    // Skip reports and Undo name segments by their index in this list, so a list with
    // any malformed entry is refused whole rather than renumbered; the browser checked
    // every entry with the same rules before sending it.
    let spans: Vec<Span> = args
        .list(1)
        .filter(|list| list.size() <= sponsorblock::MAX_SEGMENTS)
        .and_then(|list| {
            (0..list.size())
                .map(|i| {
                    let item = list.list(i).filter(|item| item.size() == 3)?;
                    Span::checked(item.double(0), item.double(1), item.double(2))
                })
                .collect()
        })
        .unwrap_or_default();
    let id = frame_id(frame);
    let wanted = !spans.is_empty();
    RECORDS.with(|records| {
        let mut records = records.borrow_mut();
        if !records.contains_key(&id) && records.len() >= MAX_FRAMES {
            records.clear();
        }
        let record = records.entry(id).or_insert_with(|| Record {
            video: String::new(),
            spans: Vec::new(),
            undone: Vec::new(),
            previous: None,
            script: None,
            reported: None,
        });
        // Undone segments are remembered by index, for this list of this video only.
        if record.video != video || record.spans != spans {
            record.previous = None;
            record.undone.clear();
        }
        record.undone.resize(spans.len(), false);
        record.video = video;
        record.spans = spans;
    });
    if wanted {
        ensure_script(frame);
    }
}

/// Installs the script in the frame's current document unless it is there already.
fn ensure_script(frame: &Frame) {
    let Some(context) = frame.v8_context() else {
        return;
    };
    let id = frame_id(frame);
    let installed = RECORDS.with(|records| {
        records
            .borrow()
            .get(&id)
            .and_then(|r| r.script.as_ref())
            .is_some_and(|(c, _)| c.is_same(Some(&mut context.clone())) == 1)
    });
    if installed || context.enter() != 1 {
        return;
    }
    let seek = (|| {
        let mut handler = SkipHandler::new();
        let native =
            v8_value_create_function(Some(&CefString::from("timeupdate")), Some(&mut handler))?;
        let mut value = None;
        let mut exception = None;
        let ok = context.eval(
            Some(&CefString::from(INSTALL_SCRIPT)),
            None,
            0,
            Some(&mut value),
            Some(&mut exception),
        );
        let install = value.filter(|_| ok == 1)?;
        install.execute_function(None, Some(&[Some(native)]))
    })();
    context.exit();
    let Some(seek) = seek.filter(|f| f.is_function() == 1) else {
        eprintln!("warning: sponsorblock: cannot install the skip script in a page");
        return;
    };
    RECORDS.with(|records| {
        if let Some(record) = records.borrow_mut().get_mut(&id) {
            record.script = Some((context, seek));
        }
    });
}

/// Seeks back to the start of segment `index` and keeps it from being skipped again.
fn undo(frame: &Frame, video: &str, index: i32) {
    let id = frame_id(frame);
    let found = RECORDS.with(|records| {
        let mut records = records.borrow_mut();
        let record = records.get_mut(&id).filter(|r| r.video == video)?;
        let index = usize::try_from(index)
            .ok()
            .filter(|i| *i < record.spans.len())?;
        record.undone[index] = true;
        record.previous = None;
        Some((record.spans[index].start, record.script.clone()?))
    });
    let Some((start, (context, seek))) = found else {
        return;
    };
    if frame
        .v8_context()
        .is_none_or(|current| current.is_same(Some(&mut context.clone())) != 1)
        || context.enter() != 1
    {
        return;
    }
    let _ = seek.execute_function(None, Some(&[v8_value_create_double(start)]));
    context.exit();
}

/// Renderer: drops the record of a frame whose document (the one the script was
/// installed in) goes away.
pub fn forget(frame: &Frame, context: &V8Context) {
    let id = frame_id(frame);
    RECORDS.with(|records| {
        let mut records = records.borrow_mut();
        let gone = records.get(&id).is_some_and(|r| {
            r.script
                .as_ref()
                .is_some_and(|(c, _)| c.is_same(Some(&mut context.clone())) == 1)
        });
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

wrap_v8_handler! {
    struct SkipHandler {}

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
            let (Some(t), Some(duration)) = (number_arg(args, 0), number_arg(args, 1)) else {
                return 1;
            };
            let moved = args
                .get(2)
                .and_then(|v| v.as_ref())
                .is_none_or(|v| v.is_bool() != 1 || v.bool_value() == 1);
            let Some(shown) = frame_video(&frame) else { return 1 };
            let id = frame_id(&frame);
            let skip = RECORDS.with(|records| {
                let mut records = records.borrow_mut();
                let record = records.get_mut(&id).filter(|r| r.video == shown)?;
                let previous = if moved { None } else { record.previous };
                let decision =
                    sponsorblock::decide(&record.spans, &record.undone, previous, t, duration);
                record.previous = Some(decision.map_or(t, |(_, to)| to));
                let (index, to) = decision?;
                let report = record.reported.is_none_or(|at| at.elapsed() >= REPORT_GAP);
                if report {
                    record.reported = Some(Instant::now());
                }
                Some((index, to, report))
            });
            let Some((index, to, report)) = skip else { return 1 };
            if let Some(retval) = retval {
                *retval = v8_value_create_double(to);
            }
            if !report {
                return 1;
            }
            if let Some(mut message) = process_message_create(Some(&CefString::from(MSG_SKIPPED))) {
                if let Some(list) = message.argument_list() {
                    list.set_string(0, Some(&CefString::from(shown.as_str())));
                    list.set_int(1, i32::try_from(index).unwrap_or(i32::MAX));
                }
                frame.send_process_message(ProcessId::BROWSER, Some(&mut message));
            }
            1
        }
    }
}
