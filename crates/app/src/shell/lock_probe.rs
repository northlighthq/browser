//! Asks a background page whether it holds locks other tabs of its site may wait for
//! (`memory::locks`), for the governor's `Action::Probe`.
//!
//! The three DevTools messages carry ids of the lock questions' range (`devtools_ids`),
//! above the ids CEF assigns to `execute_dev_tools_method` calls on the same browser
//! (which count up from 1) and apart from every other feature's, and go out through `send_dev_tools_message`, so that a message's id is
//! recorded before it is sent: CEF can answer inside the call. Answers are taken in a
//! posted task, never inside CEF's callback, and never logged. A question not answered
//! within `TIMEOUT` counts as "busy", so the tab is not frozen.

use super::*;
use crate::memory::locks;

/// The ids of the probes' DevTools messages; see the module docs.
const MESSAGE_IDS: std::ops::RangeInclusive<i32> = devtools_ids::LOCK_PROBE;

/// How long a page may take to answer before its question is given up.
const TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    FrameTree,
    World,
    Question,
}

/// A tab's last question about its locks.
pub(super) struct LockProbe {
    /// When the question was asked.
    sent: Instant,
    /// The page answered that it holds no lock and no database.
    free: bool,
    /// The message the question waits for, and its step.
    awaiting: Option<(Step, i32)>,
    /// Observes the page's DevTools answers while the question waits.
    observer: Option<Registration>,
}

impl LockProbe {
    /// The governor's facts at `now`: the time since the question was asked, and
    /// whether the page answered that it holds nothing.
    pub(super) fn facts(&self, now: Instant) -> (Option<Duration>, bool) {
        (Some(now.duration_since(self.sent)), self.free)
    }
}

/// Starts asking the page of tab `id` (shown by `browser`) about its locks.
pub(super) fn start_lock_probe(id: TabId, browser: &Browser, now: Instant) {
    let observer = browser
        .host()
        .and_then(|h| h.add_dev_tools_message_observer(Some(&mut ProbeObserver::new(id))));
    let watching = observer.is_some();
    let replaced = with_shell(|s| {
        let entry = s.entries.get_mut(&id)?;
        entry.lock_probe.replace(LockProbe {
            sent: now,
            free: false,
            awaiting: None,
            observer,
        })
    });
    // Dropped once the shell is no longer borrowed: dropping a registration calls CEF.
    drop(replaced);
    if !watching {
        eprintln!(
            "warning: cannot observe a tab's DevTools answers; it is not frozen while other tabs show its site"
        );
        return;
    }
    send(id, browser, Step::FrameTree, "Page.getFrameTree", "{}");
}

/// Gives up the questions not answered within `TIMEOUT`; their tabs count as busy.
pub(super) fn expire_lock_probes(now: Instant) {
    let expired: Vec<TabId> = with_shell(|s| {
        s.entries
            .iter()
            .filter(|(_, e)| {
                e.lock_probe
                    .as_ref()
                    .is_some_and(|p| p.awaiting.is_some() && now.duration_since(p.sent) > TIMEOUT)
            })
            .map(|(&id, _)| id)
            .collect()
    });
    for id in expired {
        finish(id, false);
    }
}

/// Sends the message of `step` for tab `id`, recording its id first.
fn send(id: TabId, browser: &Browser, step: Step, method: &str, params: &str) {
    let recorded = with_shell(|s| {
        let mut next = s.next_probe_message;
        let n = devtools_ids::take(&MESSAGE_IDS, &mut next);
        let probe = s.entries.get_mut(&id)?.lock_probe.as_mut()?;
        probe.awaiting = Some((step, n));
        s.next_probe_message = next;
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
        eprintln!("warning: DevTools refused a tab's question about its locks ({method})");
        finish(id, false);
    }
}

/// Ends tab `id`'s question with the page's answer (`free`: it holds nothing).
fn finish(id: TabId, free: bool) {
    let observer = with_shell(|s| {
        let probe = s.entries.get_mut(&id)?.lock_probe.as_mut()?;
        probe.awaiting = None;
        probe.free = free;
        probe.observer.take()
    });
    drop(observer);
}

/// Takes in DevTools answer `message` of tab `id`'s page. Answers to messages other
/// than the one the question waits for are ignored.
fn answer(id: TabId, message: i32, success: bool, result: &[u8]) {
    let waiting = with_shell(|s| {
        let entry = s.entries.get(&id)?;
        let (step, n) = entry.lock_probe.as_ref()?.awaiting?;
        (n == message).then(|| (step, entry.browser.clone()))
    });
    let Some((step, browser)) = waiting else {
        return;
    };
    let parsed = if success {
        serde_json::from_slice::<serde_json::Value>(result).ok()
    } else {
        None
    };
    let (Some(browser), Some(parsed)) = (browser, parsed) else {
        eprintln!("warning: a tab did not answer its question about locks ({step:?})");
        finish(id, false);
        return;
    };
    let next = match step {
        Step::FrameTree => locks::main_frame_id(&parsed).map(|frame| {
            let params = locks::isolated_world_params(frame);
            (Step::World, "Page.createIsolatedWorld", params)
        }),
        Step::World => locks::context_id(&parsed).map(|context| {
            let params = locks::question_params(context);
            (Step::Question, "Runtime.evaluate", params)
        }),
        Step::Question => {
            match locks::holds_nothing(&parsed) {
                Some(free) => finish(id, free),
                None => {
                    eprintln!("warning: a tab's answer about its locks was not understood");
                    finish(id, false);
                }
            }
            return;
        }
    };
    match next {
        Some((step, method, params)) => send(id, &browser, step, method, &params),
        None => {
            eprintln!("warning: a tab's DevTools answer was not understood ({step:?})");
            finish(id, false);
        }
    }
}

wrap_dev_tools_message_observer! {
    struct ProbeObserver {
        tab: TabId,
    }

    impl DevToolsMessageObserver {
        fn on_dev_tools_method_result(
            &self,
            _browser: Option<&mut Browser>,
            message_id: i32,
            success: i32,
            result: Option<&[u8]>,
        ) {
            if !MESSAGE_IDS.contains(&message_id) {
                return;
            }
            let result = result.unwrap_or_default().to_vec();
            let mut task = ProbeAnswerTask::new(self.tab, message_id, success == 1, result);
            if post_task(ThreadId::UI, Some(&mut task)) != 1 {
                eprintln!("error: cannot post a tab's answer about its locks");
            }
        }
    }
}

wrap_task! {
    struct ProbeAnswerTask {
        tab: TabId,
        message: i32,
        success: bool,
        result: Vec<u8>,
    }

    impl Task {
        fn execute(&self) {
            answer(self.tab, self.message, self.success, &self.result);
        }
    }
}
