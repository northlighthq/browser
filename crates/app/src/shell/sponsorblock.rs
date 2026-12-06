//! The browser's side of SponsorBlock (`docs/adr/0055-sponsorblock.md`): which video a
//! tab shows, the lookups and their answers, the segments each tab's renderer was sent,
//! the reports renderers send back, and the time-saved count.
//!
//! The video comes from the address the browser committed for the tab's main frame,
//! never from the page. Lookups run on worker threads outside Chromium's network
//! stack, only while the feature is on, and send only a prefix of the video id's hash
//! (`media::sponsorblock`). Answers are kept per session (`sb::Lookups`), so how soon
//! a page gets its segments says nothing about what another session looked up. A
//! renderer's report of a skip is checked against what the browser sent that tab, and
//! counts once per segment and page; nothing of it reaches the UI page but the totals.

use super::*;
use crate::media::lookup;
use crate::media::sponsorblock::{
    self as sb, Action, Answer, Category, Choices, Endpoint, Lookups, MSG_ARM, MSG_NO_PLAYER,
    MSG_SEGMENTS, MSG_SKIPPED, MSG_UNSKIPPED, Mode, Planned, Segment, Stats,
};

/// How long after a counted skip the totals are written, so that a run of skips
/// writes the settings file once.
const STATS_SAVE_MS: i64 = 10_000;

/// Whether the feature is on, for the renderer launch hook, which must not borrow the
/// shell state.
static ENABLED: AtomicBool = AtomicBool::new(false);
/// The test host, if the test switches named one; set once when the shell opens.
static TEST_HOST: OnceLock<Option<String>> = OnceLock::new();

/// The value of [`sb::RENDERER_SWITCH`] for a renderer launching now (the test host,
/// or empty), or `None` while the feature is off.
pub(crate) fn renderer_switch() -> Option<String> {
    ENABLED
        .load(Ordering::Relaxed)
        .then(|| TEST_HOST.get().and_then(|h| h.clone()).unwrap_or_default())
}

/// SponsorBlock's state in the browser process; memory only, apart from `choices` and
/// `stats`.
#[derive(Default)]
pub(super) struct SponsorBlock {
    pub(super) choices: Choices,
    pub(super) stats: Stats,
    endpoint: Endpoint,
    /// Answers and lookups by session and video id (see `sb::Lookups`).
    lookups: Lookups<Session>,
    /// What each tab's renderer was last sent; reports index into it.
    sent: HashMap<TabId, Sent>,
    /// A save of the totals is scheduled.
    save_pending: bool,
    /// The missing player was reported once already.
    warned_no_player: bool,
}

struct Sent {
    video: String,
    segments: Vec<Planned>,
    /// Segments whose skip is in the totals, so that each counts once per page.
    counted: Vec<bool>,
}

impl SponsorBlock {
    pub(super) fn new(choices: Choices, stats: Stats, endpoint: Endpoint) -> Self {
        let _ = TEST_HOST.set(endpoint.test_host.clone());
        ENABLED.store(choices.enabled, Ordering::Relaxed);
        Self {
            choices,
            stats,
            endpoint,
            ..Self::default()
        }
    }

    /// `session` ended: its answers go with it.
    pub(super) fn session_ended(&mut self, session: Session) {
        self.lookups.forget(session);
    }
}

/// Seconds of a monotonic clock, for the cache.
fn now_secs() -> u64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_secs()
}

enum Step {
    Send(Browser, String, Vec<Planned>),
    Lookup(Session, String),
}

/// UI thread: tab `tab` committed an address in its main frame (a new page, or a
/// same-document navigation such as YouTube's own) or finished loading one. Sends its
/// renderer the segments of the video it shows, looking them up first if needed; a
/// renderer that was sent segments of a video the tab no longer shows (or with the
/// feature off) is sent an empty list. Messages to a document that is still being set
/// up can be lost, which is why this runs again at load end.
pub(super) fn page_changed(tab: TabId) {
    let step = with_shell(|s| {
        let s = &mut *s;
        let entry = s.entries.get(&tab);
        let session = entry.map_or(Session::Default, |e| e.session);
        let state = &mut s.sponsorblock;
        let video = entry
            .filter(|_| state.choices.enabled)
            .and_then(|e| sb::video_id(&e.url, &state.endpoint));
        let browser = entry.and_then(|e| e.browser.clone());
        match (video, browser) {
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
                    let planned = sb::plan(all, &state.choices);
                    let same = state
                        .sent
                        .get(&tab)
                        .is_some_and(|old| old.video == video && old.segments == planned);
                    if !same {
                        state.sent.insert(
                            tab,
                            Sent {
                                video: video.clone(),
                                counted: vec![false; planned.len()],
                                segments: planned.clone(),
                            },
                        );
                    }
                    Some(Step::Send(browser, video, planned))
                }
                // Not asked again until the failure expires; nothing is acted on.
                Some(Answer::Failed) => None,
                None => state
                    .lookups
                    .request(session, &video)
                    .then_some(Step::Lookup(session, video)),
            },
        }
    });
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

fn send_segments(browser: &Browser, video: &str, segments: &[Planned]) {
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
    let index_of = |i: Option<usize>| i32::try_from(i.unwrap_or(usize::MAX)).unwrap_or(-1);
    args.set_string(0, Some(&CefString::from(video)));
    for (i, planned) in segments.iter().enumerate() {
        let Some(mut item) = list_value_create() else {
            return;
        };
        let Segment {
            category,
            action,
            span,
        } = planned.segment;
        item.set_double(0, span.start);
        item.set_double(1, span.end);
        item.set_double(2, span.video_duration);
        item.set_int(
            3,
            index_of(Category::ALL.iter().position(|c| *c == category)),
        );
        item.set_int(4, index_of(Action::ALL.iter().position(|a| *a == action)));
        item.set_int(
            5,
            index_of(Mode::ALL.iter().position(|m| *m == planned.mode)),
        );
        list.set_list(i, Some(&mut item));
    }
    args.set_list(1, Some(&mut list));
    args.set_bool(2, i32::from(REDUCED_MOTION.load(Ordering::Relaxed)));
    frame.send_process_message(ProcessId::RENDERER, Some(&mut message));
}

/// Tells the renderer of every tab's main frame whether the feature is on, so that
/// renderers launched before it was turned on install the page script's early part in
/// their next YouTube documents (renderers launched while it is on get the switch).
fn arm_renderers(on: bool) {
    let browsers: Vec<Browser> = with_shell(|s| {
        s.entries
            .values()
            .filter_map(|e| e.browser.clone())
            .collect()
    });
    let host = TEST_HOST.get().and_then(|h| h.clone()).unwrap_or_default();
    for browser in browsers {
        let Some(frame) = browser.main_frame() else {
            continue;
        };
        let Some(mut message) = process_message_create(Some(&CefString::from(MSG_ARM))) else {
            continue;
        };
        if let Some(args) = message.argument_list() {
            args.set_bool(0, i32::from(on));
            args.set_string(1, Some(&CefString::from(host.as_str())));
        }
        frame.send_process_message(ProcessId::RENDERER, Some(&mut message));
    }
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

/// Browser: a tab renderer's report ([`MSG_SKIPPED`], [`MSG_UNSKIPPED`],
/// [`MSG_NO_PLAYER`]). Returns whether the message was one. A report counts only from
/// the tab's main frame, for the video the browser sees the tab showing and sent
/// segments of, and for a skip segment it sent; each segment's skip counts once per
/// page (an Undo takes it back), and skips in private sessions are not counted.
pub(super) fn on_tab_message(browser: &Browser, frame: &Frame, message: &ProcessMessage) -> bool {
    let name = CefString::from(&message.name()).to_string();
    if name != MSG_SKIPPED && name != MSG_UNSKIPPED && name != MSG_NO_PLAYER {
        return false;
    }
    let (Some(args), Some(tab)) = (message.argument_list(), tab_of(browser)) else {
        return true;
    };
    if frame.is_main() != 1 {
        return true;
    }
    let video = CefString::from(&args.string(0)).to_string();
    if name == MSG_NO_PLAYER {
        let first = with_shell(|s| {
            let sent = s
                .sponsorblock
                .sent
                .get(&tab)
                .is_some_and(|x| x.video == video);
            let first = sent && !s.sponsorblock.warned_no_player;
            if first {
                s.sponsorblock.warned_no_player = true;
            }
            first
        });
        if first {
            eprintln!(
                "warning: sponsorblock: no YouTube player found around the video; segments are skipped but not drawn on the progress bar, and notices show in the page's corner (YouTube may have changed its player)"
            );
        }
        return true;
    }
    let Ok(index) = usize::try_from(args.int(1)) else {
        return true;
    };
    let undo = name == MSG_UNSKIPPED;
    let counted = with_shell(|s| {
        let entry = s.entries.get(&tab)?;
        if matches!(entry.session, Session::Private { .. }) {
            return None;
        }
        let state = &mut s.sponsorblock;
        if sb::video_id(&entry.url, &state.endpoint).as_deref() != Some(video.as_str()) {
            return None;
        }
        let sent = state
            .sent
            .get_mut(&tab)
            .filter(|sent| sent.video == video)?;
        let planned = sent.segments.get(index)?;
        if planned.segment.action != Action::Skip || planned.mode == Mode::Bar {
            return None;
        }
        let flag = sent.counted.get_mut(index)?;
        if *flag != undo {
            return None;
        }
        *flag = !undo;
        state.stats.count(planned.segment.span.length(), undo);
        let first = !state.save_pending;
        state.save_pending = true;
        Some(first)
    });
    if let Some(first) = counted {
        // The settings show the totals at once; the file is written once per run of
        // skips. Not `settings_changed`: no settings event for plugins, which would tell
        // them when the user watches videos.
        push_state();
        if first {
            schedule(SaveStats::new(), STATS_SAVE_MS);
        }
    }
    true
}

wrap_task! {
    struct SaveStats {}

    impl Task {
        fn execute(&self) {
            with_shell(|s| s.sponsorblock.save_pending = false);
            save_settings();
        }
    }
}

/// Replaces the choices (Settings, SponsorBlock); open tabs that show a YouTube video
/// are sent their segments again, which looks them up when the feature was just
/// turned on.
pub(super) fn set_sponsorblock(choices: Choices) -> Result<(), String> {
    let (choices, warning) = choices.sanitized();
    if let Some(warning) = warning {
        return Err(warning);
    }
    let (changed, armed) = with_shell(|s| {
        let old = s.sponsorblock.choices;
        s.sponsorblock.choices = choices;
        (
            old != choices,
            (old.enabled != choices.enabled).then_some(choices.enabled),
        )
    });
    ENABLED.store(choices.enabled, Ordering::Relaxed);
    if let Some(on) = armed {
        arm_renderers(on);
    }
    if changed {
        every_tab_changed();
    }
    settings_changed(Setting::Privacy)
}

/// Sets the time-saved totals back to zero.
pub(super) fn reset_sponsorblock_stats() -> Result<(), String> {
    with_shell(|s| s.sponsorblock.stats = Stats::default());
    push_state();
    save_settings();
    Ok(())
}
