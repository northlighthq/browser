# 0055. Skipping SponsorBlock segments on YouTube

Status: Proposed
Date: 2026-12-05

Security-sensitive: adds two switches to the startup guard's list of switches refused
on the real profile, a script in web pages' main world, renderer messages the browser
acts on, and a network request of the browser's own. Needs review by both maintainers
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
- The answer is an array of `{videoID, segments: [{segment: [start, end], UUID,
  category, actionType, locked, votes, videoDuration, description}]}`. The documented
  answer has no hash field, and the observed one had none; the client finds its video by
  `videoID`, which is the same as matching the full hash.
- "The API and database follow CC BY-NC-SA 4.0 unless you have explicit permission"
  (`https://sponsor.ajay.app/database`). The SponsorBlock browser extension is GPLv3;
  none of its code is used here.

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

## Decision

SponsorBlock is a built-in feature, off by default, turned on in Settings, Privacy. The
browser process decides which video a tab shows and looks it up; the page gets a small
script only once there are segments to skip; the skip decision is made in Rust.

**Which video.** Only a tab's main frame showing `https://{www.,m.,}youtube.com/watch?v=<id>`
counts, with `<id>` eleven characters of the URL-safe base64 alphabet, read from the
address the browser committed (`on_address_change`, and again at load end), never from
the page. Shorts, embedded players on other sites and `youtube-nocookie.com` are not
covered in this version.

**The lookup.** While the feature is on, the browser process requests
`https://sponsor.ajay.app/api/skipSegments/<first 5 hex characters of SHA-256(id)>?categories=[all eight]`
on a worker thread with `ureq`: https only, no redirects, a 5 s timeout, a 1 MiB answer
limit, a fresh agent per request (no cookies), and no `Referer` or `Origin`. It always
asks for the same eight categories whatever the user chose, so requests reveal nothing
to the network about the choices and one answer serves every choice (the page is
another matter, below). `actionType` is left to its
default, `skip`. The answer is parsed as hostile input (`media::sponsorblock::parse_answer`):
only the entry whose `videoID` equals the id, only known categories and `skip` actions,
finite times with `0 <= start < end`, at most 64 segments. Answers (none included) are
kept in memory for 30 minutes, failures for 60 seconds, at most 512 videos per session;
nothing is written to the profile. A failure is a `warning:` line without the video or
prefix, and only means no skipping. Private tabs and containers look up too: the
request carries nothing of the session.

**One cache per session.** The default session, each container and each private
session (each CEF request context) keep their own answers and their own running
lookups (`media::sponsorblock::Lookups`); a lookup's answer goes only to the tabs of
the session that asked. A private session's answers go when its last tab closes, a
container's when the container is deleted, and all with the browser. A page can time
when its skip script is installed (at once for an answer in the cache, after the
network otherwise) by replacing `addEventListener` beforehand; with one cache for every
session, a page in one session could thereby learn which videos another session
looked up and link the two. With a cache per session, timing tells it only about its
own session.

**Bounded lookups.** At most two lookups run at once, each on a thread of its own for
up to the 5 s timeout; up to eight more wait, and one more drops the oldest waiting
(the newest is the video the user just went to). A waiting lookup whose video no tab
of its session shows any longer is skipped, and a dropped one is asked for again when
its page commits or loads again. No per-tab limit: the cap holds for all tabs together,
which a page could otherwise spread its requests over.

**In the page.** The browser sends the tab's main frame the video id and the segments of
the chosen categories (`MSG_SEGMENTS`). The renderer drops the message unless its frame
shows that id; then, for a non-empty list, it installs a script in the page's main
world. The script listens, in the capture phase on the window, to trusted `timeupdate`
and `seeking` events of media elements, passes the element's time, duration and whether
it was seeked to a native function, and seeks to the time the function returns.
`media::sponsorblock::decide` skips a segment when playback crosses its start (or starts
within 1 s of it), not after a seek into its middle, not with less than 0.5 s left, not
when the element's duration differs from the segment's `videoDuration` by more than 2 s
(YouTube plays ads in the same element; thumbnails play previews in others), and never
a segment the user undid; overlapping segments are skipped to the furthest end.

The script is installed late, when the segments arrive, not at document start: with the
feature off, nothing runs in any page. Unlike the login script, it is therefore always
installed after the page's own scripts ran, and a page that replaced
`addEventListener` or other built-ins beforehand can capture the script's listener
and call it with events of its choosing. Through it the page can make the renderer
seek its own media and report a skip (`MSG_SKIPPED`), which makes the browser show a
"Skipped …" notice in its own interface. The reach is bounded: only segments the
browser sent for the video the tab's main frame shows, at most one report a second,
each checked again by the browser, and no other browser messaging. Installing at
document start on YouTube's hosts would close this, at the cost of a script in every
YouTube page with the feature off.

**Notice and Undo.** The renderer reports a skip (`MSG_SKIPPED`: video id and segment
index), at most once a second per frame. The browser accepts it only from the tab's main frame, for the video it sees the
tab showing and sent segments of, for an index it sent, and not twice within 2 s; the
notice text ("Skipped sponsor, 0:02 to 0:12") comes from the browser's own copy. The
notice is a pill above the sidebar's link status, for the active tab, for 6 seconds,
with an Undo that sends `MSG_UNDO`: the renderer seeks back to the segment's start and
does not skip it again for this video. The page never sees the notice.

**Read only.** No submitting, voting or `mute`, `full`, `poi` or `chapter` actions in
this version; segments with those actions are dropped.

**Tests.** Two switches, `--sponsorblock-api=<origin>` and
`--sponsorblock-video-host=<host>`, both required together and refused on the real
profile by `guard::check_switches`, point lookups at the end-to-end suite's fake server
and make its host count as YouTube's (over http too).

## Consequences

- **The NonCommercial term binds the maintainers.** The segment data is CC BY-NC-SA 4.0:
  shipping this feature in a commercial product, or selling or bundling the browser
  commercially with it on, needs the SponsorBlock author's permission ("contact me with
  your reason", `https://sponsor.ajay.app/database`). The settings show the attribution
  "Segment data from SponsorBlock, sponsor.ajay.app, CC BY-NC-SA 4.0". The browser does
  not redistribute the data: answers live in memory only. The browser's own licence
  (GPL-3.0-or-later, ADR 0053) covers the code, not the data, and changes none of these
  terms. Revisit before any commercial distribution.
- sponsor.ajay.app learns, while the feature is on, that this IP address watches one of
  about seven videos sharing a 5-character prefix, when, and a fixed `ureq` User-Agent.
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
- The page learns more than the network does. Once its skip script is installed (only
  for a video with segments of a chosen category), YouTube's own scripts can tell that
  the feature is on, and from which segments get skipped, which categories the user
  chose. The shared cap on lookups also lets a page notice that lookups of other tabs
  are running (its own wait longer), though not for which videos.
- In the page's main world the script can be detected only by its effect (seeks after
  `timeupdate`) and only while segments are being skipped.
- The notice is drawn in the sidebar, which a page in fullscreen hides; skips still
  happen there, and Undo is not reachable until fullscreen is left.
- If YouTube moves its player into a closed shadow root or an iframe of another origin,
  `timeupdate` no longer reaches the window's capture listener and nothing is skipped;
  if SponsorBlock changes its answer's shape, `parse_answer` drops what it does not
  know. Either shows as "never skips", not as a broken page.
- Revisit when content scripts in isolated worlds (ADR 0035) are implemented: the page
  part could then move out of the main world, or the feature into a first-party plugin.
