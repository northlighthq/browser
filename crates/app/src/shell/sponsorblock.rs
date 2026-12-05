//! The browser's side of SponsorBlock (`docs/adr/0055-sponsorblock.md`): which video a
//! tab shows, the lookups and their answers, the segments each tab's renderer was sent,
//! and the notice with its Undo after a skip.
//!
//! The video comes from the address the browser committed for the tab's main frame,
//! never from the page. Lookups run on worker threads outside Chromium's network
//! stack, only while the feature is on, and send only a prefix of the video id's hash
//! (`media::sponsorblock`). Answers are kept per session (`sb::Lookups`), so how soon
//! a page gets its skip script says nothing about what another session looked up. A
//! renderer's report of a skip is checked against what the browser sent that tab, and
//! the notice is built from the browser's own data.

use super::*;
use crate::media::lookup;
use crate::media::sponsorblock::{
    self as sb, Answer, Category, Choices, Endpoint, Lookups, MSG_SEGMENTS, MSG_SKIPPED, MSG_UNDO,
    Segment,
};

/// How long the skip notice stays, in ms; long enough to reach its Undo.
const NOTICE_MS: i64 = 6000;
/// A report of the same skip within this time shows no second notice.
const REPEAT_GAP: Duration = Duration::from_secs(2);

/// SponsorBlock's state in the browser process; memory only, apart from `choices`.
#[derive(Default)]
pub(super) struct SponsorBlock {
    pub(super) choices: Choices,
    endpoint: Endpoint,
    /// Answers and lookups by session and video id (see `sb::Lookups`).
    lookups: Lookups<Session>,
    /// What each tab's renderer was last sent; skip reports index into it.
    sent: HashMap<TabId, Sent>,
    notice: Option<Notice>,
    next_notice: u32,
}

struct Sent {
    video: String,
    segments: Vec<Segment>,
}

/// The notice of the last skip.
struct Notice {
    id: u32,
    tab: TabId,
    video: String,
    index: usize,
    category: Category,
    start: f64,
    end: f64,
    at: Instant,
}

/// The skip notice as the UI page shows it, for the active tab only.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "camelCase")]
pub(super) struct UiSkipNotice {
    pub(super) id: u32,
    /// What was skipped, such as "sponsor".
    pub(super) label: &'static str,
    /// The segment's start and end in seconds.
    pub(super) from: f64,
    pub(super) to: f64,
}

impl SponsorBlock {
    pub(super) fn new(choices: Choices, endpoint: Endpoint) -> Self {
        Self {
            choices,
            endpoint,
            ..Self::default()
        }
    }

    /// `session` ended: its answers go with it.
    pub(super) fn session_ended(&mut self, session: Session) {
        self.lookups.forget(session);
    }

    /// The notice to show while `active` is the window's active tab.
    pub(super) fn notice_for(&self, active: Option<TabId>) -> Option<UiSkipNotice> {
        let notice = self.notice.as_ref().filter(|n| Some(n.tab) == active)?;
        Some(UiSkipNotice {
            id: notice.id,
            label: notice.category.label(),
            from: notice.start,
            to: notice.end,
        })
    }
}

/// Seconds of a monotonic clock, for the cache.
fn now_secs() -> u64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_secs()
}

enum Step {
    Send(Browser, String, Vec<Segment>),
    Lookup(Session, String),
}

/// UI thread: tab `tab` committed an address in its main frame (a new page, or a
/// same-document navigation such as YouTube's own) or finished loading one. Sends its
/// renderer the segments of the video it shows, looking them up first if needed; a
/// renderer that was sent segments of a video the tab no longer shows (or with the
/// feature off) is sent an empty list. Messages to a document that is still being set
/// up can be lost, which is why this runs again at load end.
pub(super) fn page_changed(tab: TabId) {
    let (step, notice_gone) = with_shell(|s| {
        let s = &mut *s;
        let entry = s.entries.get(&tab);
        let session = entry.map_or(Session::Default, |e| e.session);
        let state = &mut s.sponsorblock;
        let video = entry
            .filter(|_| state.choices.enabled)
            .and_then(|e| sb::video_id(&e.url, &state.endpoint));
        let notice_gone = state
            .notice
            .take_if(|n| n.tab == tab && Some(&n.video) != video.as_ref())
            .is_some();
        let browser = entry.and_then(|e| e.browser.clone());
        let step = match (video, browser) {
            (_, None) => {
                state.sent.remove(&tab);
                None
            }
            (None, Some(browser)) => state
                .sent
                .remove(&tab)
                .map(|old| Step::Send(browser, old.video, Vec::new())),
            (Some(video), Some(browser)) => match state.lookups.answer(session, &video, now_secs())
            {
                Some(Answer::Found(all)) => {
                    let chosen = sb::chosen(all, &state.choices);
                    state.sent.insert(
                        tab,
                        Sent {
                            video: video.clone(),
                            segments: chosen.clone(),
                        },
                    );
                    Some(Step::Send(browser, video, chosen))
                }
                // Not asked again until the failure expires; nothing is skipped.
                Some(Answer::Failed) => None,
                None => state
                    .lookups
                    .request(session, &video)
                    .then_some(Step::Lookup(session, video)),
            },
        };
        (step, notice_gone)
    });
    if notice_gone {
        push_state();
    }
    match step {
        Some(Step::Send(browser, video, segments)) => send_segments(&browser, &video, &segments),
        Some(Step::Lookup(session, video)) => start_lookup(session, video),
        None => {}
    }
}

/// Every tab again, after the choices changed.
fn every_tab_changed() {
    let tabs: Vec<TabId> = with_shell(|s| {
        let s = &mut *s;
        let entries = &s.entries;
        s.sponsorblock
            .sent
            .retain(|tab, _| entries.contains_key(tab));
        entries.keys().copied().collect()
    });
    for tab in tabs {
        page_changed(tab);
    }
}

fn send_segments(browser: &Browser, video: &str, segments: &[Segment]) {
    let Some(frame) = browser.main_frame() else {
        return;
    };
    let Some(mut message) = process_message_create(Some(&CefString::from(MSG_SEGMENTS))) else {
        eprintln!("error: cannot create the {MSG_SEGMENTS} message");
        return;
    };
    let (Some(args), Some(mut list)) = (message.argument_list(), list_value_create()) else {
        return;
    };
    args.set_string(0, Some(&CefString::from(video)));
    for (i, segment) in segments.iter().enumerate() {
        let Some(mut item) = list_value_create() else {
            return;
        };
        item.set_double(0, segment.span.start);
        item.set_double(1, segment.span.end);
        item.set_double(2, segment.span.video_duration);
        list.set_list(i, Some(&mut item));
    }
    args.set_list(1, Some(&mut list));
    frame.send_process_message(ProcessId::RENDERER, Some(&mut message));
}

/// Whether a tab of `session` shows `video`.
fn shown_in(
    entries: &HashMap<TabId, TabEntry>,
    endpoint: &Endpoint,
    session: Session,
    video: &str,
) -> bool {
    entries
        .values()
        .any(|e| e.session == session && sb::video_id(&e.url, endpoint).as_deref() == Some(video))
}

/// Looks up `video` for `session` on a worker thread; the answer comes back to the UI
/// thread. A thread that cannot start frees its place for the next lookup waiting.
fn start_lookup(session: Session, video: String) {
    let mut next = Some((session, video));
    while let Some((session, video)) = next.take() {
        let endpoint = with_shell(|s| s.sponsorblock.endpoint.clone());
        let id = video.clone();
        let spawned = std::thread::Builder::new()
            .name("sponsorblock".into())
            .spawn(move || {
                let result = lookup::segments(&endpoint, &id);
                to_ui(Box::new(move || lookup_done(session, id, result)));
            });
        if let Err(e) = spawned {
            eprintln!("warning: sponsorblock: cannot start a lookup thread: {e}");
            next = with_shell(|s| {
                let entries = &s.entries;
                let SponsorBlock {
                    lookups, endpoint, ..
                } = &mut s.sponsorblock;
                lookups.abandon(session, &video, |s, v| shown_in(entries, endpoint, s, v))
            });
        }
    }
}

/// UI thread: keeps the answer for `session`, sends it to every tab of that session
/// that shows the video, and starts the next lookup waiting.
fn lookup_done(session: Session, video: String, result: Result<Answer, String>) {
    let answer = result.unwrap_or_else(|e| {
        eprintln!(
            "warning: sponsorblock: {e}; no segments are skipped in this video for {} s",
            sb::FAILED_TTL
        );
        Answer::Failed
    });
    let (tabs, next): (Vec<TabId>, _) = with_shell(|s| {
        let entries = &s.entries;
        let SponsorBlock {
            lookups, endpoint, ..
        } = &mut s.sponsorblock;
        let next = lookups.finish(session, &video, answer, now_secs(), |s, v| {
            shown_in(entries, endpoint, s, v)
        });
        let tabs = entries
            .iter()
            .filter(|(_, e)| {
                e.session == session
                    && sb::video_id(&e.url, endpoint).as_deref() == Some(video.as_str())
            })
            .map(|(tab, _)| *tab)
            .collect();
        (tabs, next)
    });
    for tab in tabs {
        page_changed(tab);
    }
    if let Some((session, video)) = next {
        start_lookup(session, video);
    }
}

type Job = Box<dyn FnOnce() + Send>;

wrap_task! {
    struct OnUi {
        job: Arc<Mutex<Option<Job>>>,
    }

    impl Task {
        fn execute(&self) {
            let job = self.job.lock().ok().and_then(|mut j| j.take());
            if let Some(job) = job {
                job();
            }
        }
    }
}

fn to_ui(job: Job) {
    let mut task = OnUi::new(Arc::new(Mutex::new(Some(job))));
    if post_task(ThreadId::UI, Some(&mut task)) != 1 {
        eprintln!("error: cannot hand a SponsorBlock answer to the UI thread");
    }
}

/// Browser: a tab renderer's report that it skipped a segment ([`MSG_SKIPPED`]).
/// Returns whether the message was one. The report counts only from the tab's main
/// frame, for the video the browser sees the tab showing and was sent segments of, and
/// for a segment it sent; the notice says what the browser sent, not what the renderer
/// claims.
pub(super) fn on_tab_message(browser: &Browser, frame: &Frame, message: &ProcessMessage) -> bool {
    if CefString::from(&message.name()).to_string() != MSG_SKIPPED {
        return false;
    }
    let (Some(args), Some(tab)) = (message.argument_list(), tab_of(browser)) else {
        return true;
    };
    if frame.is_main() != 1 {
        return true;
    }
    let video = CefString::from(&args.string(0)).to_string();
    let Ok(index) = usize::try_from(args.int(1)) else {
        return true;
    };
    let shown = with_shell(|s| {
        let entry = s.entries.get(&tab)?;
        let state = &mut s.sponsorblock;
        if sb::video_id(&entry.url, &state.endpoint).as_deref() != Some(video.as_str()) {
            return None;
        }
        let segment = *state
            .sent
            .get(&tab)
            .filter(|sent| sent.video == video)?
            .segments
            .get(index)?;
        if state.notice.as_ref().is_some_and(|n| {
            n.tab == tab && n.video == video && n.index == index && n.at.elapsed() < REPEAT_GAP
        }) {
            return None;
        }
        state.next_notice = state.next_notice.wrapping_add(1);
        let id = state.next_notice;
        state.notice = Some(Notice {
            id,
            tab,
            video,
            index,
            category: segment.category,
            start: segment.span.start,
            end: segment.span.end,
            at: Instant::now(),
        });
        Some(id)
    });
    if let Some(id) = shown {
        push_state();
        schedule(NoticeExpiry::new(id), NOTICE_MS);
    }
    true
}

wrap_task! {
    struct NoticeExpiry {
        id: u32,
    }

    impl Task {
        fn execute(&self) {
            let id = self.id;
            let gone = with_shell(|s| s.sponsorblock.notice.take_if(|n| n.id == id).is_some());
            if gone {
                push_state();
            }
        }
    }
}

/// Plays the segment of notice `id` after all: its tab seeks back to the segment's
/// start and does not skip it again. A notice that is gone does nothing.
pub(super) fn undo_skip(id: u32) -> Result<(), String> {
    let target = with_shell(|s| {
        let state = &mut s.sponsorblock;
        let notice = state.notice.take_if(|n| n.id == id)?;
        state
            .sent
            .get(&notice.tab)
            .filter(|sent| sent.video == notice.video)?;
        let browser = s.entries.get(&notice.tab)?.browser.clone()?;
        Some((browser, notice.video, notice.index))
    });
    push_state();
    let Some((browser, video, index)) = target else {
        return Ok(());
    };
    let frame = browser
        .main_frame()
        .ok_or("the tab of the skip has no page")?;
    let mut message = process_message_create(Some(&CefString::from(MSG_UNDO)))
        .ok_or_else(|| format!("cannot create the {MSG_UNDO} message"))?;
    if let Some(args) = message.argument_list() {
        args.set_string(0, Some(&CefString::from(video.as_str())));
        args.set_int(1, i32::try_from(index).unwrap_or(i32::MAX));
    }
    frame.send_process_message(ProcessId::RENDERER, Some(&mut message));
    Ok(())
}

/// Replaces the choices (Settings, Privacy); open tabs that show a YouTube video are
/// sent their segments again, which looks them up when the feature was just turned on.
pub(super) fn set_sponsorblock(choices: Choices) -> Result<(), String> {
    let changed = with_shell(|s| {
        let changed = s.sponsorblock.choices != choices;
        s.sponsorblock.choices = choices;
        if !choices.enabled {
            s.sponsorblock.notice = None;
        }
        changed
    });
    if changed {
        every_tab_changed();
    }
    settings_changed(Setting::Privacy)
}
