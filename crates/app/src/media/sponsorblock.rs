//! SponsorBlock: which parts of a YouTube video to skip, mute, offer or only show, from
//! the segments its community marked (`docs/adr/0055-sponsorblock.md`).
//!
//! Everything here is pure: recognising a watch page and its video id, the privacy-
//! preserving lookup address (a short prefix of the SHA-256 of the video id, never the
//! id), reading the API's answer as hostile input, turning the user's choice for each
//! category into what the page does with each segment ([`plan`]), and the answers and
//! lookups of each session. The decisions made while a video plays are in `playback`,
//! the network request in `lookup`, the page side in `skipper` and the browser's side in
//! `shell::sponsorblock`.
//!
//! The data is SponsorBlock's (`https://sponsor.ajay.app`), under CC BY-NC-SA 4.0 unless
//! its author grants otherwise; the settings attribute it
//! (`ui/src/settings/sponsorblock.tsx`).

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

/// Hosts whose pages are looked up (watch pages) and get the page script's early part
/// (every page: YouTube reaches a watch page from its home page without loading a
/// document). Only the main frame of a tab counts: embedded players on other sites and
/// `youtube-nocookie.com` are not covered (see the ADR).
pub const YOUTUBE_HOSTS: &[&str] = &["www.youtube.com", "youtube.com", "m.youtube.com"];

/// Most segments kept for one video; a real video has a handful.
pub const MAX_SEGMENTS: usize = 64;
/// Largest answer read: a five-character prefix matches a few dozen videos at most.
pub const MAX_BODY_BYTES: u64 = 1024 * 1024;
/// Latest time a segment may end, in seconds (two days, beyond any video's length).
const MAX_TIME: f64 = 2.0 * 24.0 * 3600.0;
/// Longest minimum duration the settings accept, in seconds.
pub const MAX_MIN_DURATION: u32 = 30;

/// How long an answer is used before asking again (seconds).
pub const FOUND_TTL: u64 = 30 * 60;
/// How long a failed lookup is not repeated (seconds).
pub const FAILED_TTL: u64 = 60;
/// Most videos whose answers are kept; beyond it the oldest is dropped.
pub const MAX_CACHED: usize = 512;

/// Process message from the browser to a tab's main frame: the video id the browser
/// checked, the segments the page acts on (lists of `[start, end, video duration,
/// category, action, mode]`, the last three as indices into [`Category::ALL`],
/// [`Action::ALL`] and [`Mode::ALL`]) and whether the user asked for reduced motion.
pub const MSG_SEGMENTS: &str = "sponsorblock.segments";
/// Process message from the browser to a tab's main frame: whether the feature is on,
/// and the test host (empty without one). A renderer told it is on installs the page
/// script's early part in the next YouTube documents it creates.
pub const MSG_ARM: &str = "sponsorblock.arm";
/// Process message from a tab's renderer: the video id and the index of a segment it
/// skipped, into the list the browser last sent.
pub const MSG_SKIPPED: &str = "sponsorblock.skipped";
/// Process message from a tab's renderer: the video id and the index of a skipped
/// segment the user played after all (Undo).
pub const MSG_UNSKIPPED: &str = "sponsorblock.unskipped";
/// Process message from a tab's renderer: the page script found no YouTube player
/// around the video, so the progress bar shows no segments and notices fall back to the
/// corner of the page.
pub const MSG_NO_PLAYER: &str = "sponsorblock.no_player";
/// Switch the browser adds to the command line of renderers launched while the feature
/// is on: they install the page script's early part in YouTube documents. Its value is
/// the test host, if any. Chromium ignores switches it does not know.
pub const RENDERER_SWITCH: &str = "sponsorblock-armed";

/// A kind of segment, as the API names it. `chapter` is not offered (see the ADR).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Category {
    Sponsor,
    Selfpromo,
    ExclusiveAccess,
    Interaction,
    Intro,
    Outro,
    Preview,
    Hook,
    Filler,
    MusicOfftopic,
    PoiHighlight,
}

impl Category {
    pub const ALL: [Category; 11] = [
        Category::Sponsor,
        Category::Selfpromo,
        Category::ExclusiveAccess,
        Category::Interaction,
        Category::Intro,
        Category::Outro,
        Category::Preview,
        Category::Hook,
        Category::Filler,
        Category::MusicOfftopic,
        Category::PoiHighlight,
    ];

    /// The API's name of the category.
    pub fn api_name(self) -> &'static str {
        match self {
            Category::Sponsor => "sponsor",
            Category::Selfpromo => "selfpromo",
            Category::ExclusiveAccess => "exclusive_access",
            Category::Interaction => "interaction",
            Category::Intro => "intro",
            Category::Outro => "outro",
            Category::Preview => "preview",
            Category::Hook => "hook",
            Category::Filler => "filler",
            Category::MusicOfftopic => "music_offtopic",
            Category::PoiHighlight => "poi_highlight",
        }
    }

    /// The category of an API name; `None` for names this browser does not use.
    pub fn from_api(name: &str) -> Option<Category> {
        Category::ALL.into_iter().find(|c| c.api_name() == name)
    }

    /// What the in-player notices and the progress bar's tooltips call a segment of
    /// this category ("Skipped: Sponsor").
    pub fn label(self) -> &'static str {
        match self {
            Category::Sponsor => "Sponsor",
            Category::Selfpromo => "Self-promotion",
            Category::ExclusiveAccess => "Exclusive access",
            Category::Interaction => "Interaction reminder",
            Category::Intro => "Intro",
            Category::Outro => "Outro",
            Category::Preview => "Preview",
            Category::Hook => "Hook",
            Category::Filler => "Filler",
            Category::MusicOfftopic => "Non-music",
            Category::PoiHighlight => "Highlight",
        }
    }

    /// What the player's label says when the whole video is of this category.
    pub fn full_label(self) -> &'static str {
        match self {
            Category::Sponsor => "Sponsored video",
            Category::Selfpromo => "Self-promotion video",
            Category::ExclusiveAccess => "Exclusive access",
            other => other.label(),
        }
    }

    /// The category's colour on the progress bar: SponsorBlock's own palette, so that
    /// people who know the extension recognise the segments. The settings show the same
    /// colours as `--sb-<api name>` tokens in `ui/src/styles/tokens.css`; a test keeps
    /// the two equal.
    pub fn colour(self) -> &'static str {
        match self {
            Category::Sponsor => "#00d400",
            Category::Selfpromo => "#ffff00",
            Category::ExclusiveAccess => "#008a5c",
            Category::Interaction => "#cc00ff",
            Category::Intro => "#00ffff",
            Category::Outro => "#0202ed",
            Category::Preview => "#008fd6",
            Category::Hook => "#395699",
            Category::Filler => "#7300ff",
            Category::MusicOfftopic => "#ff9900",
            Category::PoiHighlight => "#ff1684",
        }
    }

    /// The actions a segment of this category can have; others are dropped as malformed
    /// (wiki.sponsor.ajay.app, Types: `poi_highlight` only `poi`, `exclusive_access` only
    /// `full`).
    pub fn allows(self, action: Action) -> bool {
        match self {
            Category::PoiHighlight => action == Action::Poi,
            Category::ExclusiveAccess => action == Action::Full,
            _ => matches!(action, Action::Skip | Action::Mute | Action::Full),
        }
    }
}

/// What a segment marks, as the API's `actionType` names it. `chapter` is not used.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Action {
    /// A part of the video to skip.
    Skip,
    /// A part whose sound to mute (the picture plays on).
    Mute,
    /// The whole video is of this category (a sponsored video): a label, no times.
    Full,
    /// A point of interest, the highlight: one time to jump to.
    Poi,
}

impl Action {
    pub const ALL: [Action; 4] = [Action::Skip, Action::Mute, Action::Full, Action::Poi];

    pub fn api_name(self) -> &'static str {
        match self {
            Action::Skip => "skip",
            Action::Mute => "mute",
            Action::Full => "full",
            Action::Poi => "poi",
        }
    }

    pub fn from_api(name: &str) -> Option<Action> {
        Action::ALL.into_iter().find(|a| a.api_name() == name)
    }
}

/// What the page does with a segment, as [`plan`] decides it from the user's choice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Mode {
    /// Skipped (or muted, or jumped to for the highlight) without asking.
    Auto,
    /// A button in the player offers it while it plays (the highlight: when the video
    /// starts).
    Manual,
    /// Only drawn on the progress bar (a full-video label: shown in the player).
    Bar,
}

impl Mode {
    pub const ALL: [Mode; 3] = [Mode::Auto, Mode::Manual, Mode::Bar];
}

/// The user's choice for a category, as the settings offer it (the SponsorBlock
/// extension's model).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS, rename = "SponsorBlockBehaviour"))]
#[serde(rename_all = "lowercase")]
pub enum Behaviour {
    /// Skip (or mute) automatically; for the highlight, jump to it when a video starts.
    Skip,
    /// Show a button while the segment plays; for the highlight, offer to jump to it.
    Button,
    /// Only show it on the progress bar (full-video labels: show the label).
    Bar,
    /// Ignore it.
    Off,
}

/// The choice for each category, kept in `settings.json` under `sponsorblock`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS, rename = "SponsorBlockCategories"))]
#[serde(default, deny_unknown_fields)]
pub struct Categories {
    pub sponsor: Behaviour,
    pub selfpromo: Behaviour,
    pub exclusive_access: Behaviour,
    pub interaction: Behaviour,
    pub intro: Behaviour,
    pub outro: Behaviour,
    pub preview: Behaviour,
    pub hook: Behaviour,
    pub filler: Behaviour,
    pub music_offtopic: Behaviour,
    pub poi_highlight: Behaviour,
}

impl Default for Categories {
    /// Sponsors are skipped; self-promotion, interaction reminders and the highlight are
    /// offered with a button; the rest only show on the bar (filler is "very
    /// aggressive", the API's documentation advises against skipping it by default).
    fn default() -> Self {
        Self {
            sponsor: Behaviour::Skip,
            selfpromo: Behaviour::Button,
            exclusive_access: Behaviour::Bar,
            interaction: Behaviour::Button,
            intro: Behaviour::Bar,
            outro: Behaviour::Bar,
            preview: Behaviour::Bar,
            hook: Behaviour::Bar,
            filler: Behaviour::Bar,
            music_offtopic: Behaviour::Bar,
            poi_highlight: Behaviour::Button,
        }
    }
}

impl Categories {
    /// The choice for `category`.
    pub fn of(&self, category: Category) -> Behaviour {
        match category {
            Category::Sponsor => self.sponsor,
            Category::Selfpromo => self.selfpromo,
            Category::ExclusiveAccess => self.exclusive_access,
            Category::Interaction => self.interaction,
            Category::Intro => self.intro,
            Category::Outro => self.outro,
            Category::Preview => self.preview,
            Category::Hook => self.hook,
            Category::Filler => self.filler,
            Category::MusicOfftopic => self.music_offtopic,
            Category::PoiHighlight => self.poi_highlight,
        }
    }
}

/// The user's choices, kept in `settings.json` as `sponsorblock`. Off unless the user
/// turns it on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS, rename = "SponsorBlockChoices"))]
#[serde(default, deny_unknown_fields)]
pub struct Choices {
    /// Look up segments and act on them. Nothing is sent while it is off.
    pub enabled: bool,
    pub categories: Categories,
    /// Segments shorter than this many whole seconds are only shown on the bar, never
    /// skipped or offered; 0 acts on all.
    pub min_duration: u32,
}

impl Choices {
    /// The choices with a usable minimum duration (at most [`MAX_MIN_DURATION`]), and a
    /// warning when it had to change.
    pub fn sanitized(mut self) -> (Self, Option<String>) {
        let d = self.min_duration;
        if d <= MAX_MIN_DURATION {
            return (self, None);
        }
        self.min_duration = 0;
        (
            self,
            Some(format!(
                "ignoring the SponsorBlock minimum duration {d}: it is not between 0 and {MAX_MIN_DURATION} seconds"
            )),
        )
    }
}

/// Rewrites `sponsorblock` choices written before the per-category behaviours (one
/// boolean per category at the top: whether to skip it) into the current shape:
/// `true` becomes "skip", `false` the category's default unless that skips, then
/// "bar", so a category the user did not skip is still not skipped. Returns whether
/// anything changed. Unknown behaviour names of single categories are dropped with a
/// warning, so one bad value does not make the whole file unreadable.
pub fn migrate_settings(
    fields: &mut serde_json::Map<String, serde_json::Value>,
    rejected: &mut Vec<String>,
) -> bool {
    let Some(object) = fields
        .get_mut("sponsorblock")
        .and_then(|v| v.as_object_mut())
    else {
        return false;
    };
    let mut changed = false;
    // Old shape: the eight categories of the first version as booleans.
    const OLD: [&str; 8] = [
        "sponsor",
        "selfpromo",
        "interaction",
        "intro",
        "outro",
        "preview",
        "music_offtopic",
        "filler",
    ];
    let defaults = Categories::default();
    let mut categories = match object.get("categories") {
        Some(serde_json::Value::Object(map)) => map.clone(),
        _ => serde_json::Map::new(),
    };
    for name in OLD {
        let Some(old) = object.get(name).and_then(|v| v.as_bool()) else {
            continue;
        };
        object.remove(name);
        changed = true;
        let Some(category) = Category::from_api(name) else {
            continue;
        };
        let default = defaults.of(category);
        let behaviour = match (old, default) {
            (true, _) => Behaviour::Skip,
            (false, Behaviour::Skip) => Behaviour::Bar,
            (false, other) => other,
        };
        categories.insert(
            name.to_string(),
            serde_json::to_value(behaviour).unwrap_or_default(),
        );
    }
    if let Some(value) = object.get("min_duration")
        && value
            .as_u64()
            .is_none_or(|d| d > u64::from(MAX_MIN_DURATION))
    {
        rejected.push(format!(
            "ignoring the SponsorBlock minimum duration {value}: it is not a whole number of seconds from 0 to {MAX_MIN_DURATION}"
        ));
        object.remove("min_duration");
        changed = true;
    }
    for (name, value) in categories.clone() {
        if value.is_string() && serde_json::from_value::<Behaviour>(value.clone()).is_err() {
            rejected.push(format!(
                "ignoring the SponsorBlock choice {value} for {name}: it is not one of the known values"
            ));
            categories.remove(&name);
            changed = true;
        }
    }
    if changed {
        object.insert(
            "categories".to_string(),
            serde_json::Value::Object(categories),
        );
    }
    changed
}

/// Running totals of what SponsorBlock saved, kept in `settings.json` as
/// `sponsorblock_stats`: two numbers, nothing about which videos. Skips in private
/// sessions are not counted.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS, rename = "SponsorBlockStats"))]
#[serde(default, deny_unknown_fields)]
pub struct Stats {
    /// Segments skipped and not undone.
    #[cfg_attr(test, ts(type = "number"))]
    pub skipped: u64,
    /// Seconds of video those segments lasted.
    pub saved: f64,
}

impl Stats {
    /// Adds (or with `undo`, takes back) a skipped segment of `seconds`. The totals
    /// never go below zero or past a century of seconds, whatever reports come.
    pub fn count(&mut self, seconds: f64, undo: bool) {
        let seconds = if seconds.is_finite() {
            seconds.clamp(0.0, MAX_TIME)
        } else {
            0.0
        };
        if undo {
            self.skipped = self.skipped.saturating_sub(1);
            self.saved = (self.saved - seconds).max(0.0);
        } else {
            self.skipped = self.skipped.saturating_add(1);
            self.saved = (self.saved + seconds).min(100.0 * 365.0 * 24.0 * 3600.0);
        }
    }

    /// The totals, with unusable numbers from the file reset to zero.
    pub fn sanitized(self) -> Self {
        Self {
            skipped: self.skipped,
            saved: if self.saved.is_finite() && self.saved >= 0.0 {
                self.saved
            } else {
                0.0
            },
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

/// Whether `url` is a page (any path) of YouTube over https, or of `test_host` over
/// http or https: where the renderer installs the page script's early part.
pub fn youtube_page(url: &str, test_host: Option<&str>) -> bool {
    let Some((scheme, host, _)) = split_url(url) else {
        return false;
    };
    let youtube = scheme == "https" && YOUTUBE_HOSTS.contains(&host.as_str());
    youtube || test_host == Some(host.as_str())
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

/// The lookup address for `id`: the hash prefix, every category and every action this
/// browser uses, whatever the user chose, so that requests tell nothing about the
/// choices and the cache serves them all.
pub fn lookup_url(api: &str, id: &str) -> String {
    let list = |names: Vec<&str>| {
        names
            .iter()
            .map(|n| format!("%22{n}%22"))
            .collect::<Vec<_>>()
            .join("%2C")
    };
    format!(
        "{api}/api/skipSegments/{}?categories=%5B{}%5D&actionTypes=%5B{}%5D",
        hash_prefix(id),
        list(Category::ALL.iter().map(|c| c.api_name()).collect()),
        list(Action::ALL.iter().map(|a| a.api_name()).collect()),
    )
}

/// The times of a segment, in seconds.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Span {
    pub start: f64,
    /// Equal to `start` for a highlight, 0 with it for a full-video label.
    pub end: f64,
    /// The duration of the video when the segment was marked; 0 when unknown.
    pub video_duration: f64,
}

impl Span {
    /// The span of a segment with `action`, if its times can be used: finite and
    /// `0 <= start < end <= MAX_TIME` for skip and mute; `0 <= start <= MAX_TIME` for a
    /// highlight (its end is its start); none needed for a full-video label (both 0).
    /// A non-finite or negative video duration reads as unknown.
    pub fn checked(action: Action, start: f64, end: f64, video_duration: f64) -> Option<Span> {
        let video_duration = if video_duration.is_finite() && video_duration > 0.0 {
            video_duration
        } else {
            0.0
        };
        let at = |start: f64, end: f64| Span {
            start,
            end,
            video_duration,
        };
        let time = |t: f64| t.is_finite() && (0.0..=MAX_TIME).contains(&t);
        match action {
            Action::Skip | Action::Mute => {
                (time(start) && time(end) && start < end).then(|| at(start, end))
            }
            Action::Poi => time(start).then(|| at(start, start)),
            Action::Full => Some(at(0.0, 0.0)),
        }
    }

    /// Its length in seconds.
    pub fn length(&self) -> f64 {
        self.end - self.start
    }
}

/// A segment of a video, as the API marked it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Segment {
    pub category: Category,
    pub action: Action,
    pub span: Span,
}

/// The segments of `id` in an answer of `GET /api/skipSegments/:prefix`: an array of
/// videos sharing the prefix, of which only the entry whose `videoID` is `id` is kept
/// (the same as matching the full hash). Segments of unknown categories or actions, of
/// an action their category cannot have, or with unusable times are dropped; at most
/// [`MAX_SEGMENTS`] are kept, in order of their start. Fails only when the answer is
/// not an array.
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
            let action = match s.get("actionType") {
                None => Action::Skip,
                Some(action) => Action::from_api(action.as_str()?)?,
            };
            if !category.allows(action) {
                return None;
            }
            let times = s.get("segment")?.as_array()?;
            if times.len() != 2 {
                return None;
            }
            let duration = s
                .get("videoDuration")
                .and_then(|d| d.as_f64())
                .unwrap_or(0.0);
            let span = Span::checked(action, times[0].as_f64()?, times[1].as_f64()?, duration)?;
            Some(Segment {
                category,
                action,
                span,
            })
        })
        .take(MAX_SEGMENTS)
        .collect();
    kept.sort_by(|a, b| a.span.start.total_cmp(&b.span.start));
    Ok(kept)
}

/// A segment and what the page does with it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Planned {
    pub segment: Segment,
    pub mode: Mode,
}

/// What the page does with each segment of `all`, from `choices`: nothing at all while
/// the feature is off; segments of a category set to "off" are left out; skip and
/// mute segments shorter than the minimum duration are only drawn on the bar; a
/// full-video label is shown whatever the choice but "off".
pub fn plan(all: &[Segment], choices: &Choices) -> Vec<Planned> {
    if !choices.enabled {
        return Vec::new();
    }
    all.iter()
        .filter_map(|segment| {
            let mode = match choices.categories.of(segment.category) {
                Behaviour::Off => return None,
                _ if segment.action == Action::Full => Mode::Bar,
                Behaviour::Skip => Mode::Auto,
                Behaviour::Button => Mode::Manual,
                Behaviour::Bar => Mode::Bar,
            };
            let short = matches!(segment.action, Action::Skip | Action::Mute)
                && segment.span.length() < f64::from(choices.min_duration);
            Some(Planned {
                segment: *segment,
                mode: if short { Mode::Bar } else { mode },
            })
        })
        .collect()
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
        // Every category and action, whatever the user chose; never chapters.
        assert_eq!(
            url.split_once('?').unwrap().1,
            "categories=%5B%22sponsor%22%2C%22selfpromo%22%2C%22exclusive_access%22%2C%22interaction%22%2C%22intro%22%2C%22outro%22%2C%22preview%22%2C%22hook%22%2C%22filler%22%2C%22music_offtopic%22%2C%22poi_highlight%22%5D&actionTypes=%5B%22skip%22%2C%22mute%22%2C%22full%22%2C%22poi%22%5D"
        );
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
    fn the_defaults_skip_sponsors_and_offer_or_show_the_rest_once_turned_on() {
        let defaults = Choices::default();
        assert!(!defaults.enabled);
        let c = defaults.categories;
        assert_eq!(c.sponsor, Behaviour::Skip);
        for category in Category::ALL {
            let b = c.of(category);
            if category != Category::Sponsor {
                assert_ne!(b, Behaviour::Skip, "{category:?} skips by default");
            }
            assert_ne!(b, Behaviour::Off, "{category:?} is off by default");
        }
        assert_eq!(c.filler, Behaviour::Bar, "filler is not offered by default");
        assert_eq!(c.poi_highlight, Behaviour::Button);
    }

    #[test]
    fn category_and_action_names_round_trip() {
        for category in Category::ALL {
            assert_eq!(Category::from_api(category.api_name()), Some(category));
            assert!(category.colour().starts_with('#') && category.colour().len() == 7);
        }
        for action in Action::ALL {
            assert_eq!(Action::from_api(action.api_name()), Some(action));
        }
        assert_eq!(Category::from_api("chapter"), None);
        assert_eq!(Category::from_api("SPONSOR"), None);
        assert_eq!(Action::from_api("chapter"), None);
    }

    /// The UI page shows the same colours as the player: `--sb-<api name>` tokens.
    #[test]
    fn the_settings_tokens_hold_the_players_colours() {
        let tokens = include_str!("../../ui/src/styles/tokens.css");
        for category in Category::ALL {
            let line = format!("--sb-{}: {};", category.api_name(), category.colour());
            assert!(tokens.contains(&line), "tokens.css lacks `{line}`");
        }
    }

    fn segment(category: Category, start: f64, end: f64) -> Segment {
        Segment {
            category,
            action: Action::Skip,
            span: Span {
                start,
                end,
                video_duration: 300.0,
            },
        }
    }

    fn with(category: Category, action: Action, start: f64, end: f64) -> Segment {
        Segment {
            action,
            ..segment(category, start, end)
        }
    }

    #[test]
    fn the_answer_keeps_the_requested_videos_segments_of_known_kinds() {
        let body = r#"[
          {"videoID": "AAAAAAAAAAA", "hash": "5f6b0aaa", "segments": [
            {"segment": [1, 2], "UUID": "x", "category": "sponsor", "actionType": "skip", "videoDuration": 10}
          ]},
          {"videoID": "dQw4w9WgXcQ", "segments": [
            {"segment": [60.5, 90], "UUID": "b", "category": "selfpromo", "actionType": "skip", "locked": 0, "votes": 3, "videoDuration": 300, "description": ""},
            {"segment": [10, 20.25], "UUID": "a", "category": "sponsor", "actionType": "skip", "videoDuration": 300},
            {"segment": [30, 40], "UUID": "c", "category": "sponsor", "actionType": "mute", "videoDuration": 300},
            {"segment": [0, 0], "UUID": "d", "category": "sponsor", "actionType": "full", "videoDuration": 300},
            {"segment": [42, 42], "UUID": "e", "category": "poi_highlight", "actionType": "poi", "videoDuration": 300},
            {"segment": [100, 110], "UUID": "f", "category": "chapter", "actionType": "chapter", "videoDuration": 300, "description": "Part 2"},
            {"segment": [120, 130], "UUID": "g", "category": "filler", "videoDuration": 300},
            {"segment": [0, 0], "UUID": "h", "category": "exclusive_access", "actionType": "full", "videoDuration": 300},
            {"segment": [50, 60], "UUID": "i", "category": "poi_highlight", "actionType": "skip", "videoDuration": 300},
            {"segment": [50, 60], "UUID": "j", "category": "exclusive_access", "actionType": "skip", "videoDuration": 300},
            {"segment": [50, 60], "UUID": "k", "category": "sponsor", "actionType": "poi", "videoDuration": 300},
            {"segment": [50, 60], "UUID": "l", "category": "hook", "actionType": "chapter", "videoDuration": 300}
          ]}
        ]"#;
        let found = parse_answer(body, ID).unwrap();
        let poi = Segment {
            span: Span {
                start: 42.0,
                end: 42.0,
                video_duration: 300.0,
            },
            ..with(Category::PoiHighlight, Action::Poi, 0.0, 0.0)
        };
        let full = |category| Segment {
            span: Span {
                start: 0.0,
                end: 0.0,
                video_duration: 300.0,
            },
            ..with(category, Action::Full, 0.0, 0.0)
        };
        assert_eq!(
            found,
            vec![
                full(Category::Sponsor),
                full(Category::ExclusiveAccess),
                segment(Category::Sponsor, 10.0, 20.25),
                with(Category::Sponsor, Action::Mute, 30.0, 40.0),
                poi,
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

    fn on() -> Choices {
        Choices {
            enabled: true,
            ..Choices::default()
        }
    }

    fn modes(plan: &[Planned]) -> Vec<(Category, Action, Mode)> {
        plan.iter()
            .map(|p| (p.segment.category, p.segment.action, p.mode))
            .collect()
    }

    #[test]
    fn nothing_is_planned_while_the_feature_is_off() {
        let all = [segment(Category::Sponsor, 1.0, 2.0)];
        assert_eq!(plan(&all, &Choices::default()), vec![]);
    }

    #[test]
    fn each_category_gets_the_mode_of_its_behaviour() {
        let all = [
            segment(Category::Sponsor, 1.0, 5.0),
            segment(Category::Selfpromo, 6.0, 9.0),
            segment(Category::Intro, 0.0, 1.0),
            with(Category::Interaction, Action::Mute, 10.0, 12.0),
            with(Category::PoiHighlight, Action::Poi, 30.0, 30.0),
            with(Category::Sponsor, Action::Full, 0.0, 0.0),
            segment(Category::Filler, 40.0, 50.0),
        ];
        assert_eq!(
            modes(&plan(&all, &on())),
            vec![
                (Category::Sponsor, Action::Skip, Mode::Auto),
                (Category::Selfpromo, Action::Skip, Mode::Manual),
                (Category::Intro, Action::Skip, Mode::Bar),
                (Category::Interaction, Action::Mute, Mode::Manual),
                (Category::PoiHighlight, Action::Poi, Mode::Manual),
                (Category::Sponsor, Action::Full, Mode::Bar),
                (Category::Filler, Action::Skip, Mode::Bar),
            ]
        );
        let mut choices = on();
        choices.categories.sponsor = Behaviour::Off;
        choices.categories.filler = Behaviour::Skip;
        choices.categories.poi_highlight = Behaviour::Skip;
        choices.categories.interaction = Behaviour::Skip;
        assert_eq!(
            modes(&plan(&all, &choices)),
            vec![
                (Category::Selfpromo, Action::Skip, Mode::Manual),
                (Category::Intro, Action::Skip, Mode::Bar),
                (Category::Interaction, Action::Mute, Mode::Auto),
                (Category::PoiHighlight, Action::Poi, Mode::Auto),
                (Category::Filler, Action::Skip, Mode::Auto),
            ],
            "off leaves sponsors out, full-video labels included"
        );
    }

    #[test]
    fn every_behaviour_of_every_category_plans_something_sensible() {
        for category in Category::ALL {
            for behaviour in [
                Behaviour::Skip,
                Behaviour::Button,
                Behaviour::Bar,
                Behaviour::Off,
            ] {
                let mut choices = on();
                let mut categories = serde_json::to_value(choices.categories).unwrap();
                categories[category.api_name()] = serde_json::to_value(behaviour).unwrap();
                choices.categories = serde_json::from_value(categories).unwrap();
                assert_eq!(choices.categories.of(category), behaviour);
                for action in Action::ALL.into_iter().filter(|a| category.allows(*a)) {
                    let all = [with(category, action, 10.0, 20.0)];
                    let planned = plan(&all, &choices);
                    if behaviour == Behaviour::Off {
                        assert!(planned.is_empty(), "{category:?} {action:?}");
                        continue;
                    }
                    let expected = match (action, behaviour) {
                        (Action::Full, _) | (_, Behaviour::Bar) => Mode::Bar,
                        (_, Behaviour::Skip) => Mode::Auto,
                        _ => Mode::Manual,
                    };
                    assert_eq!(modes(&planned), vec![(category, action, expected)]);
                }
            }
        }
    }

    #[test]
    fn segments_shorter_than_the_minimum_are_only_shown() {
        let all = [
            segment(Category::Sponsor, 1.0, 2.5),
            segment(Category::Sponsor, 10.0, 13.0),
            with(Category::Sponsor, Action::Mute, 20.0, 21.0),
            with(Category::PoiHighlight, Action::Poi, 30.0, 30.0),
        ];
        let choices = Choices {
            min_duration: 3,
            ..on()
        };
        assert_eq!(
            modes(&plan(&all, &choices)),
            vec![
                (Category::Sponsor, Action::Skip, Mode::Bar),
                (Category::Sponsor, Action::Skip, Mode::Auto),
                (Category::Sponsor, Action::Mute, Mode::Bar),
                (Category::PoiHighlight, Action::Poi, Mode::Manual),
            ]
        );
    }

    #[test]
    fn spans_refuse_unusable_times() {
        assert!(Span::checked(Action::Skip, 1.0, 2.0, 10.0).is_some());
        assert_eq!(
            Span::checked(Action::Skip, 1.0, 2.0, f64::NAN)
                .unwrap()
                .video_duration,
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
            assert!(Span::checked(Action::Skip, s, e, 10.0).is_none(), "{s} {e}");
            assert!(Span::checked(Action::Mute, s, e, 10.0).is_none(), "{s} {e}");
        }
        // A highlight is one time; its end is its start whatever the answer said.
        assert_eq!(
            Span::checked(Action::Poi, 42.0, 41.0, 100.0).map(|s| (s.start, s.end)),
            Some((42.0, 42.0))
        );
        assert!(Span::checked(Action::Poi, f64::NAN, 0.0, 100.0).is_none());
        assert!(Span::checked(Action::Poi, -1.0, 0.0, 100.0).is_none());
        // A full-video label has no times.
        assert_eq!(
            Span::checked(Action::Full, f64::NAN, 9.0, 100.0).map(|s| (s.start, s.end)),
            Some((0.0, 0.0))
        );
    }

    #[test]
    fn the_minimum_duration_is_sanitized() {
        let (c, warning) = Choices {
            min_duration: MAX_MIN_DURATION + 1,
            ..on()
        }
        .sanitized();
        assert_eq!(c.min_duration, 0);
        assert!(warning.is_some());
        let (c, warning) = Choices {
            min_duration: MAX_MIN_DURATION,
            ..on()
        }
        .sanitized();
        assert_eq!((c.min_duration, warning), (MAX_MIN_DURATION, None));
        // In the file, a value no u32 holds is dropped alone instead of failing the file.
        for bad in ["-4", "2.5", "\"3\"", "31", "1e9"] {
            let (value, rejected, changed) =
                migrated(&format!(r#"{{"sponsorblock":{{"min_duration":{bad}}}}}"#));
            assert!(changed && rejected.len() == 1, "{bad}");
            assert_eq!(
                serde_json::from_value::<Choices>(value)
                    .unwrap()
                    .min_duration,
                0
            );
        }
    }

    fn migrated(json: &str) -> (serde_json::Value, Vec<String>, bool) {
        let mut value: serde_json::Value = serde_json::from_str(json).unwrap();
        let mut rejected = Vec::new();
        let changed = migrate_settings(value.as_object_mut().unwrap(), &mut rejected);
        (value["sponsorblock"].clone(), rejected, changed)
    }

    // Expected values written from the migration's rule, not from its output: true
    // means skip; false keeps the default unless the default skips (sponsor), then bar.
    #[test]
    fn choices_of_the_first_version_migrate_without_skipping_more() {
        let (value, rejected, changed) = migrated(
            r#"{"sponsorblock":{"enabled":true,"sponsor":false,"selfpromo":true,"interaction":false,"intro":true,"outro":false,"preview":false,"music_offtopic":false,"filler":false}}"#,
        );
        assert!(changed && rejected.is_empty());
        let choices: Choices = serde_json::from_value(value).unwrap();
        assert!(choices.enabled);
        let c = choices.categories;
        assert_eq!(c.sponsor, Behaviour::Bar);
        assert_eq!(c.selfpromo, Behaviour::Skip);
        assert_eq!(c.interaction, Behaviour::Button);
        assert_eq!(c.intro, Behaviour::Skip);
        assert_eq!(
            (c.outro, c.preview, c.music_offtopic, c.filler),
            (
                Behaviour::Bar,
                Behaviour::Bar,
                Behaviour::Bar,
                Behaviour::Bar
            )
        );
        // Categories the first version did not have keep their defaults.
        assert_eq!(c.poi_highlight, Behaviour::Button);
        assert_eq!(c.hook, Behaviour::Bar);
        // The first version's defaults (sponsor only) migrate to the current defaults.
        let (value, _, _) = migrated(r#"{"sponsorblock":{"enabled":false,"sponsor":true}}"#);
        let choices: Choices = serde_json::from_value(value).unwrap();
        assert_eq!(choices, Choices::default());
    }

    #[test]
    fn current_choices_are_left_alone_and_unknown_values_dropped_one_by_one() {
        let (_, rejected, changed) =
            migrated(r#"{"sponsorblock":{"enabled":true,"categories":{"sponsor":"button"}}}"#);
        assert!(!changed && rejected.is_empty());
        let (value, rejected, changed) =
            migrated(r#"{"sponsorblock":{"categories":{"sponsor":"always","intro":"skip"}}}"#);
        assert!(changed);
        assert_eq!(rejected.len(), 1, "{rejected:?}");
        let choices: Choices = serde_json::from_value(value).unwrap();
        assert_eq!(choices.categories.sponsor, Behaviour::Skip, "the default");
        assert_eq!(choices.categories.intro, Behaviour::Skip);
        let (_, _, changed) = migrated(r#"{"theme":"x"}"#);
        assert!(!changed);
    }

    #[test]
    fn the_stats_count_and_take_back_without_going_wrong() {
        let mut stats = Stats::default();
        stats.count(10.0, false);
        stats.count(2.5, false);
        assert_eq!((stats.skipped, stats.saved), (2, 12.5));
        stats.count(2.5, true);
        assert_eq!((stats.skipped, stats.saved), (1, 10.0));
        stats.count(50.0, true);
        stats.count(50.0, true);
        assert_eq!((stats.skipped, stats.saved), (0, 0.0));
        stats.count(f64::NAN, false);
        stats.count(f64::INFINITY, false);
        stats.count(-5.0, false);
        assert_eq!((stats.skipped, stats.saved), (3, 0.0));
        assert_eq!(
            Stats {
                skipped: 4,
                saved: f64::NAN
            }
            .sanitized(),
            Stats {
                skipped: 4,
                saved: 0.0
            }
        );
    }

    #[test]
    fn early_install_pages_are_youtube_pages_of_any_path_and_the_test_host() {
        for url in [
            "https://www.youtube.com/",
            "https://www.youtube.com/results?search_query=x",
            "https://m.youtube.com/watch?v=dQw4w9WgXcQ",
            "https://youtube.com/@channel",
        ] {
            assert!(youtube_page(url, None), "{url}");
        }
        for url in [
            "http://www.youtube.com/",
            "https://www.youtube.com.evil.example/",
            "https://music.youtube.com/",
            "https://www.youtube-nocookie.com/embed/x",
            "https://user@www.youtube.com/",
            "http://sponsorblock.localhost:1/watch?v=dQw4w9WgXcQ",
            "about:blank",
        ] {
            assert!(!youtube_page(url, None), "{url}");
        }
        assert!(youtube_page(
            "http://sponsorblock.localhost:1/watch?v=dQw4w9WgXcQ",
            Some("sponsorblock.localhost")
        ));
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
