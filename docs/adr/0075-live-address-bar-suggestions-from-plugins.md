# 0075. Live address-bar suggestions from plugins

Status: Proposed
Date: 2026-12-07

## Context

Plugins reach the address bar only through `omnibox.keyword` (Medium): the user types
the plugin's keyword and a space, the text after it goes to that plugin alone, and its
answer (at most six rows of `{title, detail?, icon?, key? | url?}`) replaces the list.
Nothing typed outside keyword mode reaches a plugin, and nothing typed in a private tab
or a protected container's tab ever does ([permissions](../plugins/permissions.md),
[host-api](../plugins/host-api.md), `docs/security/claims.md`, "Plugins' address-bar
keywords").

Two first plugins show what that leaves out:

- A bangs plugin (`!w berlin`) has to be typed as `bang w berlin`: a word where every
  other tool uses a symbol.
- A calculator has to be typed as `calc 15% of 240`. The answers people expect from an
  address bar (Chrome, Firefox and Safari show calculator and unit answers for typed
  input) need the plugin to see input that carries no keyword at all.

Plugins also cannot say how important a row is, or show an icon of their own: `icon` is
a name from the browser's set.

What a plugin can do with typed text is the risk. The address bar receives addresses,
searches, and sometimes text pasted by mistake (passwords, tokens, private notes). A
plugin that sees every keystroke is an address-bar keylogger, and with any `net:`
capability it can send what it sees to that host, even inside an innocent-looking
request (the rates request of a calculator, for example). Ordering is a second risk: if
a plugin's row could become the row Enter chooses, a plugin could take over navigation
for typed addresses.

## Decision

Plugins get two ways to answer typed input without a keyword, graded by what they see,
and rows gain an importance and package icons. Enter never goes to a plugin's row
unless the user typed that plugin's keyword or prefix.

### 1. Prefixes (`omnibox.keyword`, Medium)

`contributes.omnibox` may name a `prefix` instead of, or next to, its `keyword`: one
character from `! = > # ; ~`. Input that starts with the prefix goes to the plugin
without it (`!w berlin` sends `w berlin`); the prefix needs no space after it. The
capability, its grade and its install-card text stay those of `omnibox.keyword`
("What you type in the address bar after `!`"). Prefixes are assigned like keywords: a
prefix two plugins name goes to the one with the lowest id, and the other is told once,
in the log and with a notice. The set leaves out characters that start addresses,
paths or the browser's own modes: `/`, `.`, `:`, `?` (search) and `@`.

### 2. Live input (`omnibox.suggest`, Critical)

A new capability, `omnibox.suggest`, delivers the whole address-bar input as the user
types it, numbered, as `omnibox_input { input, text, mode: "live" }`. It is graded
Critical:

- Hold-to-confirm, always: on the install card when required, in the plugin's settings
  when optional. The sheet says "Calculator sees everything you type in the address
  bar", and with any `net:` capability "…and can send it to api.frankfurter.dev".
- The plugin runs in a plugin host of its own (the catalog marks it, as it marks
  `page.scripts`).
- Never in a private tab or a protected container's tab, whatever else it holds,
  `tabs.private` and `containers.protected` included.
- Only what the user typed or pasted after focusing the field: the address the field
  shows on focus is never sent, nor input the browser filled in.
- Never input that `omnibox::has_credentials` marks (`user:pass@host` and the like,
  which is neither opened nor searched), and never input in another keyword or prefix
  mode.
- Inputs are sent as typed; the browser keeps one outstanding input per plugin, and an
  answer to anything but the last is dropped.

A plugin may hold both: the calculator requires `omnibox.keyword` with the prefix `=`
and asks for `omnibox.suggest` as optional, so it works without seeing everything, and
shows answers for plain input only for users who allowed it.

### 3. Rows: importance and icons

`SuggestionRow` gains:

- `score`, 0 to 100 (default 50): the plugin's own estimate of how likely the row is
  the one wanted. It orders the plugin's rows among themselves, and live rows against
  each other (section 4). It never moves a row above the browser's first row.
- `icon` names either the browser's icon set or a PNG in the plugin's package, decoded
  and re-encoded by the browser process as component icons and favicons are
  ([components](../plugins/components.md)), at most 64 px and 32 KiB before decoding.
  No image travels in the message: the package path is resolved at install.
- A row with no icon of its own, or one that cannot be shown, shows the plugin's mark:
  the manifest's `icon`, which the package rules already accept (at most 256 KiB),
  decoded and re-encoded the same way when its header says at most 256 px a side, and
  drawn at the row's icon size. The 64-px and 32-KiB limits are for icons a row names.
  Without a mark that can be shown, the row shows a generic plugin symbol.

### 4. Where rows go, and Enter

- **Keyword and prefix mode**: the plugin's rows replace the list, ordered by score,
  at most six. Enter chooses the first, as it does today.
- **Live mode**: the browser's own first row, the one Enter acts on (open the typed
  address or search it), stays first. Plugin rows go in one region directly below it,
  ordered by score, at most two per plugin and three in all. Enter, Tab completion and
  inline autocompletion never use a plugin row; arrows and the pointer reach them like
  any other row.
- **Late answers**: an answer drawn into the region within 150 ms of the input it
  answers takes its place there. A later one is added at the end of the list, so a row
  under the pointer or the selection never moves. An answer later than 2 s, or to an
  older input, is dropped.

### 5. Wire and SDK

- `ipc` (in `uqlock/commons`): `omnibox_input` gains `mode` (`keyword`, `prefix`,
  `live`); `SuggestionRow` gains `score` and the package form of `icon`;
  `contributes.omnibox` gains `prefix`; the capability catalog gains `omnibox.suggest`.
  A new commons tag carries them, and the browser and devkit move to it together.
- The SDK's `onOmniboxInput` handler receives `mode`; `suggest` takes the new fields.

## Consequences

- Bangs move to the `!` prefix with no new grade. The calculator works with `=` for
  everyone and answers plain input only after a hold-to-confirm.
- `omnibox.suggest` is the first capability that sees text the user has not addressed
  to any plugin. The guard rails are its grade, its own host, the private and protected
  exclusions, the credentials filter, and the rule that Enter never reaches a plugin
  row in live mode. A plugin can still learn every search and typed address of its
  user: the install sheet must say so plainly, and the marketplace's review of a
  plugin asking for it should be stricter than for any Medium capability.
- When it is built: the threat model (`docs/plugins/threat-model.md`) gains a row for
  `omnibox.suggest`; the permissions catalog, host API and events documents gain the
  new capability, prefixes, `mode`, `score` and package icons; and
  `docs/security/claims.md` gains rows with their tests (live input never from private
  or protected tabs, never the shown address, never input with credentials, Enter
  never on a plugin row in live mode, late rows never move a row in place).
- Revisit if users find the plugin region noisy (lower the limits, or show plugin rows
  only after a short pause in typing), or if a plugin case appears that needs Enter in
  live mode; that would need a new decision, not a flag.
