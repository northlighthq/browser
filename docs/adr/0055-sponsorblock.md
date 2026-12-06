# 0055. SponsorBlock segments in YouTube's player

Status: Proposed
Date: 2026-12-05

Security-sensitive: adds two switches to the startup guard's list of switches refused
on the real profile, a switch the browser adds to renderers, a script in YouTube pages'
main world, renderer messages the browser acts on, and a network request of the
browser's own. Needs review by both maintainers
and references `docs/security/threat-model.md`.

## Context

The product owner asked for SponsorBlock: on YouTube videos, skip the segments
(sponsorships and similar) that the SponsorBlock community marked, using its public API,
opt-in, privacy-preserving, in our own code.

Facts about SponsorBlock (checked 2026-12-05):

- `GET /api/skipSegments/:sha256HashPrefix` returns the segments of every video whose
  SHA-256 of the video id starts with the prefix. The API documentation
  (`https://wiki.sponsor.ajay.app/w/API_Docs`) says the prefix "should be the first
  5 - 32 characters (5 is recommended)"; the 4-character recommendation there belongs to
  `lockCategories`. A manual request with the prefix `5f6b0` returned 7 videos; 4
  characters were also accepted; a prefix without segments was answered with HTTP 404
  and the body `[]`. Parameters: `categories` (a JSON array), `actionTypes` (default
  `skip`), `service` (default YouTube).
- Categories (wiki.sponsor.ajay.app, Types): `sponsor`, `selfpromo`, `interaction`,
  `intro`, `outro`, `preview`, `hook`, `filler`, `music_offtopic`, `poi_highlight` and
  `exclusive_access`; action types `skip`, `mute`, `full` (the whole video is of the
  category: a label), `poi` (one time, the highlight) and `chapter`. `poi_highlight`
  only has `poi`, `exclusive_access` only `full`. The documentation calls `filler` very
  aggressive and advises against skipping it by default.
- The answer is an array of `{videoID, segments: [{segment: [start, end], UUID,
  category, actionType, locked, votes, videoDuration, description}]}`. The documented
  answer has no hash field, and the observed one had none; the client finds its video by
  `videoID`, which is the same as matching the full hash.
- "The API and database follow CC BY-NC-SA 4.0 unless you have explicit permission"
  (`https://sponsor.ajay.app/database`). The SponsorBlock browser extension is GPLv3;
  none of its code is used here. Its model, which users know, is a choice per category
  (auto skip, manual skip with a button, show in the seek bar, disabled), segments drawn
  on the player's progress bar in one colour per category, and a notice in the player
  with Undo after a skip.

Facts about this browser:

- Plugins cannot reach a page's elements: content scripts are only proposed (ADR 0035,
  status Proposed, not implemented), and the plugin API offers `page.read` after a
  gesture and the automation API, neither of which can follow a video's playback. A
  first-party plugin is therefore not possible today.
- CEF's renderer API has no isolated world; the login script and the clipboard guard
  run in the page's main world and defend themselves (`passwords/logins/inject.rs`,
  `security/clickfix/inject.rs`). Isolated worlds exist through DevTools, but ADR 0011
  rejected them for element hiding: a DevTools session per tab and per out-of-process
  frame, the Runtime domain, experimental parameters.
- CEF reports a main frame's committed address in `on_address_change`, also for
  same-document navigations (`history.pushState`), which YouTube uses to change videos
  without loading a page (observed in the end-to-end check below with CEF 158.0.6).
- The filter lists are downloaded by the browser process with `ureq`, outside
  Chromium's network stack (ADR 0011); `docs/privacy.md` records that.
- Process messages to a frame whose document is still being set up can be lost
  (`security/shield/inject.rs`).
- YouTube's watch page (observed 2026-12-05 with Chromium 158 and CEF 158): the player
  is `#movie_player` (class `html5-video-player`) around `video.html5-main-video`; the
  progress bar is `.ytp-progress-bar` in `.ytp-chrome-bottom`, holding one
  `.ytp-progress-list` per chapter; the player has the class `ytp-autohide` while its
  controls are hidden and `ad-showing` while an ad plays (in the same media element).
  YouTube enforces Trusted Types: assigning HTML text throws.

## Decision

SponsorBlock is a built-in feature, off by default, with a settings category of its own.
The browser process decides which video a tab shows and looks it up; a renderer-side
state machine in Rust decides what happens while the video plays; a page script draws
the segments on YouTube's progress bar and the notices inside the player, and does the
seeking and muting.

**Which video.** Only a tab's main frame showing `https://{www.,m.,}youtube.com/watch?v=<id>`
counts, with `<id>` eleven characters of the URL-safe base64 alphabet, read from the
address the browser committed (`on_address_change`, also for YouTube's
`history.pushState` navigations, and again at load end), never from the page. Shorts,
live streams (no finite duration), embedded players on other sites and
`youtube-nocookie.com` are not covered.

**The lookup.** While the feature is on, the browser process requests
`https://sponsor.ajay.app/api/skipSegments/<first 5 hex characters of SHA-256(id)>?categories=[all eleven]&actionTypes=[skip,mute,full,poi]`
on a worker thread with `ureq`: https only, no redirects, a 5 s timeout, a 1 MiB answer
limit, a fresh agent per request (no cookies), and no `Referer` or `Origin`. It always
asks for every category and action this browser uses, whatever the user chose, so
requests reveal nothing to the network about the choices and one answer serves every
choice. `chapter` is not asked for. The answer is parsed as hostile input
(`media::sponsorblock::parse_answer`): only the entry whose `videoID` equals the id, only
known categories with an action their category can have, finite times with
`0 <= start < end` (a highlight's end is its start; a full-video label has no times), at
most 64 segments. Answers (none included) are kept in memory for 30 minutes, failures for
60 seconds, at most 512 videos per session; nothing about videos is written to the
profile. A failure is a `warning:` line without the video or prefix, and only means no
segments.

**One cache per session.** The default session, each container and each private
session (each CEF request context) keep their own answers and their own running
lookups (`media::sponsorblock::Lookups`); a lookup's answer goes only to the tabs of
the session that asked. A private session's answers go when its last tab closes, a
container's when the container is deleted, and all with the browser. A page can time
when its segments arrive (at once for an answer in the cache, after the network
otherwise); with one cache for every session, a page in one session could thereby learn
which videos another session looked up and link the two. With a cache per session,
timing tells it only about its own session.

**Bounded lookups.** At most two lookups run at once, each on a thread of its own for
up to the 5 s timeout; up to eight more wait, and one more drops the oldest waiting
(the newest is the video the user just went to). A waiting lookup whose video no tab
of its session shows any longer is skipped, and a dropped one is asked for again when
its page commits or loads again. No per-tab limit: the cap holds for all tabs together,
which a page could otherwise spread its requests over.

**Choices.** Each category gets one of: *Skip* (skip, or mute for `mute` segments; jump
to the highlight when a video starts), *Button* (a Skip, or Mute, button in the player
while the segment plays; for the highlight, an offer to jump to it), *Bar only* (drawn
on the progress bar) and *Off*. A whole-video category shows a label in the player
unless it is off. Defaults, once the feature is on: sponsor skipped; self-promotion,
interaction reminders and the highlight offered with a button; the rest drawn only
(filler included, as the API's documentation advises). Segments shorter than a minimum
(0 to 30 s, default 0) are only drawn. `media::sponsorblock::plan` turns the choices into
one mode per segment (automatic, button, bar) in the browser, which sends the tab's
main frame the planned segments (`MSG_SEGMENTS`) and keeps a copy. The choices of the
first version (one boolean per category) are migrated when the settings are read.

**Decisions while a video plays** are made in the renderer, in Rust
(`media::playback::Playback`), from the media element's time, duration, muted state,
how playback got there (playing, a seek, a new medium) and whether YouTube shows an ad.
An automatic skip happens when playback crosses a segment's start, or when a video
starts within 3 s after it (the answer can come a moment after playback began); a seek
into a segment is the user's choice and gets a Skip button instead; an undone skip is
never repeated by itself for that video; overlapping automatic segments are skipped to
the furthest end; nothing happens with less than 0.5 s left, during an ad, for an
element whose duration differs from the segment's `videoDuration` by more than 2 s
(ads and thumbnail previews play in elements of other durations), or without a finite
duration. Automatic mute segments mute the element while playback is inside them, however
it got there, and give the sound back after, unless it was muted before or the user
unmuted it. Skips are not late: besides `timeupdate` (about four times a second), the
page is asked to check again at the moment the next boundary comes (a timer scaled by the
playback rate), when it is within a second.

**In the player.** The page script draws, in two elements of its own with closed shadow
roots and their own style sheet (no CSS reaches the page or comes from it): the segments
inside `.ytp-progress-bar`, positioned over its whole width, at the height of the
progress list and in SponsorBlock's colours (the settings show the same colours as
tokens; a test keeps them equal); and, inside the player, above its controls on the
right (lower while the controls are hidden), one notice at a time: "Skipped: Sponsor"
with Undo, "Muted: Sponsor" with Unmute, "Sponsor · 1:02–1:40" with Skip (or Mute) while
a segment set to Button plays, "Highlight at 13:24" with "Jump to it", each with a close
button; a full-video label on the left. Notices fade in, auto-hide after 4 s (8 s for
the highlight; offers last while their segment plays), keep while hovered, and follow
`prefers-reduced-motion` and the browser's own reduced-motion setting. Enter acts on the
notice that shows (skip, undo, unmute, jump) when the focus is not in a text field, a
button or a link of the page and no modifier is held; YouTube's player does not use
Enter. Everything that depends on YouTube's markup is one table of selectors; the
placement is checked again when YouTube changes its player's classes or children
(theatre and fullscreen modes, its own redraws), at most four times a second. When no
player is found around the video, segments are still skipped, the notices show in the
page's bottom right corner, and the browser logs one warning per run. With no segments
(another video, the feature turned off), nothing of the script stays in the page.

**Installing the page script.** CEF's renderer API has no isolated world, so the script
runs in the page's main world. To keep page scripts from replacing what it relies on,
it is installed at document start of every YouTube page (YouTube reaches a watch page
from its home page without loading a document) in renderers that know the feature is
on: the browser adds the switch `--sponsorblock-armed` to renderers launched while it is
on, and tells running tab renderers with `MSG_ARM` when it changes. At document start
the script only takes the built-ins it needs (property getters and setters, DOM
methods, `attachShadow`, timers) and hands the renderer a function; nothing is listened
to and nothing is drawn until the browser sends segments, so a page cannot tell. A
document created before the feature was turned on (or by a renderer not told, such as
Chromium's spare renderer launched while it was off) gets the whole script late, when
segments arrive, with the weaker protection the first version had. With the feature off
nothing is installed, apart from the inert early part in a renderer launched while it
was on and not yet told it went off. A renderer reads the switch only to know whether
to install; a copy on the browser's own command line does not reach renderers (observed
with CEF 158: Chromium forwards only the switches it knows), so giving it there has no
effect.

**What the page can do.** The script accepts only trusted events (checked through
`Event.prototype`'s own getters, which throw on anything that is not an event), so a page
cannot press its buttons or key for the user. The native function it calls and the
functions it returns live in closures and in the renderer, never on an object the page
can reach. Every decision is made against the segments the browser sent and the frame's
own address: a page that feeds the script false times (possible only after a late
install, by replacing built-ins beforehand) can at most make its own video seek or mute
within those segments, and offer its own notices. Process messages come only from the
renderer's own code: a skip or its undo (`MSG_SKIPPED`, `MSG_UNSKIPPED`: video id and
segment index), for the time-saved count, at most eight a second per frame, and a missing
player (`MSG_NO_PLAYER`), once per document. The browser accepts a report only from the
tab's main frame, for the video it sees the tab showing and sent segments of, for a
`skip` segment it sent in a mode that acts on it; each segment counts once per page and
an undo takes it back. Skips in private sessions are not counted.

**Time saved.** Two numbers in `settings.json` (`sponsorblock_stats`: segments skipped and
seconds saved), nothing about videos, shown in the settings with a Reset. They are not a
settings event for plugins, which would tell them when the user watches videos. The
file is written at most once per 10 s of skips.

**Settings** (Settings, SponsorBlock, its own category so the privacy page stays about
privacy): the switch with what it sends, the time saved, one row per category with its
colour and its four choices, the minimum duration, what is sent and the attribution
"Segment data from SponsorBlock, sponsor.ajay.app, CC BY-NC-SA 4.0".

**Read only.** No submitting, voting or chapters in this version.

**Tests.** Two switches, `--sponsorblock-api=<origin>` and
`--sponsorblock-video-host=<host>`, both required together and refused on the real
profile by `guard::check_switches`, point lookups at the end-to-end suite's fake server
and make its host count as YouTube's (over http too). The suite's watch page imitates the
player's structure; the checks read the script's closed shadow roots through DevTools'
DOM domain and press its buttons with DevTools input, as a user would. The playback rules
are unit tests of `media::playback`.

## Consequences

- **The NonCommercial term binds the maintainers.** The segment data is CC BY-NC-SA 4.0:
  shipping this feature in a commercial product, or selling or bundling the browser
  commercially with it on, needs the SponsorBlock author's permission ("contact me with
  your reason", `https://sponsor.ajay.app/database`). The settings show the attribution.
  The browser does not redistribute the data: answers live in memory only. The
  browser's own licence (GPL-3.0-or-later, ADR 0053) covers the code, not the data, and
  changes none of these terms. Revisit before any commercial distribution.
- sponsor.ajay.app learns, while the feature is on, that this IP address watches one of
  a few dozen videos sharing a 5-character prefix, when, and a fixed `ureq` User-Agent.
  It never learns the address, the account or cookies. A network observer sees a
  connection to sponsor.ajay.app per new video.
- The request goes outside Chromium's network stack, like the filter lists: Chromium's
  proxy settings do not apply (ureq reads the usual proxy environment variables:
  `ALL_PROXY`, `HTTPS_PROXY`, `HTTP_PROXY` and `NO_PROXY`), nor does its secure DNS
  (DNS over HTTPS): the host name is resolved by the system's resolver. It shows in
  `strace`, not in the NetLog. The idle check is unaffected while the feature is off,
  its default.
- YouTube can make the browser look up ids of its choosing by changing the address with
  `history.pushState`; that costs it nothing it could not do by navigating. The cache
  does not bound such requests (every new id misses it); the cap on lookups does: at
  most two requests at a time, whatever the page does.
- The page learns more than the network does. While the feature is on, YouTube can see
  the script's elements in its document (it cannot see inside them) and its seeks and
  mutes, and so tell that the feature is on and, from what is skipped, drawn or
  offered, which choices the user made. The shared cap on lookups also lets a page
  notice that lookups of other tabs are running (its own wait longer), though not for
  which videos.
- Installing at document start trades the first version's "nothing in any page until
  there are segments" for a script that page scripts cannot pre-empt: while the feature
  is on, every YouTube document of an armed renderer gets the inert early part.
- The in-player interface depends on YouTube's markup. If YouTube renames its player or
  progress bar, segments are no longer drawn and notices fall back to the page's corner
  (one warning in the log); if it moves the player into a closed shadow root or an
  iframe of another origin, `timeupdate` no longer reaches the window's capture listener
  and nothing is skipped; if SponsorBlock changes its answer's shape, `parse_answer`
  drops what it does not know. Each shows as missing features, not as a broken page.
- Theatre mode on real YouTube was not verified (the test machine's window was too narrow
  for it to change the player); fullscreen was, on real YouTube (segments follow the
  wider bar) and in the end-to-end suite (segments and the notice in the fullscreen
  player).
- Revisit when content scripts in isolated worlds (ADR 0035) are implemented: the page
  part could then move out of the main world, or the feature into a first-party plugin.
