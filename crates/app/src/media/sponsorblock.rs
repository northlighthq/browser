//! SponsorBlock: which parts of a YouTube video to skip, from the segments its community
//! marked (`docs/adr/0055-sponsorblock.md`).
//!
//! Everything here is pure: recognising a watch page and its video id, the privacy-
//! preserving lookup address (a short prefix of the SHA-256 of the video id, never the
//! id), reading the API's answer as hostile input, the answers and lookups of each
//! session and the skip decision the renderer makes on every time update. The network
//! request is in
//! `lookup`, the page side in `skipper` and the browser's side in `shell::sponsorblock`.
//!
//! The data is SponsorBlock's (`https://sponsor.ajay.app`), under CC BY-NC-SA 4.0 unless
//! its author grants otherwise; the settings attribute it (`ui/src/settings/privacy.tsx`).

use crate::security::guard::Switch;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::hash::Hash;

/// The public API's origin.
pub const API_ORIGIN: &str = "https://sponsor.ajay.app";

/// Hex characters of the video id's SHA-256 sent in a lookup. The API documents 5 to 32
/// for `GET /api/skipSegments/:sha256HashPrefix` and recommends 5 (wiki.sponsor.ajay.app,
/// API Docs); the server answers with every video whose hash starts with them.
pub const PREFIX_LEN: usize = 5;

/// Hosts whose watch pages are looked up. Only the main frame of a tab is: embedded
/// players on other sites and `youtube-nocookie.com` are not (see the ADR).
const YOUTUBE_HOSTS: &[&str] = &["www.youtube.com", "youtube.com", "m.youtube.com"];

/// Most segments kept for one video; a real video has a handful.
pub const MAX_SEGMENTS: usize = 64;
/// Largest answer read: a five-character prefix matches a few dozen videos at most.
pub const MAX_BODY_BYTES: u64 = 1024 * 1024;
/// Latest time a segment may end, in seconds (two days, beyond any video's length).
const MAX_TIME: f64 = 2.0 * 24.0 * 3600.0;

/// A segment is skipped only while the media element's duration is within this many
/// seconds of the duration the segment was marked on. YouTube plays its ads in the same
/// element as the video, and thumbnails play previews in other elements; both have
/// other durations.
pub const DURATION_TOLERANCE: f64 = 2.0;
/// Segments with less than this left to play are not skipped (seconds).
pub const MIN_SKIP: f64 = 0.5;
/// Playback that starts within this many seconds after a segment's start (a video that
/// begins with one, a seek to just its start) counts as entering it (seconds).
pub const ENTRY_WINDOW: f64 = 1.0;
/// Largest step between two time updates that still counts as playback crossing a
/// segment's start; the page reports seeks, so this only guards against gaps (seconds).
pub const MAX_STEP: f64 = 5.0;

/// How long an answer is used before asking again (seconds).
pub const FOUND_TTL: u64 = 30 * 60;
/// How long a failed lookup is not repeated (seconds).
pub const FAILED_TTL: u64 = 60;
/// Most videos whose answers are kept; beyond it the oldest is dropped.
pub const MAX_CACHED: usize = 512;

/// Process message from the browser to a tab's main frame: the video id the browser
/// checked and the segments to skip, as lists of `[start, end, video duration]`.
pub const MSG_SEGMENTS: &str = "sponsorblock.segments";
/// Process message from a tab's renderer: the video id and the index of the segment it
/// skipped, into the list the browser last sent.
pub const MSG_SKIPPED: &str = "sponsorblock.skipped";
/// Process message from the browser: the video id and the index of a skipped segment to
/// play after all; the renderer seeks back to its start and does not skip it again.
pub const MSG_UNDO: &str = "sponsorblock.undo";

/// A kind of segment, as the API names it. Only the kinds the settings offer; the API's
/// others (`poi_highlight`, `exclusive_access`, `chapter`) are not skips.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Category {
    Sponsor,
    Selfpromo,
    Interaction,
    Intro,
    Outro,
    Preview,
    MusicOfftopic,
    Filler,
}

impl Category {
    pub const ALL: [Category; 8] = [
        Category::Sponsor,
        Category::Selfpromo,
        Category::Interaction,
        Category::Intro,
        Category::Outro,
        Category::Preview,
        Category::MusicOfftopic,
        Category::Filler,
    ];

    /// The API's name of the category.
    pub fn api_name(self) -> &'static str {
        match self {
            Category::Sponsor => "sponsor",
            Category::Selfpromo => "selfpromo",
            Category::Interaction => "interaction",
            Category::Intro => "intro",
            Category::Outro => "outro",
            Category::Preview => "preview",
            Category::MusicOfftopic => "music_offtopic",
            Category::Filler => "filler",
        }
    }

    /// The category of an API name; `None` for names this browser does not skip.
    pub fn from_api(name: &str) -> Option<Category> {
        Category::ALL.into_iter().find(|c| c.api_name() == name)
    }

    /// What the skip notice calls a segment of this category ("Skipped {label}").
    pub fn label(self) -> &'static str {
        match self {
            Category::Sponsor => "sponsor",
            Category::Selfpromo => "self-promotion",
            Category::Interaction => "interaction reminder",
            Category::Intro => "intro",
            Category::Outro => "outro",
            Category::Preview => "preview",
            Category::MusicOfftopic => "non-music section",
            Category::Filler => "filler",
        }
    }
}

/// The user's choices, kept in `settings.json` as `sponsorblock`. Off unless the user
/// turns it on; then only sponsor segments are skipped until other categories are.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS, rename = "SponsorBlockChoices"))]
#[serde(default, deny_unknown_fields)]
pub struct Choices {
    /// Look up and skip segments. Nothing is sent while it is off.
    pub enabled: bool,
    pub sponsor: bool,
    pub selfpromo: bool,
    pub interaction: bool,
    pub intro: bool,
    pub outro: bool,
    pub preview: bool,
    pub music_offtopic: bool,
    pub filler: bool,
}

impl Default for Choices {
    fn default() -> Self {
        Self {
            enabled: false,
            sponsor: true,
            selfpromo: false,
            interaction: false,
            intro: false,
            outro: false,
            preview: false,
            music_offtopic: false,
            filler: false,
        }
    }
}

impl Choices {
    /// Whether segments of `category` are skipped: the feature is on and so is the
    /// category.
    pub fn skips(&self, category: Category) -> bool {
        self.enabled
            && match category {
                Category::Sponsor => self.sponsor,
                Category::Selfpromo => self.selfpromo,
                Category::Interaction => self.interaction,
                Category::Intro => self.intro,
                Category::Outro => self.outro,
                Category::Preview => self.preview,
                Category::MusicOfftopic => self.music_offtopic,
                Category::Filler => self.filler,
            }
    }
}

/// Where lookups go and which host counts as YouTube, replaced only on throwaway
/// profiles by the end-to-end test's fake server (`--sponsorblock-api`,
/// `--sponsorblock-video-host`, refused on the real profile by `guard`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Endpoint {
    /// Origin of the API, without a trailing slash.
    pub api: String,
    /// A host whose watch pages count as YouTube's, over http too.
    pub test_host: Option<String>,
}

impl Default for Endpoint {
    fn default() -> Self {
        Self {
            api: API_ORIGIN.to_string(),
            test_host: None,
        }
    }
}

impl Endpoint {
    /// Lookups refuse plain http, except to the test's fake server.
    pub fn https_only(&self) -> bool {
        self.test_host.is_none()
    }
}

/// The endpoint the test switches name, if any. Both switches are given together or not
/// at all; a value that is not a bare origin or host name, or a switch given twice with
/// different values, is refused rather than ignored, so a test never reaches the real
/// API by mistake.
pub fn test_endpoint(switches: &[Switch]) -> Result<Option<Endpoint>, String> {
    let api = single_value(switches, "sponsorblock-api")?;
    let host = single_value(switches, "sponsorblock-video-host")?;
    match (api, host) {
        (None, None) => Ok(None),
        (Some(api), Some(host)) => {
            let rest = api
                .strip_prefix("http://")
                .or_else(|| api.strip_prefix("https://"))
                .ok_or("--sponsorblock-api needs an http or https origin")?;
            let (name, port) = rest.split_once(':').unwrap_or((rest, ""));
            if !is_host_name(name) || !port.bytes().all(|b| b.is_ascii_digit()) || port.len() > 5 {
                return Err(format!(
                    "--sponsorblock-api needs an origin without a path, such as http://127.0.0.1:8080, not {api:?}"
                ));
            }
            if !is_host_name(&host) {
                return Err(format!(
                    "--sponsorblock-video-host needs a host name, not {host:?}"
                ));
            }
            Ok(Some(Endpoint {
                api,
                test_host: Some(host),
            }))
        }
        _ => Err(
            "--sponsorblock-api and --sponsorblock-video-host are only accepted together"
                .to_string(),
        ),
    }
}

fn single_value(switches: &[Switch], name: &str) -> Result<Option<String>, String> {
    let mut found: Option<String> = None;
    for switch in switches.iter().filter(|s| s.name == name) {
        let value = switch
            .value
            .clone()
            .filter(|v| !v.is_empty())
            .ok_or_else(|| format!("--{name} needs a value"))?;
        match &found {
            Some(other) if *other != value => {
                return Err(format!("--{name} is given twice with different values"));
            }
            _ => found = Some(value),
        }
    }
    Ok(found)
}

fn is_host_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 253
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'.' || b == b'-')
}

/// Whether `id` has the form of a YouTube video id: eleven characters of the URL-safe
/// base64 alphabet.
pub fn is_video_id(id: &str) -> bool {
    id.len() == 11
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Scheme, lower-case host and the rest (path and query, without the fragment) of an
/// http or https URL; `None` for anything else, including URLs with credentials.
fn split_url(url: &str) -> Option<(&str, String, &str)> {
    let url = url.split('#').next().unwrap_or("");
    let (scheme, rest) = url.split_once("://")?;
    if scheme != "https" && scheme != "http" {
        return None;
    }
    let end = rest.find(['/', '?']).unwrap_or(rest.len());
    let (authority, tail) = rest.split_at(end);
    if authority.contains('@') {
        return None;
    }
    let host = match authority.rsplit_once(':') {
        Some((host, port)) if port.bytes().all(|b| b.is_ascii_digit()) => host,
        _ => authority,
    };
    Some((scheme, host.to_ascii_lowercase(), tail))
}

/// The video id of a watch page's path and query (`/watch?v=<id>`), whatever the host.
/// The renderer uses it to check the browser's message against its frame's address; a
/// `v` given twice with different values is refused.
pub fn watch_id(url: &str) -> Option<String> {
    let (_, _, tail) = split_url(url)?;
    let (path, query) = tail.split_once('?')?;
    if path != "/watch" {
        return None;
    }
    let mut found: Option<&str> = None;
    for pair in query.split('&') {
        if let Some(value) = pair.strip_prefix("v=") {
            if found.is_some_and(|f| f != value) {
                return None;
            }
            found = Some(value);
        }
    }
    found.filter(|id| is_video_id(id)).map(str::to_string)
}

/// The video id of `url` if it is a YouTube watch page over https, or a watch page on
/// the endpoint's test host.
pub fn video_id(url: &str, endpoint: &Endpoint) -> Option<String> {
    let (scheme, host, _) = split_url(url)?;
    let youtube = scheme == "https" && YOUTUBE_HOSTS.contains(&host.as_str());
    let test = endpoint.test_host.as_deref() == Some(host.as_str());
    if youtube || test { watch_id(url) } else { None }
}

/// The lower-case hex SHA-256 of a video id.
fn full_hash(id: &str) -> String {
    ring::digest::digest(&ring::digest::SHA256, id.as_bytes())
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// The first [`PREFIX_LEN`] hex characters of the SHA-256 of `id`: all a lookup sends.
pub fn hash_prefix(id: &str) -> String {
    let mut hash = full_hash(id);
    hash.truncate(PREFIX_LEN);
    hash
}

/// The lookup address for `id`: the hash prefix, and every category the settings offer
/// whatever the user chose, so that requests tell nothing about the choices and the
/// cache serves them all. `actionType` is left to the API's default, `skip`.
pub fn lookup_url(api: &str, id: &str) -> String {
    let names: Vec<String> = Category::ALL
        .iter()
        .map(|c| format!("%22{}%22", c.api_name()))
        .collect();
    format!(
        "{api}/api/skipSegments/{}?categories=%5B{}%5D",
        hash_prefix(id),
        names.join("%2C")
    )
}

/// The times of a segment, in seconds.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Span {
    pub start: f64,
    pub end: f64,
    /// The duration of the video when the segment was marked; 0 when unknown.
    pub video_duration: f64,
}

impl Span {
    /// The span, if its times can be used: finite, `0 <= start < end <= MAX_TIME`, and a
    /// finite, non-negative video duration (negative or missing reads as unknown).
    pub fn checked(start: f64, end: f64, video_duration: f64) -> Option<Span> {
        let usable =
            start.is_finite() && end.is_finite() && start >= 0.0 && start < end && end <= MAX_TIME;
        let video_duration = if video_duration.is_finite() && video_duration > 0.0 {
            video_duration
        } else {
            0.0
        };
        usable.then_some(Span {
            start,
            end,
            video_duration,
        })
    }
}

/// A segment of a video to skip.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Segment {
    pub category: Category,
    pub span: Span,
}

/// The segments of `id` in an answer of `GET /api/skipSegments/:prefix`: an array of
/// videos sharing the prefix, of which only the entry whose `videoID` is `id` is kept
/// (the same as matching the full hash). Segments of unknown categories, with an
/// `actionType` other than `skip` (`mute`, `full`, `poi`, `chapter`), or unusable times
/// are dropped; at most [`MAX_SEGMENTS`] are kept, in order of their start. Fails only
/// when the answer is not an array.
pub fn parse_answer(body: &str, id: &str) -> Result<Vec<Segment>, String> {
    let value: serde_json::Value =
        serde_json::from_str(body).map_err(|e| format!("the answer is not JSON: {e}"))?;
    let videos = value
        .as_array()
        .ok_or("the answer is not a list of videos")?;
    let Some(video) = videos
        .iter()
        .find(|v| v.get("videoID").and_then(|v| v.as_str()) == Some(id))
    else {
        return Ok(Vec::new());
    };
    let Some(segments) = video.get("segments").and_then(|s| s.as_array()) else {
        return Ok(Vec::new());
    };
    let mut kept: Vec<Segment> = segments
        .iter()
        .filter_map(|s| {
            let category = Category::from_api(s.get("category")?.as_str()?)?;
            // The API's default action is `skip`; an answer without the field means it.
            match s.get("actionType") {
                None => {}
                Some(action) if action.as_str() == Some("skip") => {}
                Some(_) => return None,
            }
            let times = s.get("segment")?.as_array()?;
            if times.len() != 2 {
                return None;
            }
            let duration = s
                .get("videoDuration")
                .and_then(|d| d.as_f64())
                .unwrap_or(0.0);
            let span = Span::checked(times[0].as_f64()?, times[1].as_f64()?, duration)?;
            Some(Segment { category, span })
        })
        .take(MAX_SEGMENTS)
        .collect();
    kept.sort_by(|a, b| a.span.start.total_cmp(&b.span.start));
    Ok(kept)
}

/// The segments of `all` that `choices` skips.
pub fn chosen(all: &[Segment], choices: &Choices) -> Vec<Segment> {
    all.iter()
        .filter(|s| choices.skips(s.category))
        .copied()
        .collect()
}

/// Where to seek on a time update, if playback just entered a segment: the index of
/// the segment and the time to seek to.
///
/// - `t` is the media element's current time and `duration` its duration; nothing is
///   skipped while either is not a finite number, or the duration is 0.
/// - `previous` is the time of the element's last update, `None` after a seek or for a
///   new element. A segment is entered when playback crosses its start (`previous`
///   before it, `t` at or after it, at most [`MAX_STEP`] apart) or `t` is within
///   [`ENTRY_WINDOW`] of its start; a seek into the middle of a segment is the user's
///   choice and is not undone.
/// - The start is inclusive and the end exclusive; a segment with less than
///   [`MIN_SKIP`] left is not skipped.
/// - Segments marked on a video of another duration (beyond [`DURATION_TOLERANCE`]) and
///   those in `undone` are never skipped.
/// - Overlapping or adjacent segments are skipped together, to the furthest end; the
///   target is never past `duration`.
pub fn decide(
    spans: &[Span],
    undone: &[bool],
    previous: Option<f64>,
    t: f64,
    duration: f64,
) -> Option<(usize, f64)> {
    if !t.is_finite() || !duration.is_finite() || duration <= 0.0 || t < 0.0 {
        return None;
    }
    let previous = previous.filter(|p| p.is_finite());
    let usable = |i: usize, s: &Span| {
        !undone.get(i).copied().unwrap_or(false)
            && (s.video_duration == 0.0
                || (s.video_duration - duration).abs() <= DURATION_TOLERANCE)
    };
    let (index, first) = spans.iter().enumerate().find(|(i, s)| {
        let inside = s.start <= t && t < s.end && s.end - t >= MIN_SKIP;
        let crossed = previous.is_some_and(|p| p < s.start && t - p <= MAX_STEP);
        inside && (crossed || t - s.start <= ENTRY_WINDOW) && usable(*i, s)
    })?;
    let mut target = first.end;
    for _ in 0..spans.len() {
        let further = spans
            .iter()
            .enumerate()
            .filter(|(i, s)| usable(*i, s) && s.start <= target && target < s.end)
            .map(|(_, s)| s.end)
            .fold(target, f64::max);
        if further <= target {
            break;
        }
        target = further;
    }
    Some((index, target.min(duration)))
}

/// What a lookup found: the segments of the video (possibly none), or that it failed.
#[derive(Debug, Clone, PartialEq)]
pub enum Answer {
    Found(Vec<Segment>),
    Failed,
}

/// Answers by video id, in memory only (which videos the user watched is browsing data,
/// never written to the profile). Times are seconds of a monotonic clock the caller
/// passes in.
#[derive(Debug, Default)]
pub struct Cache {
    entries: HashMap<String, (u64, Answer)>,
}

impl Cache {
    /// The answer for `id` if it is still fresh at `now`: [`FOUND_TTL`] for segments
    /// (none included), [`FAILED_TTL`] for a failure.
    pub fn get(&self, id: &str, now: u64) -> Option<&Answer> {
        let (at, answer) = self.entries.get(id)?;
        let ttl = match answer {
            Answer::Found(_) => FOUND_TTL,
            Answer::Failed => FAILED_TTL,
        };
        (now.saturating_sub(*at) < ttl).then_some(answer)
    }

    /// Keeps `answer` for `id`, dropping expired entries and then the oldest when more
    /// than [`MAX_CACHED`] would be kept.
    pub fn put(&mut self, id: &str, answer: Answer, now: u64) {
        self.entries.retain(|_, (at, a)| {
            let ttl = match a {
                Answer::Found(_) => FOUND_TTL,
                Answer::Failed => FAILED_TTL,
            };
            now.saturating_sub(*at) < ttl
        });
        if !self.entries.contains_key(id)
            && self.entries.len() >= MAX_CACHED
            && let Some(oldest) = self
                .entries
                .iter()
                .min_by_key(|(_, (at, _))| *at)
                .map(|(k, _)| k.clone())
        {
            self.entries.remove(&oldest);
        }
        self.entries.insert(id.to_string(), (now, answer));
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.entries.len()
    }
}

/// Most lookups running at once, each on a thread of its own for up to the lookup's
/// timeout; more wait in a queue.
pub const MAX_RUNNING: usize = 2;
/// Most lookups waiting; one more drops the oldest waiting, since the newest is the
/// video the user just went to.
pub const MAX_QUEUED: usize = 8;

/// Answers and lookups, kept apart per session `S` (a request context: the default
/// one, a container, a private session). A page can time when its skip script is
/// installed: at once for a cached answer, after the network otherwise. One cache for
/// every session would let a page in one session learn which videos another session
/// looked up, linking the two; with a cache per session, timing tells it only about
/// its own. Lookups are also bounded: [`MAX_RUNNING`] at once, [`MAX_QUEUED`] waiting,
/// so a page that changes its address through ever new video ids costs at most that.
#[derive(Debug)]
pub struct Lookups<S> {
    caches: HashMap<S, Cache>,
    running: Vec<(S, String)>,
    queued: VecDeque<(S, String)>,
}

impl<S> Default for Lookups<S> {
    fn default() -> Self {
        Self {
            caches: HashMap::new(),
            running: Vec::new(),
            queued: VecDeque::new(),
        }
    }
}

impl<S: Copy + Eq + Hash> Lookups<S> {
    /// The answer for `id` in `session` if it is still fresh at `now` (see [`Cache`]).
    pub fn answer(&self, session: S, id: &str, now: u64) -> Option<&Answer> {
        self.caches.get(&session)?.get(id, now)
    }

    /// Asks for a lookup of `id` in `session`, which has no fresh answer. Returns
    /// whether the caller starts it now; otherwise it waits (or already runs or waits).
    pub fn request(&mut self, session: S, id: &str) -> bool {
        self.caches.entry(session).or_default();
        let key = (session, id.to_string());
        if self.running.contains(&key) || self.queued.contains(&key) {
            return false;
        }
        if self.running.len() < MAX_RUNNING {
            self.running.push(key);
            return true;
        }
        if self.queued.len() >= MAX_QUEUED {
            self.queued.pop_front();
        }
        self.queued.push_back(key);
        false
    }

    /// The lookup of `id` in `session` ended with `answer` at `now`: keeps the answer
    /// unless the session ended meanwhile. Returns the next lookup to start, skipping
    /// the waiting ones no longer `wanted` (no tab of their session shows the video).
    pub fn finish(
        &mut self,
        session: S,
        id: &str,
        answer: Answer,
        now: u64,
        wanted: impl Fn(S, &str) -> bool,
    ) -> Option<(S, String)> {
        if let Some(cache) = self.caches.get_mut(&session) {
            cache.put(id, answer, now);
        }
        self.abandon(session, id, wanted)
    }

    /// The lookup of `id` in `session` ended without an answer to keep (it could not
    /// start). Returns the next lookup to start, as [`Lookups::finish`] does.
    pub fn abandon(
        &mut self,
        session: S,
        id: &str,
        wanted: impl Fn(S, &str) -> bool,
    ) -> Option<(S, String)> {
        self.running.retain(|(s, i)| !(*s == session && i == id));
        while self.running.len() < MAX_RUNNING {
            let (s, i) = self.queued.pop_front()?;
            if wanted(s, &i) {
                self.running.push((s, i.clone()));
                return Some((s, i));
            }
        }
        None
    }

    /// `session` ended: its answers and waiting lookups go, and the answer of one still
    /// running is dropped when it comes.
    pub fn forget(&mut self, session: S) {
        self.caches.remove(&session);
        self.queued.retain(|(s, _)| *s != session);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::security::guard::parse_switches;

    // Expected hashes from `printf %s <id> | sha256sum`, not from this code.
    #[test]
    fn hash_prefix_is_the_start_of_the_ids_sha256() {
        assert_eq!(hash_prefix("dQw4w9WgXcQ"), "5f6b0");
        assert_eq!(hash_prefix("jNQXAC9IVRw"), "67454");
        // FIPS 180-2's "abc" vector: ba7816bf...
        assert_eq!(
            full_hash("abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(hash_prefix("abc"), "ba781");
        assert_eq!(hash_prefix("abc").len(), PREFIX_LEN);
    }

    #[test]
    fn the_lookup_address_carries_the_prefix_and_never_the_id() {
        let url = lookup_url(API_ORIGIN, "dQw4w9WgXcQ");
        assert!(url.starts_with("https://sponsor.ajay.app/api/skipSegments/5f6b0?"));
        assert!(!url.contains("dQw4w9WgXcQ"));
        assert!(!url.contains("5f6b0b"), "only the prefix is sent");
        // Every category, whatever the user chose.
        for category in Category::ALL {
            assert!(url.contains(&format!("%22{}%22", category.api_name())));
        }
        assert!(url.ends_with("%22filler%22%5D"));
    }

    const ID: &str = "dQw4w9WgXcQ";

    #[test]
    fn watch_pages_of_youtube_have_a_video_id() {
        let official = Endpoint::default();
        for url in [
            "https://www.youtube.com/watch?v=dQw4w9WgXcQ",
            "https://youtube.com/watch?v=dQw4w9WgXcQ&t=42s",
            "https://m.youtube.com/watch?feature=share&v=dQw4w9WgXcQ#comments",
            "https://WWW.YouTube.com:443/watch?v=dQw4w9WgXcQ",
            "https://www.youtube.com/watch?v=dQw4w9WgXcQ&v=dQw4w9WgXcQ",
        ] {
            assert_eq!(video_id(url, &official).as_deref(), Some(ID), "{url}");
        }
    }

    #[test]
    fn other_pages_have_no_video_id() {
        let official = Endpoint::default();
        for url in [
            "http://www.youtube.com/watch?v=dQw4w9WgXcQ",
            "https://www.youtube.com/",
            "https://www.youtube.com/shorts/dQw4w9WgXcQ",
            "https://www.youtube.com/embed/dQw4w9WgXcQ",
            "https://www.youtube.com/watch?v=",
            "https://www.youtube.com/watch?v=short",
            "https://www.youtube.com/watch?v=dQw4w9WgXc%51",
            "https://www.youtube.com/watch?v=dQw4w9WgXcQx",
            "https://www.youtube.com/watch?v=dQw4w9WgXcQ&v=jNQXAC9IVRw",
            "https://www.youtube.com/watch/?v=dQw4w9WgXcQ",
            "https://www.youtube.com.evil.example/watch?v=dQw4w9WgXcQ",
            "https://evil.example/watch?v=dQw4w9WgXcQ",
            "https://www.youtube.com@evil.example/watch?v=dQw4w9WgXcQ",
            "https://user@www.youtube.com/watch?v=dQw4w9WgXcQ",
            "https://www.youtube-nocookie.com/watch?v=dQw4w9WgXcQ",
            "https://evil.example/?u=https://www.youtube.com/watch?v=dQw4w9WgXcQ",
            "javascript:https://www.youtube.com/watch?v=dQw4w9WgXcQ",
            "data:text/html,https://www.youtube.com/watch?v=dQw4w9WgXcQ",
            "",
        ] {
            assert_eq!(video_id(url, &official), None, "{url}");
        }
    }

    #[test]
    fn the_test_host_counts_as_youtube_over_http_only_when_named() {
        let test = Endpoint {
            api: "http://127.0.0.1:9".into(),
            test_host: Some("sb.localhost".into()),
        };
        assert_eq!(
            video_id("http://sb.localhost:8123/watch?v=dQw4w9WgXcQ", &test).as_deref(),
            Some(ID)
        );
        assert_eq!(
            video_id(
                "http://sb.localhost:8123/watch?v=dQw4w9WgXcQ",
                &Endpoint::default()
            ),
            None
        );
        assert_eq!(
            video_id("http://other.localhost/watch?v=dQw4w9WgXcQ", &test),
            None
        );
        assert!(!test.https_only());
        assert!(Endpoint::default().https_only());
    }

    #[test]
    fn the_renderer_reads_the_id_whatever_the_host() {
        assert_eq!(
            watch_id("http://sb.localhost:1/watch?v=dQw4w9WgXcQ").as_deref(),
            Some(ID)
        );
        assert_eq!(watch_id("http://sb.localhost:1/?v=dQw4w9WgXcQ"), None);
        assert_eq!(watch_id("file:///watch?v=dQw4w9WgXcQ"), None);
    }

    #[test]
    fn test_switches_come_together_and_hold_bare_origins() {
        let ok = parse_switches([
            "--user-data-dir=/tmp/x",
            "--sponsorblock-api=http://127.0.0.1:8123",
            "--sponsorblock-video-host=sb.localhost",
        ]);
        assert_eq!(
            test_endpoint(&ok),
            Ok(Some(Endpoint {
                api: "http://127.0.0.1:8123".into(),
                test_host: Some("sb.localhost".into())
            }))
        );
        assert_eq!(
            test_endpoint(&parse_switches(["--user-data-dir=/tmp/x"])),
            Ok(None)
        );
        for bad in [
            &["--sponsorblock-api=http://127.0.0.1:8123"][..],
            &["--sponsorblock-video-host=sb.localhost"],
            &[
                "--sponsorblock-api=http://127.0.0.1:8123/api",
                "--sponsorblock-video-host=sb.localhost",
            ],
            &[
                "--sponsorblock-api=ftp://127.0.0.1",
                "--sponsorblock-video-host=sb.localhost",
            ],
            &[
                "--sponsorblock-api=http://a@b",
                "--sponsorblock-video-host=sb.localhost",
            ],
            &[
                "--sponsorblock-api=http://127.0.0.1:8123",
                "--sponsorblock-video-host=sb.localhost/x",
            ],
            &[
                "--sponsorblock-api=http://127.0.0.1:8123",
                "--sponsorblock-video-host=SB.localhost",
            ],
            &[
                "--sponsorblock-api",
                "--sponsorblock-video-host=sb.localhost",
            ],
            &[
                "--sponsorblock-api=http://127.0.0.1:1",
                "--sponsorblock-api=http://127.0.0.1:2",
                "--sponsorblock-video-host=sb.localhost",
            ],
        ] {
            assert!(
                test_endpoint(&parse_switches(bad.iter().copied())).is_err(),
                "{bad:?}"
            );
        }
    }

    #[test]
    fn video_ids_are_eleven_url_safe_characters() {
        assert!(is_video_id("dQw4w9WgXcQ"));
        assert!(is_video_id("a-b_c-d_e-f"));
        for bad in [
            "",
            "dQw4w9WgXc",
            "dQw4w9WgXcQQ",
            "dQw4w9WgXc/",
            "dQw4w9WgXc ",
            "dQw4w9WgXcé",
        ] {
            assert!(!is_video_id(bad), "{bad}");
        }
    }

    #[test]
    fn the_settings_skip_sponsors_only_once_turned_on() {
        let off = Choices::default();
        for category in Category::ALL {
            assert!(!off.skips(category), "{category:?} while off");
        }
        let on = Choices {
            enabled: true,
            ..Choices::default()
        };
        for category in Category::ALL {
            assert_eq!(
                on.skips(category),
                category == Category::Sponsor,
                "{category:?}"
            );
        }
        let everything = Choices {
            enabled: true,
            sponsor: true,
            selfpromo: true,
            interaction: true,
            intro: true,
            outro: true,
            preview: true,
            music_offtopic: true,
            filler: true,
        };
        for category in Category::ALL {
            assert!(everything.skips(category), "{category:?}");
        }
        let without_sponsor = Choices {
            sponsor: false,
            filler: true,
            ..on
        };
        assert!(!without_sponsor.skips(Category::Sponsor));
        assert!(without_sponsor.skips(Category::Filler));
    }

    #[test]
    fn category_names_round_trip() {
        for category in Category::ALL {
            assert_eq!(Category::from_api(category.api_name()), Some(category));
        }
        assert_eq!(Category::from_api("poi_highlight"), None);
        assert_eq!(Category::from_api("SPONSOR"), None);
    }

    fn segment(category: Category, start: f64, end: f64) -> Segment {
        Segment {
            category,
            span: Span {
                start,
                end,
                video_duration: 300.0,
            },
        }
    }

    #[test]
    fn the_answer_keeps_only_the_requested_videos_skips() {
        let body = r#"[
          {"videoID": "AAAAAAAAAAA", "hash": "5f6b0aaa", "segments": [
            {"segment": [1, 2], "UUID": "x", "category": "sponsor", "actionType": "skip", "videoDuration": 10}
          ]},
          {"videoID": "dQw4w9WgXcQ", "segments": [
            {"segment": [60.5, 90], "UUID": "b", "category": "selfpromo", "actionType": "skip", "locked": 0, "votes": 3, "videoDuration": 300, "description": ""},
            {"segment": [10, 20.25], "UUID": "a", "category": "sponsor", "actionType": "skip", "videoDuration": 300},
            {"segment": [30, 40], "UUID": "c", "category": "sponsor", "actionType": "mute", "videoDuration": 300},
            {"segment": [0, 300], "UUID": "d", "category": "sponsor", "actionType": "full", "videoDuration": 300},
            {"segment": [42, 42], "UUID": "e", "category": "poi_highlight", "actionType": "poi", "videoDuration": 300},
            {"segment": [100, 110], "UUID": "f", "category": "chapter", "actionType": "chapter", "videoDuration": 300},
            {"segment": [120, 130], "UUID": "g", "category": "filler", "videoDuration": 300}
          ]}
        ]"#;
        let found = parse_answer(body, ID).unwrap();
        assert_eq!(
            found,
            vec![
                segment(Category::Sponsor, 10.0, 20.25),
                segment(Category::Selfpromo, 60.5, 90.0),
                segment(Category::Filler, 120.0, 130.0),
            ]
        );
        assert_eq!(parse_answer(body, "jNQXAC9IVRw").unwrap(), vec![]);
    }

    #[test]
    fn hostile_answers_give_no_segments_or_an_error() {
        // Not a list: an error, which means no skipping.
        for body in [
            "",
            "null",
            "{}",
            r#"{"videoID":"dQw4w9WgXcQ"}"#,
            "\"x\"",
            "[",
            "Not Found",
        ] {
            assert!(parse_answer(body, ID).is_err(), "{body}");
        }
        // Malformed entries and segments are dropped one by one.
        for body in [
            "[]",
            "[null, 1, \"x\"]",
            r#"[{"videoID": 5}]"#,
            r#"[{"videoID": "dQw4w9WgXcQ"}]"#,
            r#"[{"videoID": "dQw4w9WgXcQ", "segments": {}}]"#,
            r#"[{"videoID": "dQw4w9WgXcQ", "segments": [null, 1, [], {}]}]"#,
            r#"[{"videoID": "dQw4w9WgXcQ", "segments": [{"segment": [5], "category": "sponsor"}]}]"#,
            r#"[{"videoID": "dQw4w9WgXcQ", "segments": [{"segment": [5, 6, 7], "category": "sponsor"}]}]"#,
            r#"[{"videoID": "dQw4w9WgXcQ", "segments": [{"segment": ["5", "6"], "category": "sponsor"}]}]"#,
            r#"[{"videoID": "dQw4w9WgXcQ", "segments": [{"segment": [6, 5], "category": "sponsor"}]}]"#,
            r#"[{"videoID": "dQw4w9WgXcQ", "segments": [{"segment": [-1, 5], "category": "sponsor"}]}]"#,
            r#"[{"videoID": "dQw4w9WgXcQ", "segments": [{"segment": [5, 5], "category": "sponsor"}]}]"#,
            r#"[{"videoID": "dQw4w9WgXcQ", "segments": [{"segment": [1, 1e300], "category": "sponsor"}]}]"#,
            r#"[{"videoID": "dQw4w9WgXcQ", "segments": [{"segment": [1, 5], "category": 1}]}]"#,
            r#"[{"videoID": "dQw4w9WgXcQ", "segments": [{"segment": [1, 5], "category": "sponsor", "actionType": 1}]}]"#,
            r#"[{"videoID": "dQw4w9WgXcQ", "segments": [{"segment": [1, 5]}]}]"#,
            r#"[{"videoID": "dQw4w9WgXcq", "segments": [{"segment": [1, 5], "category": "sponsor"}]}]"#,
        ] {
            assert_eq!(parse_answer(body, ID), Ok(vec![]), "{body}");
        }
        // A bad duration reads as unknown, not as a reason to drop the segment.
        let body = r#"[{"videoID": "dQw4w9WgXcQ", "segments": [{"segment": [1, 5], "category": "sponsor", "videoDuration": -3}]}]"#;
        assert_eq!(parse_answer(body, ID).unwrap()[0].span.video_duration, 0.0);
    }

    #[test]
    fn an_answer_keeps_at_most_the_segment_limit() {
        let many: Vec<String> = (0..200)
            .map(|i| {
                format!(
                    r#"{{"segment": [{i}, {}], "category": "sponsor"}}"#,
                    i as f64 + 0.5
                )
            })
            .collect();
        let body = format!(
            r#"[{{"videoID": "dQw4w9WgXcQ", "segments": [{}]}}]"#,
            many.join(",")
        );
        assert_eq!(parse_answer(&body, ID).unwrap().len(), MAX_SEGMENTS);
    }

    #[test]
    fn chosen_keeps_the_categories_the_user_skips() {
        let all = [
            segment(Category::Sponsor, 1.0, 2.0),
            segment(Category::Intro, 0.0, 1.0),
            segment(Category::Filler, 3.0, 4.0),
        ];
        assert_eq!(chosen(&all, &Choices::default()), vec![]);
        let on = Choices {
            enabled: true,
            filler: true,
            ..Choices::default()
        };
        assert_eq!(chosen(&all, &on), vec![all[0], all[2]]);
    }

    fn span(start: f64, end: f64) -> Span {
        Span {
            start,
            end,
            video_duration: 100.0,
        }
    }

    #[test]
    fn playback_crossing_a_start_skips_to_the_end() {
        let spans = [span(10.0, 20.0)];
        // Just before: nothing. At the start (inclusive): skip.
        assert_eq!(decide(&spans, &[], Some(9.5), 9.75, 100.0), None);
        assert_eq!(
            decide(&spans, &[], Some(9.75), 10.0, 100.0),
            Some((0, 20.0))
        );
        // Crossed between two updates, later in the segment.
        assert_eq!(decide(&spans, &[], Some(9.9), 13.0, 100.0), Some((0, 20.0)));
        // At the end (exclusive): nothing.
        assert_eq!(decide(&spans, &[], Some(19.9), 20.0, 100.0), None);
        // With less than MIN_SKIP left: nothing.
        let short = [span(10.0, 12.0)];
        assert_eq!(
            decide(&short, &[], Some(9.9), 12.0 - MIN_SKIP, 100.0),
            Some((0, 12.0))
        );
        assert_eq!(
            decide(&short, &[], Some(9.9), 12.0 - MIN_SKIP + 0.01, 100.0),
            None
        );
    }

    #[test]
    fn a_seek_into_the_middle_is_not_undone() {
        let spans = [span(10.0, 20.0)];
        // After a seek (no previous time) only the entry window counts.
        assert_eq!(decide(&spans, &[], None, 15.0, 100.0), None);
        assert_eq!(
            decide(&spans, &[], None, 10.0 + ENTRY_WINDOW, 100.0),
            Some((0, 20.0))
        );
        assert_eq!(
            decide(&spans, &[], None, 10.0 + ENTRY_WINDOW + 0.01, 100.0),
            None
        );
        // A jump larger than MAX_STEP is no playback crossing.
        assert_eq!(decide(&spans, &[], Some(2.0), 15.0, 100.0), None);
        // Inside already (previous time after the start): playback continues there.
        assert_eq!(decide(&spans, &[], Some(14.75), 15.0, 100.0), None);
    }

    #[test]
    fn a_video_starting_with_a_segment_skips_it() {
        assert_eq!(
            decide(&[span(0.0, 8.0)], &[], None, 0.25, 100.0),
            Some((0, 8.0))
        );
    }

    #[test]
    fn undone_segments_and_other_durations_are_never_skipped() {
        let spans = [span(10.0, 20.0)];
        assert_eq!(decide(&spans, &[true], Some(9.9), 10.1, 100.0), None);
        assert_eq!(
            decide(&spans, &[false], Some(9.9), 10.1, 100.0),
            Some((0, 20.0))
        );
        // An ad of 15 s plays in the same element: not the marked video.
        assert_eq!(decide(&spans, &[], Some(9.9), 10.1, 15.0), None);
        assert_eq!(
            decide(&spans, &[], Some(9.9), 10.1, 100.0 + DURATION_TOLERANCE),
            Some((0, 20.0))
        );
        assert_eq!(
            decide(
                &spans,
                &[],
                Some(9.9),
                10.1,
                100.0 - DURATION_TOLERANCE - 0.1
            ),
            None
        );
        // An unknown duration does not hold the skip back.
        let unknown = [Span {
            start: 10.0,
            end: 20.0,
            video_duration: 0.0,
        }];
        assert_eq!(
            decide(&unknown, &[], Some(9.9), 10.1, 15.0),
            Some((0, 15.0))
        );
    }

    #[test]
    fn overlapping_segments_skip_to_the_furthest_end() {
        let spans = [
            span(10.0, 20.0),
            span(18.0, 30.0),
            span(30.0, 35.0),
            span(50.0, 60.0),
        ];
        assert_eq!(decide(&spans, &[], Some(9.9), 10.1, 100.0), Some((0, 35.0)));
        // An undone link breaks the chain.
        assert_eq!(
            decide(&spans, &[false, true], Some(9.9), 10.1, 100.0),
            Some((0, 20.0))
        );
        // Never past the end of the media.
        assert_eq!(
            decide(&[span(90.0, 120.0)], &[], Some(89.9), 90.1, 100.0),
            Some((0, 100.0))
        );
    }

    #[test]
    fn nonsense_times_skip_nothing() {
        let spans = [span(10.0, 20.0)];
        for (t, duration) in [
            (f64::NAN, 100.0),
            (10.1, f64::NAN),
            (10.1, f64::INFINITY),
            (f64::INFINITY, 100.0),
            (10.1, 0.0),
            (-1.0, 100.0),
        ] {
            assert_eq!(
                decide(&spans, &[], Some(9.9), t, duration),
                None,
                "{t} {duration}"
            );
        }
        assert_eq!(decide(&spans, &[], Some(f64::NAN), 15.0, 100.0), None);
        assert_eq!(decide(&[], &[], Some(9.9), 10.1, 100.0), None);
    }

    #[test]
    fn spans_refuse_unusable_times() {
        assert!(Span::checked(1.0, 2.0, 10.0).is_some());
        assert_eq!(
            Span::checked(1.0, 2.0, f64::NAN).unwrap().video_duration,
            0.0
        );
        for (s, e) in [
            (2.0, 1.0),
            (1.0, 1.0),
            (-0.1, 1.0),
            (f64::NAN, 1.0),
            (0.0, f64::INFINITY),
            (0.0, MAX_TIME + 1.0),
        ] {
            assert!(Span::checked(s, e, 10.0).is_none(), "{s} {e}");
        }
    }

    #[test]
    fn answers_expire_and_failures_sooner() {
        let mut cache = Cache::default();
        let found = Answer::Found(vec![segment(Category::Sponsor, 1.0, 2.0)]);
        cache.put(ID, found.clone(), 1000);
        cache.put("jNQXAC9IVRw", Answer::Failed, 1000);
        assert_eq!(cache.get(ID, 1000), Some(&found));
        assert_eq!(cache.get(ID, 1000 + FOUND_TTL - 1), Some(&found));
        assert_eq!(cache.get(ID, 1000 + FOUND_TTL), None);
        assert_eq!(
            cache.get("jNQXAC9IVRw", 1000 + FAILED_TTL - 1),
            Some(&Answer::Failed)
        );
        assert_eq!(cache.get("jNQXAC9IVRw", 1000 + FAILED_TTL), None);
        assert_eq!(cache.get("AAAAAAAAAAA", 1000), None);
        // No segments is an answer too, kept as long as segments.
        cache.put("AAAAAAAAAAA", Answer::Found(vec![]), 1000);
        assert_eq!(
            cache.get("AAAAAAAAAAA", 1000 + FOUND_TTL - 1),
            Some(&Answer::Found(vec![]))
        );
        // A clock that went back (it never should) does not make an entry eternal.
        assert_eq!(cache.get(ID, 0), Some(&found));
    }

    #[test]
    fn the_cache_is_bounded_and_drops_the_oldest() {
        let mut cache = Cache::default();
        for i in 0..MAX_CACHED {
            cache.put(&format!("{i:011}"), Answer::Found(vec![]), i as u64);
        }
        assert_eq!(cache.len(), MAX_CACHED);
        cache.put("newnewnewne", Answer::Found(vec![]), MAX_CACHED as u64);
        assert_eq!(cache.len(), MAX_CACHED);
        assert_eq!(cache.get(&format!("{:011}", 0), MAX_CACHED as u64), None);
        assert!(
            cache
                .get(&format!("{:011}", 1), MAX_CACHED as u64)
                .is_some()
        );
        assert!(cache.get("newnewnewne", MAX_CACHED as u64).is_some());
        // Expired entries go first.
        cache.put("latelatelat", Answer::Failed, MAX_CACHED as u64 + FOUND_TTL);
        assert_eq!(cache.len(), 1);
    }

    const DEFAULT: u32 = 0;
    const PRIVATE: u32 = 1;
    const ANY: fn(u32, &str) -> bool = |_, _| true;

    #[test]
    fn an_answer_in_one_session_is_no_answer_in_another() {
        let mut lookups = Lookups::default();
        let found = Answer::Found(vec![segment(Category::Sponsor, 1.0, 2.0)]);
        assert!(lookups.request(DEFAULT, ID));
        lookups.finish(DEFAULT, ID, found.clone(), 1000, ANY);
        assert_eq!(lookups.answer(DEFAULT, ID, 1000), Some(&found));
        // The private session looks the video up itself, as if nobody had.
        assert_eq!(lookups.answer(PRIVATE, ID, 1000), None);
        assert!(lookups.request(PRIVATE, ID));
        // A failure is kept per session too.
        lookups.finish(PRIVATE, ID, Answer::Failed, 1000, ANY);
        assert_eq!(lookups.answer(PRIVATE, ID, 1000), Some(&Answer::Failed));
        assert_eq!(lookups.answer(DEFAULT, ID, 1000), Some(&found));
    }

    #[test]
    fn a_running_lookup_in_one_session_does_not_hold_back_another() {
        let mut lookups = Lookups::default();
        assert!(lookups.request(DEFAULT, ID));
        // The same video in the same session waits for the running lookup...
        assert!(!lookups.request(DEFAULT, ID));
        // ...but another session starts its own.
        assert!(lookups.request(PRIVATE, ID));
    }

    #[test]
    fn an_ended_session_loses_its_answers_and_a_late_answer_is_dropped() {
        let mut lookups = Lookups::default();
        assert!(lookups.request(PRIVATE, ID));
        lookups.forget(PRIVATE);
        lookups.finish(PRIVATE, ID, Answer::Found(vec![]), 1000, ANY);
        assert_eq!(lookups.answer(PRIVATE, ID, 1000), None);
        assert!(lookups.request(DEFAULT, "jNQXAC9IVRw"));
        lookups.finish(DEFAULT, "jNQXAC9IVRw", Answer::Found(vec![]), 1000, ANY);
        lookups.forget(DEFAULT);
        assert_eq!(lookups.answer(DEFAULT, "jNQXAC9IVRw", 1000), None);
    }

    /// The ids `0000000000n`, distinct for each `n`.
    fn id(n: usize) -> String {
        format!("{n:011}")
    }

    #[test]
    fn lookups_are_bounded_and_the_oldest_waiting_is_dropped() {
        let mut lookups = Lookups::default();
        let started: Vec<bool> = (0..MAX_RUNNING + MAX_QUEUED + 3)
            .map(|n| lookups.request(DEFAULT, &id(n)))
            .collect();
        // Only the first ones start; the rest wait, at most MAX_QUEUED of them.
        assert!(started[..MAX_RUNNING].iter().all(|s| *s));
        assert!(started[MAX_RUNNING..].iter().all(|s| !*s));
        // The first answer starts the oldest waiting lookup still in the queue: the
        // three oldest were dropped for the three newest.
        let next = lookups.finish(DEFAULT, &id(0), Answer::Found(vec![]), 1000, ANY);
        assert_eq!(next, Some((DEFAULT, id(MAX_RUNNING + 3))));
        // A dropped lookup is asked again when its page asks again.
        assert!(!lookups.request(DEFAULT, &id(MAX_RUNNING)));
        // Waiting lookups no tab wants any longer are skipped.
        let wanted = |_: u32, i: &str| i == id(MAX_RUNNING + MAX_QUEUED + 2);
        let next = lookups.finish(DEFAULT, &id(1), Answer::Found(vec![]), 1000, wanted);
        assert_eq!(next, Some((DEFAULT, id(MAX_RUNNING + MAX_QUEUED + 2))));
        // A lookup that could not start frees its place.
        let next = lookups.abandon(DEFAULT, &id(MAX_RUNNING + 3), ANY);
        assert_eq!(next, Some((DEFAULT, id(MAX_RUNNING))));
    }
}
