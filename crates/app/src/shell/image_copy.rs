//! "Copy image" in a page's context menu (see `navigation::copied_image` for why the
//! copy is made in the image's own tab).
//!
//! The image is fetched in the tab's request context, then three DevTools messages go
//! to the tab: its frame tree, an isolated world in the main frame, and the script that
//! decodes the image and writes the clipboard. Their ids run from `FIRST_MESSAGE_ID` to
//! `LAST_MESSAGE_ID`, apart from CEF's own (which count up from 1) and every other
//! feature's (`devtools_ids`), and go out through `send_dev_tools_message`, so a message's id
//! is recorded before it is sent: CEF can answer inside the call. Answers are taken in
//! a posted task. One copy runs at a time; a new one replaces it. A failure is shown to
//! the user as a notice.

use super::*;
use crate::navigation::copied_image::{self, Source};
use crate::navigation::fetch;

/// First and last id of the copy's DevTools messages; see the module docs.
const FIRST_MESSAGE_ID: i32 = *devtools_ids::IMAGE_COPY.start();
const LAST_MESSAGE_ID: i32 = *devtools_ids::IMAGE_COPY.end();

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    FrameTree,
    World,
    Copy,
}

/// The copy under way.
pub(super) struct ImageCopy {
    /// Tells this copy from one that replaced it.
    id: u32,
    tab: TabId,
    image: Vec<u8>,
    /// The message the copy waits for, and its step.
    awaiting: Option<(Step, i32)>,
    /// Observes the tab's DevTools answers while the copy waits; held only so that
    /// dropping the copy ends the observation.
    _observer: Option<Registration>,
}

/// Copies the image at `url` that the page in `browser` shows; the image is fetched
/// first unless the address carries it.
pub(super) fn copy_image(browser: &Browser, url: &str) -> Result<(), String> {
    let tab = tab_of(browser).ok_or("the image's page is not a tab")?;
    // This copy replaces any under way, also while its image is still being fetched.
    let (id, replaced) = with_shell(|s| {
        s.next_image_copy = s.next_image_copy.wrapping_add(1);
        s.latest_image_copy = s.next_image_copy;
        (s.next_image_copy, s.image_copy.take())
    });
    // Dropped once the shell is no longer borrowed: dropping a registration calls CEF.
    drop(replaced);
    match copied_image::source(url)? {
        Source::Inline(image) => {
            start(id, tab, image);
            Ok(())
        }
        Source::Web(url) => {
            let host = browser.host().ok_or("the image's page has no browser")?;
            let context = host
                .request_context()
                .ok_or("the image's page has no request context")?;
            let referrer =
                with_shell(|s| s.entries.get(&tab).map(|e| e.url.clone())).unwrap_or_default();
            fetch::get_for_page(
                &url,
                &referrer,
                copied_image::MAX_BYTES,
                context,
                Box::new(move |outcome| {
                    let mut task = FetchedTask::new(id, tab, Arc::new(Mutex::new(Some(outcome))));
                    if post_task(ThreadId::UI, Some(&mut task)) != 1 {
                        eprintln!("error: cannot post a fetched image to the UI thread");
                    }
                }),
            )
            .map(drop)
            .map_err(|e| format!("cannot fetch the image: {e}"))
        }
    }
}

/// Starts writing `image` to the clipboard from tab `tab`, for copy `id`.
fn start(id: u32, tab: TabId, image: Vec<u8>) {
    let browser = with_shell(|s| {
        (s.latest_image_copy == id)
            .then(|| s.entries.get(&tab)?.browser.clone())
            .flatten()
    });
    let Some(browser) = browser else {
        return fail("the page is no longer open");
    };
    let Some(host) = browser.host() else {
        return fail("the page has no browser");
    };
    let observer = host.add_dev_tools_message_observer(Some(&mut CopyObserver::new(id)));
    if observer.is_none() {
        return fail("the page's developer channel cannot be observed");
    }
    let replaced = with_shell(|s| {
        s.image_copy.replace(ImageCopy {
            id,
            tab,
            image,
            awaiting: None,
            _observer: observer,
        })
    });
    drop(replaced);
    // The clipboard takes writes only from the document with the keyboard focus; the
    // menu's surface had it.
    host.set_focus(1);
    send(&browser, Step::FrameTree, "Page.getFrameTree", "{}");
}

/// Sends the message of `step`, recording its id first.
fn send(browser: &Browser, step: Step, method: &str, params: &str) {
    let recorded = with_shell(|s| {
        let n = s
            .next_image_message
            .clamp(FIRST_MESSAGE_ID, LAST_MESSAGE_ID);
        let copy = s.image_copy.as_mut()?;
        copy.awaiting = Some((step, n));
        s.next_image_message = if n >= LAST_MESSAGE_ID {
            FIRST_MESSAGE_ID
        } else {
            n + 1
        };
        Some(n)
    });
    let Some(n) = recorded else {
        return;
    };
    let message = format!(r#"{{"id":{n},"method":"{method}","params":{params}}}"#);
    let sent = browser
        .host()
        .is_some_and(|h| h.send_dev_tools_message(Some(message.as_bytes())) == 1);
    if !sent {
        finish(Err(format!("the page refused the copy ({method})")));
    }
}

/// Ends the copy under way; a failure becomes a notice.
fn finish(outcome: Result<(), String>) {
    let ended = with_shell(|s| s.image_copy.take());
    drop(ended);
    if let Err(why) = outcome {
        fail(&why);
    }
}

fn fail(why: &str) {
    eprintln!("warning: cannot copy an image: {why}");
    with_shell(|s| {
        s.notices.push(
            Level::Error,
            Topic::Downloads,
            format!("The image was not copied: {why}."),
        )
    });
    push_state();
}

/// Takes in DevTools answer `message` for copy `id`; answers to other messages, or for
/// a copy that was replaced, are ignored.
fn answer(id: u32, message: i32, success: bool, result: &[u8]) {
    let waiting = with_shell(|s| {
        let copy = s.image_copy.as_ref().filter(|c| c.id == id)?;
        let (step, n) = copy.awaiting?;
        (n == message).then(|| {
            (
                step,
                s.entries.get(&copy.tab).and_then(|e| e.browser.clone()),
            )
        })
    });
    let Some((step, browser)) = waiting else {
        return;
    };
    let parsed = success
        .then(|| serde_json::from_slice::<serde_json::Value>(result).ok())
        .flatten();
    let (Some(browser), Some(parsed)) = (browser, parsed) else {
        return finish(Err(format!("the page did not answer ({step:?})")));
    };
    match step {
        Step::FrameTree => match crate::memory::locks::main_frame_id(&parsed) {
            Some(frame) => {
                let params = copied_image::isolated_world_params(frame);
                send(&browser, Step::World, "Page.createIsolatedWorld", &params);
            }
            None => finish(Err("the page has no frame to copy from".into())),
        },
        Step::World => match crate::memory::locks::context_id(&parsed) {
            Some(context) => {
                let params = with_shell(|s| {
                    s.image_copy
                        .as_mut()
                        .map(|c| copied_image::copy_params(context, &std::mem::take(&mut c.image)))
                });
                match params {
                    Some(params) => send(&browser, Step::Copy, "Runtime.evaluate", &params),
                    None => finish(Err("the copy was replaced".into())),
                }
            }
            None => finish(Err("the page gave no place to copy from".into())),
        },
        Step::Copy => finish(copied_image::outcome(&parsed)),
    }
}

wrap_task! {
    struct FetchedTask {
        id: u32,
        tab: TabId,
        // Taken once.
        outcome: Arc<Mutex<Option<fetch::Outcome>>>,
    }

    impl Task {
        fn execute(&self) {
            let outcome = self.outcome.lock().ok().and_then(|mut o| o.take());
            if with_shell(|s| s.latest_image_copy) != self.id {
                return;
            }
            match outcome {
                Some(Ok(image)) => start(self.id, self.tab, image),
                Some(Err(e)) if e.contains("larger than") => fail(&copied_image::too_large()),
                Some(Err(e)) => fail(&format!("cannot fetch the image: {e}")),
                None => fail("the image's download ended twice"),
            }
        }
    }
}

wrap_dev_tools_message_observer! {
    struct CopyObserver {
        id: u32,
    }

    impl DevToolsMessageObserver {
        fn on_dev_tools_method_result(
            &self,
            _browser: Option<&mut Browser>,
            message_id: i32,
            success: i32,
            result: Option<&[u8]>,
        ) {
            if !(FIRST_MESSAGE_ID..=LAST_MESSAGE_ID).contains(&message_id) {
                return;
            }
            let result = result.unwrap_or_default().to_vec();
            let mut task = CopyAnswerTask::new(self.id, message_id, success == 1, result);
            if post_task(ThreadId::UI, Some(&mut task)) != 1 {
                eprintln!("error: cannot post a page's answer about a copied image");
            }
        }
    }
}

wrap_task! {
    struct CopyAnswerTask {
        id: u32,
        message: i32,
        success: bool,
        result: Vec<u8>,
    }

    impl Task {
        fn execute(&self) {
            answer(self.id, self.message, self.success, &self.result);
        }
    }
}
