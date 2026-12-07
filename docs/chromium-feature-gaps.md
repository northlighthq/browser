# Chromium features: what the browser has and lacks

The browser runs Chromium through CEF in Alloy style, which shows none of Chrome's
interface: no dialogs, prompts, bubbles, infobars, choosers or menus. Every feature a
Chrome user reaches through that interface exists here only if the browser builds it.
This document lists what desktop Chrome users expect, whether the browser has it, and
what closing each gap would cost.

Checked on 2026-12-04 against CEF 158.0.6 with a stock libcef (no ADR 0037 patch),
debug build, under Xvfb, by reading the code and by driving the browser through the
end-to-end harness (`tools/e2e/`). A row marked UNVERIFIED was neither run nor settled
by the code.

Columns:

- **Status**: works, partial, missing, or out of scope (a decision, with its source).
- **Cost**: S (a day or less, no new interface pattern), M (a few days, a new card,
  sheet or settings page), L (a week or more, or work inside CEF).
- **Patch**: whether closing the gap needs a change to libcef (ADR 0037 describes how
  the browser builds a patched one).

## Highest user impact per cost

Ordered by impact per cost; the first rows are the ones to do first.

| # | Feature | Status | Evidence | User impact | Cost | Security and privacy | Patch |
|---|---|---|---|---|---|---|---|
| 1 | Crashed tab ("Aw, Snap") | works (was missing) | No tab handler implemented `on_render_process_terminated`; after `Page.crash` the tab kept its last frame, looked alive and took no input, as did every tab sharing the renderer. The tab now shows a crash page with Reload (`tab_views::renderer_ended`, `error_page::crashed`); a background tab shows it when next shown, so tabs sharing a killed renderer do not each start one (e2e `navigation.crashedTabShowsCrashPage`) | A dead page that looked alive | S | None | no |
| 2 | Reload on an error page | works (was partial) | Error pages are `data:` URLs (`shell/handlers/load.rs`); Ctrl+R reloaded the error page itself, so a page that failed while offline never came back with Reload. Reload now loads the address again (`error_page::retry_address`, e2e `navigation.reloadRetriesErrorPage`) | Reload, the obvious recovery, did nothing | S | None | no |
| 3 | Links to `mailto:`, `tel:` and other external schemes | works (was partial) | A click on a `mailto:` link replaced the page with Chromium's error document, so the page and what was typed into it were gone. `on_before_browse` now cancels navigations to schemes Chromium does not load (`navigation/external.rs`) and the tab asks whether to hand the address to the desktop (`xdg-open`, Explorer on Windows; `shell/external_links.rs`). Without a click nothing is asked; a few schemes used to run code from links are refused. Links opened as pop-ups (`target=_blank`) were not checked (UNVERIFIED) | Clicking an e-mail link destroyed the page the user was on (form contents included) | M | Handing links to other programs is an attack surface (protocol handler abuse): the user sees the address first, dangerous schemes are refused | no |
| 4 | Hard reload (Ctrl+Shift+R, Shift+F5, Ctrl+F5) | works (was missing) | No action or command used `reload_ignore_cache`; now the action "Reload without the cache" does, bound to those chords (`input/keymap.rs` `DEFAULTS`; e2e `gestures.reloadBypassingCache`) | Developers and users of stale pages | S | None | no |
| 5 | View page source (page menu, Ctrl+U) | works from the page menu (was partial) | `view-source:` worked only when typed (`navigation/omnibox.rs` `ALLOWED_SCHEMES`). The page menu now has "View page source" for web and file pages, opened in the page's session (`omnibox::view_source`, e2e `menus.pageSource`). No Ctrl+U: hotkeys are taken before the page sees the key, and Ctrl+U underlines text in web editors (see row 6). The source tab's address bar shows the page's own address: CEF reports it without `view-source:`, which only the tab's title carries | Common for developers and curious users | S | Must stay in the page's session (private tab, container) | no |
| 6 | Keyboard shortcut parity | works (was partial) | Defaults in `input/keymap.rs` `DEFAULTS`, including F11 (the window fills the screen; the browser's interface stays). Ctrl+S (save the page) and Ctrl+D (bookmark) go to the page first and run only if it did not take the key (`keymap::PAGE_FIRST`, e2e `downloads.pageKeepsSaveAndBookmarkChords`); every other hotkey is taken in `on_pre_key_event` before the page sees the key | Muscle memory from every other browser | - | None | no |
| 7 | HTML fullscreen (videos) and its exit | partial | A page's `requestFullscreen()` is granted and the page believes it is fullscreen, but the window and layout do not change (the page kept 1024x752 beside the sidebar) and Escape does not leave it; only the page's own control or the escape chord (Ctrl+Shift+L, `shell/warnings.rs`) does. Nothing implements `on_fullscreen_mode_change` | Fullscreen video, presentations and games are broken | M (layout: hide the sidebar and bars, window fullscreen, Escape exits, a hint how to leave) | Fullscreen is a spoofing surface: the exit hint and Escape matter | no |
| 8 | HTTP authentication (Basic, Digest, NTLM) | missing | Nothing implements `get_auth_credentials`; a 401 with `WWW-Authenticate` shows "Page not available" | Routers, intranet and staging sites cannot be used | M (a prompt with two fields; the prompt queue exists) | Credentials typed into browser UI: must name the origin, never be offered to another, never logged | no |
| 9 | Print, print preview, save as PDF | missing | No print handler; `window.print()` returns at once and nothing happens (checked); no menu entry or Ctrl+P | Printing tickets, invoices, forms | M for "Save as PDF" (`print_to_pdf` into the download folder); L for printing (a `CefPrintHandler` and a dialog) | Low | no (UNVERIFIED for printing on Linux without GTK) |
| 10 | Session restore after a restart | works (was missing) | Open tabs, groups and workspaces are sealed to the Passwords keyring's inbox key and offered back after an unlock; only the shown tab loads; private tabs are never saved (`workspace/saved_session/`, `shell/session_restore.rs`, ADR 0048, e2e `restore.mjs`) | Losing every tab on a crash or restart is the most common complaint about any browser | M to L | Without a Passwords keyring nothing is saved; a key file replaced while the browser is closed exposes the tabs saved until the next unlock, which detects it (ADR 0048) | no |
| 11 | Download pause and resume | works (was missing) | The downloads sheet pauses and resumes a running download, and resumes one the connection interrupted, through the item callback (`shell/handlers/download.rs`, `ui/src/sheets/downloads.tsx`) | Large downloads on slow links | S to M | None | no |
| 12 | Tab search | works (was partial) | The address bar suggests open tabs first (`navigation/history.rs` `suggest`); the tab search sheet (Ctrl+Shift+A, "Search tabs" in the sidebar menu) lists the window's tabs in every workspace by title and address, and shows the chosen one in its workspace (`ui/src/sheets/tabsearch.tsx`, e2e `workspaces.tabSearch`) | Many-tab users (the browser's target) | - | None | no |
| 13 | History page and search | works for the session | History is kept in memory for the session only, by design (`navigation/history.rs:1-4`); the history sheet lists it by day, searches it and forgets pages (`ui/src/sheets/history.tsx`, Ctrl+H); nothing survives a restart | Finding a page seen earlier today | M for a history that survives a restart | A persistent history needs the encrypted store first | no |
| 14 | Bookmarks manager, import and export | partial | Folders, colours, icons, tags, notes, favourite tiles, smart folders and per-workspace bookmarks in the sidebar's tree and the bookmark card (Ctrl+D); HTML bookmark files imported and exported from Settings, Import; synced field by field (ADR 0069; e2e `bookmarks.bookmarkFolders`, `bookmarks.bookmarkFile`). No manager view with search, multi-select and duplicates yet, and no read-later list | Users moving from another browser | M | Import reads other browsers' files: hostile input (`navigation::bookmarks::netscape`, tested with hostile files) | no |
| 15 | Site settings overview | partial | Per site in the lock card: permissions, cookies, storage, clear data (`ui/src/overlays/sitecard/lock.tsx`); no list of all sites with remembered permissions or data | Finding which site holds a permission | M | None | no |
| 16 | Clear browsing data | partial | Per site in the lock card; private tabs and containers discard theirs; no "clear everything for the last hour/day" | Expected privacy control | M | Positive | no |
| 17 | Copy image | works (was missing) | CEF has no copy-image call and the UI page has no asynchronous clipboard, so the browser fetches the image in the tab's request context and a script in an isolated world of the tab decodes it to PNG and writes the clipboard (`navigation/copied_image.rs`, `shell/image_copy.rs`); secure pages only, images up to 20 MB | Pasting images into chats and documents | M (fetch and write an image to the clipboard) | Clipboard writes are guarded (`security/clickfix`) | UNVERIFIED |
| 18 | Save page as | done | "Save page" in the page menu saves one MHTML file (`Page.captureSnapshot`) in the download folder, listed in the downloads sheet (`downloads.savePageMhtml`); no choice of folder or format | Keeping pages offline | - | None | MHTML through DevTools is experimental |
| 19 | Client certificate selection | missing | Nothing implements `on_select_client_certificate` (UNVERIFIED what CEF then does) | Some company and government sites | M | Choosing which identity to send: must be the user's choice | no |
| 20 | Spell check | partial | Off by default because Chromium downloads the dictionary from Google (`security/privacy.rs:96`); when on, suggestions and "Add to dictionary" are in the menu (`input/menus.rs`); no language choice | Typing in forms | M (dictionary choice and a download the user asked for) | The dictionary download reveals the IP address to Google (`docs/privacy.md`) | no |
| 21 | Picture-in-picture | UNVERIFIED | `document.pictureInPictureEnabled` is true; not tried with a playing video. Chrome's window for it is Chrome interface Alloy lacks | Watching while working | L | None | probably |
| 22 | Global media controls, media keys (MPRIS) | UNVERIFIED | `navigator.mediaSession` exists; whether CEF registers an MPRIS service was not checked | Pausing music from the desktop | M if CEF lacks it | None | UNVERIFIED |
| 23 | Web notifications | partial | Asked in the browser's prompt (README); whether a granted notification is shown on the desktop was not checked (UNVERIFIED) | Chat and mail sites | M | Notification spam is a scam vector | UNVERIFIED |
| 24 | WebAuthn and passkeys | partial | With the patched libcef each step of a request is a card under the address bar in the browser's style (ADR 0073); with a stock libcef Chrome's own dialog appears over the page (checked 2026-12-07: a `create` request showed its "Turn on Bluetooth?" sheet). Conditional mediation (passkeys in a login field's suggestions) is not offered | Sign-in with security keys and passkeys | L | High value for users' security; the PIN passes through the interface page (ADR 0073) | yes (ADR 0073) |
| 25 | USB, HID, serial and Bluetooth device choosers | missing | `navigator.usb.requestDevice` and `navigator.serial.requestPort` fail at once with "No device selected"; `navigator.hid.requestDevice` returns no device; `navigator.bluetooth` is absent | Hardware tools (firmware flashers, keyboards' configurators) | L | Device access needs a careful chooser | yes (no chooser callbacks in CEF 158; UNVERIFIED) |
| 26 | Screen-share source picker | partial (X11), missing (Wayland) | `getDisplayMedia` asks in the browser's prompt (`security/prompts.rs`). In an X11 session the page then gets the whole screen (`screen:-1:0`), with no choice of screen or window. In a Wayland session Chromium asks the ScreenCast portal from the non-dumpable browser process, which the portal is expected to refuse (UNVERIFIED against the real portal): against a stand-in portal that refused it, the page got a track that ended at once and no picture (ADR 0064; checked 2026-12-06 on Xvfb and a headless Weston). The browser now refuses the request there without asking and says why in a notice | Video calls | M to L (a picker for X11); L for Wayland (a libcef change, or the browser process dumpable, which ADR 0064 rules out) | Choosing what is shared is a privacy decision; on X11 the prompt is the only consent to sharing everything on screen | X11 picker: no. Wayland: yes |
| 27 | Reader mode | missing | Nothing | Reading cluttered articles | M to L | None | no |
| 28 | Autofill of addresses and payment cards | missing | Only saved logins are filled (`passwords/`) | Checkout forms | L | Card data is the first thing infostealers take; needs the vault and a decision | no |
| 29 | Accessibility: screen readers, caret browsing | UNVERIFIED | Not checked with Orca; caret browsing (F7) is Chrome interface | Blind and keyboard-only users | M to L | None | UNVERIFIED |
| 30 | Touchpad overscroll navigation, IME, smooth scrolling | UNVERIFIED | Ctrl+Space is reserved for input methods (`input/keymap.rs` `RESERVED`); nothing else checked | Many users (IME for CJK languages) | UNVERIFIED | None | UNVERIFIED |
| 31 | Dropping a link or file on the tab list to open it | UNVERIFIED | The tab list drags tabs (`ui/src/app/interact.ts`); dropping page links on it was not checked | Convenience | S to M | None | no |

## Works

| Feature | Evidence |
|---|---|
| Find in page (Ctrl+F) | e2e `navigation.findInPage` |
| Zoom | e2e `navigation.zoom` (another maintainer's area) |
| Page dialogs: `alert`, `confirm`, `prompt`, leaving with unsaved changes | e2e `navigation.pageDialogs`, `shell/handlers/jsdialog.rs` |
| Permission prompts, remembered per site | e2e `permissions.*`, ADR 0038 |
| Reopen a closed tab (Ctrl+Shift+T) | e2e `tabs.reopenClosedTab` |
| Error page for failed loads | e2e `navigation.unreachableShowsErrorPage` |
| Built-in PDF viewer | e2e `navigation.pdfViewer` |
| Context menu: open link in new, private or container tab; copy link; download link, image, video; search for the selection; spelling; edit entries; inspect | `input/menus.rs`, e2e `menus.pageMenus` |
| Downloads sheet: progress, cancel, open (in a tab), delete, show folder; programs in disguise marked | `ui/src/sheets/downloads.tsx`, e2e `downloads.*` |
| Password generation | e2e `passwords.generatedPassword` |
| Cookies per site (list, delete) | e2e `sitecards.deleteCookieAndCopyPem` |
| Certificate viewer (chain, fingerprint, copy as PEM) | e2e `sitecards.certificateFingerprint` |
| Certificate errors | The load fails and the error page shows the error; there is no way past it, which is deliberate fail-closed behaviour (nothing implements `on_certificate_error`) |
| Developer tools (docked) | ADR 0013, e2e `devtools.inspectDocks` |

## Out of scope by design

| Feature | Source |
|---|---|
| Chrome extensions | ADR 0059 (the Chrome Web Store's install buttons are turned off) |
| Translate | Off so that no page text goes to Google (`security/privacy.rs:239-240`) |
| Spelling service (misspelled words sent to Google) | `security/privacy.rs:241-242` |
| Federated sign-in (FedCM) | Disabled: Alloy lacks its dialog and it crashed the browser (`system/tuning.rs`) |
| Location | No location service; requests are denied (README) |
| Web Share | `navigator.share` is absent; Chrome has no Web Share on Linux either |
| Installing web apps (PWA) | Chrome's web app system is Chrome interface; not planned |
| Persistent browsing history on disk | Kept in memory until an encrypted store exists (`navigation/history.rs:1-4`) |

The file chooser, pop-up blocking and the sidebar's tab selection are being changed
elsewhere and are not assessed here.
