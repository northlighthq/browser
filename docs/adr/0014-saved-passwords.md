# 0014. Saved passwords

Status: Proposed
Date: 2026-11-30

This decision is security-sensitive: it decides where saved credentials live, when they
leave the browser process and what an infostealer gets. It needs review by both
maintainers before it is accepted or merged. It builds on the key vault
(`docs/adr/0008-vault.md`), whose amendment "Wiring into the browser" describes the
worker thread, the prompts, the TPM helper and the memory hardening this ADR relies on.

## Context

Saved browser passwords are the first thing infostealers collect. Chromium on Linux
encrypts them with a key from the desktop's Secret Service, which any process of the
user can ask for while the session is unlocked, or with a fixed key when there is none;
copying the profile and the key takes seconds. On every platform, Chromium also fills a
saved password into a page when it loads (when one login is saved), which lets a script
injected into the page, or a hidden form on a compromised page, harvest it without the
user doing anything.

The browser already has an encrypted keyring store whose keys are released only by an
unlock method (password, recovery code, FIDO2 `hmac-secret`, TPM with a PIN), and an
in-process surface on which the UI page draws cards over the window.

CEF does not expose Chromium's isolated worlds or its password manager; Alloy-style
browsers have no password manager at all. Whatever reads login forms runs in the page's
main JavaScript world.

## Decision

Saved logins are sealed in a vault keyring ("Passwords") created on first use with the
method the user chooses; they are offered only on the exact origin they were saved on,
after the user picks one in the browser's own dropdown, and never in private tabs.

### Storage

- One store per keyring and scope: the Passwords keyring holds the store of default
  tabs and one store per unprotected container (so a container's logins are never
  offered in another session); a protected container's keyring holds that container's
  store. Each store is one file, `<profile>/passwords/<keyring id>.<scope>.logins`,
  sealed whole with the vault's blob API under the context `saved logins v1|<scope>`.
- The plaintext (format in `crates/app/src/passwords/logins/record.rs`, golden tests) holds every
  login (id, origin, user name, password, note, created and last-used times) and the
  sites the user chose "Never" for. The list of sites is inside the sealed plaintext; the
  plaintext is padded to 4 KiB buckets, so the file size gives only a coarse count.
  Parsing is strict: bounded counts and lengths, canonical origins, unique ids and
  (origin, user name) pairs, zero padding, no trailing bytes, versioned.
- While the keyring is unlocked the vault's thread keeps an index (ids, origins, user
  names, times) in memory; passwords and notes are opened from the file when needed
  and dropped afterwards, so they do not sit in swappable heap for hours.
- The id of the Passwords keyring is kept in `<profile>/passwords/keyring`. If that file
  is missing or replaced, the browser does not make a new keyring silently over saved
  logins: it shows "Set up saved passwords" only when no Passwords keyring is recorded.
- Rotating the keys (`rekey`) re-seals every store of the keyring with the vault's
  two-phase rekey: re-sealed files are written beside the old ones (`.next`), the keyring
  file is committed, then the files are renamed; loading finishes or discards an
  interrupted rotation (tested).

### Origins

A login belongs to an origin: scheme, host and port, exactly. No public-suffix or
subdomain matching. Hosts are compared in the ASCII form Chromium commits (IDN in
punycode); anything else in a host, user info in the URL, malformed ports and every
scheme other than `https` are refused (`logins/origin.rs`). Plain `http` is refused on
anything but loopback hosts (`localhost`, `*.localhost`, `127.0.0.0/8`, `[::1]`, the
W3C "potentially trustworthy" set): the choice was between filling with a warning and
refusing, and anyone on the network can rewrite an `http` page and add a hidden form, so
a warning would only hand that decision to a user who cannot see the form. Loopback
`http` never leaves the machine (and is what the end-to-end fixtures use). Mixed content
is refused the same way: a form whose resolved `action` is not a secure origin (an
`https` page posting to `http`, or a `javascript:` action) gets no dropdown and its
submission is not offered for saving; the action may be another secure origin (a
sign-in service).

### Capture

- A login script is installed in every web document when its script context is created,
  before page scripts run (`logins/inject.rs`). CEF offers no isolated world, so it runs
  in the page's world; it takes every built-in it uses at that moment (property getters
  and setters, `addEventListener`, `querySelectorAll`, ...) and keeps its native function
  and its fill function in closures and in the renderer's Rust state, out of the page's
  reach. A page that later replaces built-ins changes nothing for it; a page can only
  make it report the page's own fields, which the page can read anyway.
- It reports trusted `submit` events, Enter in a password field and clicks on submit
  buttons, with the origin it sees, the user name and the password, in one process
  message. Logins without such an event (a script posting the fields itself) and
  sign-in pages that ask for the user name and password on separate pages are not
  seen.
- The browser process judges the message against what it knows (`logins/capture.rs`):
  the message must come from a tab (never the browser's own UI pages); the tab's
  session must not be private; the origin is taken from the URL the browser committed
  for the frame, which must be a secure origin, equal to the tab's top-level origin and
  to the origin the renderer named (a submit that raced a navigation to another site is
  dropped rather than filed under the next site); sizes are bounded.
- Then the save card asks "Save password?" (or "Update the saved password?" when the
  user name has a different one): Save, Never for this site, Not now. Nothing is asked
  when the exact login is saved or the site is on the never list. If the keyring is
  locked the card still appears and Save unlocks it first; if no Passwords keyring
  exists, Save creates one. A protected container's login is refused with a message
  while its keyring is locked, because it may only be saved in that keyring.

### Fill

- When a login field gets the focus (reported by the login script with its rectangle),
  the browser checks the frame as for capture and, if the store is unlocked, shows a
  dropdown under the field with the user names saved for that origin; if it is locked,
  one row "Unlock saved passwords". Sign-up fields get "Use a strong password".
- A row fills only after a click in the dropdown, or Enter after choosing it with the
  arrow keys (handled in the browser's key handler before the page sees the key). Both
  are input to the browser's own views, which a page cannot synthesize. The dropdown
  arms 350 ms after it is on screen (counted from when the surface shows it, not from
  when the page reported the field), so a page that focuses a field just before a click
  it lured the user into cannot turn that click into a choice. Nothing is ever filled on
  page load.
- The password goes from the vault's thread to the browser process and in one process
  message to the renderer of the frame that reported the field, only if that frame and
  the tab's top frame still show the login's origin; the renderer checks the frame's
  origin again and fills the focused form through the setters it took at the start,
  firing `input` and `change` events. It never passes through the UI page.
- Cross-origin frames get nothing: their origin differs from the top-level origin. This
  also excludes legitimate embedded sign-in frames; that is accepted.

### Chromium's form history (resolved)

Resolved by `docs/adr/0017-privacy-defaults.md`: the attempt below failed because the
cef crate passes a null error buffer, which CEF rejects. Set with a non-empty buffer,
`autofill.profile_enabled` = false keeps typed user names out of `Web Data` (end-to-end
check "the profile holds no saved password, no keyring password and no typed user name
in plain form"). Whether Chromium's popup still competes with the login dropdown was
not checked again. The original finding:

Chromium's own Autocomplete is on in CEF Alloy: it keeps what is typed into forms, user
names included, in the profile's `Web Data` database in plain form (observed: a typed
user name was found there), and draws its own popup over the login dropdown, competing
for the arrow keys. Turning it off through `RequestContext::set_preference`
(`autofill.profile_enabled`) was tried and failed without an error in CEF 158. Until
it is turned off another way, a copy of the profile shows user names typed into forms
(not passwords: password fields are never kept by it). This is a decision for the
maintainers.

### Generator

Generated passwords are 20 characters drawn uniformly from 65 (letters and digits
without `l I O 0 1`, and `- _ . ! @ # % +`), about 120 bits, with every class present
(`logins/generate.rs`, tested for length, classes, uniform draws and rejection
sampling). They go straight to the page's new-password fields; the save card follows
when the form is submitted.

### Settings

"Passwords & keys" lists every keyring with its unlock methods (add a password, a
security key, the TPM or a recovery code; remove, but never the last password or
recovery code; change a password; rotate the keys; lock now), the auto-lock time
(5 minutes to 4 hours of inactivity; the settings file accepts 1 to 720 minutes and
nothing else), "New protected container", and the saved logins: searchable by site and
user name, editable and deletable. Revealing or copying a password needs a fresh check
of an unlock method (a touch for a security key), not only an unlocked keyring. A
copied password is put on the clipboard by the UI page (Chromium writes the clipboard
only from a focused document during a user gesture) and the clipboard is cleared 30 s
later, unless another saved password was copied since. It is cleared whatever it holds
then: comparing would need reading the clipboard, which Chromium allows a page only
while it handles the user's own input (a DevTools gesture was tried and reads nothing),
so text the user copied in another program within those 30 s is lost too. The clear,
like the copy, needs the browser's UI page to have the focus at that moment; if another
program has it, the password stays (UNVERIFIED how often this happens on Wayland).
Clipboard managers that keep a history may have copied it before then; that is outside
the browser's control.

There is no export. A file of every password in plain text is exactly what an
infostealer wants, and an "Export" button is what it would press through the browser's
UI or ask the user to press. Export may be added later only behind a hardware method's
fresh check (a security key touch) and into an encrypted format.

### Events

Password commands, the cards and the dropdown are announced as silent in the event
catalog (`commands::announced`): which sites have saved logins, keyrings and typed
secrets are never passed to plugins or logged.

### Threat model

| Adversary | What it gets |
|---|---|
| Copies the profile and leaves | Keyring files (which methods each keyring has), sealed stores (a size in 4 KiB buckets), the id of the Passwords keyring, and labels saying which password slots are recovery codes. No site, user name or password without breaking a method: guessing a password at Argon2id cost (64 MiB, t = 3) per guess, or a 140-bit recovery code, or holding the security key (and touching it), or this machine's TPM with its PIN under the TPM's lockout. |
| Stays resident as the user, keyring locked | As above, plus it can watch the screen and keystrokes (X11) and wait. A typed password or TPM PIN falls to a keylogger; a security key needs a touch the malware cannot make. It can ask the browser for nothing: no command or page can open a keyring without the user's method. It cannot read the browser process's memory (non-dumpable, see ADR 0008's amendment) unless it runs as root. |
| Stays resident, keyring unlocked | The master secret is in the browser process, locked in RAM and kept out of core dumps; the process is non-dumpable, so `ptrace` and `/proc/<pid>/mem` are closed to other processes of the user. What remains: it can drive the browser's UI like a user (synthetic X11 input), it can read what is filled into a page it controls the renderer of, and it can read a revealed or copied password from the UI page's renderer or the clipboard. Revealing and copying need a fresh method check. Auto-lock bounds how long a keyring stays open. |
| A compromised or hostile web page | Only logins saved for its own origin, and only after the user picks one in the dropdown on that page. It cannot see which other sites have logins, cannot trigger a fill, and is never sent a password for another origin, also not in a cross-origin frame. |
| Root or administrator | Out of scope: it reads any process's memory. |

Not covered: a session compromised before the password was saved (it sees it typed),
copies of the keyring files taken before a method was removed (see ADR 0008), and
rollback to an older store file (undetected, as for keyring files).

## Amendment (2026-12-01): saving while locked and user-name hints

Status of this amendment: Proposed (security-sensitive; needs both maintainers). Decided
in `docs/adr/0027-locked-saves-and-user-name-hints.md`.

- With "Save new logins while locked" on (the default), Save on the save card of a
  locked keyring no longer asks for an unlock: the login is sealed to the keyring's
  inbox key and merged at the next unlock, never replacing a saved password, and listed
  for review. "Never for this site" still unlocks first.
- With "Show user-name hints while locked" on (off by default), the dropdown of a
  locked keyring shows masked user names; choosing one unlocks and fills that login,
  checked against the field's origin.
- The threat model table above gains what these add; it now lives in
  `docs/security/threat-model.md`.

## Consequences

- Saved passwords are no longer collected by copying the profile; the price is an
  unlock per session (or after the auto-lock time) with one of the user's methods.
- Fewer logins are captured than in Chrome: no heuristics for forms without a submit,
  no multi-step sign-in pages, no cross-origin sign-in frames. Saving or filling such a
  login needs the settings' editor.
- The UI page's renderer sees typed keyring passwords and PINs while they are typed,
  and revealed or copied passwords; it is a sandboxed renderer of the browser's own
  page, and the page keeps no copies, but nothing can zero a JavaScript string.
- Revisit if: CEF exposes isolated worlds (move the login script there), a review finds a
  way for a page to reach the script's functions, users need cross-origin sign-in frames,
  or export is requested (only behind a hardware check and encrypted).
