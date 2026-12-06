# 0063. Links from other programs: ask first, mark the tab, limit the rate

Status: Proposed
Date: 2026-12-06

Security-sensitive: input from another process, and the process model (a second start
on a profile in use). Needs review by both maintainers before it is accepted or merged,
and references `docs/security/threat-model.md` ("Links from other programs").

## Context

When the browser is the desktop's default browser, a mail client, a chat or a file
manager opens a link by starting the browser with the address as an argument. On a
profile already in use, Chromium's process singleton hands that second start's command
line to the running browser (`CefBrowserProcessHandler::OnAlreadyRunningAppRelaunch`)
and the second process exits. Until now the browser reported the relaunch handled and
opened nothing (a CEF default of "unhandled" opens a Chrome-style window with Chrome's
new tab page outside the browser's window).

What arrives, checked with CEF 158 on Xvfb by logging the forwarded command line of
second starts with various arguments:

- The second process's whole `argv`: its program path, every switch it was started
  with, the switches CEF adds (`--lang`,
  `--disable-signin-promo-on-avatar-pill-for-testing`), the switches the browser's own
  start adds in `on_before_command_line_processing` (`--no-experiments`,
  `--disable-extensions`, the feature lists, ...), then the positional arguments. A
  bare `--` is kept, and everything after it is positional.
- With `XDG_ACTIVATION_TOKEN` in the second process's environment, a
  `--xdg-activation-token=<token>` switch. Chromium's own handler would take it from
  the command line before activating a window; it is still present when CEF calls the
  browser's handler, so a handler that reports the relaunch handled keeps Chromium from
  using it, and CEF Views has no API to hand it on.
- The callback runs on the browser process's UI thread.

A link clicked while the browser is closed arrives the same way, as the positional
argument of the browser's own first start. Any program running as the user can start
the browser either way, as often as it likes, with any arguments. The threat model's resident infostealer can therefore open pages
in the user's browser: a phishing page next to the user's tabs, a page that loads with
the user's default-session cookies (a request the user did not make, or a drive-by
exploit), or a flood of tabs.

## Decision

Links handed over by a second start, and the addresses a first start names, open only
as the "Links from other programs" setting allows, always visibly marked and kept apart;
the second start's switches never apply. Details (`security::relaunch`, pure and tested; `shell::program_links`):

1. **Hostile input.** Positional arguments are addresses; at most 5 per start, each at
   most 8 KiB (the longest address a kept tab may have). Only absolute `http` and
   `https` addresses are opened; user information (`https://bank.example@evil.example/`),
   spaces, control characters, a bad port or a percent-encoded host are refused. On
   Linux a local page may open too, because the desktop entry registers the browser for
   HTML files and a file manager's "Open with" passes an absolute `file://` URL: no host
   but `localhost`, an absolute path decoded strictly (no NUL, no encoded `/`, no `.` or
   `..` segment, UTF-8, no control or bidirectional characters), ending in `.html` or
   `.htm` (any case). On a worker thread the path must resolve, every symbolic link
   followed, to a regular `.html` or `.htm` file outside the browser's profile (a
   profile that cannot be resolved refuses every file); the resolved file is what opens.
   Every other scheme, a relative path and a bare path are refused. Switches are
   ignored; those the browser's own start would not add are named, cleaned, in one
   warning on stderr. Addresses and paths are never logged.
2. **The setting** (Settings, General, Tabs & memory): "Ask before opening" (default),
   "Open" or "Refuse". Ask shows a card in front of the window's tray (ahead of the standing
   message about the browser's protection, which would otherwise hide every question)
   naming the site (the registrable
   domain in ASCII, so an internationalized lookalike shows its `xn--` form) with the
   whole address on request, and "Don't open" / "Open". A local page is always asked
   about, also with "Open" ("Refuse" still refuses): a program could have written it a
   moment before, and no reputation check has ever seen it. Its card names the file and
   always shows its whole path. The card takes the keyboard on
   "Don't open", and Open ignores input for 600 ms, so a key or click meant for
   something else does not open the link; Escape declines. The UI page answers by id
   only; the address stays in the browser. Refuse opens nothing and says so in a
   notice.
3. **Marked and grouped.** The tab opens in the default session (never a workspace's
   container, so another program cannot reach a protected container's cookies or make
   it ask for its keyring), is activated, and joins the workspace's group "From other
   apps", created when needed and collapsed again whenever a link joins it; the active
   tab still shows in its collapsed group. Its row carries a mark, and its tooltip and
   lock card say "Opened by another program", for as long as the tab is open. Without
   room for one more group the link is refused.
4. **Rate.** At most N links a minute are opened or asked about (default 10, 1 to 60;
   Settings, General, Tabs & memory). N counts links when they arrive, asked or opened;
   refused ones do not count, except a local page refused only once it was looked at on
   disk, which has counted already. At most 10 questions wait at once, local pages still
   being looked at included. Past either limit links are
   refused, never queued, and the refusals are counted in one notice ("N links from
   other programs were refused: ..."), whose count grows while it waits.
5. **The window comes forward** when the start is handed over, with or without links
   (a launcher clicked again). On X11 the window manager decides. On Wayland the
   compositor may refuse to focus a window without an activation token; the token the
   second start carries cannot be passed on (see Context), so the window may only be
   marked as wanting attention. UNVERIFIED: the end-to-end test runs on Xvfb (X11), and
   no Wayland compositor was tried.
6. **First starts.** The addresses of the browser's own start follow rules 1 to 4 once
   its first window exists; the first tab is then the one a start without an address
   opens. One exception: a start that opens a DevTools port (`--remote-debugging-port`
   with a port Chromium accepts, which `guard` refuses on the real profile; checked
   against the throwaway profile again) opens its first address in its first tab as
   given, if it is an `http` or `https` address rule 1 accepts. Whoever holds that port
   can open any page without a question (DevTools' `/json/new`), so a question would
   protect nothing; it would only stop the end-to-end test, the benchmarks and the
   privacy audit, which all start the browser with a DevTools port and an address. The
   other addresses of such a start, and a `file:` first address, follow the rules.
7. **The second process** prints that its start was handed to the running browser and
   what that browser does with it (from the profile's setting), instead of "CEF failed
   to initialize", and exits with 1 as before: a program that started it learns that no
   window of its own opened.

## Consequences

- A program that only starts the browser can no longer open a page unseen: by default
  the user decides, and with "Open" every such tab is marked and grouped apart. It can
  still show the user up to 10 questions a minute (fewer with a lower setting).
- A program that can write the profile can switch the setting to "Open" in
  `settings.json`, as it can change any profile setting; the rate limit and the marks
  still apply, and it is outside what this decision defends (the threat model's
  resident infostealer can already drive the UI like a user on X11).
- Links clicked in other programs take one more step by default. Users who find that
  tiresome choose "Open".
- A link clicked while the browser is closed now asks too: the window opens with the
  blank page a start without an address opens and the question in front of it. When
  the first link opens (answered "Open", or opened by the setting), that blank tab
  closes and the link's tab is shown, as long as nothing happened in it: never
  navigated, nothing typed into its page or the window's address bar, and in the
  window and workspace the link opened in (`relaunch::initial_tab_gives_way`). A link
  declined or refused leaves it, so the window always has a tab. On a profile that has
  not finished onboarding, the onboarding view covers the window until it is done.
- A local HTML file always takes one more step. Only `.html` and `.htm` files open: other
  local files (PDFs, images, text) and relative or bare paths are refused, because the
  second start's directory is not known and a decision on which file types may open is
  still to be made.
- A file replaced between the check and the load (a symbolic link swapped in a
  directory the attacker can write) could lead to another file than the one checked;
  the resolved path narrows that to the directories on it. Such a program can already
  write the profile, which is outside what this decision defends.
- The setting is not synced: another device must not decide what this device's programs
  may open.
- Revisit the Wayland focus behaviour if CEF gains a way to pass an activation token to
  `Window::Activate`, or if Chromium's handler can run after the browser's.
