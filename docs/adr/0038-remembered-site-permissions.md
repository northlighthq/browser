# 0038. Remembered site permissions

Status: Proposed
Date: 2026-12-03

## Context

Alloy-style views show no permission prompts, so every request reaches the browser's
permission handler and is asked in the UI (`shell/handlers/permission.rs`,
`shell/prompt_queue.rs`). A request the browser cannot describe in plain words is denied
without asking (`security/prompts.rs`). ADR 0012 says the answers are kept in memory only,
for the lock card, and that CEF cannot forget a decision Chromium remembers. Users want
answers that last ("remember for this site") and a way to take them back.

What CEF 158 does, observed with the end-to-end harness on a throwaway profile (Xvfb and
the desktop's Wayland session, December 2026):

- **Chromium already remembers prompt answers.** An answer given through
  `OnShowPermissionPrompt` (location, notifications, clipboard, multiple downloads) is
  recorded as a content setting of the request context, written to the context's
  `Preferences` file (`profile.content_settings.exceptions.<type>`, pattern
  `"<origin>,*"`, allow 1, block 2) when the context is on disk, and Chromium then answers
  later requests of the origin itself, after a reload and across restarts, without asking
  the handler. So in the default session and plain containers every "Allow" or "Block"
  given once was in fact remembered on disk, contradicting ADR 0012.
- **Media requests are not recorded.** `OnRequestMediaAccessPermission` (camera,
  microphone, screen, system audio) is called for every request.
- `RequestContext::SetContentSetting(origin, origin, type, DEFAULT)` makes Chromium ask
  the handler again (verified for location and notifications). Resetting it right after
  an "Allow" revokes the grant before the page uses it: a location request that was
  allowed ended in "permission denied", and a notification just allowed failed to show.
- Setting the dictionary preferences `profile.content_settings.exceptions.<type>` to an
  empty dictionary through `SetPreference` clears every per-site answer of that type.
- **What works when allowed:** camera and microphone (Chromium's fake devices), screen
  capture (the whole screen: there is no picker), notifications (shown by the desktop's
  notification service through D-Bus `org.freedesktop.Notifications.Notify`), clipboard
  reading, multiple downloads (every file of a second batch was saved without asking
  after a remembered "Allow"). **Location never works:** Chromium on Linux finds a
  position only through a network location service that needs an API key; every allowed
  request ended in "position unavailable". **Pointer lock** never reached the handler
  when requested from DevTools with a user gesture (Chromium reported an internal error);
  UNVERIFIED with real input.
- `--enable-media-stream` and `--use-fake-ui-for-media-stream` grant camera requests with
  no call to the handler.

Which sites a user allowed is browsing data. ADR 0003 keeps browsing data off the disk;
ADR 0028 makes an exception for bookmarks, which the user chose to keep. Protected
containers keep their site data sealed or in memory (ADRs 0025, 0026), and their
permissions are listed there as not kept.

## Decision

The browser keeps its own record of remembered answers and decides what Chromium keeps:
Chromium's record is a cache the browser sets and clears, never a second source of
truth.

- **Key and rule.** A remembered answer is keyed by session, origin (`scheme://host[:port]`
  of an http or https origin; anything else is never remembered) and permission (a stable
  name: `camera`, `microphone`, `notifications`, `clipboard`, `multiple_downloads`, ...).
  A request is allowed without asking only when every permission it asks for is
  remembered as allowed for that origin in that session; one remembered "block" among
  them denies it without asking; otherwise the user is asked. Requests the browser denies
  by itself are never remembered.
- **Prompt.** A permission prompt has a "Remember …" switch, off by default: "Allow" and
  "Block" apply this time only unless it is on. It is offered only when every permission
  asked for may be remembered: camera, microphone, notifications, clipboard and multiple
  downloads. Screen and system audio capture are asked every time (the Screen Capture
  specification forbids keeping display capture grants, and the grant is the whole
  screen). Pointer lock is asked every time until a remembered answer is verified.
  Location is denied without asking, with "this browser has no location service" in the
  lock card, because an "Allow" would grant nothing.
- **Where answers live.**
  - Profile's own session and plain containers: `<profile>/site-permissions.json`,
    mode 0600, written through a temporary file and a rename on a thread of its own:

    ```json
    { "version": 1, "decisions": [
      { "origin": "https://meet.example", "permission": "camera", "allowed": true },
      { "container": 3, "origin": "https://news.example", "permission": "notifications", "allowed": false }
    ] }
    ```

    It is read before CEF starts and validated like external input: at most 1 MiB and
    2000 entries; an unknown field, version or malformed JSON makes the browser ignore the
    whole file with a warning; an entry with an unknown permission, a permission never
    remembered, a non-canonical origin, a container that is not defined or is protected,
    or a repeat is dropped with a warning that does not name the site.
  - Private sessions: memory only; forgotten when the session ends.
  - Protected containers (every level): memory only; forgotten when the container locks.
    Sealing them with the container's state would change a sealed format for little
    gain; a protected container is meant to leave as little as possible behind.
- **Chromium's record.** When a request context is ready (the default one at startup, a
  container's or a private session's when created), the browser clears Chromium's per-site
  answers for location, notifications, clipboard, automatic downloads, pointer lock,
  camera and microphone, then sets the remembered answers of the session again
  (`SetContentSetting` ALLOW or BLOCK). Remembering or forgetting an answer sets or clears
  Chromium's at once. An answer given only this time stays in Chromium's record for the
  visit, so the page can use it, and is cleared once no tab of the session shows the site.
  In a protected container whose context is on disk (level "passwords") remembered
  answers are also kept by Chromium for the visit only, so they never reach its
  `Preferences` file beyond that. Media requests are answered by the handler from the
  remembered answers.
- **Revoking.** The lock card lists remembered answers ("Always allowed", "Always blocked")
  before the answers given while the browser runs, each with a button that forgets it
  (`forget_permission`, naming the card, never a site). Chromium forgets it too.
- **Startup guard.** `--enable-media-stream` and `--use-fake-ui-for-media-stream` are
  refused on the real profile, like the other switches that weaken it.

This replaces ADR 0012's statements that permission answers are kept in memory only and
cannot be forgotten.

## Consequences

- Sites the user trusts stop asking, and a decision can be taken back from the lock card.
  Answers given once no longer persist silently, which they did before this change in the
  default session and plain containers.
- The file lists sites the user allowed or blocked, readable by any program running as the
  user, like bookmarks (ADR 0028). Moving it into a vault-sealed store is expected once
  the browser has one for browsing data.
- While a page of a site is open, Chromium's `Preferences` file of an on-disk context may
  hold the answer given for that visit. After a crash it can stay there until the
  context is next ready, when it is cleared before any page loads.
- Requests the browser denies without asking because it cannot describe them (MIDI
  system exclusive, for example) are recorded by Chromium as a block for the origin
  (observed: `midi_sysex`, setting 2). The browser maps each such request type to its
  content setting and clears the block like an answer given once, when no tab of the
  session shows the site; the preferences are cleared too when a context is ready.
  Types the browser does not clear (storage access, recorded per pair of sites, which
  would need the top-level site too; disk quota and protocol handlers have none) are
  reported when denied, and Chromium may keep those denials (a `requestStorageAccess`
  without a user gesture from a cross-site frame, denied, left no record in a probe).
- Forgetting a camera or microphone answer stops the site's running streams: Chromium
  stops a capture whose permission stops being granted (observed when an allow becomes
  "ask", and when "ask" becomes a block). Where Chromium never held the remembered
  answer (protected containers at level "passwords"), going back to "ask" changes
  nothing it sees, so the browser blocks the answer for a moment before clearing it.
  Chromium stops the whole stream: forgetting the camera also ends a microphone track
  the page asked for in the same request.
- The names of Chromium's preferences and the observed recording behaviour belong to
  Chromium 158; a CEF update can change them. A preference that no longer exists is
  reported at startup, and the end-to-end checks of one-time answers, remembered answers
  and answers Chromium recorded by itself fail if the behaviour changes.
- Security-sensitive (permission handling, profile storage, the startup guard): needs
  review by both maintainers before merge.
- Revisit when CEF offers a one-time grant (Chromium's "allow this time") through
  `CefPermissionPromptCallback`, when a location provider is added, or when the vault
  gains a store for browsing data.
