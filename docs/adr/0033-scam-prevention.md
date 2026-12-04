# 0033. Scam prevention without lookups

Status: Proposed; the fullscreen and keyboard lock part is superseded by 0047
Date: 2026-12-02

## Context

The product owner asked for six protections against scams, decided on 2026-12-02 with
three conditions: everything runs locally, with no lookup of a visited address on any
server (Google Safe Browsing stays off, `docs/privacy.md` section 4); warnings are rare
and name a concrete fact ("this password belongs to bbva.es and this page is
bbva-seguro.com"), never a vague "dangerous site"; and each protection has its own
setting.

What the browser already has, and what limits it:

- Every decision about a page is made in the browser process, against what the browser
  committed for the frame; a renderer may be compromised (`passwords/logins/capture.rs`,
  `docs/security/threat-model.md`). The browser sees every key a user types into a page:
  CEF calls `on_pre_key_event` in the browser process with the character and whether
  the focus is in an editable field (observed: characters typed with the real keyboard
  on the end-to-end display arrive as `CHAR` events with `focus_on_editable_field` 1;
  input sent through DevTools does not reach the handler).
- Saved logins are sealed under the Passwords keyring and opened only by the keys
  worker, while it is unlocked (ADR 0014). While locked, not even their sites are
  readable (ADR 0027). History is kept in memory for the session only, never on disk
  (ADR 0003): "frequently visited" and "visited for the first time" can only mean
  "in this session".
- The shield compiles filter lists into Brave's `adblock` engine and checks subresource
  requests only; top-level navigations are not checked (`shell/handlers/request.rs`).
  Lists come from a fixed catalog of HTTPS addresses and are validated before use
  (`security/shield/lists.rs`, ADR 0011).
- Page dialogs, `beforeunload` and permission requests are asked by the browser's own
  sheets (`shell/prompt_queue.rs`); permissions it cannot describe, keyboard lock
  among them, are denied without asking (`security/prompts.rs`).
- The escape chord, Ctrl+Shift+L, can be bound by no plugin and no user, and its key
  press never reaches a page (ADR 0032).

Findings from throwaway checks on CEF 158.0.6 (Alloy, CEF Views), made for this ADR:

- **Clipboard writes.** CEF 158 has no handler, preference or DevTools event for a page
  writing the clipboard: the write goes from the renderer to Chromium's clipboard host,
  which CEF does not expose (searched in the `cef` 158 bindings; DevTools has no
  clipboard domain). A script in the page's own world, installed from
  `on_context_created` like the login script, saw all four ways a page writes text:
  `navigator.clipboard.writeText`, `navigator.clipboard.write` with a `text/plain`
  item, `DataTransfer.setData` in a `copy` handler, and `execCommand("copy")` on a
  selected hidden `<textarea>`. Chromium adds the secure-context `Clipboard` interface
  after `on_context_created` (and after its microtasks), so those two are wrapped by
  the first task or the first trusted press or key, which always comes before a write
  (writes need a user gesture). Calling the original `writeText` of a fresh
  `about:blank` frame, synchronously after creating it, wrote the clipboard unseen.
- **Fullscreen.** `requestFullscreen()` resolves and CEF reports
  `on_fullscreen_mode_change(1)`, but the window does not become fullscreen: the tab's
  view keeps its size and the browser's own interface stays on screen. A page cannot
  cover the window or hide the address field this way.
- **Keyboard lock.** `navigator.keyboard.lock()` resolves, but with no fullscreen
  window it captures nothing, and the escape chord still opened the browser's lock
  card with the real keyboard afterwards.

Candidate threat lists, checked against each project's own pages on 2026-12-02:

| List | Licence and terms | Updates | Address | Size |
|---|---|---|---|---|
| Phishing URL Blocklist (`phishing-filter`, curben, malware-filter) | Filters CC BY-SA 4.0; built from OpenPhish ("available free of charge"), IPThreat (CC BY-SA 4.0) and PhishTank ("available free of charge"); popular domains (Umbrella, Tranco, Cloudflare Radar top 1M) are excluded from host rules. OpenPhish's terms: "You agree not to use any part of the Services for any commercial purposes"; its feed page lists the Community feed's commercial use as "Limited". | Twice a day | `https://malware-filter.gitlab.io/malware-filter/phishing-filter.txt` (five mirrors listed in its README) | 1.8 MB, 40 526 lines (16k host lines, 24k URL rules) |
| Malicious URL Blocklist (`urlhaus-filter`, online version) | Filters' README says URLhaus data is CC0. abuse.ch's own terms (effective 2025-11-04, updated 2026-10-21) say commercial use of URLhaus "may require a paid subscription, which will be managed by Spamhaus" (section 4.1), require authenticated access (2.1) and forbid using the data to train AI models without consent (7.3). | Twice a day | `https://malware-filter.gitlab.io/malware-filter/urlhaus-filter-online.txt` | about 13 MB |
| Phishing.Database (`phishing-domains-ACTIVE.txt`) | MIT | "updated regularly", no interval stated | `https://raw.githubusercontent.com/Phishing-Database/Phishing.Database/master/phishing-domains-ACTIVE.txt` (the project names `https://phish.co.za/latest/` as its official source) | 10.5 MB, 370 008 plain host names, no header |
| HaGeZi Threat Intelligence Feeds, medium | List files GPL-3.0; the README says the licence "doesn't hand you any rights in the upstream data itself"; upstream feeds' terms not stated | Daily (11:00 UTC) on GitHub | `https://cdn.jsdelivr.net/gh/hagezi/dns-blocklists@latest/adblock/tif.medium.txt` | 8.8 MB, 414 925 entries |

Sources: `https://gitlab.com/malware-filter/phishing-filter` (README, licence section),
`https://gitlab.com/malware-filter/urlhaus-filter` (README), `https://abuse.ch/terms-of-use/`,
`https://openphish.com/terms.html`, `https://openphish.com/phishing_feeds.html`,
`https://www.phishtank.com/faq.php`, `https://github.com/Phishing-Database/Phishing.Database`,
`https://github.com/hagezi/dns-blocklists`. Sizes from downloads on 2026-12-02.

## Decision

Six protections, each decided in the browser process from local data kept in memory,
each with a setting in Settings, Privacy, "Scam protection" (on by default, except the
threat lists section 6 names as off). None sends anything anywhere, and none deletes anything.
Warnings appear in one place, a warning sheet in the sidebar like the page-dialog
sheet, naming the site and the fact; actions in it are the browser's own, never the
page's. Where a protection cannot see something, this ADR says so and the claim is
not made.

### 1. A saved password typed on another site

- **Detects**: the end of what the user types into an editable field of a page, or a
  submitted login, equals a password saved for a different site, and that password is
  not also saved for the page's own site.
- **Signal**: characters from `on_pre_key_event` (`CHAR`, `focus_on_editable_field`)
  are kept per tab in a short buffer in the browser process (the last 128 characters,
  zeroed when dropped; cleared on navigation, Tab, Enter, arrows and when the tab
  changes). Once it holds at least 8 characters, the buffer goes to the keys worker,
  which compares its endings with the saved passwords (at least 8 characters long) and
  answers only with the sites whose password matched. A submitted login (the login
  script's report, which the browser already receives) is compared the same way.
  Sites are compared by registrable domain, so `login.bbva.es` and `www.bbva.es` are
  one site. Typed text never leaves the browser process; it already passes through it.
- **User sees**: "You typed the password you saved for bbva.es. This page is
  bbva-seguro.com." with "Close tab" and "It's mine, dismiss"; after a submit, "You
  sent ... to bbva-seguro.com. If this was not bbva.es, change that password there."
  The save offer for that submit is not shown, so the phishing site's origin is not
  filed under the stolen password. Dismissing it stops the warning for that pair of
  sites until the browser closes.
- **Rare**: 8 characters or more; the same registrable domain never warns; a site that
  also has that password saved never warns; one warning per tab page and site pair.
- **Locked**: the saved passwords cannot be read, so the check compares truncated
  salted hashes of them instead, only when a password field is left or a login is
  submitted, and the warning says the text "may be" a password saved for another
  site, without naming it (section 7). First proposed and left to the maintainers,
  because the hashes are a new storage format and an offline target for the
  profile-copying infostealer this browser is built against (threat model, first
  row); the product owner decided for it on 2026-12-02 with the limits section 7
  states.
- **Not covered**: the page sees every key itself and can send the password before the
  warning; the warning can stop the user from submitting or prompt a change, not stop
  the page. Pasted passwords are seen only when submitted through a form. Passwords
  typed into another program are not seen.
- **Setting**: "Warn when a saved password is typed on another site".

### 2. Look-alike addresses

- **Detects**, on every top-level navigation and redirect, before it starts: (a) a host
  whose name, decoded from punycode and with confusable letters mapped to the Latin
  letters they imitate (a hand-written table of the Cyrillic, Greek and Armenian letters
  in Unicode's confusables data that imitate Latin ones, and the digits 0 and 1),
  equals a known site's while the registrable domains differ; (b) a registrable domain
  whose name mixes Latin with Cyrillic, Greek or Armenian letters in one label, or is
  written entirely in such letters that imitate a Latin name under a Latin top-level
  domain; (c) a registrable domain one edit (insertion, deletion, substitution or
  transposition of neighbours) away from a known site's, under the same public suffix,
  with names of at least 5 characters.
- **Known sites**: bookmarks, sites with saved logins (only while the Passwords keyring
  is unlocked: their sites are sealed otherwise), and sites with at least 3 pages in
  this session's history (the history keeps each address once, so pages stand in for
  visits). Kept in memory, rebuilt from those sources; nothing new is stored.
- **User sees**: the navigation is replaced by the browser's own page (like the error
  page) saying, for example, "paypa1.com is not paypal.com: its name differs by one
  character (1 in place of l) from paypal.com, a site you saved a password for", and
  the warning sheet offers "Go to paypal.com", "Go back" and "Continue to paypa1.com".
  Continuing allows that site in that tab until the browser closes (memory only).
  "Go back" closes a tab that has nowhere to go back to; "Go to" opens the bookmark,
  the saved login's origin or the most recent page of the imitated site.
- **Rare**: a known site never warns about itself; two known sites never warn about
  each other; names under 5 characters are not compared by edits.
- **Setting**: "Warn about addresses that imitate sites you use".
- **UNVERIFIED**: how often edit distance 1 hits legitimate pairs among real users'
  bookmarks; the table covers the common Latin imitations, not all of Unicode's
  confusables.

### 3. Commands put on the clipboard (ClickFix)

- **Detects**: text a page writes to the clipboard (mechanism above) that is a command
  for a shell or the Run dialog and also hides or obfuscates what it does. A command
  alone does not warn: install instructions copy `curl ... | sh` (rustup) or
  `iwr ... | iex` (Scoop) on purpose.
- **Signal**: the text is normalized (NFKC-style folding of full-width forms, zero-width
  and bidi characters removed, `^` escapes removed, confusable letters mapped) and
  judged by a pure function. A command (`powershell`, `pwsh`, `cmd`, `mshta`,
  `rundll32`, `regsvr32`, `msiexec`, `certutil`, `bitsadmin`, `wscript`, `cscript`,
  `curl`, `wget`, `bash`, `sh`, `osascript`, ...) warns only with one of: a hidden
  window (`-w hidden`, `-WindowStyle Hidden`), an encoded command (`-enc` with base64,
  `FromBase64String`, `base64 -d |`), download-and-execute by a tool install
  instructions do not use (`DownloadString` and the other `Net.WebClient` calls,
  `mshta` or `rundll32`/`regsvr32`/`msiexec` with a URL, `certutil -urlcache`,
  `bitsadmin /transfer`; piping `iwr` into `iex` or `curl` into `sh` is what Scoop and
  rustup do, and is not a signal on its own), or a decoy: a comment after the
  command (`#`, `REM`, `::`) that mentions a robot, CAPTCHA, human or verification
  check, or a run of 20 or more spaces that pushes the command out of the Run box.
- **User sees**: the browser empties the clipboard at once and the warning sheet says
  what the page copied: "bad.example put a command on your clipboard that downloads and
  runs a program, hidden behind the text "I'm not a robot". The browser removed it.
  Never paste commands a page asks you to run." The command is shown, escaped and cut.
- **Rare**: only page-made writes (not the user's own copy of a selection) are judged;
  a command needs one of the signals above.
- **Setting**: "Remove commands that pages copy to run".
- **Not covered, stated in the claim**: a page written against this browser can write
  unseen (a fresh frame's original functions, a compromised renderer); the wrapped
  functions are visible to pages (`toString`), which tells this browser apart; a command
  typed by the user from the page's instructions is not seen.

### 4. Pages that keep the user from leaving

- **Detects**: a page that shows more than 3 dialogs (`alert`, `confirm`, `prompt`,
  "Leave this page?") within 10 seconds; repeated permission requests.
- **What happens**: after the limit, the page's further dialogs are suppressed
  (`suppress_message` for `alert`, `confirm` and `prompt`; "Leave this page?" is
  answered "Leave") until the tab shows another site (a page that reloads itself, or
  shows its dialogs from frames of other sites, stays stopped), and the warning sheet
  says "bad.example opened 4 dialogs in 10 seconds; its further dialogs are not
  shown", offering "Close tab". A permission request is denied without asking while
  the same request from the same origin waits in that tab, and when the user refused
  it on that site in that tab before. Chromium already remembers a refused request
  that goes through its permission prompts (geolocation, asked again on the same page
  with this rule off, was denied without a prompt); the rule matters for camera,
  microphone and screen capture, which CEF asks for separately and Chromium does not
  remember.
- **Escape**: the escape chord, which the page never receives, frees a page that
  shows signs of trapping the user: the page is in fullscreen, one of its dialogs is
  shown or waits, or it went over the dialog limit in that tab (counted with the
  setting off too). Then the chord leaves page fullscreen, declines the active tab's
  waiting dialogs and suppresses further ones on that page. A press on any other page,
  to look at the lock card, changes nothing about its dialogs (decided 2026-12-02 by
  the product owner: a site's `confirm()` must keep working after the user merely
  checked its lock). The lock card offers "Close this tab" in both cases, which closes
  the tab without running its `beforeunload` handler.
- **Fullscreen and keyboard lock**: as found above, neither takes the window in CEF 158
  Alloy Views; no further measure is needed today. If a CEF update makes page
  fullscreen take the window, this ADR must be revisited (the escape still leaves it).
- **Rare**: legitimate pages seldom show four dialogs in ten seconds.
- **Setting**: "Stop pages that flood you with dialogs".
- **UNVERIFIED**: pointer lock (asked as a permission first) released by the escape
  chord: the lock card takes the focus, and Chromium releases pointer lock when the
  page loses the focus; not observed on the end-to-end display, which has no pointer
  lock.

### 5. Dangerous downloads

- **Detects**, from the suggested file name, the platform and the tab's site:
  (a) a deceptive name, on any platform: a document, image, audio or video extension
  followed by an executable or script one (`invoice.pdf.exe`, `photo.jpg.desktop`), a
  run of spaces before the last extension, or bidi controls in the name (a right-to-left
  override can show `invoice‮fdp.exe` as `invoiceexe.pdf`); (b) a type that runs on this
  platform and has almost no legitimate download use (Windows: `.lnk`, `.hta`, `.scr`,
  `.pif`, `.cpl`; Linux: `.desktop`); (c) any other type that runs on this platform
  (Windows: `.exe`, `.msi`, `.bat`, `.cmd`, `.ps1`, `.vbs`, `.vbe`, `.js`, `.jse`,
  `.wsf`, `.jar`, `.iso`, `.img`, ...; Linux: `.sh`, `.run`, `.AppImage`, `.deb`,
  `.rpm`, `.bin`, `.jar`) from a site that is not bookmarked, has no saved login and
  was not visited before in this session (fewer than two of its pages in the session
  history: the page that offers the download is one). The site is the page's, where
  the user clicked, not the download server's, which is often a CDN. A run of blanks is
  two or more; invisible fillers (Braille blank, Hangul fillers, zero-width
  characters) count as blanks.
- **User sees**: the download is saved as usual and never deleted or opened; its entry
  in the downloads sheet says why ("invoice.pdf.exe is a program named like a PDF
  document"), and the sheet opens.
- **Rare**: (c) needs both a runnable type and a first visit; types that cannot run on
  the platform (`.exe` on Linux) warn only through (a).
- **Setting**: "Mark downloads that are programs in disguise".

### 6. Threat lists

- **Detects**: a top-level navigation or redirect to an address that a threat list
  matches. Threat lists are compiled into an engine of their own, apart from the ad
  and tracker lists, so turning ad blocking off, "allow ads on this site" or an ad
  domain never shows a threat page. Host-only lines (most of each list) are compiled
  as host rules, never as text matched anywhere in an address.
- **User sees**: the browser's own page: "bad.example is on the Phishing URL Blocklist
  (malware-filter), updated 2026-12-02, as a phishing site", with the warning sheet's
  "Go back" and "Continue to bad.example", which allows that host in that tab until the
  browser closes.
- **Lists**: added to the filter-list catalog under "Threat lists", downloaded whole
  like the others (daily, the update request carrying no address the user visited),
  each with its licence and attribution in the settings, whether the list is on or off.
  **`phishing-filter` is on by default; the others are off**, with the reason shown:
  `urlhaus-filter` (abuse.ch's terms), HaGeZi TIF (upstream terms unknown), and
  Phishing.Database (MIT, but 370 008 plain host names with no header, which the list
  validator refuses and the engine would hold in memory at an unmeasured cost; not
  added until a host-list format and a memory measurement exist). Turning one on is the
  user's choice.
- **Decided 2026-12-02 (product owner): `phishing-filter` on by default.** The list was
  first proposed off because OpenPhish's terms forbid commercial use. The reading
  adopted is that this browser, free and open source, with no paid tier, no
  advertising and no sale of data, makes non-commercial use of OpenPhish's data when
  it downloads the list for its users; the list's own licence (CC BY-SA 4.0) asks for
  attribution, which the switch shows. This is the project's reading of the terms, not
  legal advice, and no lawyer has reviewed it. It is revisited if the project gains a
  commercial side (a paid edition, sponsorship tied to the feature, a company shipping
  the browser), if OpenPhish's or PhishTank's terms change, or if OpenPhish objects.
  `urlhaus-filter` and HaGeZi TIF stay off. The default applies to new profiles (and
  to settings files that name no lists); a profile whose settings already name its
  lists keeps them.
- **Rare**: the lists exclude the most popular domains; a hit names the list and its
  date, so a false positive can be reported to the list.
- **Setting**: each list's switch in Settings, Privacy, Threat lists (after Filter lists).

### 7. Saved-password tags: the check while locked

Decided 2026-12-02 by the product owner: the warning of section 1 also works while the
Passwords keyring is locked, from truncated salted hashes of the saved passwords
("tags") kept outside the sealed store. This section is the storage format and what
it gives away.

- **Tag**: the first 16 bits of Argon2id over `saved password tag v1|` followed by the
  password's UTF-8 bytes (exactly as saved: no case folding, no normalization, like
  the unlocked comparison), under a random 32-byte salt of the profile's Passwords
  keyring. The derivation is `vault::LookupKey::derive` with `vault::LOOKUP_PARAMS`
  (32 MiB, 6 passes, 1 lane), the function the user-name hints already use (ADR 0027),
  so no crate is added: 75 ms median, 82 ms at the 95th percentile on the machine of
  `results/lookup-kdf-2026-12-01`. The prefix keeps a tag from ever equalling a hint
  record's name for the same input under the same salt. Passwords shorter than 8
  characters get no tag, and typed text shorter than 8 characters is never hashed
  (section 1's `MIN_PASSWORD`).
- **Truncation, and why 16 bits.** A 16-bit tag has 65 536 values, so every tag is
  shared by a very large number of passwords: among the 95^8 = 6.6 × 10^15 strings of 8
  printable ASCII characters alone, about 1.0 × 10^11 per tag; among the 10^9
  candidates of a large cracking list, about 15 000 per tag, and about 150 000 among
  10^10. Cracking the file therefore cannot tell which of those candidates is the
  password. False positives: a typed text that is not a saved password matches one of
  N saved tags with probability 1 − (1 − 2^−16)^N ≈ N / 65 536, that is 0.015 % for
  N = 10 (one check in 6 554), 0.15 % for N = 100 (one in 656) and 1.5 % for N = 1 000
  (one in 66). That rate is why the warning says "may be". 12 bits would leave 16
  times more candidates but warn wrongly once in 41 checks at N = 100; 24 bits would
  warn wrongly once in 168 000 checks but leave only 60 candidates per tag in a list of
  10^9, close to a confirmation. 16 bits keeps false warnings rare for a few hundred
  logins and the candidates per tag in the thousands for any list worth running.
- **Sites are kept as ids, not names.** Each tag is stored with the id of its login's
  site: the first 16 bytes of the same derivation over `saved password site v1|`
  followed by the registrable domain, under the same salt. The check only needs to
  know whether a matching tag belongs to the page's own site (then it does not warn,
  as in section 1), so it derives the page's site id, and only after a tag matched.
  The file then names no site, as the hint files name none (ADR 0027): a list of the
  sites where the user has logins is what a profile-copying program collects, and the
  check is on by default.
- **Wording**: while locked the warning never says "is", and it cannot name the saved
  site: "What you typed may be a password you saved for another site. This page is
  bbva-seguro.com." and, after a submit, "What you sent to bbva-seguro.com may be a
  password you saved for another site. If so, change it on that site now." Its actions
  are those of section 1; dismissing it stops these warnings on that page's site until
  the browser closes. A submit that warns gets no save offer (while locked, the offer
  to save until the next unlock), as when unlocked.
- **When a tag is computed**: never per keystroke. Only (a) when a login is submitted
  (the login script's report, as for the unlocked check, which needs a secure origin
  and a tab that is not private), and (b) when a password field is left: the login
  script reports that the field lost the focus, or the user presses Tab or Enter in
  it. For (b) the browser hashes its own record of the keys typed since that field got
  the focus (the login script's focus report starts the record over), never a value
  the page reports; each typed text is hashed at most once, and a tab has at most one
  derivation waiting at a time (further ones are dropped), so a page cannot make the
  browser derive in a loop. While the keyring is unlocked nothing is hashed: section
  1's exact comparison runs instead.
- **Which logins**: those of the Passwords keyring's stores (the main store and the
  unprotected containers' stores), each tag labelled with its store, so a tab compares
  with the tags of the store it would compare with when unlocked. Protected containers'
  keyrings get no tags: their sites must not leave their seal. As in section 1, a page
  whose own site has a login with a matching tag does not warn.
- **Lifecycle**: tags are written whenever a store of the Passwords keyring is written
  with a login added or its password changed (a save, an edit, a login merged from the
  locked queue or kept from the review list), and removed with the login. At each
  unlock the browser compares the file with the stores and derives the missing tags
  (logins saved before the check existed, or a file that was refused) and drops the
  tags of logins that are gone; this runs on a thread of its own, about 75 ms per
  missing tag, and the vault's thread does not wait for it. Turning the check off
  deletes the file, salt included; turning it on again derives every tag anew under a
  new salt at the next unlock.
- **Storage**: `passwords/<keyring id>.tags`, a file of its own beside the sealed
  stores, written atomically (temporary file with mode 0600, synced, renamed) in the
  0700 logins directory, and read only from a regular file of mode 0600 or stricter.

  ```text
  magic        8   "NLPWTAG\0"
  version      2   1
  m_cost_kib   4   Argon2id parameters; must equal vault::LOOKUP_PARAMS
  t_cost       4
  p_cost       4
  salt        32
  count        4   0..=MAX_TAGS
  tag × count, 39 bytes each
    scope      1 + 4   0 and 0: main store; 1 and the container id
    login     16       the login's id (random)
    site      16       the site's id: Argon2id over the registrable domain
    tag        2       the first 16 bits of Argon2id over the password
  ```

  A file with another magic or version, other parameters, a count over the limit or
  that does not fit its length, an unknown scope, or the same login twice is refused
  as a whole: the browser prints a warning, compares nothing while locked, and writes
  a new file (new salt) at the next unlock. Nothing in it is trusted beyond a "may be"
  warning: a planted file can at most cause or hide such a warning.
- **What an infostealer that copies the profile gains** (threat model, first row), and
  is therefore not claimed against:
  - how many logins there are, and which of them share a site (equal site ids), but
    not which sites: each guessed site costs one Argon2id run per profile, as for the
    hint files (ADR 0027). A dictionary of the 10^6 most popular domains is about 21
    hours of one core at 75 ms per run (an estimate from the measurement above), so
    the sites among popular domains can be recovered by an attacker who spends that;
    the others stay unknown. The user names and passwords stay sealed.
  - which logins share a password: equal tags under one salt (two different passwords
    share a tag with probability 1 / 65 536; among 100 passwords, about 0.08 such
    coincidences are expected).
  - a 16-bit filter per password. Against a cracking list it narrows each password to
    about one candidate in 65 536 of the list, at one Argon2id run per candidate for
    all tags at once (10^9 candidates are about 2.4 years of one core at 75 ms, an
    estimate from the measurement above, not a measured attack); it never singles one
    out. Against a short list of candidates the attacker already holds for this user
    (passwords from another breach), it is close to a confirmation: k candidates give
    about k / 65 536 false matches, so a match among 10 is almost certainly the
    password, and the site id says on which site to use it once that site is
    guessed. That is what the decision accepts.
  - nothing that opens the sealed stores: tags are derived from the passwords, not
    from the keyring's secrets, and the vault's own Argon2id (64 MiB, 3 passes, ADR
    0014) still guards the keyring.
- **Not covered**: pages served without encryption, private tabs and password fields
  the login script does not recognize (a text field styled to hide its text) are not
  checked while locked: the login script reports focus, blur and submits only from
  secure origins of tabs that are not private. Typed text that does not start at the
  field's focus (the user clicked into the middle of it) is hashed as typed and does
  not match. A password pasted and never submitted is not seen.

## Consequences

- No protection adds a request the user did not cause, except the phishing list's own
  download, at first start and then daily, as the default ad and tracker lists do
  (`docs/privacy.md` section 4); a threat list the user turns on adds its daily
  download the same way. Every new profile also compiles and keeps the phishing list's
  engine (about 40 000 rules) in the browser process; its memory is not measured
  (UNVERIFIED).
- The clipboard guard and the per-keystroke check add work on every typed character and
  every page: a buffer append, and a job to the keys worker per character once 8 are
  typed while the Passwords keyring is unlocked. Not measured (UNVERIFIED); the worker
  opens the store per job as it does for a save check.
- The clipboard guard's wrapped functions make this browser identifiable to a page that
  looks for them.
- The warning sheet is one more thing the UI page draws for a tab; plugins that replace
  interface pieces (ADR 0032) must not be able to replace it: it carries the browser's
  trust like the dialog sheet.
- Every claim goes into `docs/security/claims.md` with its test; what is listed as not
  covered above is stated there as not claimed.
- A profile with the password check on keeps, outside the sealed stores, a 16-bit tag
  per password and an id per site with saved logins (section 7); each tag and each new
  site costs one Argon2id run (32 MiB) when its login is saved, and each password field
  left or login submitted while locked costs one more, two when a tag matches.
- Revisit when: CEF exposes clipboard writes or makes page fullscreen take the window;
  a list's terms change; users report warnings for legitimate sites (then the
  thresholds above change first); or "may be" warnings turn out frequent or ignored
  (then the tag length changes, with the arithmetic of section 7).
