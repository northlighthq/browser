# 0054. Scriptlets: uBlock Origin's code, downloaded on request and pinned by hash

Status: Proposed (security-sensitive: needs review by both maintainers)
Date: 2026-12-05

Supersedes the scriptlet part of ADR 0011 (its analysis of `##+js(...)` rules); the rest
of 0011 is unchanged.

## Context

Network and cosmetic rules cannot remove the ads in YouTube's videos: the page's own
scripts read the ad slots from the player's data (`ytInitialPlayerResponse` in an inline
script, then `/youtubei/v1/player` responses). uBlock Origin and Brave remove them with
scriptlets, small functions run in the page's main world before its scripts, which edit
that data (`json-prune`, `set`, `trusted-replace-xhr-response`, `trusted-edit-inbound-object`
and others). The rules are in uBlock Origin's lists; on 2026-12-05 uBlock filters
(`filters.txt`) had 2364 `+js` rules (12 of them `trusted-`, 15 for YouTube), Quick
fixes (`quick-fixes.txt`) 197 (87 `trusted-`, 41 for YouTube), EasyList none.

ADR 0011 required the scriptlet code to be shipped with the browser and reviewed, because
code loaded from the network runs in every site a rule names, banking and mail included:
whoever controls the host would have a cross-site scripting channel into all of them. It
also left two problems: uBlock Origin's resources are GPLv3, and scriptlets only work if
they run before the page's scripts, which an asynchronous request cannot guarantee.

Since ADR 0053 the browser is GPL-3.0-or-later, so the license no longer forbids
shipping uBlock Origin's scriptlets with it. Whether to ship them (the project then
redistributes and tracks another project's code in each release) or to have each user
download them is a separate review and update decision; this ADR keeps them out of the
repository and out of the build.

What the engine and CEF offer (cef 158.0.0, adblock 0.13.6):

- `adblock` keeps resources in an `InMemoryResourceStorage`; each has a name, aliases,
  dependencies, a kind (`ApplicationJavascript` for scriptlets, `FnJavascript` for shared
  functions) and a `PermissionMask`. `url_cosmetic_resources(url).injected_script` is the
  frame's dependencies followed by one `try { name("arg", ...) } catch {}` per rule. For
  a resource that starts with `function name(`, arguments are JSON string literals
  (`"`, `\` and control characters escaped); any other resource is a text template
  that escapes neither `'` nor backticks. A rule's permission bits come from the
  `ParseOptions` of the list it was parsed from; a resource with bits is injected only
  for rules that carry them.
- `adblock` does not read uBlock Origin's current resource format. Since 2024 the
  resources are ES modules (`src/js/resources/*.js`) in which each scriptlet is a
  function passed to `registerScriptlet(fn, { name, aliases, dependencies, world,
  requiresTrust })`, except 31 in `scriptlets.js` (1.77.4) that are still registered
  the older way, `builtinScriptlets.push({ name, aliases, fn, dependencies, world,
  requiresTrust })` with dependencies named by their resource names
  (`trusted-replace-xhr-response.js`, `trusted-replace-fetch-response.js`,
  `adjust-setTimeout.js` among them); the crate's assembler reads the old single-file
  format.
- CEF has no synchronous message from a renderer to the browser. A message the browser
  sends to a frame is delivered once CEF has connected the frame to its renderer, and
  CEF connects a frame created in a new renderer (a navigation to another site, a new
  tab) only when its document commits. Measured with the end-to-end fixtures: a message
  sent to such a frame at the start of the navigation, with the server holding the
  response for 800 ms, arrived after the document's script context was created. A
  message sent through a frame already connected in the same renderer arrived first.
  `extra_info` reaches every renderer of a browser synchronously, but is fixed when
  the browser is created: CEF keeps it in the browser's `CefBrowserInfo` and sends a
  copy to each renderer process that gets a frame of the browser, before its first
  document there (`libcef/browser/browser_info_manager.cc`), including a new renderer
  after a navigation to another site. A dictionary that is not read-only, which is
  all the embedder can create, is copied into each browser (`browser_info.cc`).
- `BrowserProcessHandler::OnBeforeChildProcessLaunch` can add switches to each new
  renderer process's command line, which the renderer reads before its first
  document.

## Decision

Scriptlets are an opt-in feature. When the user turns it on, the browser downloads
uBlock Origin's resource files from uBlock Origin's repository at one reviewed commit,
accepts each file only if its SHA-256 is the reviewed one, reads them with a loader of
its own, and runs a site's scriptlets in its frames' main world, before the page's
scripts where CEF allows it.

1. **Opt-in.** The setting `scriptlets` is off by default and nothing is downloaded
   before it is turned on. It is offered in the first-run flow's last step and in
   Settings, Privacy, "Blocking", with a note that says what is downloaded (uBlock
   Origin's scriptlets), from where (its repository on GitHub), its authors and
   license (the uBlock Origin authors, GPL version 3), and what it does (runs code in
   the pages the uBlock filters and Quick fixes lists name, before their scripts).
   Turning it on also turns those two lists on; turning it off deletes the stored
   files. A status line shows the version in use, a download in progress, or why no
   code is in use.

2. **Integrity.** The browser pins uBlock Origin 1.77.4, commit
   `107ff911f2c091fb38ef9b3d3c7e84e2d0eb18fa` (the commit the `1.77.4` tag points to),
   and the SHA-256 of 35 files: every module in `src/js/resources/` and the three modules
   they import (`src/js/arglist-parser.js`, `jsonpath.js`, `urlskip.js`). Files are
   fetched from `https://raw.githubusercontent.com/gorhill/uBlock/<commit>/<path>`, by
   commit, never by branch or tag, over HTTPS, at most 1 MiB each. The set is stored
   only if every file matches; a mismatch refuses the whole set with a message naming
   the file and both hashes, keeps the previous set, and is shown in the settings.
   Stored files are hashed again each time they are read. With no accepted set the
   feature does nothing and the settings say why. The hashes were computed from the
   files downloaded at that commit and checked against the git blob hashes GitHub's
   API gives for the same paths at that commit.

3. **Loader.** `shield::scriptlets::modules` reads the module files as text: a small
   tokenizer (strings, templates, comments, regular expressions, brackets) finds the
   top-level `function`, `async function` and `class` declarations, the
   `registerScriptlet` calls and the top-level `builtinScriptlets.push` calls, and turns
   each registered function into an engine resource, its source untouched. It refuses
   duplicate names, unknown dependencies, names outside `[A-Za-z0-9._-]` and details
   that are not plain literals. Scriptlets registered for the isolated world (22 in
   1.77.4) are left out and counted in a warning; with the lists of 2026-12-06 two
   YouTube rules of Quick fixes name one (`rmnt`, `rpnt`) and do nothing. No uBlock
   Origin code is in the repository; the tests use hand-written modules in the same
   layout.

4. **Arguments and trust.** Every scriptlet resource starts with `function name(`, so
   the engine always uses its JSON escaping, and arguments reach the function as string
   values only (`hostile_arguments_stay_strings` parses the generated call back for
   quotes, backslashes, backticks, `</script>`, line separators and template syntax).
   Scriptlets registered with `requiresTrust` or named `trusted-*` get the `TRUSTED`
   permission bit, which only rules from uBlock Origin's own lists (uBlock filters,
   Quick fixes) carry; the same rule in any other list injects nothing.

5. **Injection.** The browser computes a frame's script from the engine for the frame's
   URL, gated like cosmetic filtering: nothing when blocking is off, the site is
   allowed, or the frame is not an http(s) page. The script is wrapped in a function
   that defines `scriptletGlobals`, so none of its functions or variables reach the
   page's global scope. Renderers of the UI page, DevTools and the browser's own pages
   never ask and are never sent scripts. Delivery:
   - When a frame is about to navigate to a page of its own site (its renderer stays
     the same), the browser sends the script ahead (`shield.scriptlets`). The renderer
     keeps it per browser and site and runs it in the main world when the document's
     script context is created, after the login script and the clipboard guard and
     before any page script.
   - Otherwise, when the tab carries a scriptlet index that is still current (see 6a),
     the renderer finds the frame's scriptlets in it and runs them in the same place,
     before any page script. This covers the documents in a renderer of their own: the
     first page of a site reached from another site or opened in a new tab, and frames
     of another site inside a page.
   - Otherwise the document-start request asks for the scriptlets, and the load-end
     message asks again if that answer was lost; they then run late, after the page's
     first scripts. The next documents of that site in the same renderer (links within
     the site, reloads) get them first again.
   - A renderer is sent only scripts for the site it shows or is navigating to,
     computed from public lists and the user's choices; a frame showing another site,
     or a blank main frame (which may be a page's pop-up), is never told where a
     navigation goes. A late answer carries scriptlets only if the site the renderer
     names is the one the browser shows in that frame, so a compromised renderer cannot
     ask for another site's (cosmetic rule texts, being public, are still answered for
     the address the renderer names, as in ADR 0011).

6. **Updates.** Filter lists, uBlock filters and Quick fixes included, are refreshed
   when older than 24 hours (`MAX_AGE`), checked hourly (`CHECK_INTERVAL`). The
   scriptlet code moves to a newer reviewed release only through a manifest signed with
   the project's Ed25519 key (`package::resources`, the same key format, domain
   separation and strict parsing as marketplace indexes): it lists reviewed uBlock
   Origin commits, newest first, with the SHA-256 of each file, a serial that must not
   go down, and an expiry of at most 180 days. The browser fetches it daily while the
   feature is on, verifies the signature with the key compiled into the browser, keeps
   the last accepted copy against rollback, and downloads the first release from
   uBlock Origin's repository with the hashes it lists. No key is configured yet
   (`MANIFEST_KEY` and `MANIFEST_URL` are `None`): the updater is off, says so in the
   log and in the settings, and only the pinned release is accepted. To turn it on the
   maintainers:
   1. make the key offline with `devkit key new <file>` and keep the file and its
      passphrase off the build machines;
   2. put the public key (64 hex digits, `devkit key show <file>`) in `MANIFEST_KEY`
      and the HTTPS URL of the manifest in `MANIFEST_URL`
      (`crates/app/src/security/shield/scriptlets/mod.rs`), and add that host to
      `docs/privacy.md` and the idle check's catalog;
   3. for each reviewed uBlock Origin release, run `devkit scriptlets add <dir>
      <clean checkout at the commit> --version <v> --commit <sha> --key <file>`,
      which hashes the files the browser downloads, adds the release, raises the serial
      and signs; then publish `scriptlets-manifest.json` and its `.sig` at that URL,
      and sign again before the expiry (default 90 days).
   The pinned release in the browser stays the fallback, and a manifest can only name
   files that its signer reviewed. A manifest authorizes releases only while it is
   current: once it expires (also when the host keeps serving the expired copy, or the
   stored copy is read at a start) only the pinned release is accepted, a release only
   the expired manifest listed is unloaded, and the settings say so; its serial and
   hash still guard against rollback. A clock set before 1970 is reported and accepts
   no manifest. A newer manifest that no longer lists the loaded release unloads it at
   once, before its replacement is downloaded. To revoke a release after signing it,
   a maintainer runs `devkit scriptlets remove <dir> --commit <sha> --key <file>`, which
   drops it, raises the serial and signs again; a manifest keeps at least one release,
   and revoking the pinned release needs a browser release.

6a. **Scriptlet index.** The filter-lists worker builds, whenever the lists or the code
   change, one index for all tabs (`shield::scriptlets::index`): an engine compiled by
   the same function (`lists::compile_catalog`), from the same list texts and with the
   same permission bits as the browser's engine, but from their `+js(` lines only,
   serialized; and the resources those rules name with their dependencies, as text.
   Each scriptlet it carries must match the engine's `^function\s+NAME\s*\(` pattern,
   or no index is built. The whole is deflated (zlib) and put in the `extra_info` of
   every tab and web pop-up created afterwards, with the gate it was handed out under.
   A renderer keeps the compressed bytes (one copy for every browser that has the same
   index) and, for a document nothing was sent ahead for, decodes them and asks the
   engine for the frame's URL, so the result is the browser path's for the same lists.
   - The index is the same for every tab, holds only rules from the user's lists and
     code that passed the hash check, and never depends on the sites a tab visits.
     Interface browsers (UI page, divider, DevTools, the hidden browser of a protected
     container) get none, and a renderer of the UI page ignores one.
   - Per-site choices cannot be in it without telling one site's renderer about
     another site, and `extra_info` cannot change after the browser is created. So the
     browser keeps a gate, a counter raised whenever blocking is turned on or off, a
     site is allowed or has hiding turned off (or back), or scriptlets are turned off.
     A renderer uses an index only if it was handed out under the newest gate it knows:
     the browser sends every frame of every tab and pop-up the new gate when it rises,
     and puts the current gate on each new renderer process's command line, because a
     tab's new renderer gets the tab's old `extra_info`. No index is handed out while
     blocking is off or any site exception exists in the session. A renderer without
     an index therefore learns only that some exception exists, never which.
   - A tab created before the latest change of the gate uses the late path in new
     renderers until it is closed; tabs created after it carry the new index. A list
     update does not raise the gate: a tab keeps the index of the lists of its
     creation, which are public and verified, until it is closed.

7. **Not in this change.** `$redirect` resources: a rule with `$redirect` still blocks
   the request. Scriptlets in the isolated world.

## Consequences

- With the feature on, the scriptlets uBlock Origin's lists name run on those sites,
  YouTube's video ads among them, before the page's first script: on links within a
  site and reloads, and, through the index, on the first page of a site in a new tab
  or after a navigation from another site. They still run late on such a first page in
  a tab created before the gate last rose (blocking or scriptlets turned off and on, a
  site allowed or its hiding turned off), in any tab created while a site exception
  exists, and when a gate message has not yet reached a renderer that starts a
  document (a few milliseconds after the change). Whether this holds on YouTube today
  is UNVERIFIED by any repeatable test: the end-to-end test checks the mechanism with
  fixture scriptlets only. One manual visit on 2026-12-06 is in
  `docs/spikes/youtube-scriptlets.md`.
- The index costs memory in every live tab and time at a document start: one
  compressed copy per tab in the browser process (CEF copies `extra_info` into each
  browser; discarding a tab frees its copy), one per renderer process that holds a
  tab's frames, and, for each document it is used for, decoding it and matching the
  frame's URL, on the renderer's main thread before the page's first script, sites
  without scriptlets included. With the lists of 2026-12-05 and uBlock Origin 1.77.4
  the index is 87,433 bytes compressed; the browser process grew by a median 56 KiB per
  tab (27-90 KiB over three rounds) and each renderer by a median 172 KiB (78-233 KiB);
  decoding and matching took 18-22 ms in a debug build, and the release figure is
  UNVERIFIED (`results/scriptlet-index-2026-12-05`). Those figures predate the loader
  reading `builtinScriptlets.push`: with the lists of 2026-12-06 and those scriptlets
  too, `index::build` makes an index of 91,284 bytes compressed (computed from the
  stored lists, not a run in `results/`), and the memory and time figures were not
  measured again. A renderer could keep the decoded engine to decode once, at a memory
  cost that is not measured. A per-tab cost that grows with the lists is the
  observation that would make us revisit this (a read-only dictionary shared by all
  browsers would need a libcef change).
- Revisit when CEF can deliver a message to a frame before it commits: the index and
  the gate would then not be needed.
- Code from another project runs in the main world of many sites. The hashes make the
  code exactly the reviewed release; they do not make the release harmless, and a
  scriptlet can see and change everything its page can. Reviewing each release before
  it is pinned or signed is therefore the security boundary, and it is a manual step.
- A page can detect that scriptlets ran (their effects, wrapped functions), as it can
  with any content blocker.
- Memory and CPU cost (70 KB of script for a YouTube page with 1.77.4 and the lists of
  2026-12-06, 61 KB before the loader read `builtinScriptlets.push`; a copy kept per
  site in each renderer, at most 32) are UNVERIFIED: not measured in `results/`.
- The scriptlet files are requests the user chose: they go to
  `raw.githubusercontent.com` when the feature is turned on and when a new release is
  accepted, and turning it on adds `ublockorigin.github.io` for the two lists
  (`docs/privacy.md`).
