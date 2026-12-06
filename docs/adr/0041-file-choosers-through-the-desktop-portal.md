# 0041. File choosers through the desktop portal

Status: Proposed
Date: 2026-12-04

## Context

CEF's Alloy style, which every view of the browser uses (ADR 0002), shows no file dialog
on Linux: Chromium's Linux dialogs need a toolkit integration (GTK or Qt) that Alloy does
not set up. Without a `CefDialogHandler`, `<input type=file>` is cancelled at once and
`showOpenFilePicker()` fails with `AbortError`, on X11 and on Wayland. Uploading a file
to any site is impossible.

`CefDialogHandler::OnFileDialog` (CEF 158, `cef_dialog_handler.h`) hands the browser the
mode (open one file, open several, open a folder, save), a title, a default path and the
accepted types: lower-case MIME types (`image/*`) and extensions (`.png`), with each MIME
type's extensions and description when CEF knows them. The handler answers later through
a callback with paths, or cancels.

The XDG desktop portal's file chooser (`org.freedesktop.portal.FileChooser`, part of
xdg-desktop-portal) shows the desktop's own dialog in another process, on GNOME, KDE,
wlroots and Hyprland desktops alike, and returns only the files the user picked, as
`file://` URIs. It is the interface sandboxed applications (Flatpak, Snap) use, so the
browser would need nothing else if it ran in one. A request is a D-Bus method call that
returns a request object; the answer comes later as that object's `Response` signal,
possibly minutes later. The browser has no D-Bus client: the systemd scope is created
by running `busctl` (`system/scope.rs`).

Options for a D-Bus client, measured with `cargo tree` on 2026-12-04:

| Option | New crates in the browser's tree | Notes |
|---|---|---|
| `zbus` 6.6.0, `default-features = false, features = ["default-rt"]` | 16 (14 new to the workspace) | Pure Rust (MIT). No C library, no build-time headers. Its own small runtime (`zruntime`), used from a worker thread through `zbus::block_on`. Released 2026-11-30; issues answered within days. |
| `zbus` 6.6.0 with `tokio` instead of `default-rt` | 18 | Pulls Tokio and mio into the browser for no gain. |
| `zbus` 5.19.0, `blocking-api` with `async-io` | 43 | The previous major version: its blocking API needs the async-io stack. |
| `dbus` 0.9.12 (dbus-rs) | 2 (`dbus`, `libdbus-sys`) | Binds the C libdbus, which libcef already links, but needs its development headers and `pkg-config` at build time and adds a `NEEDED` entry to the executable, whose order matters (libcef must precede libc). Single maintainer; released 2026-07-03. |
| GDBus through libgio, which libcef links | 0 | Hand-written `unsafe` FFI over GVariant and a GLib main context for the signal: far more `unsafe` code than any other part of the browser. |
| `busctl call` and `busctl wait` | 0 | Text output to parse, and a race: the answer can arrive before `busctl wait` subscribes. `wait` needs systemd 256. |

## Decision

File choosers go through the portal's file chooser, asked with `zbus` (MIT) with only the
`default-rt` feature: no proxy macros, no object server, no `tracing`. There is no
fallback dialog: without a portal, a chooser is cancelled, the browser warns once on
stderr and the UI says that xdg-desktop-portal with a file chooser backend is needed.

- `shell/handlers/file_dialog.rs` is the dialog handler of tabs, of pop-up windows
  (the portal draws the chooser, so pop-ups need no prompt of the browser's) and of the
  UI page, whose settings open the browser's own choosers with
  `BrowserHost::run_file_dialog` (a backup to import, a plugin package, the sync
  folder); CEF hands those to the page's dialog handler too. It keeps
  CEF's callback in the shell state and starts one thread per chooser, so one tab's
  chooser never waits behind another's; the outcome comes back as a UI-thread task.
- `system/portal.rs` asks the portal on a connection of its own per request: it reads the
  file chooser's `version` (a missing service, interface or property means "no portal";
  choosing a folder needs version 3), subscribes to `Response` before calling `OpenFile`
  or `SaveFile`, and waits for the answer without a limit (the call itself has 30 s).
- Accepted types become portal filters: MIME types as MIME filters, extensions as globs
  matching either case (`*.[pP][nN][gG]`). Entries that are not valid MIME types or plain
  extensions are dropped, and "All files" is always offered: the page's list is a hint.
- The default path gives the starting folder (absolute and existing only) and, for saving,
  the suggested name, cleaned like a download's name.
- The answer is checked before a page gets it: only `file://` URIs with an empty host or
  `localhost`, without query, fragment or control characters, with well-formed percent
  escapes, and whose decoded path has no NUL, no encoded `/`, no `.` or `..` segments and
  is valid UTF-8 (CEF takes paths as text; a lossy conversion would name another file).
  A single-file request answered with several files is refused. A refused answer cancels
  the chooser and the UI says it failed.
- The browser remembers nothing between choosers. Chromium does: it passes the folder
  of the last choice as the default path, per profile. A private session's profile lives
  in memory, so a folder chosen there is forgotten with the session, never offered to
  other tabs and never written to the profile (the end-to-end test checks both). A
  protected container whose cookies are sealed has a memory-only profile too (not
  checked end to end). Every profile on disk (the default one, containers, protected
  containers that seal only their logins) keeps the last folder in Chromium's
  preferences (`selectfile.last_directory`; UNVERIFIED that it reaches the file), as
  Chrome does.
- The chooser is not parented to the browser window (`parent_window` is empty): CEF does
  not give the browser an X11 window id or an exported Wayland surface handle for it.
  Changed by ADR 0064: on X11 the window's id is named (`x11:<id>`); on Wayland it is
  still empty.
- `--portal-bus=<address>` sends the requests to another bus. It is refused on the real
  profile (`guard`), since whoever owns that bus decides which files pages get; the
  end-to-end test uses it to reach a private bus with no portal, and then a fake one,
  never the desktop's.

## Consequences

- File uploads (files and folders), `showOpenFilePicker` and `showSaveFilePicker` work
  wherever xdg-desktop-portal and a backend with a file chooser (gtk, gnome, kde,
  hyprland via gtk, wlr via gtk) run, which is the default on current desktops. Without
  them, choosers are cancelled with a notice; a minimal window manager without a portal
  has no file selection at all.
- The browser links 16 more crates, all MIT or MIT OR Apache-2.0 (`linux-raw-sys` and
  `rustix`, already linked, also offer Apache-2.0 WITH LLVM-exception), pure Rust.
- The dialog is not modal to the browser window and can open behind it on some window
  managers.
- After a folder is chosen for `<input webkitdirectory>`, Chromium asks "Upload N files to
  this site?" in a dialog of its own drawn over the page (Chrome UI that Alloy still
  shows). It works with mouse and keyboard but is not the browser's own prompt; replacing
  it is separate work.
- A portal older than version 3 cannot choose folders; such a request fails visibly
  instead of letting the user pick a file.
- On Windows CEF's own dialog is used: the handler leaves every chooser to CEF there.
- `showDirectoryPicker` goes through the same handler, but is not checked end to end.
- Revisit if CEF gains a working Linux dialog for Alloy views, if the browser needs D-Bus
  for more than this (the scope could then move from `busctl` to `zbus`), or if `zbus`
  stops being maintained (dbus-rs is the fallback).
