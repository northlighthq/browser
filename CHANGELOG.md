# Changelog

All notable changes to this project are documented in this file. The format is based on
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

## [Unreleased]

### Added

- Settings, Privacy, "Chromium components": each of Chromium's downloadable
  components is a choice of its own, off by default, with what it does and what it
  tells Google: certificate revocation lists (CRLSet), certificate and Certificate
  Transparency data (PKI metadata), hyphenation dictionaries, and "Play protected
  video (Netflix and similar)" (the Widevine module). The components Chromium would
  otherwise fetch without asking and that have no use in this browser (Private State
  Token key commitments, the password strength data, Chrome's safety tips and others)
  are never fetched. A changed choice applies at
  the next start; the section says so and offers a restart. Widevine needs two: one to
  download the module, one to load it. Needs the browser's own libcef build; with a
  stock libcef the choices are shown but stay off, and the section says why. See
  `docs/adr/0078-optional-chromium-components-and-the-widevine-check.md`.

- Plugins granted the critical permission `omnibox.suggest` get what you type in the
  address bar as you type it, to answer with rows of their own (a calculator, unit
  answers). It is always asked with hold-to-confirm, on a sheet that says the plugin
  sees everything you type there and names the hosts it can send it to, and the plugin
  runs in a host of its own. It never gets input from private tabs or protected
  containers, the address shown when you focus the field (or that address with more
  typed after it), input with a user name and password, or input in another plugin's
  keyword or prefix mode or after a search engine keyword. Its rows appear right below
  the first row, which stays what Enter does with your text; at most two rows per
  plugin and three in all; a row that comes late is added at the end of the list, so
  nothing moves under the pointer or the selection. See
  `docs/adr/0075-live-address-bar-suggestions-from-plugins.md`.
- Plugins can answer address-bar input that starts with a prefix character (`!`, `=`,
  `>`, `#`, `;` or `~`), as with a keyword but with no space needed: `=15% of 240`
  sends `15% of 240` to the plugin that named `=`, with the plugin's name shown in the
  field, its rows in place of the list and Enter choosing its first row. The prefix
  needs the same permission as a keyword, `omnibox.keyword`; a search engine keyword of
  yours that starts with the same character and is followed by a space still goes to
  the engine; never in private tabs or protected containers. When two plugins name the
  same prefix, the one with the lowest id keeps it and the other is told with a notice.
- A plugin's address-bar rows show their own icon when it is a PNG of the plugin's
  package (at most 64 pixels a side and 32 KiB), decoded and re-encoded by the browser;
  other rows show the plugin's own icon from its package (at most 256 pixels a side),
  re-encoded the same way, or a generic plugin symbol when it has none that can be
  shown.
- Security keys and passkeys ask in the browser's own card under the address bar,
  in the browser's theme, instead of Chrome's dialog over the page: choosing a
  security key, passkey or phone, touching the key, entering or setting its PIN,
  choosing an account, and the QR code for a phone. The card names the site the
  request is for. Needs the browser's own libcef build.
- New tab page with widgets. A new tab shows a board of widgets on a grid: clock,
  search (which searches exactly as the address bar does), favourites, recent and
  recently closed tabs, workspaces, notes, a to-do list, blocked requests and sleeping
  tabs, and plugins' widgets. **Customize** enters edit mode: drag widgets to move or
  resize them, or use the keyboard (arrows move, Shift and the arrows resize, Delete
  removes); presets Classic, Minimal, Focus and Dashboard; density and alignment. The
  background can be the theme's colour, a gradient from the theme, a slow animated
  background (still when the tab is hidden, under reduced motion and by default on
  battery), the photo, or an image of your own with blur and dim. Each workspace can
  have a page of its own. Notes and to-do lists stay on this device, unencrypted, and
  are never synced. Private tabs show only the clock and search. Nothing on the page
  is fetched from the internet. Settings › Appearance › New tab page. See
  `docs/new-tab-page.md`.
- "Search", a built-in search engine: DuckDuckGo's own results page
  (`html.duckduckgo.com`) in the browser's look. The address bar shows DuckDuckGo's
  real address. A skeleton of the results covers the page the moment a search starts,
  and the page takes its place when it is ready; the page gets the theme's colours
  and font, a results column that
  rises into place one result after another, a highlight that the arrow keys (or j
  and k) move and Enter opens, `/` for the search field, and a fade when DuckDuckGo's
  own buttons leave for the next page. Results link straight to their sites
  (DuckDuckGo's "Redirect" setting is off). The look is added in a world of its own
  that the page's scripts cannot reach, and nothing is read out of the page. When
  DuckDuckGo's page changes in a way the look does not know, the page keeps
  DuckDuckGo's own look. Reduced motion turns the animations off. Not the default
  engine yet. See `docs/adr/0070-search-skin-and-sources.md`.
- Search's sources card, beside the results: what Wikipedia, Wikidata, Stack
  Overflow, GitHub and Hacker News have on the same query, three items each, filling
  in as each answers, with each source's credit (Stack Overflow's items name their
  author and licence). Each search from the address bar with Search sends the query
  to `<language>.wikipedia.org`, `www.wikidata.org`, `api.stackexchange.com`,
  `api.github.com` and `hn.algolia.com`, once, without cookies or a referrer; nothing
  is sent before the search, for DuckDuckGo's next page or from private tabs, which
  show no card. A source that cannot answer says why (GitHub allows ten searches a
  minute without an account). The card shows only with Search's results and hides in
  split view and fullscreen.
- A bookmark card, rising in the sidebar: Ctrl+D bookmarks the shown page and opens it,
  and the edit button of a bookmark or folder row opens it for that item. A bookmark
  gets its name, folder, colour, icon (one of 24, or the site's), tags, note, a tile
  above the folders and the workspace it shows in; a folder its name, colour, icon and
  workspace, and a tag or site that makes an empty folder a smart folder. Nothing
  changes until Save; Remove removes the item (ADR 0069).
- Bookmark files: Settings, Import can import an HTML bookmark file, as every browser
  exports, into a new folder at the end of the bookmarks, and export the bookmarks as
  one. An imported file is read as data, never shown as a page: only web addresses are
  kept, at most 2000 bookmarks and 500 folders from a file of at most 8 MB, and a
  message says how many were imported and what was left out (ADR 0069).
- Bookmarks in the sidebar, under the pinned tabs: favourite bookmarks as tiles, then
  the folders as a tree. Drag a tab onto a folder to bookmark it there, drag bookmarks
  and folders to move them (a closed folder opens while a drag rests on it), click a
  folder to fold it (it stays so), double-click it or press F2 to rename it, and open
  a folder as a tab group with the button on its row. Smart folders list the
  bookmarks with a tag or of a site. Bookmarks and folders kept for a workspace show
  only in it. The compact sidebar keeps the favourite tiles (ADR 0069).
- Sync carries bookmark folders and what each bookmark is filed with (folder, place,
  colour, icon, tags, note, favourite, workspace), merged field by field, so a bookmark
  moved on one device and renamed on another keeps both changes. Which folders are
  closed and the read-later list stay on each device. Builds before this one keep
  syncing the bookmarks they know and leave folders alone (ADR 0069).
- A testers' guide (`docs/testing-guide.md`): installing each format, backing up the
  profile, what to test first, the known issues, how updates work and how to report.
  New issue forms for crashes (with how to get `coredumpctl info` and what never to
  paste) and ideas; the bug report form asks how the browser was installed.
- `packaging/release.sh` prepares a release from the built packages without
  publishing it: it signs the release list (reusing the delegation to the release key
  while it is valid), embeds it in the AppImage, names the files for GitHub, writes the
  GitHub release's files with `SHA256SUMS` and the update site's
  `<channel>/x86_64/manifest.json` and `.sig`, and prints the commands that publish
  them.
- Downgrade guard. Each profile records the format generation of the newest build
  that used it, and an older build refuses to open it instead of setting its settings
  aside or replacing them with defaults: it prints "this profile was used by a newer
  version of the browser (…); this version would lose its data, so it did not open
  it", with both generations, exits, and changes nothing in the profile; started from
  a menu, it also shows a desktop notification. Profiles from earlier builds have no
  record yet and open as before. Builds from before this change do not know the
  record. See `docs/adr/0066-profile-format-generation.md`.
- Diagnostics report for bug reports: Settings › Advanced › Diagnostics shows a
  plain-text report and copies exactly what it shows. It names the version, the commit
  it was built from, the CEF version, which libcef patches are present and how the
  browser was installed; the kernel, distribution, session type, desktop and
  compositor, GPU vendors; cgroup v2, the browser's own systemd scope, swap and zram,
  zswap, the sandbox, and whether a TPM device and libfido2 are present (yes or no
  only); safe mode and whether the last run closed properly; and the number of
  plugins, with their ids only when "Include plugin ids" is ticked. It holds no
  profile path, page address, history, account, sync identifier or key.
- Links from other programs. When a mail client, a chat or another program opens a
  link, whether the browser runs or is started by it, the browser asks first by
  default: a card names the site, shows the whole address on request, and offers Open
  and Don't open ("Don't open" has the keyboard). The tab opens marked "Opened by
  another program" (its row, tooltip and lock card say so) in the collapsed group "From
  other apps", in the default session. Settings, General, Tabs & memory: "Links from
  other programs" (Ask before opening, Open, Refuse) and at most how many a minute (10
  unless changed); links past that, more than 5 at once, and anything but http and
  https addresses without a user name or password are refused, and a notice counts
  them. Switches of such a start are ignored. On Linux, an .html or .htm file opened
  from a file manager opens too, always after a question that shows its whole path
  (also with Open); a file inside the browser's profile, or a link leading into it, is
  refused. A link that starts the browser opens after the question in place of the
  blank first tab, which stays only if the link is declined or refused, or if the
  user already used that tab.
- A plugin with many settings can spread them over pages grouped under categories
  (`categories` in its settings schema, with each setting naming its `page`). Its entry
  in the settings opens like the browser's own sections: an Overview page with its
  state and permissions, then each category as a heading over its pages. A plugin
  without categories keeps one page.
- Each container can have a download folder of its own, chosen in Settings, Privacy &
  security, Containers: downloads, saved pages and PDFs from its tabs go there. By
  default a container uses the browser's download folder; private tabs always do. A
  protected container's settings say that its downloaded files are ordinary files, not
  encrypted.
- A plugin can ask to work in private tabs (the `tabs.private` permission). It is off
  until you allow it by holding to confirm, on the install card or in the plugin's
  settings, where you can take it back at any time. Allowed, the plugin treats
  private tabs as your other tabs within its other permissions: it is told of them,
  can act on them, and its scripts, styles, filter lists, rules, menu entries and
  shortcuts work there; the lock card lists it there without "Pause on this site",
  which would keep the site in your settings. The confirmation says that what it
  learns in private tabs can outlast them. Taken back, it hears nothing more of
  private tabs at once, and its scripts and rules stop from the next page.
- A plugin can ask to work in protected containers (the `containers.protected`
  permission). It is off until you allow it by holding to confirm, on the install card
  or in the plugin's settings, and even then the plugin sees no protected container
  until you turn one on for it: under "Plugins that see it" in the container's
  settings (Privacy & security, Containers), or under "Protected containers it sees"
  in the plugin's. In a container you turned on, the plugin works as in your other
  tabs within its other permissions, its downloads included; the lock card lists it
  there without "Pause on this site", and nothing typed there reaches its address-bar
  keyword. The confirmation says that what it learns there can outlast the
  container's lock. Turning a container off, taking the permission back or deleting
  the container hides it from the plugin at once; taking the permission back also
  turns every container off for it.
- Plugins that change pages can be paused on a site. A mark next to the address shows
  when plugins change the page in the tab (their scripts or styles apply, or their
  lists or rules acted on its requests); it opens the lock card, whose "Plugins on
  this page" says what each did and offers "Pause on this site". A paused plugin's
  lists, rules, styles and scripts do nothing on that site from the page's next load,
  including in frames of other sites inside its pages, and it stays listed there with
  "Resume". Pauses are kept until resumed and are not synced.
- Plugins can draw the new tab page. A plugin that declares it shows its page in new
  tabs once you accept it, on installing or in its settings category ("Parts of the
  browser it draws"), and only one plugin draws it at a time. Plugins' widgets can also
  be placed in the new tab page's grid from "Arrange widgets", each tile naming its
  plugin. Both are written by the browser as plain content, with no script of the
  plugin's; private tabs always show the browser's own page. While the plugin is off,
  has failed, has not drawn its page within 5 seconds or drew something the page
  cannot show, new tabs show the browser's page with a line saying why.
- Settings say which value is the default: a list of choices marks its default option,
  and an item changed from its default names it ("Default: Off"). "Reset to default" in
  an item's menu puts any setting back, including plugins' settings.
- Sync, end-to-end encrypted, through storage you connect: a folder on this computer
  (carried to your other computers by Syncthing, a cloud client or a share) or a WebDAV
  server such as Nextcloud or ownCloud, with an app password. Settings, Sync turns it on
  and shows a recovery code once, which another computer joins with; bookmarks,
  settings, themes and shortcuts each have a switch. The storage only ever gets files
  encrypted with a key of your own, padded to fixed sizes under random names; a file
  that was changed or taken back to an older state is reported in Settings, Sync and
  in the window and not applied, and an old file shown again is ignored. Nothing is sent until sync is turned on, and nothing syncs
  while its keyring is locked. Sync can be stopped on one computer, or stopped with the
  synced data deleted. Removing a single computer from sync is not available yet
  (`docs/sync.md`).
- Finished downloads can be dragged out of the downloads sheet: the row carries the
  file itself, for a file manager, a chat or a page that takes dropped files. The
  dragged image shows the file's symbol and name.
- When a page asks for files, a menu next to its button offers a file from your
  computer (the system's file chooser), from a link (https only, up to 100 MB, sent
  without your cookies) or from your last downloads of the same session. Settings,
  General, Downloads switches back to opening the system's file chooser at once.
  Saving files and choosing folders still use the system's chooser.
- While sync is unlocked, the upload menu also offers your own files on the storage sync
  is connected to ("From <server or folder>…"): a file browser over the folder you
  connected, with folders first and only the files the page accepts, usable with the
  keyboard. The chosen file is copied for that tab only (up to 100 MB; in memory for a
  private tab) and nothing is uploaded; sync's own encrypted folder is never shown.
- Sync can list your other computers' open tabs: with "Open tabs" on in Settings, Sync
  (off by default), History shows "On other devices", each computer's tabs under its
  workspaces, and a click opens one here. Only ordinary tabs of web pages are sent:
  never private tabs, container tabs or tabs of private groups. Your other computers'
  tabs are only listed, never added to your windows; turning the switch off, or
  stopping sync while it is unlocked, removes this computer's tabs from the others'
  lists.
- F6 and Shift+F6 move the keyboard focus between the parts of the window: the address
  bar, the tab list, an open sheet, the find bar, docked developer tools and the page.
  From a page, F6 still reaches the address bar first. Alt+D focuses the address bar,
  as Ctrl+L does. A shortcut a user already gave F6 keeps it.
- The tab list works with the keyboard: Up, Down, Home and End move between pinned
  tabs, tabs and folder rows, Enter shows the tab and gives its page the focus, Space
  shows it and stays in the list, and Shift+F10 or the menu key opens the focused
  tab's menu. The list is a single stop for Tab: the shown tab.
- Caret browsing: F7 shows a caret in the text of pages that the arrow keys move, and
  Shift with them selects. As in Chromium, F7 asks before turning it on until told not
  to; Settings › Shortcuts has both switches. It applies to private and container tabs
  too, and stays on between runs.
- Escape gives the page the keyboard focus back from the tab list, the find bar (which
  it closes) and the address bar once nothing is left to undo there.
- Link hints: Ctrl+Shift+Space puts a short letter label on every link, button and
  field in view, in the page and in the sidebar and top bar; typing a label clicks
  its target or focuses its field, and typing it with Shift opens a link in a new tab.
  Backspace takes a letter back, Escape or a click takes the labels away. Labels use
  the theme's accent, follow reduced motion and are announced to screen readers. A
  second action, without a default shortcut, always opens links in a new tab. Pages
  cannot see or change the labels, which leave nothing behind in the page.
- Vim mode, off by default (Settings › Shortcuts): j and k scroll a line, d and u half
  a page, gg and G to the top and bottom, H and L go back and forward, J and K show
  the previous and next tab, f and F show link hints, / finds, x closes the tab, o
  focuses the address bar and t opens a tab. Keys never act while typing in a field,
  while a page is fullscreen, or when the page handles the key itself; i passes every
  key to the page until Escape. Each key can be changed or removed in the settings.
- A High contrast theme, in dark and light: pure black or white grounds, text at 7:1,
  strong borders and a bright focus ring, with no translucency. While the system asks
  for more contrast or forces its colours, the browser draws with it in place of the
  chosen theme, which stays chosen; Settings › Appearance can turn that off.
- Sites in the settings: every site that keeps cookies, storage or remembered
  permissions, searchable and sortable by name, size or last use, for your profile and
  each container apart (a protected container only while it is unlocked; private tabs
  are never listed). A site's detail lists its cookies by name, domain, path, expiry and
  flags (never their values), its storage per kind and its permissions per address,
  each set to Ask, Allow or Block. You can delete one cookie, a site's data, a site's
  data and permissions, or every site's data; when the site is open, the page offers to
  reload it. The lock card's "Site settings" and Privacy's "Manage sites" open it.
  Local storage is cleared but its size is not shown, which Chromium does not report.
- Permissions can be blocked for every site (camera, microphone, screen sharing,
  notifications, clipboard, automatic downloads and others): sites are then denied
  without being asked, except those you allowed yourself. A default never allows
  anything.
- Plugins' context menu entries: an entry a plugin's manifest declares appears in the
  page, link, image, selection, tab and other menus it names, after the browser's own
  entries in a section of its own (more than two entries of one plugin go into a
  submenu named after it). Choosing it runs the plugin's command with only the page
  data the entry declared it receives, such as the link's address or the selected
  text, which the install card lists per entry. Private tabs' menus never show plugin
  entries.
- Plugins can offer filter lists and request rules. A filter list blocks requests and
  hides page elements on every site; each is off until you turn it on in the plugin's
  settings, and lists may not run scripts in pages or rewrite them. Request rules
  block, upgrade or redirect requests and change some request headers on the sites the
  install card lists; you can switch each rule file off. Neither applies in private
  tabs, on sites where you allowed ads, or once you revoke the plugin's permission.
- Plugins can restyle pages: a plugin allowed to change how pages look adds its own
  style sheets (colours, fonts, sizes, hiding elements) to the pages its install card
  lists. The sheets cannot load anything, insert text or read what you type, and never
  apply in private tabs.
- Plugins can run their own scripts on the pages their install card lists, each
  plugin's in a world of its own that the page cannot see into; the scripts talk to the
  plugin only through the browser. Scripts that would run on every site are asked for
  with a hold to confirm. They never run in private tabs or protected containers, and
  revoking the permission stops them from the next page. Where a plugin's script runs,
  the login dropdown says that it can read what is filled, and a login fills only when
  chosen a second time. Scripts a plugin runs inside the pages' own code need a
  permission of their own, always asked for with a hold to confirm.
- Plugins allowed to switch themes can switch the browser to one of their own themes,
  at most 10 times a minute; never to a built-in theme or another plugin's. Themes of
  plugins loaded from a folder for development now appear in the theme gallery.
- Shortcuts that plugins suggest for their commands are listed in each plugin's
  settings, off until you turn them on. A shortcut the browser or you already use, or
  one kept for the browser, cannot be turned on and says why. A plugin that later
  suggests a different key is asked about again, and plugin shortcuts do nothing while
  a private tab is shown.
- Plugins that see tabs are told which tab a new tab was opened from as a link, after
  the browser placed it, so they can move it elsewhere; never when either tab is
  private.
- Plugins allowed to read downloads can list this session's downloads: file names,
  sizes, progress and the site each came from, never where the file is saved, and
  never downloads from private tabs.
- Plugins can have an address-bar keyword. Type the keyword and a space and the address
  bar shows the plugin's name: what you type after it goes to that plugin alone, and
  its suggestions, marked with its name, replace the usual list. Enter chooses the
  plugin's first suggestion; the text is never searched or opened. Your own search
  engines' keywords win over plugins'. Nothing typed in a private tab, or without the
  keyword, ever reaches a plugin.
- Links opened from a tab go into its group, and a tab in no group forms a new group
  with its link, named after the tab's site; it can be renamed like any group.
  Settings › General › Tabs offers "In a group with it" (the default), "Next to it"
  and "At the end". Links from a pinned tab open first after the pinned tabs, in no
  group; links from a private tab stay in its private session, and a group they form
  is a private group of that session. Links opened one after another keep their order.
- Ctrl+click and middle click on a link open it in a new tab in the background, and
  Shift+click in a new tab shown at once; they used to load the link in the same tab.
  A page's script cannot open such tabs: they need a real click.
- Group menus can move a group to another workspace or to a new window, and a group
  whose tabs all move to another window together arrives there as a group. "New
  group" in a tab's menu opens the new group's name for typing.
- Shortcuts (no chord by default) to put the shown tab in a new group, collapse or
  expand its group, and open a new tab in its group.
- Tab search: Ctrl+Shift+A, or "Search tabs" in the sidebar's menu, opens a sheet that
  finds open tabs in every workspace by title or address; Enter or a click shows the
  tab, switching to its workspace.
- F11 makes the window fill the screen, or gives it back its size; the sidebar stays.
  Pressed while a page has the window, it gives the window back, like Escape.
- Ctrl+S saves the page and Ctrl+D bookmarks it, or removes its bookmark. A page that
  handles either key itself, as web editors do with Ctrl+S, keeps it.
- "Save page" in a page's context menu saves the page, with its images and styles, as
  one MHTML file in the download folder, where it shows in the downloads sheet.
- "Copy image" in an image's context menu puts the image on the clipboard, from pages
  served over HTTPS; a copy that fails says why in the sidebar.
- Downloads can be paused and resumed from the downloads sheet; a download the
  connection interrupted shows as interrupted and can be resumed too.
- F3 and Ctrl+G show the next match of the find bar, Shift+F3 and Ctrl+Shift+G the
  previous one; with the find bar closed they open it. Escape stops a page that is
  still loading, and the page still gets the key.
- The shortcuts of other browsers: Ctrl+1 to Ctrl+8 show the tab at that place in the
  sidebar and Ctrl+9 the last one, Ctrl+Page Down and Ctrl+Page Up the next and
  previous tab, Ctrl+J the downloads, Alt+Home the home page and F6 the address bar.
  Settings › Shortcuts lists them and lets them be changed; shortcuts a user already
  set keep their chords.
- A history sheet, opened from a button beside the home button, the profile menu or
  Ctrl+H: this session's pages by day with the time of the last visit, a search, and
  removing one page or all of them. History is still kept in memory only and ends
  when the browser closes.
- A line between the pinned tabs and the others, with "Clear", which closes the
  workspace's unpinned tabs. A notice in the sidebar offers Undo for a few seconds,
  which reopens them in their order; private tabs cannot be reopened. When no pinned
  tab is left, a new tab takes their place. The first-run flow's Look step also offers
  the new tab button's place, above the tabs or after them.
- Linux packages can be built from a release: a `.deb` (Debian 13, Ubuntu 24.04 and
  later), an `.rpm` (Fedora), an AUR `-bin` package and a tarball, all installing the
  browser with the project's patched libcef into `/opt/northlight-browser`, owned by
  root, with Chromium's setuid sandbox, a menu entry and icons (`packaging/`). None are
  published yet.
- An AppImage of the same files, which is both an installer and a portable copy. Started,
  it offers to install the browser ("Install Northlight Browser"), with a choice of how
  updates are installed: silently by a daily system task (the default), when you click
  "Update now", or not at all (notify only); "Run without installing" keeps using the
  file, with a profile of its own. Installing asks for the administrator's password and
  checks the file's signature with the key it carries. Where the system gives programs
  no sandbox without root (Ubuntu 24.04 and later), the AppImage cannot run without
  installing: it says why and asks to install itself, and `--portable` stops with the
  reason. The offer waits in the notice tray. Once installed, Settings › Privacy, next
  to the update check, shows the installed version, the update mode (changing it asks
  for the password), the updater's last check, "Check now", "Update now" and
  "Uninstall"; the update notice offers "Update now" too, and a step that fails also
  leaves a message in the tray. A newer version installed while the browser runs asks
  for a restart there, which can be put off until the next start. Copies installed by a
  package manager say in Settings how they are updated.
- Scriptlets, off by default: Settings › Privacy and the first-run flow's last step offer
  to download uBlock Origin's scriptlets (code by the uBlock Origin authors under the
  GPL version 3) from its repository on GitHub, and then run the ones uBlock Origin's
  lists name in those sites' pages, for example to remove the ads in YouTube's videos.
  Turning them on also turns on the uBlock filters and Quick fixes lists; turning them
  off deletes the downloaded code. They run before the page's own scripts, also on the
  first page of a site opened in a new tab or reached from another site. That first page
  gets them later, once it has started, in tabs opened while a site is allowed ads or
  has hiding turned off, and in tabs opened before blocking or scriptlets were last
  turned off or a site's exception last changed. Scriptlets that need an isolated world,
  and `$redirect` rules' surrogates, are not supported.
- "uBlock filters – Quick fixes" in the filter lists, off by default.
- `devkit scriptlets add` signs the manifest of reviewed uBlock Origin releases that the
  browser will accept scriptlet updates from once the project configures a key, and
  `devkit scriptlets remove` takes a release out of it again and signs the rest.
- Update check, on by default once the project publishes its release manifest (no
  request is made before that, nor in a developer build): once a day the browser
  fetches the signed list of releases and, when a newer one exists, shows a notice in
  the sidebar with how to update this copy (with the system's updater for a package,
  by downloading the new AppImage for an AppImage). An update that fixes a security
  problem in this copy is shown after every check and at every start, and when no
  current list could be had for 14 days the browser says so once. Settings › Privacy,
  "Check for updates", turns it off and shows this copy's version and what the last
  check found. Nothing is downloaded or installed by the browser.
- `devkit release delegate`, `devkit release add` and `devkit release sign` write and
  sign the manifest of the browser's releases, one per architecture, from the built
  files (their sizes and SHA-256 are computed): an offline root key delegates to an
  online release key for up to 400 days, and a delegation to a new key revokes the old
  one; a manifest is valid for up to 14 days (7 by default).
- SponsorBlock on YouTube, off by default (Settings, SponsorBlock). While it is on, the
  segments the SponsorBlock community marked are drawn on the player's progress bar in
  one colour per category, and each category can be skipped, offered with a Skip button
  in the player while it plays, only drawn, or ignored. Sponsors are skipped by default,
  with a notice in the player that offers Undo; self-promotion and interaction reminders
  get a Skip button; Enter presses the notice's button. Segments marked as mute are muted
  and the sound comes back after them; the highlight is offered (or jumped to) when a
  video starts, and a video that is sponsored as a whole gets a label. A minimum
  duration and a local time-saved count (two numbers) are in the settings. Each new
  video is looked up at sponsor.ajay.app with only 5 characters of a hash of its id,
  without cookies or the page's address. Answers are kept in memory for each session
  apart (private tabs and each container their own, gone when the session ends), and at
  most two lookups run at once. The segment data is SponsorBlock's, under CC BY-NC-SA
  4.0. Shorts, live streams and players embedded in other sites are not covered.
- More than one window. Ctrl+N, "New window" in the sidebar's and the new tab row's
  menus, opens a window with its own sidebar, tabs and layout. Each window shows one
  workspace of its own; workspaces, groups and containers are shared by all windows.
  Closing a window closes its tabs; closing the last one quits as before. A saved
  shortcut that already gave Ctrl+N to another action keeps it, and "New window" then
  has no shortcut until one is set in Settings, Shortcuts.
- "Quit" in the profile menu closes every window at once and keeps the tabs of all of
  them for the next start; closing windows one by one keeps only the last one's. It
  has no shortcut by default (one can be set in Settings, Shortcuts).
- Tabs move between windows and keep their pages (nothing reloads): "Move to new
  window" in a tab's menu (or for the selected tabs), dragging tabs out of the window,
  which opens a new window where they are let go, and dragging them onto another
  window's sidebar, which shows where they will land as within a window. A window
  keeps at least one tab of its own when tabs are dragged out. Tabs dropped on another
  application give it their addresses (only tabs of the default session) and also
  move to a new window. Tabs of a private group arrive in another window in a private
  group of the same session, whose header shows that they still share it. On Wayland,
  where the window cannot tell where the pointer is on the screen, dragging out is
  untested.
- Restored sessions bring back every window, with its place on the screen, the
  workspace it showed and the tab it showed; sessions saved by earlier versions come
  back in one window as before.

- A first-run flow on a new profile, on the new tab page's photo blurred: a short
  welcome with the word written out by hand, then one screen each for
  setting up saved passwords (with its recovery code; "Not now" postpones it), so that
  passwords imported next are saved at once, importing from another browser, the
  theme and layout with the window drawn in the choice at once, which tabs come back
  at start, and a read-only summary of what is blocked by default. "Skip" ends it at
  any step, and every step is also in Settings. It is shown once: finishing or
  skipping it records that in the settings (quitting during it shows it again at the
  next start), and existing profiles never see it. Nothing is reported about it.
- The window no longer shows an empty sidebar, a white page and the page jumping down
  while the interface loads at startup. It shows the theme's background until the
  interface has drawn, then fades the interface in. When that takes longer than a
  moment, a small ring with a dot in the accent colour fades in at the centre and
  breathes slowly. When the system asks for reduced motion, the ring is still and the
  interface appears at once. On X11 the window can still show the desktop toolkit's
  window colour for its first few frames.
- Tabs come back after a restart or a crash. The open tabs, with their workspaces,
  groups and pinned state, are saved encrypted to the saved passwords' keyring, also
  while it is locked; at the next start the browser offers them ("Restore tabs"), and
  restoring asks for an unlock. Restored tabs stay asleep until shown, except the one
  that was shown. Private tabs and protected containers' tabs are never saved, and back
  and forward history is not kept. Without saved passwords set up nothing is saved,
  and Settings › Startup says why; there, restoring can also be limited to after a
  crash, or turned off, which removes what was saved. The offer says when the browser
  did not close properly last time.
- Safe mode after failed starts: when the browser ends three times within 15 minutes
  before it has run for three minutes, it starts in safe mode (plugins do not replace
  parts of the interface, themes do not arrange the window), says so in the window and
  on the terminal, and offers "Start normally next time". It starts normally again once
  it has closed properly.
- A damaged settings file no longer resets the browser to its defaults. At every start
  the browser keeps a snapshot of its settings, remembered site permissions and plugin
  records when they changed (the five newest, and ones a day to a month old), and a
  file that cannot be read at start is replaced by its newest readable snapshot. The
  window and Settings › Backups say what was restored and from when; the damaged file is
  kept in the profile's `backups/broken/` folder. Keyrings and saved logins are not
  snapshotted.
- Settings › Backups exports the profile's state into one file in the download folder:
  settings, bookmarks, workspaces and containers, site permissions, installed plugins,
  keyrings, saved logins and protected containers, protected by a generated recovery
  code (shown once) or a passphrase of at least 12 characters. Saved logins and
  protected containers stay sealed with their own keyrings inside it. Importing a backup
  checks the whole file first, shows what it holds and what it will replace, and puts
  it in place at the next start; what it replaced is kept in `backups/replaced/`. A
  wrong passphrase, a changed or truncated file, or a backup from a newer version is
  refused without changing anything.
- Selecting several tabs: Ctrl+click adds a tab to the selection or takes it out (the
  first one also selects the tab on screen), Shift+click selects the tabs shown from
  the last one clicked to the clicked one, pinned tiles included and tabs hidden in a
  collapsed group left out. Escape, a plain click or clicking elsewhere ends it. The
  menu of a selected tab acts on all of them: pin or unpin, mute, keep active or let
  sleep, show two of them side by side, put them in a new group (pinned tabs and tabs
  of another private session stay out), move them to another workspace, or close them;
  Ctrl+W closes the selection and shows the nearest tab left. Dragging a selected tab
  carries the whole selection, to a place in the list, into a group, onto the pinned
  tiles or to another workspace, and the tabs land in the order they were picked.
- Picking up tabs during a drag: with Ctrl held, every tab the pointer passes joins the
  dragged stack (its row flies into the stack), and a count below the dragged tab says
  how many tabs it carries.
- With a libcef built with the browser's pop-up patch (ADR 0040), a pop-up a page
  opened without a click no longer disappears silently: the tab says it was blocked and
  where it was going, and offers Open (in a new tab) or Keep blocked. Remembering the
  answer allows or blocks the site's pop-ups from then on; the lock card lists and
  forgets it like other permissions. Allowing a site's pop-ups also lets its frames
  navigate the page without a click, as in Chrome. With a stock libcef, or the libcef
  of the 0.1.0-alpha.1 packages (whose first version of the patch ended the browser at
  the first such pop-up, so the browser does not use it), pop-ups stay blocked without
  a notice.
- Linux: Settings › Import brings bookmarks, saved passwords, the tabs of the last
  session, cookies and the search engine and download folder from Chrome, Chromium,
  Brave, Edge, Vivaldi, Opera, Firefox, LibreWolf, Zen or Floorp on the same computer.
  You choose the profile and what to import, see which of its files will be read, and
  none of your data is read before you start; the other browser must be closed.
  Passwords are saved encrypted in Passwords & keys (the ones you already saved are
  kept), tabs open unloaded in a new workspace that is kept, with its tabs, across
  restarts like any other, and cookies, off by default, go into your default session.
  Afterwards the browser offers to remove the imported passwords and the cookies from
  the other browser, where other programs can read them easily. The offer says when
  that browser's settings show sync turned on or an account signed in, since sync may
  bring back what is removed, and that removing cookies removes all of that profile's
  cookies, not only the imported ones, signing you out of every site there.
  Bookmark folders are not kept; KWallet and the newest Chromium keyring format are not
  supported yet.
- Linux: file choosers work. `<input type=file>` (one file, several files or a folder),
  `showOpenFilePicker` and `showSaveFilePicker` open the
  desktop's own dialog through the XDG desktop portal, in tabs and pop-up windows, with
  the page's accepted file types as filters and its suggested name when saving. The page
  gets only the files picked there. Without xdg-desktop-portal and a file chooser
  backend the chooser is cancelled and the browser says what is missing.
- "View page source" in a page's context menu opens the source of a web or file page in
  a new tab of the same private tab or container.
- Ctrl+Shift+R, Shift+F5 and Ctrl+F5 reload the page without the cache, fetching the
  page and everything it loads again; "Reload without the cache" can be bound to other
  keys in Settings, Shortcuts.
- A tab whose page crashed, or whose process the system stopped to free memory, shows
  a page that says so with a Reload link, instead of the dead page's last picture, which
  looked alive and took no input. A tab in the background shows it when it is next
  shown.
- Settings › Chromium offers a few of Chromium's own options, each checked on this
  version: instant back and forward, a spare page process, JavaScript optimizers,
  overlay scrollbars and the Web Neural Network API. Each says what it costs, and the
  two that undo the browser's memory tuning say so; features apply at the next start
  and the category counts the changes waiting for it, the JavaScript setting applies at
  once in every session. Below them, everything that cannot be changed (the sandbox,
  site isolation, debugging and certificate switches, Google services, the browser's
  own tuning) is listed with the reason. Starting with `--safe-mode` also starts
  Chromium without the features chosen there, so a choice that keeps the browser from
  starting can be undone.
- The PDF viewer takes the theme's colours: its toolbar, side panel, menus, dialogs and
  annotation tools follow the chosen theme (in its dark variant, also when the browser
  is light, since the viewer draws the space around the pages dark), and change with
  it while a PDF is open. A PDF embedded in a page keeps Chromium's look.
- Printing works by saving a PDF: `Ctrl+P`, Print… in the page menu, a page's own print
  button and the PDF viewer's print button ask first, then save the page (every page of
  a PDF) in the download folder and list it with the downloads. Printing to a printer
  is not supported yet, and the question says so; before, printing did nothing.
- Pages can go full screen: a video's full-screen button, a slide deck or the PDF
  viewer's Present fill the screen, with the sidebar, top bar and developer tools
  hidden. For a few seconds the browser names the site and says that Esc leaves; Esc
  always does, and so do a question from the page, another tab or the settings.
  Before, the page only believed it was full screen and stayed in its place.
- Ctrl+Shift+S compacts and widens the sidebar, which glides between its widths with a
  small bounce at the end, whichever way it is changed. The shortcut can be changed in Settings › Shortcuts.
- The compact sidebar peeks: resting the pointer on it shows it wide over the page,
  which keeps its place and size, until the pointer leaves it.
- "Address colours" in Settings › Appearance turns off the tints the address bar gives
  the site, path and query while the pointer is over it; they stay on by default.
- Bookmarks keep their site's logo, so the new tab page shows it even when the site
  is not open; visiting a bookmarked page keeps the logo current.
- "New tab button" in Appearance settings puts the sidebar's New tab row above the
  tabs, always in the same place, or after the last tab.
- Linux: Settings › Plugins installs a plugin from a signed package file. Before
  anything is installed, a card shows what the plugin may do, grouped by how much it
  reveals, with the riskiest highlighted, which parts of the interface it replaces, the
  events it listens to and the publisher key; a package that only holds themes says it
  cannot run code or read anything. Settings › Plugins lists each installed plugin with
  its state, Roll back and Uninstall, which deletes its data; a plugin with logic also
  has its own settings category, where its permissions and event switches are (each
  can be turned off at once, and what it was allowed is kept) and how much it read
  this session. The category stays while the plugin is turned off or disabled, so
  its permissions and switches can still be changed there; a disabled plugin's
  permissions can only be taken away, and its own settings change only while it is
  on. Installed plugins' widgets can be placed like those of a plugin loaded for
  development. Allowing access to saved passwords asks to hold a button for two seconds or to
  type the plugin's name, and is kept only in the Passwords keyring. Updates must be
  signed by the same publisher key, or one it handed over to, and anything new they ask
  for is asked again. A plugin whose files were changed by another program is disabled
  at the next start with the reason; when the Passwords keyring is unlocked, plugins
  added or changed outside the browser are turned off and named.
- Linux: Settings › Plugins › Marketplaces lists plugin marketplaces: Git repositories
  whose list of plugins is signed by the marketplace's key. A marketplace is added with
  its address (a GitHub repository's page works) and its key fingerprint, and is
  refused if the list is not signed by that key, is older than one seen before, or has
  expired. Browse shows its plugins and which are installed or have a newer version;
  Install downloads the package, which must be exactly the one listed and signed by the
  listed publisher, and shows the usual install card, which says when the plugin comes
  from a third-party marketplace and that the browser's maintainers have not reviewed
  it. A marketplace is fetched only when it is added, opened or installed from, never
  at start-up or in the background. The official marketplace is listed but not yet
  available.
- For marketplace maintainers: `devkit marketplace init`, `add`, `sign` and `check`
  create a marketplace repository, list a signed package in it (newer versions only,
  from the same publisher key), sign its list again before it expires, and check a
  checkout the way the browser will.
- For plugin authors: `devkit new` writes a plugin project from a template (a JSX
  widget, or Rust compiled to WebAssembly), `devkit build` builds it into a directory
  ready to pack, and `devkit check` checks that directory and lists what only the
  browser can check at install. The JavaScript SDK bundles a plugin's logic module in
  the same build and has a test harness that runs that logic in Node. `devkit build`
  writes widgets into the directory the manifest names for them, so the demo plugin
  in `examples/plugins/demo-counter` builds, packs and installs with it.
- Linux, for plugin developers: `--load-plugin=<dir>` loads a plugin with logic from a
  directory on a throwaway profile (it is refused on the real profile; at most eight
  directories). The plugin runs in a sandboxed plugin host, alone in a host of its own
  when it lists a sensitive capability; it is granted nothing until the UI page's
  `plugin_grant` command grants a capability its manifest lists, and receives the events
  it subscribed to with only the fields its grants allow (`plugin_grant` refuses
  installed plugins, whose grants change only by the user's consent). It is loaded
  when an event marked as waking it arrives and unloaded after 30 seconds without
  activity; its log lines are printed to the browser's standard error. A plugin host
  that hangs, crashes or breaks the protocol is stopped without affecting the others.
- Linux, for plugin developers: plugins' widgets appear in the sidebar (top, bottom and
  compact rail), the footer, the status line and the title bar, each in a frame that
  names the plugin (and says "development" for an unpacked plugin). "Arrange widgets"
  in the profile menu lists the loaded plugins' widgets to place, and lets you move,
  resize and remove placed ones; placements are kept in the settings. Widgets update as
  their plugin draws them; an update the browser refuses leaves the widget as it was.
  A plugin can open a framed dialog over the window after a click on one of its
  controls, which closes on Escape, a click outside it or a tab switch, and a menu at
  one of its controls headed by the plugin's name. A focused text field in a plugin's
  widget names the plugin the text goes to. While a plugin has a widget placed, its
  timers may be as short as one second. A demo plugin is in
  `examples/plugins/demo-counter`.
- For plugin authors, the JavaScript SDK: logic widgets receive events (`useEvent`),
  see their grants (`useGrants`), open modals (`openModal`) and menus (`useMenu`) from
  a control's handler, and `bin/build.mjs --logic <module>` writes a plugin's logic and
  its logic widgets' files.
- Linux, for plugin developers: a loaded plugin's requests are carried out when it
  holds their grant and answered 403 otherwise. It can keep values in its own store
  (`local` stores are kept in the profile), set timers that wake it (at least one
  minute apart while none of its widgets is visible), read its settings, show notices
  in the sidebar that name it, list and change tabs, workspaces and groups (never
  private ones), copy text and open its settings during a click on its own controls,
  and fetch from the HTTPS hosts it was granted (public addresses only, no cookies, no
  proxy). Requests are rate limited, and a plugin with more than 100 refused requests
  in a minute is stopped.
- Settings show a category for each loaded plugin: its own settings, checked by the
  browser whenever they change, and an area the browser keeps with the plugin's state,
  its store, switches to revoke each permission and to stop each kind of event, and
  the servers named in its settings, each to allow or refuse.
- Typing a saved password on a page of another site shows a warning in the sidebar
  that names the site the password was saved for and the site of the page, before the
  form is sent; sending it there warns too, and the browser does not offer to save it.
  "Close tab" closes the page; "Dismiss" stops the warning for those two sites until
  the browser closes. While saved passwords are locked, leaving a password field or
  sending a login checks what was typed against short tags of the saved passwords, and
  a match warns that it may be a password saved for another site; one check in about
  650 with 100 saved passwords warns about a password that is not one of them. The
  check compares in the browser only and can be turned off in Settings › Privacy ›
  Scam protection, which also deletes the tags.
- When a page puts a command on the clipboard that hides what it does (a hidden
  window, encoded instructions, a download run by a Windows system tool, a fake
  "I am not a robot" comment, or spaces that push the command out of sight), the
  browser empties the clipboard and the sidebar shows the command and why it was
  removed. Install commands such as rustup's or Scoop's stay. It can be turned off in
  Settings › Privacy › Scam protection.
- Addresses that imitate a site you use (a bookmark, a site with a saved password, or a
  site you visited several pages of in this session) are not loaded: `paypa1.com` or
  a Cyrillic `раураl.com` for `paypal.com`, or a name one character away. The
  browser's own page says what it imitates and how, and the sidebar offers to go back,
  continue (for that tab until the browser closes) or go to the real site. Names that
  mix Latin with Cyrillic, Greek or Armenian letters are stopped too. It can be turned
  off in Settings › Privacy › Scam protection.
- A page that shows dialog after dialog (more than 3 in 10 seconds) is stopped: its
  further dialogs are not shown until the tab shows another site, and the sidebar says
  so and offers to close the tab. A request to use the camera, microphone or screen
  that the user refused, or that already waits, is denied without asking again until
  the tab shows another site. It can be turned off in Settings › Privacy › Scam
  protection.
- Downloads that are programs in disguise are marked in the downloads sheet, which
  opens to say why: a program named like a document (`invoice.pdf.exe`), a name that
  hides its type behind blanks or reverses with Unicode controls, a type that is
  almost never a legitimate download (`.desktop` on Linux; `.lnk`, `.hta`, `.scr`,
  `.pif`, `.cpl` on Windows), or a program from a site not used before in the session.
  The file is saved all the same and never opened or deleted. It can be turned off in
  Settings › Privacy › Scam protection.
- Ctrl+Shift+L also frees a page that traps you: when the page is in fullscreen, has
  a dialog open or waiting, or showed more than 3 dialogs in 10 seconds, it takes the
  page out of fullscreen, declines its waiting dialogs and shows none of its later
  ones. Pressed on any other page, it only shows the lock card and the page's dialogs
  keep working. The lock card offers "Close this tab", which closes the tab without
  asking the page.
- Threat lists in Settings › Privacy: the Phishing URL Blocklist and the Malicious
  URL Blocklist (malware-filter) and HaGeZi's Threat Intelligence Feeds. The Phishing
  URL Blocklist is on by default in new profiles and is downloaded at first start and
  then daily, like the ad and tracker lists; the other two are off, and each switch
  shows the list's source and licence and why it is on or off. An address on a list
  that is on is not loaded: the browser's page names the list and the date of its
  copy, and the sidebar offers to go back or continue. Nothing is looked up online.
- Ctrl+Shift+L shows the browser's own lock card for the page, whatever has the
  keyboard focus, below the browser's own address bar (a compact sidebar widens for it
  and the settings close), with a switch that turns plugins' replacements of the
  interface off or back on. No plugin and no custom shortcut can take the chord, and
  pages no longer receive it. Plugins cannot replace parts of the interface yet.
- `--safe-mode` starts the browser with the whole interface its own: no plugin draws
  any part of it and no theme rearranges the window, whatever the settings say, and the
  browser prints a warning that it runs in safe mode. It is allowed on the real profile
  and changes no setting. Plugins cannot replace parts of the interface and no built-in
  theme rearranges the window yet, so today it changes nothing else you can see.
- Themes: Settings › Appearance shows the installed themes, Default and the new Fjord,
  Ember and Moss, each drawn in its own colours with your changes, and switches the
  whole window to one with a click. "Customize" changes any value of the light or dark
  variant as you type; a value that would make text hard to read or change the meaning
  of the red, amber and green colours is refused, and the settings name the value and
  the rule. "Export" saves the theme with your changes as a `theme.json` in the
  download folder. The accent colours start with the theme's own, and Corners › Normal
  keeps the theme's radii. See `docs/themes.md`.
- `devkit`, a command-line tool for plugin authors, with its first commands: `key new`,
  `key show` and `key rotate` make, show and rotate publisher signing keys (kept in a
  file sealed with a passphrase), `pack` writes a plugin directory into a package and
  `sign` signs it (`docs/plugins/packages.md`). The browser does not install packages
  yet.
- Site permissions can be remembered: a permission prompt has a "Remember for this site"
  switch (off by default; "Allow" and "Block" then apply this time only). A site whose
  camera, microphone, notifications, clipboard or multiple downloads were remembered as
  allowed is not asked again for them; one remembered as blocked is denied without
  asking. The lock card lists remembered answers as "Always allowed" or "Always blocked",
  each with a button that forgets it. Answers are kept in `site-permissions.json` in the
  profile for the profile's own session and plain containers; private tabs remember them
  until the private session ends and protected containers until they lock. Screen and
  system audio capture and pointer lock are asked every time.

- "Keep tab active" in a tab's menu: the tab is never frozen, compressed or discarded to
  save memory, and its icon carries a yellow lightning bolt. "Let tab sleep" removes the mark.
- Zoom controls in the page's context menu: a "Zoom" row with
  buttons to zoom out, back to 100 % and in, which leave the menu open and show each
  step. The zoom shortcuts are in the buttons' tooltips.

- Saved passwords: "Save new logins while locked" (on by default). A login saved while
  the saved passwords are locked is encrypted without unlocking them and added at the
  next unlock; it can be filled only after that. A notice says how many were added,
  and "Saved while locked" in Passwords & keys lists them to keep, edit or discard. A
  login that clashes with a saved one never replaces it without the user.
- Saved passwords: "Show user-name hints while locked" (off by default). The login list
  of a locked page shows the start of each saved user name (`joh•••••@gmail.com`);
  choosing one unlocks and fills that login. Hints are stored under a slow hash of the
  site, which slows but does not stop someone with a copy of the profile from testing
  popular sites.

- Settings › Privacy: "Signals to sites" (Global Privacy Control, on; Do Not Track,
  off), "Cookies and tracking" (block third-party cookies, on; remove tracking parameters
  such as fbclid and gclid from links to other sites, on; also remove `utm_` campaign
  parameters, on), "WebRTC" (default route only, all networks, or only through a proxy)
  and "Connections the browser makes" (components from Google, off; spell checking,
  off). Private tabs always send Global Privacy Control and block third-party cookies.
- The shield card has "Remove tracking parameters" for the site: turned off, links to
  it keep their parameters until the browser closes.
- `tools/privacy/`: a network audit (`netaudit.mjs`, `summarize.mjs`), an idle check
  that fails on any request the user did not cause (`idle-check.mjs`), and a probe of
  what pages see (`probe.mjs`).

- Saved passwords. After a login form is submitted the browser offers to save the
  password (Save, Never for this site, Not now); when a login field of the same site
  gets the focus, a dropdown lists the saved user names, and choosing one fills the user
  name and password. Nothing is ever filled when a page loads, only on the exact site
  (scheme, host and port) it was saved on, only in that page's own frames, and never in
  private tabs or on plain `http` pages (local addresses excepted). Sign-up forms are
  offered a strong generated password.
- Saved passwords are kept in an encrypted keyring that opens with any combination of a
  password, a recovery code (shown once), a FIDO2 security key with a touch, and this
  computer's TPM with a PIN. Nothing about the saved sites can be read from the profile
  without unlocking it.
- Settings › Passwords & keys: add or remove unlock methods (a password or recovery code
  always stays), change the password, rotate the keys, lock now, lock automatically after
  5 minutes to 4 hours without use, and search, edit, delete, reveal or copy saved
  logins. Revealing or copying asks for an unlock method again; the clipboard is cleared
  30 seconds after a password was copied. There is no export.
- Protected containers: "New protected container" creates a container with a keyring of
  its own; its tabs open once the keyring is unlocked, and its passwords are saved in
  it.
- Protected containers have a level, chosen in Settings › Containers when one is made:
  "Passwords" encrypts only its saved passwords and keeps its cookies and site data on
  disk like a plain container; "Cookies" (also the level of protected containers made
  before) keeps its cookies and the tabs it had open encrypted under its keyring, and
  other site data in memory only.
- Protected containers at level "Everything": besides its cookies and tabs, the local
  storage, IndexedDB, Cache Storage and private files of the sites it used are saved
  encrypted when it locks or the browser closes, up to 64 MiB, and are back before any
  of its pages loads once it is unlocked. Nothing of it is written to disk unencrypted.
  Settings › Containers lists what the level does not keep (storage of embedded
  third-party frames, keys a site made unexportable, service workers, session storage)
  and that memory can reach disk through swap, hibernation or crash reports. A
  container at level "Cookies" can move to "Everything"; it applies from its next lock.
  When its site data cannot be saved in time or is too large, its cookies and tabs are
  still saved and the window says so; the site data saved before stays.
- A protected container at level "Cookies" is saved encrypted when the browser closes
  and every 2 minutes while it is unlocked; once it is unlocked again, its cookies are
  back before any of its pages loads, and the window offers to open its tabs again.
- Locking a protected container (its Lock button in Settings › Containers, "Lock
  everything" in the profile menu, Lock now, or auto-lock) saves its open tabs
  encrypted and closes them; unlocking it offers them again. "Lock everything" is also
  a shortcut action, unbound by default.
- When this computer's TPM is chosen as an unlock method but the user may not open it
  (not in group `tss`), a card explains why and offers "Grant access": a password window
  of the system asks for an administrator's password and adds the user to the group,
  which takes effect after logging out and back in. The browser never sees the password.
  The card names the way it uses, best first: the desktop's polkit dialog; KDE's `kdesu`
  window; sudo with a graphical password helper (`ksshaskpass` and the like); an
  installed polkit agent started for this one request and closed afterwards; or a
  terminal window running `sudo`, which the card also offers next to the command. When a
  way cannot show a window at all, the card says why and offers the next one; it never
  moves on after the user canceled or typed a wrong password, but the user can choose
  the next way themselves (for example when kdesu asks for root's password and root has
  none). The command to run by hand
  is always shown, with a copy button. Linux only.
- `--allow-ptrace` (throwaway profiles only) keeps the browser process open to
  debuggers and profilers.

- Browser window with its own UI: one bar with back, forward, reload/stop, address bar and
  tabs. No Chrome or Google interface.
- Tabs: open, close, switch and cycle; popups and `target=_blank` links open as tabs.
- Address bar resolution for URLs, bare host names and search queries.
- Error page for failed navigations that keeps the failed address visible.
- Keyboard shortcuts for tabs, navigation and the address bar.
- Profile stored under the XDG data directory.
- Tab governor: background tabs are frozen after 30 seconds (no CPU use, state kept)
  and, when the browser's memory exceeds its budget, the least recently used
  background tab is discarded and reloaded when the user returns to it. Tabs that
  played audio, are loading or have typed input are protected; tabs whose site is open
  in several tabs are discarded rather than frozen, since a frozen page keeps its
  locks. Sleeping tabs are shown dimmed.
- `--memory-budget-mb=<MiB>` sets the memory budget (default 1024).
- Memory compression (Linux, zram swap only): over budget, the browser asks the
  kernel to compress its coldest memory, in practice that of frozen tabs, into zram
  through cgroup v2 `memory.reclaim`, before discarding anything. Compressed tabs keep
  their state. It acts only on cgroups that contain nothing but browser processes and
  is disabled when any swap device is not zram, so tab memory never reaches a disk.
- Over budget, background tabs are frozen after 10 seconds instead of 30.
- The governor acts from 95 % of the memory budget, so the browser stays under the
  budget rather than oscillating around it.
- Ad and tracker blocking at the network level with Brave's adblock engine and the
  EasyList and EasyPrivacy lists. The lists are downloaded in the background, compiled
  once and cached in the profile, and refreshed daily. Page navigations are never
  blocked.
- Cosmetic filtering: page elements that the filter lists' element-hiding rules (`##`)
  select are hidden, in frames (each by its own site's rules) and on pages with a strict
  Content-Security-Policy.
  Site exceptions (`#@#`) and `$generichide` are honoured. Generic rules keyed by a class
  or id apply to the classes and ids a page has when it finishes loading; elements added
  later are matched only by the other rules. Procedural filters and scriptlets (`+js`)
  are not applied.
- Site cards in the address bar. Each opens from its own icon with a verdict in green,
  amber or red, a row of figures that count up, and sections that fold.
  - The shield's card shows the requests blocked on the page per host as bars (third-party
    hosts and request types marked, never their addresses), what kinds of requests were
    blocked, the hiding rules applied and the filter lists in use, with two switches for
    the site: allow everything, or keep blocking requests but stop hiding page elements.
  - The lock's card shows the connection (plain http and certificate errors say "Not
    secure"), the certificate with its chain (each copyable as PEM), names and SHA-256
    fingerprint, the site's cookies (names and attributes, never their values; each can
    be deleted), its storage per type (each can be cleared), the answers given to its
    permission requests while the browser runs, and "Clear site data".
  - The cards name a private or container session and close on Escape, a click outside,
    a second click on their icon, a tab switch or a navigation.
- Filter lists can be chosen in the settings (Privacy): EasyList and EasyPrivacy are on
  by default; uBlock filters and EasyList Germany, Liste FR, EasyList Spanish, EasyList
  Italy and EasyList Dutch are optional. Each list shows when it was last updated, and
  "Update now" downloads them at once.
- A shield in the address bar shows how many requests were blocked on the page; a click
  allows ads on that site until the browser closes (the page reloads), and another click
  blocks them again.
- Tabs can be pinned from their context menu (right-click), which shows them as
  favicon tiles above the tab list; tabs are reordered by dragging. The context menu
  also opens a tab side by side, mutes it and closes it.
- Tabs show the site's favicon, and a spinner while loading.
- Downloads sheet at the bottom of the sidebar with each download's progress, size and
  state.
- Home button that opens the search engine's start page.
- Find in page (Ctrl+F) with a match counter and previous/next.
- Page zoom (Ctrl+Plus, Ctrl+Minus, Ctrl+0) in Chromium's steps; the address bar shows
  the zoom when it is not 100 % and resets it on click.
- Reopen the last closed tab (Ctrl+Shift+T), up to 25 tabs back.
- New tab page with a search box.
- Link targets under the pointer are shown at the bottom of the sidebar.
- Tabs playing audio show a speaker that mutes and unmutes them.
- Page dialogs (`alert`, `confirm`, `prompt`, leaving a page with unsaved changes) and
  permission requests (camera, microphone, location, notifications, clipboard, screen
  sharing and a few others) are asked in the sidebar, naming the site that asks.
- "Open link in new tab" in the context menu of links.
- Downloads can be canceled, and the downloads folder opened from the downloads sheet.
- Compact sidebar mode with icons only.
- Light theme, switched from the sidebar. The theme and the compact mode are kept
  between sessions in `settings.json` in the profile.
- Address-bar suggestions from open tabs and the pages visited in this session; open
  tabs are offered as "Switch to tab". History is kept in memory only and ends with the
  session.
- Workspaces: separate groups of tabs, each with its own icon and colour. A bar above
  the footer switches between them in one click (or Alt+1 to Alt+9) and shows the
  current one's name; its last button opens a sheet to create and rename them
  (double-click). Ctrl+Tab cycles within the workspace on screen. Workspaces last for
  the session.
- Widgets at the top of the sidebar: the time and date on a sky that follows the time
  of day, tabs asleep as a ring with how long the browser has been open, and, while a
  tab makes sound, what is playing (go to it, mute it).
- The interface uses the Inter typeface, bundled with the browser (SIL Open Font
  License 1.1).
- Placeholder window icon (an empty square).
- Split view: Ctrl+click a tab to show it next to the active one.

- Tab groups: a tab's context menu puts it in a new group; groups have a name and a
  colour, collapse to their header and are dissolved or closed as a whole. Tabs join a
  group by dropping them on its header or among its tabs.
- Tab groups move as a whole: drag a group's header to put it, with all its tabs,
  elsewhere in the list (between ungrouped tabs or other groups, never inside one) or
  drop it on a workspace to move it there, collapsed or not; resting on a workspace
  shows its list to drop the group at an exact place.
- Workspaces can be deleted (closing their tabs, after a confirmation), reordered by
  dragging and given an icon and a colour; their names, icons and colours are kept
  between sessions (their tabs are not).
- Drag and drop: tabs are dragged with the system's drag and drop, so the dragged tab
  shows over the page and outside the window; dropping tabs on a text field or another
  application gives their URLs. Shift+click selects several tabs, and dragging one of
  them takes them all; during a drag, Shift over another tab adds it. Dropping on a
  workspace moves the tabs there; resting on it shows its tabs to drop at an exact
  place. Dropping on the pinned tiles or on the new-tab row pins tabs.
- Settings page (from the profile menu): theme (dark, light or following the system), compact
  sidebar, search engine, download folder, ad blocking and, on Linux, the memory
  budget. Changes apply at once.

- Tab rows glide to their new place when a group opens or closes, a tab moves or
  closes, in step with the active tab's highlight, instead of jumping.

- Split view has a divider between the two pages: drag it to share the width
  differently (each page keeps at least a fifth), double-click it to go back to
  halves. Both pages now have rounded corners on every side.

- Private tabs (Ctrl+Shift+N, the glasses on the new-tab row, or its right-click menu):
  each keeps its cookies, storage, cache and permissions in memory, apart from every
  other tab, and they are gone when it closes. A private group (new-tab row menu, or
  "Add to new group" on a private tab) shares one such session between its tabs until
  the last one closes. Private pages are never suggested in the address bar and cannot
  be reopened once closed. A private tab shows glasses where the close button is, which
  turn into the close button on hover; a private group shows them in its header.
- A group's context menu opens a new tab in the group.
- Containers: named, coloured sessions with their own cookies, storage and cache, kept
  in the profile under `container-<id>/` (Settings, Containers). A tab opens in one from
  the new-tab row's right-click menu, shows the container's colour as a dot on its
  favicon, and its links and popups stay in it. A workspace can open all its new tabs
  in a container (workspace sheet, icon and colour). Deleting a container closes its
  tabs; its data is removed the next time the browser starts, and never for any other
  reason, also not when `settings.json` cannot be read. A container protected by a
  passphrase cannot be opened yet: the browser says so instead of opening it
  unprotected.
- Reopening a closed tab puts it back in the container it was in.
- Layout settings (Settings, Appearance): the address bar and the navigation buttons
  can sit in a bar above the page instead of the sidebar, and the sidebar can be on the
  right. A preview shows the chosen layout, changes apply at once and are kept in
  `settings.json`; an unknown layout value there is ignored with a warning and the
  other settings are kept. The top bar uses no extra process. Its address-bar
  suggestions float over the page below the address field; the page never moves.
- Custom search engines: add, edit, remove and choose them in the search settings,
  next to the built-in ones. Each has a name, an https search URL with `%s` where the
  query goes, an optional suggestion URL and an optional keyword: typing
  `keyword query` in the address bar searches that engine. The new tab page searches
  the chosen engine when its URL fits a plain search form, and otherwise points to the
  address bar.
- Suggestions from the search engine while typing, off unless turned on in the search
  settings. They are sent without cookies, cache or referrer, after a short pause in
  typing, and never for addresses, local paths, e-mail addresses, long text or what
  looks like a password or a number. The engine still sees the IP address and the
  text (see `docs/adr/0010-private-search-suggestions.md`).
- Keyboard shortcuts can be changed in a new "Shortcuts" settings category: add a key
  to any action by pressing it, remove one, or restore the defaults. A key another
  action uses is reported, and can be moved over. A shortcut needs Ctrl or Alt, or is
  a function key, so it never takes away typing. More actions can have a shortcut
  (new workspace, compact sidebar, settings, close split view, stop, home). Changes
  are kept in `settings.json`; entries the browser cannot use are dropped with a
  warning instead of resetting the other settings.
- Middle-click on empty space in the sidebar opens the copied web address in a new
  tab, or a blank tab when the clipboard holds anything other than one `http` or
  `https` address; double-click there opens a new tab. Both gestures can be changed or
  turned off in the "Shortcuts" settings. The clipboard is read only for that gesture,
  never the primary selection.
- `--log-events` prints the browser's events (tabs, workspaces, groups, split view,
  window, settings, gestures) to stderr, one JSON object per line, for developing
  against the coming plugin interface. Events carry no addresses, titles or file
  names. Like the debugging switches, it is refused on the real profile.
- Context menus everywhere: tabs and pinned tabs, groups, workspaces and the workspace
  switcher, the new-tab row, empty sidebar space, the address bar and the other text
  fields, the settings and each setting, downloads, the split view divider and web
  pages each have their own right-click menu, also opened with the menu key or
  Shift+F10. Menus in the sidebar and the settings grow from the pointer, highlight the
  row under the pointer or keyboard, open submenus on hover or with the arrow keys,
  find rows by their first letter, and close with Escape, a click elsewhere or when
  the window loses focus. Every menu, also in the compact sidebar, the top bar, over
  pages and on the split view divider, is drawn over the whole window with the same
  look, so none is cut off at the sidebar's edge. A menu also closes when the page
  under it scrolls or navigates, on a tab or workspace switch, when the window is
  resized and when the settings open. The click that closes a menu reaches what is
  under it, except on the menu's own shadow.
- Page menus offer, depending on what is under the pointer: opening, downloading and
  copying links, images, video and audio; searching for the selected text; spelling
  suggestions and editing in text fields; back, forward, reload and copying the page
  address; and "Inspect" on throwaway profiles. Links, images, video, audio and
  searches opened from a page stay in that page's session (private or container).
  "Open link in private tab" opens a new private session, and "Open link in container
  tab" lists the containers.
- Menu entries show their keyboard shortcuts, as bound in the Shortcuts settings.
- The top bar's address field has the browser's menu too.
- Developer tools open inside the browser window, in a dock beside or below the page,
  on throwaway profiles only: "Inspect" in the page menu, F12 or Ctrl+Shift+I. The dock
  has its own header (move it below or beside the page, close it), a splitter to resize
  it (double-click restores the size), and slides in and out. Its side and size are
  kept. Developer tools take the browser's colours, accent and font, follow its light
  or dark theme and belong to their tab: switching tabs shows that tab's, closing or
  discarding the tab closes them. No remote debugging port is opened for them.

- New tab page: a photo of Lago di Braies (Luca Bravo, CC0, `crates/app/assets/`)
  behind the browser's provisional mark, a search box that names the search engine, the
  pinned tabs and the sites visited in this session (one per site, most recent first),
  each with a favicon when an open tab of that site has one. With no history yet it
  says where sites will appear. Private tabs and containers never list the profile's
  pinned tabs or sites.
- The address bar's list starts with what Enter does with the typed text (search with
  the default engine, or go to the address), shows favicons, marks open tabs and lists
  the keys that move through it.
- Profile menu (the avatar at the bottom left of the sidebar): settings, theme, compact
  sidebar and, when there are containers, a new tab in one. It is drawn like every
  other menu, also from the compact sidebar.
- The downloads and workspace sheets snap when their header is dragged: up, they grow
  tall and stay open through clicks elsewhere; down, they go back to their size, and
  from there close.
- Bookmarks: a gold ribbon beside a tab's close button bookmarks its page or removes
  the bookmark, unfolding forward when the page is saved (an outline on hover and on the
  active tab until then); the new tab page lists them first. They
  are kept in `settings.json` until an encrypted store exists
  (`docs/adr/0028-bookmarks-in-the-settings-file.md`); private tabs cannot be
  bookmarked.
- Downloads: each finished download opens in a new tab (never with another program,
  so nothing downloaded is executed) and can be deleted from the disk, after a second
  click; canceled ones can be removed from the list. Running downloads show their
  percentage, and the downloads button a ring of their progress.
- Appearance settings: an accent colour for selections, switches and highlights, the
  density (text size and row heights), how round corners are, and whether floating
  surfaces use frosted glass.
- The new tab page shows the time and date, how many ads and trackers were blocked on
  the open tabs and how many tabs are asleep; the address bar's suggestions are grouped
  under headings (open tabs, history, search suggestions).
- Containers: a cube button beside "New tab" (and Ctrl+Shift+E, which can be rebound)
  shows the containers to open a tab in, a workspace for each, and "New container". A
  container tab has a stripe in its colour along its leading edge, and a workspace that
  opens its tabs in a container shows its colour on its icon. The workspace sheet shows
  each workspace's container and changes it with two clicks, and offers a workspace for
  each container that has none: named and coloured after it, its new tabs open in it.
- Search settings show each built-in engine's logo (Simple Icons, CC0); the settings sit
  on a blurred photo of the lake and show the local profile at the bottom.

### Changed

- The window and the installed packages (menu entry, AppImage) show Nyzuri's icon
  instead of a placeholder square; at 16 and 24 px it is drawn on the pixel grid so its
  arcs stay apart.
- The first-run welcome shows Nyzuri's icon over the word "welcome", and Settings,
  Privacy, shows it beside this copy's version; each in its dark or light version with
  the theme.
- New tabs show Nyzuri's mark in the tab list instead of the globe of a page without a
  favicon.
- A window showing a page without a title is called "Nyzuri Browser" on the desktop
  (task bar, window switcher) instead of "Browser".
- The single "component updates" choice is replaced by one choice per component. A
  profile that had component updates on gets every component on, Widevine included;
  one that had them off gets none. The profile format moves to generation 6: builds
  before this one refuse to start on a profile this one used.

- Each build follows one release channel, stable, beta or nightly, chosen when it is
  built (`NYZURI_CHANNEL`, stable when unset). The update check and the AppImage
  updater ask for that channel's release list
  (`updates.uqlock.com/<channel>/x86_64/manifest.json`) and refuse another channel's,
  and Settings, Privacy and the diagnostics show the channel next to the version. A
  copy never changes channel by itself; `packaging/release.sh` and
  `maintainer release add` take `--channel`. See
  `docs/adr/0077-release-channels-chosen-at-build-time.md`.
- The official plugin marketplace is available: `uqlock/registry` on GitHub, with its
  key built in (fingerprint `ZTBU-TPCC-L37L-BJUP-SSIR`), so it can be browsed and
  installed from without entering a fingerprint. If you had added it by hand, it is
  now listed once, as the official marketplace.
- Plugin marketplaces may keep their packages as GitHub release assets instead of in
  their repository (index format 2). Installing from such a marketplace downloads the
  package from the marketplace's own GitHub releases and follows GitHub's redirect to
  its asset host, which then learns which package was installed and the IP address;
  at most five redirects, HTTPS only, each checked before it is followed. The index
  and its signature still follow no redirect. See
  `docs/adr/0076-marketplace-packages-as-release-assets.md`.
- Plugins built with the 0.2.0 tools load: a manifest's address-bar contribution may
  name a prefix (`!`, `=`, `>`, `#`, `;` or `~`), suggestion rows may carry a score
  and a package icon, and the permission `omnibox.suggest` (everything typed in the
  address bar) is listed on the install card as critical, asked with hold-to-confirm,
  and runs the plugin in a host of its own; a plugin's rows are shown in order of their
  score.
- The plugin authors' tools moved out of the browser's repository: `devkit`, its
  templates, the JavaScript SDK (`@uqlock/widgets`) and the demo plugin are in
  uqlock/devkit, and the marketplace commands, formerly `devkit marketplace`, are the
  `marketmaker` tool in uqlock/marketmaker. The SDK now carries the types it needs, so
  it installs as an ordinary npm package. The browser's own release and scriptlet
  commands are `maintainer release` and `maintainer scriptlets`. A marketplace whose
  index has expired is now reported with "marketmaker sign" as the command that renews
  it. See ADR 0074.
- The browser is now called Nyzuri Browser, made by uqLock. Its command and packages
  are `nyzuri-browser` (AUR `nyzuri-browser-bin`), installed in `/opt/nyzuri-browser`,
  and its application id is `com.uqlock.Nyzuri`; the new packages replace the
  `northlight-browser` ones. The profile moves from `~/.local/share/northlight-browser`
  to `~/.local/share/nyzuri-browser` (under `$XDG_DATA_HOME` when set) at the first
  start, which the browser prints; while a browser still runs on the old profile it is
  not moved and the browser does not start. If both exist, the new one is used and the
  old one is left as it is. Install links use `nyzuri://`, and the plugin SDK is
  `@uqlock/widgets` (sources importing `@northlight/widgets` still build). Sync keeps
  its `northlight-sync` folder. The window's Wayland app id and X11 class are now
  `com.uqlock.Nyzuri`, so window rules written for `northlight-browser` need updating.
  The desktop file is now `com.uqlock.Nyzuri.desktop`: where the old one was the
  default browser or a pinned launcher, set the browser as default and pin it again,
  or links from other programs stop opening in it. See
  `docs/adr/0072-product-name-nyzuri-browser.md`.
- Ctrl+D no longer removes a bookmark when pressed again: it opens the bookmark card,
  where the bookmark is filed or removed. The ribbon on a tab row still bookmarks and
  removes in one click.
- Up to 2000 bookmarks are kept (500 before). The settings file now also holds bookmark
  folders, each bookmark's folder, colour, icon, tags, note and workspace, and the
  read-later list, the search engine may be Search, and the settings file holds the
  new tab page's boards (shared and per workspace) and when its backgrounds move, with
  its notes in `landing-notes.json` and chosen background images in `landing/`, so the
  profile format moves to generation 5: builds before this one refuse to start on a
  profile this one used. Bookmarks of older profiles keep their order (ADR 0069), and
  older profiles get the new tab page they showed (ADR 0071).
- The browser's version is `0.1.0-alpha.3`, the third test build's (the earlier ones
  were `0.1.0-alpha.1` and `0.1.0-alpha.2`).
- Packages of a pre-release sort before the release in every package manager: the
  `.deb` and `.rpm` write `0.1.0-alpha.1` as `0.1.0~alpha.1`, the AUR package as
  `0.1.0alpha.1`.
- The AppImage's updater downloads a new release from the project's GitHub releases
  (`https://github.com/uqlock/browser/releases/download/v<version>/<file>`), following
  GitHub's redirect to its download host: at most 5 redirects, each to an HTTPS
  address. The signed list of releases and its signature come from
  `updates.uqlock.com` and still follow no redirect. The file is installed only if its
  size and SHA-256 match the signed list, as before.
- Releases may be pre-releases such as `0.1.0-alpha.1`: the signed list of releases,
  `devkit release add` and the AppImage's updater accept them, and order them before
  the release they precede (`0.1.0-alpha.1` < `0.1.0-alpha.2` < `0.1.0`).
- Switching an installed plugin's event kind on, or turning its automatic updates on,
  asks to unlock the saved passwords first, as granting already did, so that the
  plugin is not turned off at a later start as changed outside the browser.
- In the settings' sidebar, the highlight stays on the section that holds the page
  shown, and the pages of an open section (a plugin's too, through its category
  headings) hang from a thin guide line. Beside the page shown the line swells into
  a short bar in the strongest text colour, which slides along the line to the next
  page of the section (at once with reduced motion); the other pages' names are
  greyer.
- The settings are a tree of sections, each opening into its pages: General (Startup,
  Tabs & memory, Downloads & files), Appearance (Themes, Layout, Accessibility), Search
  & address bar, Privacy & security (Privacy, Security, Sites, Ad blocking,
  SponsorBlock, Passwords & keys, Containers), Keyboard (Shortcuts, Vim mode), Sync,
  Import & backups, Advanced (Chromium) and Plugins (Installed, Install); each plugin
  has an entry of its own below a divider. Sections fold open and closed with the mouse
  or the keyboard as the tab list does (arrow keys, Home and End, Enter and Space), and
  Alt+Up and Alt+Down step through the pages. The search finds items on every page,
  counts them per page and opens the first page with results; links into the settings
  from elsewhere in the browser land on the page that now holds what they named. Caret
  browsing and the density moved to Accessibility, the address colours to Search &
  address bar.
- Import & backups is three pages: Import, Back up & restore, and Snapshots. Importing
  from another browser and restoring a backup show their steps (choose, review or
  unlock, confirm) with what is done and what is in progress, and end with what was
  imported or restored.
- The download folder is chosen in the system's folder chooser ("Choose…" in
  Settings, General, Downloads & files) instead of typed. A folder that cannot hold
  downloads is refused and the settings say why.
- Tab groups are folders in the sidebar: a folder in the group's colour, its name, and
  its tabs indented along a line in that colour. Over the row the folder turns into a
  chevron and a button opens a new tab in the group; a collapsed folder shows how many
  tabs it holds, and keeps its active tab in sight. Opening a folder unfolds its tabs
  from under its row and closing it folds them back (at once with reduced motion).
  Tabs dragged onto a collapsed folder open it after a moment. The folder row takes
  the keyboard focus: Enter or Space opens or closes it, the left and right arrows
  close and open it, F2 renames it.
- From the compact sidebar, the history, downloads and workspaces sheets wait for the
  sidebar to widen before they rise, and when the last of them goes down the sidebar
  becomes compact again, unless it was changed meanwhile.
- The error page sits on the new tab page's photo, blurred, in a card of the theme's
  colours with a symbol for what went wrong; Chromium's error name and code are folded
  under "Details". When an address that cannot be found is one character away from a
  site in the bookmarks or this session's history, the page asks "Did you mean …?" and
  links to it.
- Notices share one card and each kind has its place. A message about what was just
  done in the page (a refused address, a file chooser) hangs under the address bar; a
  page's question comes first there, and such a message waits behind it. The browser's
  own messages (security warnings, updates, a crash loop, tabs to restore, locked
  containers, failures, backups, plugin notices) rise from the bottom of the sidebar
  like the downloads sheet, over the footer, the most important in front with the next ones' edges and "N more" behind.
  Messages never take the keyboard; questions do. Notices queue instead of replacing
  each other, the same message is shown once, and with reduced motion they only fade.
- The settings are grouped by what people look for: General (startup, downloads, the
  memory budget), Ad blocking (the switch, scriptlets, filter lists), SponsorBlock,
  Security (threat lists, Safe Browsing, scam protection), Privacy (cookies and
  tracking, signals to sites, WebRTC, the browser's own connections) and Import &
  backups.
  Notes are one line, with sources and licences below their section; the search
  matches every word typed in labels, notes, choices and related words. Choosing to
  keep no tabs and resetting the Chromium options ask first. `settings.json` is
  unchanged.
- On Linux the `browser` executable finds `libcef.so` in its own directory, so a build
  starts without `LD_LIBRARY_PATH`.
- The browser is free software under the GNU GPL, version 3 or later; the plugin and
  theme kit (`ipc`, `package`, `devkit`, `theme`, `host`, the JavaScript SDK) is under
  MIT OR Apache-2.0, so plugins and themes can use any license.
- The login dropdown shows saved logins with an account symbol and suggests a password
  with a key, in clearer contrast, and draws no rule above "Manage passwords…".
- Plugin widgets and dialogs name their plugin beside a plugin symbol, no longer a grey
  square.
- The shield and lock cards and plugin dialogs draw no rules between their parts:
  sections and buttons are set apart by space alone.
- The shield and lock cards start with a symbol of their verdict. Only a page that is not
  secure is marked in red (its title and its problems); a partly secure page and the
  count of third-party hosts are no longer amber, and the problems fold away.
- The note after saving a password reads like the other sheets: a symbol, a title over
  the site and a sentence on what happens next; a failed save shows a warning sign in
  the text's colour, no longer a red key.
- Icons come from MingCute in place of Phosphor: softer corners at one even weight, in
  the interface and on the browser's own pages.
- Unlocking, setting up and saving passwords ask in a sheet that rises in the sidebar,
  like the other questions, instead of a card over the page; the confirmation of a
  save shows there too, and so does the login list's "Unlock saved passwords", after
  which the list opens again on the field with the user names. From the settings they
  rise in the settings' column, where the sidebar was.
- Permission requests, warnings and notices open with a symbol and a title saying what
  they are about. A stopped address offers going back first; continuing to it anyway is
  a quiet link under the buttons. A plugin's notice closes with its own button instead
  of an extra "OK".
- Downloads show a symbol of the file's type instead of a generic file in a box, and
  their warnings in smaller type.
- The symbols of questions, notices and password cards are drawn alone in the text's
  colour, without a tinted tile or disc behind them, and a short sheet is never a
  sliver.
- A password that could not be saved says so in a title, with the reason under it and
  Close below, instead of one cramped line.
- A protected container's keyring in the settings is laid out in one column: "Rotate
  keys" sits next to its name, and the ways to unlock that can be added follow "Add".
- Pages sit in a thin frame in the theme's hairline colour, rounded with their corners,
  so a page whose background matches the window no longer blends into it.
- Settings are reordered: Downloads comes after Containers and Plugins last; Customize
  sits with the theme; the password-reuse warning moved to Passwords & keys and the
  disguised-downloads mark to Downloads; Privacy runs from blocking to the browser's own
  connections; a protected container is set up from a folded row; installed plugins are
  listed apart from the ways to add one; the nine workspace shortcuts fold into one row
  and sidebar gestures come last.
- Ctrl+click on a tab selects it instead of showing it side by side (the tab's menu
  still offers "Open side by side"), and Shift+click selects a range instead of adding
  one tab; during a drag, Ctrl picks up tabs as Shift does.
- The PDF viewer no longer shows a "Save to Google Drive" button: it needs a Google
  account in the browser, which this browser does not have.
- A page that fails to load says what happened in words and names the site ("Cannot
  find example.org", "You are offline", "example.org refused to connect") with what
  to try; the address and Chromium's error code stay below in small type. A page the
  browser stopped is laid out the same way.
- The new tab page is centred, across and down, over a new photo of a cabin in winter
  fog: the clock and date above the search box, bookmarks and pinned tabs as tiles
  below it, and the blocked and sleeping counts in one quiet line at the bottom. The
  search box is a frosted field with the search engine's name beside it, and it now
  shows the search engine's suggestions as you type, joined to the box. Recent sites and the note shown
  before any site was visited are gone.
- Up to seven suggestions from the search engine are shown, in the address bar and on
  the new tab page, instead of four.
- With the address bar at the top, back, forward and reload sit at the start of the
  page area and lead into a wider, slimmer and quieter address field.
- Icons are drawn a little bolder.
- A tab kept active is marked with a yellow lightning bolt instead of a small blue one.
- The site cards, page prompts and password cards are plainer: no icon tile or colour
  wash, the figures in one line without counting up, switches as rows, and nothing said
  twice (a secure connection, an empty list of blocked hosts, the hiding rules). A page
  prompt is only as tall as its question, search suggestions from the search engine take
  one line each, and a switch that is off shows its track in the light theme.
- The settings' introductions and notes are shorter, and a choice under a setting's text
  is only as wide as its options.
- The lock card shows a site's empty cookies and storage as one line each, and the empty
  downloads sheet and the workspaces sheet are only as tall as what they list.

- The interface is larger: text, tab rows, pinned tiles, the sidebar's footer and the
  settings grow a step at the normal density (compact keeps the earlier sizes), and the
  sidebar is wider.
- Submenus open a little apart from their menu instead of overlapping its edge.
- A menu goes at once when an item is chosen, as native menus do, and fades out when
  dismissed.
- "New container" in the container picker leaves the picker open, with the new
  container in it.
- "Manage containers…" in the container picker opens the containers' settings, where
  they are renamed, recoloured, protected and deleted.
- The workspaces sheet is quieter: a workspace without a container shows no label (a
  button appears on hover), and adding a workspace for a container has its own
  section.
- "New tab" follows the last tab instead of heading the list.
- The light theme is a warm grey instead of white: surfaces no longer glare, edges and
  secondary text are darker, and settings cards stand out from their backdrop.
- Menus have a fill of their own and a visible edge and separators, so they stand
  apart from the sidebar and from dark pages.
- Calmer motion: nothing bounces any more but sheets. Menus unfold, submenus come out
  of their row and the settings slide in with a soft settle; cards fade in where they
  stay, and the address field no longer pulses when focused. Sheets follow a drag with
  resistance and spring back when released.
- The profile button shows its menu is open by looking pressed instead of a ring.
- The accent colour, density, corners and glass of Settings › Appearance are kept as
  overrides of the theme's values; settings from earlier versions are converted when
  the browser starts. In the light theme the orange accent is slightly darker, so that
  it stands out from white surfaces enough (3:1).
- Switching between the light and dark theme cross-fades the whole window in a quarter
  of a second, the window's edges and page corners included; with reduced motion it
  switches at once. The new tab and error pages take the theme's colours (their cards
  are a shade lighter in the dark theme than before), and DevTools in the dock follow
  the theme's colours as well as its light or dark choice.
- `window.open` with a size (a sign-in or payment window) opens a pop-up window of its
  own instead of a tab. A line above the page shows the site it is on, and "Not
  secure" for a plain HTTP page; the window title ends with it too. The pop-up shares
  its opener's session and can answer it. Links it opens become tabs; downloads and
  permission requests from it are refused.

- Location requests are denied without asking, and the lock card says the browser has
  no location service: Chromium cannot find a position without a network location
  service, so an "Allow" granted nothing.
- The address bar shows the whole address while it is not being edited: the host as
  before, the path dimmed, the query and fragment more so. A piece that looks like a
  token or a long id is shortened to "…" and shown whole when hovered; while the
  pointer is over the bar, each piece takes a faint tint of its kind. Clicking edits the whole address, as
  before.
- Tabs are discarded (and reload when you return) far less: only tabs unused for 12
  hours, only while 100 or more tabs are open, and never pinned tabs. Until then
  background tabs stay frozen and compressed with their state. `--discard-after-minutes`
  and `--discard-min-tabs` change both limits.
  When the whole system runs out of memory (under 5 % of RAM available and under 10 %
  of swap free), the least recently used tabs are discarded whatever their age, so
  that the kernel does not kill tabs instead; pinned tabs, tabs kept active and tabs
  with typed input still stay.
- Background tabs of a site open in several tabs (articles, papers, wiki pages) are
  frozen and compressed like any other, instead of staying awake: just before, the
  page is asked whether it holds a Web Lock or has an IndexedDB database, which a
  frozen page would keep from its other tabs. Sites that do stay awake and are asked
  again every 10 minutes. The question runs where the page's scripts can neither see
  nor change it, and only two counts come back.
- With a libcef built with the browser's patch (ADR 0037), a discarded tab comes back
  where it was left: its back and forward history, scroll position and form contents
  are kept, and only its page and renderer process go. With a stock libcef the browser
  says so on standard error and discards as before. Checked on a non-official and an
  official build of the patched libcef (ADR 0037).
- With the patched libcef, the browser also knows when a tab sounds: its speaker icon
  and "Mute tab" appear while it plays and go when it stops, and a tab that has been
  silent for a minute can be frozen again. With a stock libcef, a tab that started
  audio stays awake until it navigates, and shows no speaker. Checked on a non-official
  and an official build of the patched libcef.

- Background tabs use less memory on Linux with zram swap. A sleeping tab (frozen in
  the background) has its memory compressed 35 s after it was left, even while the
  browser is within its memory budget; this needs the browser's own cgroup per page
  process, which it sets up unless another program moves its processes elsewhere.
  Chromium's own clean-up of hidden tabs runs 15-20 s after a tab is hidden
  instead of 1-4 minutes later, so it no longer undoes the compression. With 20 tabs
  and the default budget, nine tabs stay loaded instead of five, in 15 % less memory;
  with all 20 kept loaded, the browser uses 41 % less memory
  (`results/purge-before-compress-2026-12-02`). Showing such a tab again first reads
  back the part of its memory it needs.
- Locking keyrings, by hand or after a while without use, now closes the open tabs of
  protected containers (saved encrypted first) instead of leaving them usable. Browsing
  in a protected container counts as use for the automatic lock.
- Pages of protected containers are no longer suggested in the address bar or offered
  by "Reopen closed tab", so nothing shows what a locked container had open.
- The browser sends much less to its own interface: tab icons only when one changes, the
  link under the pointer on its own, and one update for changes made together. With 20
  tabs, moving the pointer over links sent about 2.3 MB of data a second to the
  interface and now sends about 4 KB (`results/uistate-*-2026-12-01`).
- New tabs use much less memory: the new tab page's photo is served once by the browser
  instead of being copied into every new tab's address. With ten new tabs the browser
  held about 205 MiB less (`results/ntp-*-newtab10-2026-12-01`).
- Downloads no longer touch the disk on the window's thread: finding the download folder,
  creating it, choosing the file name and opening the folder in the file manager happen in
  the background, so a slow or network disk no longer freezes the window.
- The browser no longer contacts Google on its own: no component updates (certificate
  revocation lists included, see the setting), network time, spelling dictionaries, "AI
  mode" eligibility checks, Safe Browsing list updates (refused by Google in this build)
  or preconnections to Google as search engine. Hyperlink auditing (`<a ping>`),
  translate, network prediction (preconnect and prefetch on pages too), and the
  remaining Privacy Sandbox APIs (Topics, Attribution Reporting, Fenced Frames,
  Protected Audience) are off. The filter-list downloads remain.

- A click on the shield in the address bar opens its card; allowing ads on the site is a
  switch in the card instead of the click itself.
- The lock and the shield are easier to hit: the lock answers from the bar's start to the
  address text, the shield from its icon to the bar's end. Only the icon lights up.
- Pages no longer show Chromium's own context menu; the browser's menu replaces it,
  in the browser's light or dark theme.

- The browser UI is a sidebar on the left (navigation, address bar, tabs, downloads)
  instead of a bar on top, and the page sits on the window background with a margin
  and rounded corners.
- The address bar shows a lock for HTTPS pages, a warning sign for other pages, and a
  search icon while typing or on an empty tab.

- The memory budget counts anonymous and shared memory plus the compressed size of
  swapped-out memory, and no longer counts clean file cache (the mapped CEF library),
  which the kernel can drop at any time.
- A discard waits at least 4 seconds after the previous one, so freed memory is
  measured before discarding more.
- The extension system is disabled (`--disable-extensions`); the built-in PDF viewer
  keeps working. This removes a background service worker process.
- The spare pre-launched renderer and the back/forward cache are disabled.
- Freed memory goes back to the system: CEF's processes use glibc malloc, which kept
  it. Large allocations get mappings of their own, and the browser and renderer
  processes trim their heaps every 5 seconds. Five heavy tabs use about a quarter less
  memory.
- The processes without a trimming thread (network, GPU, storage, audio) now also
  trim their heaps, at most every 5 seconds while they are active. The network service
  held about 65 MB less with twenty live tabs; the others did not change measurably.
- Chromium's built-in "Gemini in Chrome" component extension no longer starts. It ran
  a background worker in its own process that google.com pages could message.
- On Linux with a systemd user session, the browser runs in a systemd scope of its own
  with one cgroup per renderer. Memory compression takes memory only from the renderers
  of tabs that have been in the background for at least 10 seconds and are not loading
  or playing audio, never from the visible tab, the browser or the GPU process. It now
  also works when the browser is started from a terminal, where renderer memory was
  never compressed before. Chromium logs a `UnitExists` error at startup, because the
  browser creates the scope Chromium would otherwise create; this is expected.
- Memory compression pauses while zram swap is full, and the browser says so; over
  budget, tabs are discarded instead.
- Process listings (`ps`, `top`) show each browser process's type, as in Chrome.
- When the governor discards a tab whose service worker is still running, the worker is
  stopped once the tab has closed, unless another open tab shows the same site. The
  tab's renderer and its memory are released within a few seconds instead of after
  Chromium's 30-second idle timeout. The worker restarts by itself the next time the
  site needs it.
- Memory measurement uses less CPU: inside its own scope the browser lists its processes
  from its cgroups and skips walking their page tables while its memory does not change.
- The browser UI is written in TypeScript with SolidJS and built into one self-contained
  HTML page. Only the parts of the bar that change are updated, instead of rebuilding
  every tab on each state change. The commands and state it exchanges with the browser
  are typed from the Rust definitions.
- Links and popups opened from a tab in a group join that group, and a new tab opened
  while the active tab is in a group goes after the group instead of splitting it.

- The top bar is always shown across the whole window, above the sidebar and the
  pages, as the window's title bar: home, back, forward and reload at the left, the address field centred over the page when it is set to the top, and on Windows
  minimize, maximize and close at the right. On Windows the window has no system frame;
  the bar's empty space moves the window, snaps it and maximizes it on a double-click
  (see `docs/adr/0015-top-bar-as-the-window-title-bar.md`).
- Sidebar: the widgets are gone; the workspaces sit in the footer between the profile
  menu and downloads, without the add button, and clicking the current one opens the
  workspace list; the link under the pointer floats above the footer. Icons are
  MingCute's; pages without a favicon show a globe; private tabs show an incognito hat;
  tab groups are cards a step lighter than the sidebar, with an open or closed folder
  and no tab count. The theme, settings and compact buttons left the footer for the
  profile menu. The address bar's site button is a globe and the shield is filled;
  their cards drop the coloured badge, put each section in a block of its own and fold
  the certificate's details.
- Compact sidebar: the workspaces are a column of icons.
- Saving a password: the save card hangs from the address field, names the site in its
  title and lets the user name be corrected; "Never for this site" moved behind the
  card's "more" button. With no saved passwords yet, the same card asks for a password
  to protect them ("Use a security key or this computer instead" for the other ways),
  then shows the new recovery code, and ends with a short "Saved for <site>".
- The saved passwords' keyring always gets a recovery code when it is created, also
  when it starts with a password. The card shows it once, with a Copy button (the
  clipboard is cleared after 30 seconds); "I wrote it down" can be pressed after a copy
  or after three seconds.
- The login dropdown lists the user names without repeating the site under each, links
  to "Manage passwords…", and draws its rows dimmed until it takes a choice. Its
  "Unlock saved passwords" row opens into the unlock card in the dropdown's place
  ("Unlock saved passwords / to fill <site>"), which turns back into the user names once
  unlocked. Without room below its field it opens above it and grows upwards.
- Unlocking: a wrong password shakes the card and stays selected to be typed over
  ("Wrong password. Try again."); after too many, the card counts down to the next try
  and holds the Unlock button until then. A new password typed twice that does not match
  clears only the second field ("Does not match the first one"), and a strength hint
  shows under the first.
- Password cards open and close with the menus' motion and change size smoothly from
  one step to the next instead of jumping; a card opened from the settings hangs below
  the row it came from instead of covering the page's title.
- Settings › Passwords & keys: the saved passwords come first with their state and Lock
  (which locks only them) or Unlock, the ways to unlock folded under "Ways to unlock…",
  the saved logins next, and "Rotate keys" under Advanced. Protected containers'
  keyrings list only their ways to unlock; they are locked, unlocked and created in
  Containers. When a button's action fails, the reason shows at the top of the section.

### Fixed

- The new tab page's favourites widget shows bookmarks and pinned tabs side by side when
  it is wide enough, so a few of each fit its usual size; at its default size on the
  Classic board it showed a scroll bar as soon as both were there.
- The plugin install card dims the settings behind it, and a long list of commands or
  widgets it adds shows as a count ("6 commands") that opens to list them; menu entries
  are still listed one by one with the page data each gets.
- The shield and lock cards are as tall as their content, up to the window's bottom
  edge, instead of stopping at 560 pixels; the shield card cut its last row in half in
  a 900-pixel window. When the window is too short, the card's foot fades out while
  more is below.
- When the page that had the keyboard focus was hidden without the next page asking for
  it (a plugin opening a tab in the background, a tab moved to another window), the
  focus went to the top bar's Home button, which showed a focus ring; the page shown
  now takes it.
- Requests the browser makes itself (search suggestions, plugin marketplaces, files the
  upload menu fetches from a link) now send Global Privacy Control (`Sec-GPC: 1`) while
  it is on, as the tabs do; they sent none before.
- The mark of a tab opened by another program now sits on the tab's icon. In the compact
  sidebar it pushed the icon out of the column of the other tabs, next to the bookmark
  ribbon it jumped sideways whenever the ribbon showed on hover, and a pinned tab lost
  it altogether; pinned tiles now show it, and their tooltip says so.
- Scriptlets ignored the 31 resources uBlock Origin still registers the older way (29
  scriptlets and 2 shared functions), so every rule naming one of those scriptlets did
  nothing: on YouTube the rules that rewrite the player's ad data in its network
  responses (`trusted-replace-xhr-response`, `trusted-rpfr`), stop the page from taking
  an untouched `fetch` from a new frame (`trusted-prevent-dom-bypass`) and speed up a
  17-second timer (`nano-stb`). They are now loaded; 7 of them need an isolated world
  and are still left out.
- The shield and lock cards opened up to a pixel to one side of their usual place when
  the icon was held down a moment, which could leave the shield's card edge less than
  its margin from the icon's centre.

- An installed plugin was turned off as "added or changed outside the browser" after a
  restart when, in a session in which the saved passwords stayed locked, one of its
  grants was revoked, a protected container was turned off for it or deleted, or it or
  one of its event kinds was turned off. Such changes now only take access away and
  are accepted; one that adds anything still turns the plugin off. See
  `docs/adr/0067-plugin-changes-while-the-keyring-is-locked.md`.
- Closing a tab no longer shows its row twice. A row closed with its button, a middle
  click or the tab menu came back at full size for a moment after it had collapsed,
  then faded again while the rows below jumped back and slid up a second time; a tab
  closed with Ctrl+W left a fading copy that the row below slid over. The row now
  collapses once and the rows below close the gap with it, and the highlight of the
  active tab stays in place for the tab shown next. Several tabs next to each other
  closed with Ctrl+W collapse as one block.
- Downloads started in a pop-up window (a sign-in or "export" window) are saved;
  before, every one was cancelled. They go where a download of the tab that opened
  the pop-up would: its container's own folder, the browser's folder otherwise, with
  the same safe file names, and they are listed in the downloads sheet.
- A download in a container or a private tab no longer takes the place of another
  session's download in the downloads sheet: each container and private session
  counted its downloads from one, so their first downloads shared a number, and the
  later one replaced the earlier one's row, which could then no longer be opened,
  paused or canceled from the sheet.
- In a Wayland session, a page asking to share the screen is refused at once, and a
  notice explains that screen sharing isn't available in Wayland sessions yet and
  why. Before, the browser asked, and after "Allow" the page got a picture that ended
  at once. X11 sessions are unchanged.
- File choosers work on desktops whose portal checks which program asks
  (such as xdg-desktop-portal 1.22); before, every chooser failed with "Portal
  operation not allowed: Unable to open /proc/<pid>/root" and nothing was chosen. The
  browser's memory stays closed to other programs: each chooser is asked by a small
  helper process of the browser, which ends when the chooser closes or the browser
  quits.
- A file chooser closes when the page that opened it goes: its tab is closed or it
  loads another page. Before, it stayed open until answered, and the answer went
  nowhere.
- On X11 the system's file chooser belongs to the browser window that asked: the
  desktop places it above that window and keeps it there. On Wayland it is still not
  tied to the window (CEF gives no handle the desktop could use).
- "Choose a file…" in the settings (importing a backup, installing a plugin) opens the
  system's file chooser; before, nothing happened.
- "Choose a folder…" in Settings, Sync opens the system's folder chooser; before, it
  closed the browser.
- Plugins no longer learn that private tabs exist unless you allow them there: no
  event about a private tab or a private group reaches them, not even its id, so they cannot tell when private
  browsing happens or how much. Before, they were told of private tabs' opening,
  loading, moving and closing, without their addresses.
- An installed plugin's settings category marks every permission that asks with a
  hold to confirm, including scripts in the pages' own code and scripts on every site;
  before, only the sensitive ones were marked.
- Text on the accent colour (link hints, drag badges) is readable with every accent:
  it is black where white text would fall below 4.5:1, which is the case for every
  accent swatch, and stays white on High contrast's accent.
- Starting the browser again while it runs on the same profile no longer opens a
  window with Chrome's new tab page in the running browser. Before, the stray window
  kept the browser running after its last tab was closed. That start now says it was
  handed to the running browser instead of "CEF failed to initialize".
- Such a second start no longer deletes the running browser's Chromium history
  database or moves and deletes containers' data before it gives up; only the browser
  holding the profile does that cleanup.
- The page shown after a tab's process ended had no card behind its text; it and the
  page shown for a stopped address now look like the error page, with the blurred
  photo, a glass card and a symbol, in the light and dark themes.
- In split view the gap between the pages no longer shows a white strip: the divider
  takes the window's colour and follows theme changes, and it no longer hides the inner
  edges of both pages' frames.
- Clicking a `mailto:`, `tel:` or other link to another program no longer replaces
  the page with an error page, losing what was typed into it. The tab asks whether to
  open the link in the desktop's program for it. A page cannot open one without a
  click, and links to schemes whose programs have been used to run code from a link
  (`ms-msdt:`, `search-ms:` and a few others) are never opened.
- The Chrome Web Store no longer seems to install extensions: its "Add to Chrome"
  buttons are turned off and a notice says that Chrome extensions cannot be installed,
  that the browser runs plugins instead, and where extension authors find the porting
  guide. Before, the button opened Chromium's own install dialog and, when accepted,
  downloaded the extension, which Chromium then refused without telling the user while
  the store waited forever. The "Add to Chrome" button now says why on hover ("Chrome
  extensions aren't supported in this browser") and stays off even if the store turns
  it back on.
- The protection of an exported backup is chosen in a list like the other settings;
  its two radio buttons were drawn as large circles.
- A window cannot be made smaller than 468 by 348, and a restored window comes back at
  least that large and on a display (the primary one when its own is gone), whatever
  size and position its saved session holds. Before, a saved session could bring a
  window back 1 by 1 or off every display.
- Importing from Firefox reads its bookmarks and cookies again: databases Firefox
  keeps in write-ahead-log mode (all of its own) failed with "not a readable
  database: unable to open database file".
- A plugin's text field has the interface's look, a list row in a plugin or a site card
  puts its icon beside its text, and a plugin loaded for development no longer has its
  mark in the middle of its modal's title bar.
- Menus show a group's items with the folder groups have in the sidebar, no longer with
  the workspace icon.
- A page in full screen fills the window again, also in split view: the sidebar's
  space and the page's edge stayed around it.
- Switching to a tab in split view gives the keyboard to that page; it could go to the
  other one.
- A plugin's notice no longer has its title under the sheet's handle, and its text lines
  up with the sheet's edges.
- Importing from Firefox brings the tabs of the previous session when Firefox was
  started without restoring it (they wait behind "Restore previous session"), not only
  the tabs opened since.
- A login checked against the saved passwords after its save offer had gone (its tab
  closed right after signing in) or had been replaced by a newer one no longer opens a
  save card with nothing in it. That empty card was never drawn, but it kept the saved
  logins' dropdown from opening on any site until another password card replaced it.
- In a tab whose page the browser had once looked into from a world of its own (as it
  does before putting a background tab to sleep), every later page got the login script
  and the clipboard guard twice: each submitted login was reported and checked twice,
  and each focused login field asked for its saved user names twice. They now run once
  per page.
- Closing the window while sleeping tabs were open (tabs put to sleep to save memory,
  restored from the last session or imported from another browser) no longer crashes
  the browser on its way out, which also made the next start report that it had not
  closed properly.
- The profile no longer keeps a list of the sites visited in Chromium's preferences:
  Chromium recorded a site engagement and a media engagement entry for every site, and
  the client hints of sites that asked for them and the directory last picked in a
  site's file chooser, in the default profile and in
  containers, and wrote them at exit. The browser now
  empties them at start and before it exits; while it runs, they can still be in the
  file between Chromium's saves.
- A request the browser cannot describe and denies without asking (MIDI system
  exclusive messages, for example) is no longer remembered as blocked for the site in
  the profile; like an answer given once, the denial lasts the visit.
- Forgetting a camera or microphone answer in the lock card of a protected container
  at level "passwords" stops the stream the site was running, as it already did
  elsewhere.
- A plugin marketplace whose server answers with a redirect is refused with a message
  that says so, instead of "network error -3".
- Reload on the error page loads the address again; it used to show the error page
  again, so a page that failed while the network was down never came back with Reload.
- While a tab is dragged, the place to drop it to pin it shows only a pin: its text no
  longer shows through the dragged tab's image.
- Dragging the last tab (or the one above it) no longer pins it when it is let go where
  it was grabbed: the place to pin takes a tab only once the pointer has been brought
  to it, and looks dimmer until then.

- Clicking the profile button or the container picker button while its menu is open
  closes the menu instead of opening it again.
- The active tab's highlight no longer stops at a stale place, or passes over the new
  tab row, when a tab is opened or closed.
- A closing menu no longer leaves a box in the window's colour behind for a moment.
- The settings page's scroll bar is visible in the light theme; it was white on white.
- An answer to a location, notification, clipboard or multiple-downloads prompt given
  once is no longer remembered for the site: Chromium kept it in the profile and answered
  the site's later requests itself, across restarts. Answers it kept that way before this
  version are cleared at startup.
- Locking a protected container at level "everything" no longer aborts a libcef built
  from source; the stock libcef only logged an error for it.
- A window with private tabs no longer aborts a libcef built from source with the
  browser's patches (ADR 0037).
- Menus, site cards, password cards and address suggestions open sooner, without waiting
  for a picture of what is under them. They no longer cast a shadow past their edges; a
  thin border sets them apart, and menus have smaller corners.
- Menus, site cards, password cards and address suggestions show their box from the
  first frame they appear, instead of a plain rectangle in the window's colour or a box
  fading in over one; a menu's rows ease in. Their opening animations no longer play
  partly before they are on screen, and address suggestions that grew while they were
  drawn no longer open without the cover that hides their first frames.
- The address bar kept showing the previous page's zoom after a navigation, and did not
  show a zoom set by Ctrl+wheel. It now shows the zoom Chromium applies: each site keeps
  its own until the browser closes.

- Containers kept nothing: their cookies and site data were held in memory only and
  were gone after a restart, without a warning. A container now keeps them in its own
  directory of the profile (`container-<id>`); data in the old place
  (`containers/<id>`) is moved there at start. Protected containers stay in memory only
  until their data can be kept encrypted. If a container's data cannot be opened, its
  tabs do not open and the window says why.
- Clicking a row of the saved-logins list under a login field ("Unlock saved
  passwords", a saved user name, "Use a strong password") with the mouse did nothing:
  the list closed as the button went down. It now acts on the click, and typing goes on
  in the page's field afterwards.
- A row chosen in that list that could not be acted on (a login deleted meanwhile, a
  keyring that could not be asked for) did nothing; the window now says why.
- Settings › Containers said to open a container from the new tab row's right-click
  menu; it is the box button next to "New tab" (Ctrl+Shift+E).
- DevTools opened from Inspect sometimes kept Chromium's appearance instead of the
  browser's, mostly on a busy machine.
- The memory budget stopped working, and no tab was discarded or compressed, when
  another program (such as a process manager that groups processes by name) moved the
  browser's processes out of the systemd scope the browser creates for itself. The
  browser now says so in a warning and measures its processes wherever they are.
- Settings changed in quick succession could be saved out of order, leaving older
  settings in `settings.json`, and a change made just before closing the window could be
  lost. `settings.json` is now also flushed to disk before it replaces the old file.
- Showing the downloads folder no longer leaves an exited `xdg-open` process behind.
- Opening the settings while a page had the keyboard focus left the focus on no part of
  the window until a click; the settings now take it, and give it back to the page when
  they close.
- The icons of saved passwords (the "Passwords & keys" settings entry, the unlock
  methods, reveal) were drawn as a speck and looked missing.
- When a password card (save, unlock, TPM access), a site card or a menu closes, the
  keyboard focus goes back to the page or the browser UI that had it; before, keys
  could reach nothing until something was clicked. After unlocking saved passwords from
  a login field's dropdown, the dropdown that opens again works with the arrow keys and
  Enter.
- A login field that gets the keyboard focus back (after a card or menu closes, or when
  the window is raised again) no longer opens its dropdown again; clicking the field
  still does.
- Buttons reached with the keyboard show a focus ring in the interface's own style;
  buttons such as a page dialog's showed Chromium's default ring instead.
- Find in page highlights the first match as soon as something is typed and counts from
  it ("1/3"); it used to show "0/3", with no match highlighted, until Enter was pressed.
- Chromium no longer keeps visited addresses in its own history database
  (`Default/History`), and no longer keeps what is typed into forms, user names
  included, in `Default/Web Data`. Both were written to the profile in plain form. The
  history database, where Chromium still records downloads, is removed at start and
  after the browser closes.

- Windows: typing a character with AltGr (`@`, `€`, brackets on many European layouts)
  no longer runs a Ctrl+Alt shortcut that happens to be bound to the same key
  (UNVERIFIED: not yet tried on Windows).
- Windows: the TPM and FIDO2 unlock methods say that they are not supported on Windows
  yet, instead of failing with a missing helper or a generic error.
- The shield's card sometimes opened where the lock's belongs, in the sidebar: a card
  now always hangs from its own icon.
- Using a site card could play the address bar's "focused" bounce: the icon that opened
  the card kept the focus and gave the bar its focused look whenever the sidebar or top
  bar got the focus back.
- A workspace's icon did not change in the sidebar after choosing another one.
- Submenus of menus opened near the bottom of a maximized window on Windows were cut
  off: menus now fit the part of the window the screen shows.
- On Windows, the rounded page corners, menus, site cards, the address bar's suggestions
  over the page and the split view divider were drawn lower than their place by the
  height of the window's title bar: a dark notch showed inside the page and menus were
  cut off.
- After Escape in the top bar's address field, the surface over the page could stay
  placed for suggestions that were gone, and take the clicks meant for the page there.
- The settings showed the compact sidebar's icon-only layout when the sidebar was
  compact.
- A collapsed group whose active tab stays visible is drawn as one card with that tab.
- A context menu opening for the first time, or in a new place, flicked for a frame:
  a plain or stretched rectangle showed before the menu. Menus now appear at their
  size, with only their opening animation.
- Clicking the lock or the shield in the address bar, or just beside them, could start
  editing the address: the icons sat inside the field's label, and once an address had
  been typed the field took the focus back with the next click anywhere in the sidebar
  or the top bar. Only the field itself starts editing now. Moving the address bar
  between the sidebar and the top bar no longer starts editing it either.
- Middle-clicking a tab closed it and then opened a new tab, and double-clicking a tab's
  close button did the same: the click landed on the space the row left behind and ran
  the empty-space gesture. Gestures now need the press itself on empty space.
- Address-bar suggestions in the sidebar pushed the tab list down; they now float over it.
- Moving the pointer over the window made the whole browser lag, the sidebar and pages
  alike, and on Wayland input and animations fell behind by up to seconds. The rounded
  page corners were drawn with over a hundred tiny native views, each examined for every
  pointer movement; each corner is now a single image.
- A page using federated sign-in (FedCM) could crash the browser, because Alloy lacks
  the dialog it opens. FedCM is disabled.
- Downloads were cancelled: the cef crate's default download handler refuses every
  download. Files are now saved to the XDG download directory (`XDG_DOWNLOAD_DIR`,
  `user-dirs.dirs`, or `~/Downloads`) under a sanitized, unique name.
- A captive portal or error page served instead of a filter list was compiled as the
  list, which silently turned blocking off. Downloads are now checked (list header, at
  least 100 rules, at most 16 MiB, HTTPS only) and a failure keeps the previous copy and
  is shown in the settings.
- The window could not be resized, maximized or minimized, and tiling window managers
  such as Hyprland floated it. It now resizes like any other window and carries the
  app id `northlight-browser` (Wayland) and WM class (X11), so window rules and
  desktop files can match it.
- Dragging a tab to reorder it was cancelled as soon as it started: pressing the tab
  moved the keyboard focus to the page, which released the press. The tab is now
  shown on press and the page gets the focus on release.
- The selection highlight stayed behind at a dragged tab's old place while the other
  rows made room, and the dragged image of the active tab was see-through. The
  highlight now goes with the tab: the dragged image carries it, opaque, a row making
  room keeps it, and on drop it glides with the tab from where it was let go into its
  new place. Dropped rows no longer flash back to their old places for the moment the
  move takes; this holds for several selected tabs and for groups too.

### Security

- An installed plugin that holds a critical or sensitive permission (scripts in pages,
  live address-bar input, private tabs, protected containers, page snapshots, reading
  the clipboard, filling logins, automation) no longer starts until saved passwords are
  unlocked in the session and the browser has checked that no other program installed
  or changed it. At start a notice names the plugins that wait and offers Unlock; they
  start right after, without a restart, and Settings, Plugins shows them as waiting and
  why. Plugins with lesser permissions start at once as before. Without Passwords &
  keys set up such a plugin does not start, critical permissions cannot be granted and
  a plugin that requires one is not installed ("set up Passwords & keys first"); when
  Passwords & keys is then set up, plugins that already held such permissions are
  turned off once and can be turned on again in Settings, Plugins. Before, another
  program of the user could add a plugin with scripts in every page, and it ran until
  the first unlock, or for good on a profile without saved passwords.
- The JSON parser the browser uses for answers from the network and messages about
  pages is updated past an advisory: crafted input could overflow its stack and end
  the browser (serde_json 1.0.157, RUSTSEC-2026-0650).
- Filter-list rules kept in the profile can no longer run uBlock Origin's trusted
  scriptlets (which can rewrite a page's forms, cookies and responses): only a copy of
  uBlock filters or Quick fixes downloaded since the browser started may, so with
  scriptlets on each start downloads those two lists again. Until it has, and without
  network, their trusted scriptlets do not run. Before, another program could add such
  a rule for any site to the stored list.
- The ad-blocking engine is no longer cached in the profile: the lists are compiled
  at each start (about 0.13 s in a release build, `results/shield-compile-2026-12-09`;
  nothing is blocked until then), and
  a cached engine left by an earlier version is removed unread. A rewritten cache was
  read without checks by the browser process.
- A backup import staged for the next start is checked again even when that start
  resumes an interrupted one. Before, the file marking an interrupted import, which
  any program of the user can write, made the browser move the staged files into the
  profile unchecked. A link or anything but a regular file in a state file's place is
  refused too. When the rest of a really interrupted import fails, the message names
  where the files it already replaced are kept.
- Sync through a folder no longer writes through a symbolic link. Whoever could write
  to the synced folder (another device of a Syncthing share, a mounted share) could put
  a link under the name of the browser's temporary file, and the next round overwrote
  the file it pointed at (any file of the user) with sealed data. Reading a synced file
  checks what it opened, so a link or a pipe swapped in after a check is refused too.
- On Windows, a copied password or recovery code is marked as private, so clipboard
  history (Win+V), the cloud clipboard and clipboard monitors that honour the mark keep
  no copy (not yet tested on Windows). Linux offers the browser no such mark, and
  copying a password or recovery code now says that a clipboard manager may keep its
  own copy.
- A page can no longer empty the clipboard by pretending to copy a disguised
  command. The browser now removes a command only while the clipboard still holds
  what the page wrote, so text the user copied in the meantime, or never replaced,
  stays. The comparison happens inside the browser's own interface; nothing of the
  clipboard is sent anywhere.
- A file name a website suggests for a download can no longer hide or reorder its
  characters: invisible format characters (right-to-left overrides and other
  direction controls, zero-width characters) become `_`, so a program named
  `invoice<U+202E>fdp.exe` is saved and listed as `invoice_fdp.exe` instead of reading
  `invoiceexe.pdf`. Saved pages, prints and files fetched in the upload menu follow
  the same rule. The downloads sheet and the upload menu show file names left to
  right. Names that use zero-width joiners (some scripts, emoji sequences) now show
  `_` in their place.
- A page's `target=_blank` links, `window.open` and forms posted to a new tab now open
  as the page's own requests: another site gets its referrer and `Sec-Fetch-Site:
  cross-site`, a form keeps its POST body, and the site's SameSite=Strict cookies are no
  longer sent. Before, the browser opened them itself, as if the address had been
  typed, which let any page send another site's Strict cookies with a request it chose.
  A page can open only web pages and blank tabs this way: `data:`, `javascript:`,
  `file:`, `filesystem:` and another site's `blob:` addresses are refused, and the tab
  says so. A link to another program with `target=_blank` is asked about like any
  other. Links opened with Ctrl or the middle button still open as before (see
  `docs/adr/0081-pop-ups-made-by-chromium-and-adopted-as-tabs.md`).
- Links to other programs refuse more schemes by default, each with its reason: Office
  (`ms-word:`, `ms-excel:`, `ms-powerpoint:`), `ms-appinstaller:`, `microsoft-edge:`,
  Windows help (`hcp:`, `ms-its:`, `mk:`, `its:`), `jnlp:`, `ldap:`, `ms-cxh:`,
  `ms-settings:`, `steam:`, and network file systems (`smb:`, `sftp:`, `nfs:` and
  similar). A one-letter scheme, which is a Windows drive (`c:/…/file.exe`), is always
  refused. Settings › Advanced › Links to other programs (also on Settings › Chromium)
  lets you ask about a refused scheme instead, or refuse one that is asked about; only
  your changes are kept, so later defaults still reach you. On Windows a link is handed
  over only to a scheme registered as a URL protocol. A link that was not opened says
  why in the tab.
- The question about a link to another program (`mailto:`, `zoommtg:`) names the site of
  the frame that asked, not the page around it, and a frame of another site (an
  advertisement inside a bank's page, say) is refused without a question. Before, such
  a frame's link was asked about in the page's name.
- On Linux, when no system keyring (the Secret Service, or KWallet on KDE) is
  available, the browser says at start, in the window and on standard error, that the
  cookies of your default session are encrypted only with a fixed key that any program
  can undo, and that only protected containers keep cookies sealed then. With a keyring
  the cookies were and remain encrypted with its key. If the session bus does not
  answer within half a second, the browser starts anyway and says on standard error
  that it could not check.
- A plugin host that another program is tracing when it finishes starting is killed
  before any plugin is loaded into it, and the browser says so. The browser also warns
  once when the system lets any of your programs attach to another
  (`kernel.yama.ptrace_scope` 0), since a program could then take over a plugin host
  in the moment before its sandbox is in place.
- On your profile the browser now starts only with the few switches it needs there:
  `--user-data-dir`, `--ozone-platform`, `--safe-mode`, `--portable`,
  `--memory-budget-mb`, `--discard-after-minutes` and `--discard-min-tabs`, besides
  links. Any other switch stops the start with an error naming it; before, only a list
  of known dangerous switches was refused, and switches such as `--ssl-key-log-file`
  (which writes the keys of every TLS connection to a file), `--disable-gpu-sandbox`
  or `--enable-logging` were accepted. Programs that start the browser with other
  switches (`--new-window`, `--incognito`) must pass links only. Throwaway profiles
  (`--user-data-dir=<empty directory>`) accept every switch as before, except the ones
  that turn the sandbox off and `--ssl-key-log-file` (see the next entry). See
  `docs/adr/0082-startup-guard-allowlist.md`.
- The browser does not start when `SSLKEYLOGFILE` is set or `--ssl-key-log-file` is
  given, either of which would make it write the keys of every TLS connection to a
  file, except in a debug build on a throwaway profile.
- The warning that another program may be injecting code also covers the variables
  that make GTK, GIO, gdk-pixbuf, the GL and Vulkan loaders load code or drivers from
  files of the caller's choice (`GTK_MODULES`, `GIO_MODULE_DIR`, `VK_ICD_FILENAMES` and
  others), when they name a file or directory that programs running as you can change.
  Values a distribution sets, such as library and module names or vendor files under
  `/usr/share`, are not reported.
- The profile's directory is private to you: the browser creates it readable only by
  your user and, at every start, removes access by other users from one that has it
  (a profile created by an earlier version with the usual umask was readable by every
  user of the machine, cookies and history included). If it cannot, it does not start
  and says why.
- A Widevine module in the profile is loaded only when protected video is on, and only
  when Google's two signatures over it (the publisher's and the Chrome Web Store's)
  check out against keys built into the browser; the bytes checked are the bytes
  loaded (with the browser's own libcef; UNVERIFIED until that build has been compiled
  and run). Before, any library named by the hint file in the profile's `WidevineCdm`
  directory was loaded into the zygotes before their sandbox started, so a program
  that could write to the profile could run code in every renderer's ancestor. A
  refused module is said on standard error and in the window. With a stock libcef the
  browser checks the profile's module once before the engine starts and moves the hint
  aside when the module is not Google's; that check can be raced by a program writing
  to the profile at the same moment.
- With the browser's own libcef, components are downloaded only over HTTPS and only
  from Google's update server; a plain HTTP download address is upgraded or refused
  (UNVERIFIED until that build has been compiled and run).
- `--allowed-components`, `--allow-widevine-cdm` and `--component-updater` are refused
  on the real profile.

- A sensitive plugin grant (such as automation) revoked while the saved passwords
  were locked came back at the next start if they stayed locked until the browser
  quit. The revocation is now kept on disk at once and applied when the grants are
  next read.
- Protected containers are hidden from every plugin, whatever it was granted, the
  permission to see private tabs included. Before, plugins were told of their tabs
  (opening, loading, moves, closing) and could list them; their menu entries,
  shortcuts, filter lists, request rules and style sheets acted there; and plugins
  allowed to read downloads learnt the names and origins of files downloaded, saved or
  printed there. Now no plugin learns that a protected container's tab or file exists
  unless you turn that container on for a plugin granted `containers.protected`, and
  nothing typed in one reaches a plugin's address-bar keyword.
- A download folder is never the browser's profile or inside it, the root of the file
  system, a system folder (`/usr`, `/etc`, `/dev` and others) or a folder the browser
  cannot write to, also when a link leads there; before, any absolute path was taken,
  so a website's file could be saved among the files the browser reads. A folder in
  the settings file that is relative, goes up with `..` or names a system folder is
  dropped with a warning. A folder path sent by the interface is taken only on
  throwaway profiles; otherwise folders are chosen in the system's chooser.
- Plugins allowed to read downloads were told of downloads, saved pages and printed
  PDFs from private tabs, by file name. They no longer learn of anything downloaded or
  saved from a private tab, or from a tab the browser could not place.
- A site that opened a file with the File System Access API shortly before the browser
  exited was still named in Chromium's `Preferences` file afterwards: Chromium wrote
  its record of the site again while shutting down, after the browser had emptied it.
  The browser now also takes Chromium's site records out of the `Preferences` files
  after Chromium has shut down and before it starts.
- On Windows an exported backup is readable only by the user and the system, also in a
  download folder other users of the computer can read; before, it took that folder's
  permissions. On Linux it already had mode 0600.
- The browser no longer starts on your profile with a command-line switch that maps
  host names to other addresses or chooses or removes its proxy (`--host-resolver-rules`,
  `--host-rules`, `--proxy-server`, `--proxy-pac-url`, `--no-proxy-server`), so a
  program that launches it cannot send your traffic through a server of its choice
  that way. A proxy set in the system's settings still applies; on a throwaway profile
  the switches still work.
- Dragging a private or container tab no longer hands its address to what it is
  dropped on (another window's page, a text field, another application); tabs of the
  default session still give theirs.
- A copied password or recovery code is cleared from the clipboard after 30 s also when
  the window it was copied in closed before: another window clears it, and if none
  can, the window says so.
- Password cards stay in their window: a card takes answers only from the window that
  shows it, a save offered in another window's tab gets a card of its own there instead
  of taking over the open one, and a revealed or copied password goes only to the
  window that asked for it, not to the one that has the focus. If that window closed,
  the password is dropped and the settings say so.
- Closing a window while its card waits for a security key's or the TPM's PIN (or for
  a touch, or for the system's access dialog) stops that step. Before, the key vault
  kept waiting for it: keyrings no longer locked, logins were neither filled nor saved
  and protected containers were not sealed until the browser was restarted.
- Scriptlet code is accepted only if the SHA-256 of every file matches the reviewed
  uBlock Origin release built into the browser (1.77.4); a file that does not match is
  refused with a message in the settings, and the stored files are checked again each
  time they are read. Scriptlets that uBlock Origin marks as needing trust run only
  from uBlock Origin's own lists, and filter arguments reach scriptlets only as strings.
- With a libcef built with the browser's keyboard lock patch, no page can lock the
  keyboard (`navigator.keyboard.lock()` is refused), so the browser's shortcuts and
  Ctrl+Shift+L always reach the browser, also from a page that went full screen. With
  a stock libcef such a page could keep them until it unlocked or was left; the
  browser now says so on standard error and in a notice at startup, and disables
  Chromium's `SystemKeyboardLock` feature, meant to keep such a lock from also taking
  the desktop's shortcuts (UNVERIFIED).
- Pop-up windows take the escape chord (Ctrl+Shift+L) and the Escape that leaves a
  page's full screen before their page sees them: Escape ends the full screen inside the
  pop-up, and Ctrl+Shift+L brings the browser's window forward with its lock card. The
  browser's other shortcuts still go to the pop-up's page.
- The check for the browser's libcef patches counts an export only if it comes from
  the libcef the browser runs on, not from another loaded library.
- An expired manifest of reviewed scriptlet releases no longer authorizes anything but
  the release built into the browser, a release a newer manifest drops is unloaded at
  once, and a clock set before 1970 is reported instead of counting as 1970 (which made
  every manifest look current). The settings say why.
- Choices made in chrome://flags and stored in the profile's `Local State` file no
  longer reach Chromium. Any program that could write that file could turn off site
  isolation, treat a plain-HTTP site as secure or ignore the GPU blocklist on the real
  profile, past the switches the browser refuses at startup.
- The zoom of each site is no longer written to the profile. Chromium kept the list of
  zoomed sites in plain text in `Preferences`; the browser removes it there, including
  what earlier versions left, and keeps the zoom in memory only.

- `--enable-media-stream` and `--use-fake-ui-for-media-stream` are refused on the real
  profile: either grants camera, microphone and screen capture requests without asking.
- `--log-net-log`, `--net-log-capture-mode` and `--net-log-max-size-mb` are refused on
  the real profile: they let a program that starts the browser record its network
  traffic, cookies and credentials included, to a file.

- The browser process can no longer be read by other programs of the user (it is
  non-dumpable): an infostealer cannot read unlocked keyrings out of its memory through
  `ptrace` or `/proc`. It also leaves no core dump the user can read.
- Keyring keys are kept on locked memory pages, out of swap and core dumps.
- The TPM is used through a small helper program next to the browser; the browser itself
  loads no TPM or OpenSSL library.
- Windows: other programs of the user can no longer open the browser process to read its
  memory or take over its handles, and saved passwords stay off, with a message, if that
  protection cannot be set up. Programs that inject through window hooks or drive the
  window are not stopped (UNVERIFIED: not yet run on Windows).
- Windows: keyring keys are kept on locked memory pages, out of the page file
  (UNVERIFIED: not yet run on Windows).
- Windows: keyrings and saved logins are kept in folders only the user (and the system)
  can open, also in a profile outside the user's own folder; a folder or file other
  accounts can open is refused (UNVERIFIED: not yet run on Windows).

- The UI page's Content-Security-Policy allows only its own inlined script and styles,
  by hash, instead of any inline code.
- The Chromium sandbox is always on; `--no-sandbox` and `--single-process` are refused.
- Remote debugging is disabled. Switches that open debugging channels, load extensions,
  weaken site isolation or TLS are refused unless the browser runs on a throwaway profile
  (`--user-data-dir` outside the real profile).
- A warning is printed when `LD_PRELOAD` or `LD_AUDIT` is set. On the real profile it
  is also shown in the window, and also covers `LD_LIBRARY_PATH` entries that a program
  running as the user could change.
- Filter lists come only from a fixed catalog of HTTPS addresses; `settings.json` can
  name lists but not addresses. Element-hiding rules are parsed as CSS when lists are
  compiled and inserted one rule at a time, so a rule from a list cannot add other CSS
  to a page. Sites where ads are allowed are kept in memory only.
- Permission requests the browser cannot describe in plain words, or that bundle such a
  permission with others, are denied without asking. Prompts of a closed tab are
  declined. "Leave this page?" no longer shows the page's own text.
- The UI's command channel is only exposed to the UI page, never to web content, and the UI
  page cannot be navigated away.
- `javascript:` and `data:` input in the address bar is treated as a search.
- Address-bar input with a user name and password (`user:pass@host`, also inside a
  search or after a keyword) or a name before `@` in a web address
  (`https://bank.test@evil.test/`) is neither opened nor searched; the browser says
  why. It never reaches the search engine.
- Search URL templates of custom engines are checked when added and when the settings
  are loaded: https only, exactly one `%s` after the host, no user name or password,
  printable ASCII and at most 2048 characters. Invalid engines are dropped with a
  warning. Choosing a search suggestion always opens a search on that engine, never an
  address it suggested; oversized or malformed suggestion answers are discarded.
- Permission requests from websites are denied until permission prompts exist.
- Popups, `target=_blank` links and "Open link in new tab" open in the session of the
  page that opened them, so a page cannot carry a private tab's cookies into the
  default session; a popup whose opener is unknown is refused.
- The browser's own UI page may write the clipboard without a click of its own, for
  menu entries such as "Copy link address", and read it for the sidebar's clipboard
  gesture; Chromium hands the contents over only while the page handles the user's
  input. Web pages keep Chromium's defaults and still cannot read it. Clipboard text
  is never logged.
