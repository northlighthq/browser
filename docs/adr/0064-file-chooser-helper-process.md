# 0064. A helper process asks the portal's file chooser

Status: Proposed
Date: 2026-12-06

Security-sensitive: a change to the process model, next to the browser process's
non-dumpable hardening. Needs review by both maintainers before it is accepted or merged,
and references `docs/security/threat-model.md` ("File choosers").

## Context

File choosers go through the XDG desktop portal (ADR 0041). The browser process asked it
itself, on a D-Bus connection of its own per request.

Since the startup hardening that makes the browser process non-dumpable
(`guard::deny_ptrace`, `PR_SET_DUMPABLE` 0, set once CEF has started its zygotes), every
file chooser failed on a desktop with xdg-desktop-portal 1.22.1 (Arch):
`org.freedesktop.DBus.Error.AccessDenied: Portal operation not allowed: Unable to open
/proc/<pid>/root`, with the browser's pid. The portal identifies the calling app from
the D-Bus sender's process and opens `/proc/<pid>/root` to look for Flatpak and other
sandboxes. A non-dumpable process's `/proc/<pid>` files belong to root, and opening
`root` needs ptrace read access (`ptrace_may_access`), which a process of the same user
no longer has, so the portal refuses the request. Checked on the failing machine:
`/proc/<browser pid>/root` owned by root, `readlink` refused, while the browser ran as
the user.

The end-to-end test did not see it: its fake portal answered any caller. It now does
what the real portal does (resolves the sender's pid with
`GetConnectionUnixProcessID`, opens `/proc/<pid>/root` and answers `AccessDenied` when
that fails); the old code fails the file chooser checks against it.

Options:

- Make the browser dumpable around each request. Any program of the user could then
  read the browser's memory (unlocked keyrings, the sync key) for as long as a chooser
  is open, which can be minutes. Refused.
- Drop the non-dumpable hardening. Refused for the same reason, permanently.
- Ask the portal from a separate process that is dumpable. `execve` resets the
  dumpable flag, so any freshly started program is; it inherits the browser's cgroup
  (its systemd scope), so the portal sees the same app.

For that process, a separate executable, as `sealer` (the TPM helper) and the plugin
hosts are, would add a file to every package: `packaging/stage.sh` checks and installs
each executable by name in four places, and the deb, rpm, AUR, AppImage and container
tests list them. A file next to the browser is also what a running browser starts
during an update that replaced its files (ADR 0058), so the two could differ in
version. The `browser` executable already contains `zbus` and the portal code.

## Decision

Each file chooser request is carried out by a helper process: the browser's own
executable, started from `/proc/self/exe` with exactly one argument,
`--portal-file-chooser`. `main` checks for that exact command line before anything else
of the browser's startup and before CEF, and runs the helper instead
(`system/portal/helper.rs`). A CEF subprocess always carries `--type=`, and the switch
among other arguments starts the browser as usual, so neither can be mistaken for it.

- **Wire format** (`system/portal/wire.rs`): one request on the helper's stdin, then at
  most two messages on its stdout: "accepted" once the portal took the request, then
  the portal's raw answer (`response` and `uris`), or "unavailable" or "failed" with a
  reason. Each is a frame of a 4-byte length and JSON, at most 4 MiB, with unknown or
  missing fields, trailing bytes and short frames refused; the request carries a
  version. Both sides are the same build (`/proc/self/exe` stays the running file even
  after an update replaced it), so the format needs no compatibility between versions.
- **The browser decides, the helper only asks.** Filters, the start folder (which is
  checked on disk) and the suggested name are worked out in the browser and sent; the
  helper reads no file. The answer is checked in the browser as before
  (`path_of_uri`, one file where one was asked for), and the order of messages too.
  The helper's reason texts reach notices without control characters or bidirectional
  overrides and cut to 300 characters.
- **No limit on the user, a limit on the portal.** The browser waits 75 s for
  "accepted" (the helper's own 30 s limit on each of its two portal calls, its start and
  its connection) and kills the helper after that; the user's answer has no limit. A
  helper that cannot start, ends or crashes without an answer, exits with a failure,
  breaks the order or says more than one answer fails the chooser with a notice. None
  of these is reported as a missing portal, and there is no fallback dialog.
- **Environment and descriptors.** The helper gets only `DBUS_SESSION_BUS_ADDRESS`
  (replaced by `--portal-bus` on throwaway profiles), `XDG_RUNTIME_DIR` and
  `LD_LIBRARY_PATH` (a development build finds `libcef.so` only through it; the browser
  was started with it and `guard` checked it on the real profile). Every descriptor but
  stdin, stdout and stderr is closed when it starts (`close_range` with
  `CLOSE_RANGE_CLOEXEC` in the forked child; on kernels before 5.11 each descriptor is
  marked on its own), because not all of Chromium's descriptors are close-on-exec and a
  dumpable process's descriptors are open to the user's other programs. It never gets a
  secret or a profile path.
- **Lifetime.** The browser keeps a process descriptor of each helper (`pidfd_open`,
  taken before the helper can be reaped), by request. When the page that asked goes
  (its browser closes, or its main frame starts loading another document; a
  same-document navigation keeps the page), its requests are withdrawn: their CEF
  callbacks are cancelled and their helpers killed, and a request whose helper has not
  started yet never starts it (the request is announced on the UI thread before its
  worker thread starts, so a withdrawal cannot slip in between). When the last window
  closes, every helper still waiting is killed and none starts after. Withdrawn
  requests are dropped without an answer or a notice. The portal closes the dialog of
  a caller that left the bus. The helper also watches its stdin and exits when it
  closes, so a browser that crashed leaves no chooser behind.
- **Parent window.** The request names the window that shows the page, so that the
  desktop keeps the chooser above it: `x11:<window id in hex>` when Chromium draws
  through X11, empty otherwise. Chromium writes the platform it settled on into its
  command line (`--ozone-platform`, also when it chose one itself; checked with CEF 158
  on Xvfb and on a headless Weston), and the browser reads it there. On Wayland the
  portal wants a handle exported through `xdg-foreign`, which CEF does not offer; the
  window handle CEF returns there is a number of Chromium's own (1 for the first
  window), so the request names no parent. The value is formatted and checked in pure
  code, and the helper refuses any other form.

## Consequences

- File choosers work again with portals that check their caller, and the browser
  process stays non-dumpable.
- A program running as the user can attach to a helper while its chooser is open (it is
  dumpable on purpose) and make it report other files than the user chose, or read the
  request (the page's title for the dialog and its accepted types). It gains nothing it
  could not do directly: it can read those files itself, and the browser still applies
  every check to what the helper says, so it cannot hand a page a `..` path, a
  non-`file` URI or several files for one. It can make a page receive a file the user
  did not choose; that adversary can already drive the browser's interface
  (`docs/security/threat-model.md`).
- Each request starts a process that loads `libcef.so` without initializing CEF and
  runs for as long as the chooser is open; its start-up time and memory are not
  measured (UNVERIFIED). The process is named `exe` in `ps` (the kernel
  takes the name from `/proc/self/exe`); its command line shows the switch.
- A tool that groups or moves processes by executable sees the helper as the browser
  (`/proc/<pid>/exe` is the browser's file).
- Closing a tab, or leaving the page, closes its chooser on the desktop; the end-to-end
  test checks that the helper leaves the bus (against the fake portal; the real
  portal's dialog closing is UNVERIFIED).
- On Wayland the chooser is still not tied to the browser window: the desktop may
  place it anywhere and does not keep it above the window.
- Screen sharing does not work in a Wayland session. Checked with CEF 158 on a headless
  Weston and a private session bus, against a stand-in portal that recorded each
  caller and refused every call (no real portal was asked): when the session is
  Wayland (`XDG_SESSION_TYPE=wayland` with `WAYLAND_DISPLAY`), with either Ozone
  platform, Chromium's capturer calls `org.freedesktop.portal.ScreenCast.CreateSession`
  from the browser process itself, whose `/proc/<pid>/root` cannot be opened, so
  xdg-desktop-portal is expected to refuse it as it refuses the file chooser's
  requests from that process (UNVERIFIED: the stand-in refused every caller, and no
  real portal was asked). With the stand-in's refusal, `getDisplayMedia` still
  resolves after the browser's prompt, with a track that ends about 33 ms later and no
  picture. A helper probably cannot stand in here (an estimate from reading the
  capturer, not tried): the capture runs inside Chromium, which has no way to take a
  PipeWire stream opened by another process, so a fix likely needs a libcef change or
  a dumpable browser process, which this decision rules out. The browser therefore
  refuses a page's request for the screen in a Wayland session without asking
  (`permissions::Permission::unavailable_in`, as Chromium tells the session:
  `permissions::wayland_session`), and a notice by the page says why, instead of
  handing out a picture that ends at once. In an X11 session the capturer reads the X
  server directly (no portal) and the page gets the whole screen, with no choice of
  screen or window.
- Revisit if CEF gains a working Linux file dialog for Alloy views, or if the portal
  stops identifying callers through `/proc/<pid>/root`.
