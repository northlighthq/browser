# Plugins: automation API for agent plugins

Status: proposed design. Decision record: `docs/adr/0021-automation-api-for-agent-plugins.md`.
Capability: `automation` (sensitive, [permissions](permissions.md)). A plugin that lists
it runs in a plugin host process of its own ([process-model](process-model.md), section
1.1).

## 1. Goal and limits

A plugin holding `automation` can turn the browser into an AI agent's browser: open and
navigate tabs, wait for pages, read a structured snapshot of a page with stable element
references, click, type, scroll, select and press keys on those elements, take
screenshots, and handle downloads and file choosers, within the sites the user allowed,
while the browser shows that an agent is in control and offers a stop button.

What it never gets: raw DevTools protocol access, script evaluation in pages, cookies,
storage, network traffic of pages, passwords (logins go through handles,
[passwords](passwords.md)), private tabs, the browser's own pages and interface, files
on disk.

## 2. Sessions and agent tabs

- An agent acts only inside a **session**: `automation_session_start { purpose }`
  (purpose: plain text, at most 120 characters, shown in the indicator). With the grant
  option `ask_each_session` on (default), the browser shows "Let <plugin> start: <purpose>?"
  (Allow, Deny) before the session starts.
- One active session per plugin, and at most two in the whole browser.
- The session acts only on **agent tabs**:
  - tabs it opened (`automation_tab_open`), placed in a tab group named after the plugin
    with the agent colour, in the current workspace; and
  - a tab the user hands over: "Let <plugin> use this tab" in the tab's menu, or a
    plugin command the user runs while the tab is active with "on this page" semantics.
  An agent cannot act on the user's other tabs, and cannot list them.
- At most 10 agent tabs per session. Popups opened by pages in agent tabs become agent
  tabs if their origin is in scope; otherwise they open as normal tabs outside the
  session.
- A session ends when the plugin ends it, the user presses Stop, the grant is revoked,
  the plugin is unloaded or fails, or the browser shuts down. Ending detaches every
  DevTools session it used (section 9), cancels pending operations with 499 and sends
  `session_stopped` with who stopped it. The agent tabs stay open as ordinary tabs.
- Agent tabs are exempt from freezing and discarding by the governor while the session
  is active.

## 3. Site scope

- The grant's `sites` option ([permissions](permissions.md), section 3) is the scope:
  exact hosts, `*.` suffixes, or all sites.
- Every operation checks the agent tab's committed top-level origin against the scope
  at the time it runs. `automation_navigate` and `automation_tab_open` to a URL outside
  the scope fail with 403.
- If a page in an agent tab navigates itself outside the scope (a link the agent
  clicked, a redirect), the tab is **parked**: operations on it fail with 403
  `out_of_scope`, the indicator shows "Agent stopped at pay.example.net (not one of its
  sites)" with "Allow this site for this session" and "Stop". The tab resumes when it
  returns in scope or the user allows the site.
- Always outside the scope, whatever the grant: private tabs; the browser's own pages
  (new tab, error, settings); `file:`, `data:`, `blob:` top-level documents,
  `view-source:`, `devtools:` and other non-web schemes; sites on the user's "never let
  agents act here" list (plugins page).
- Cross-origin frames: a frame whose origin is in scope is part of the snapshot and can
  be acted on; a frame outside the scope appears as an opaque `iframe` node with its
  origin and no children or refs.

## 4. Page snapshot

`automation_snapshot { tab, max_nodes?, viewport_only?, include_text? }` returns a
structured, accessibility-tree-like view of the page:

```json
{
  "url": "https://shop.example/cart",
  "title": "Your cart",
  "document": "d7",
  "truncated": false,
  "viewport": { "width": 1280, "height": 720, "scroll_y": 0 },
  "nodes": [
    { "ref": "e1", "role": "main", "children": ["e2", "e3"] },
    { "ref": "e2", "role": "heading", "name": "Your cart", "level": 1, "bounds": [24, 80, 400, 32] },
    { "ref": "e3", "role": "button", "name": "Checkout", "states": ["focusable"], "bounds": [24, 600, 120, 40] },
    { "ref": "e4", "role": "textbox", "name": "Password", "value_hidden": true, "states": ["editable", "focusable"] }
  ]
}
```

| Field | Content |
|---|---|
| `ref` | Opaque element reference (section 5) |
| `role` | ARIA role or Chromium's computed role, lowercase |
| `name`, `description` | Accessible name and description, plain text, at most 200 characters each |
| `value` | Current value of form controls, at most 200 characters; omitted with `value_hidden: true` for password fields and fields whose `autocomplete` is `cc-number`, `cc-csc`, `cc-exp*`, `one-time-code`, `current-password` or `new-password` |
| `states` | From a fixed list: `focused`, `focusable`, `disabled`, `checked`, `mixed`, `expanded`, `selected`, `required`, `invalid`, `editable`, `readonly`, `hidden`, `offscreen` |
| `level`, `url` (links, in scope only), `options` (selects, at most 100) | When applicable |
| `bounds` | `[x, y, width, height]` in CSS pixels of the viewport |
| `children` | Refs, in document order |
| `text` | With `include_text`: the visible text of the node's subtree, for reading articles, at most 64 KiB per snapshot |

- Built in the browser process from the tab's DevTools session: the accessibility tree
  (`Accessibility.getFullAXTree`, which returns `backendDOMNodeId` per node) and, for
  bounds, visibility and text, `DOMSnapshot.captureSnapshot`. Ignored nodes are pruned
  and generic containers with one child collapsed, so the tree stays small.
- Limits: 5,000 nodes by default, at most 20,000; 512 KiB of text in total; at most
  8 MiB serialized; `truncated` says when a limit cut it (breadth-first, viewport first).
  The snapshot is delivered as a JSON attachment of the reply, since it can exceed a
  protocol message ([ipc](ipc.md), section 2).
- Parsing CDP's answers and building the snapshot happens on a worker thread, never on
  the UI thread.
- The same snapshot, without refs that can be acted on, is what `page_snapshot` returns
  to plugins holding `page.read` after a gesture ([host-api](host-api.md), section 3.2).

## 5. Element references

- A ref is an opaque string (`e` followed by random base64url) that the browser maps to
  (session, tab, frame, document generation, `backendDOMNodeId`).
- Stable: the same DOM node keeps the same ref within a document for the whole session,
  so an agent can take a snapshot, think, and act on the refs it saw.
- A ref dies with its document: after a navigation, or when its node is removed,
  operations with it fail with 404 `stale_ref`; the agent takes a new snapshot.
- Refs are scoped to the session: another plugin, or the same plugin in a later
  session, cannot use them. The browser holds at most 50,000 refs per session and
  forgets those of closed documents.

## 6. Operations

All take `session` and `tab`. Every input operation first resolves the ref, scrolls it
into view (`DOM.scrollIntoViewIfNeeded`), finds its box (`DOM.getBoxModel`), and checks
that the topmost node at the target point is the element or inside it
(`DOM.getNodeForLocation`); if another node covers it, the operation fails with 409
`obscured` and names the covering node's ref, so pages cannot redirect an agent's click
with an invisible overlay.

| Operation | Does | Limits |
|---|---|---|
| `automation_tab_open { url, background }` | Opens an agent tab | In scope; 10 tabs per session |
| `automation_tab_close`, `automation_tabs_list` | Close one; list agent tabs with URL and title | Only agent tabs |
| `automation_navigate { url }`, `_back`, `_forward`, `_reload` | Navigation | `http`/`https`; in scope; 30 per minute |
| `automation_wait { for, timeout_ms }` | Wait for `load`, `network_idle` (no request for 500 ms), `ref_visible`, `text_visible`, or `url_prefix` | At most 30 s; answered from page lifecycle events, never by polling the page with script |
| `automation_snapshot` | Section 4 | 2 per second |
| `automation_click { ref, button, count, modifiers }` | Mouse press and release at the element's centre (`Input.dispatchMouseEvent`) | 10 input operations per second per session |
| `automation_type { ref, text, clear_first, submit }` | Focuses the element (`DOM.focus`) and types (`Input.dispatchKeyEvent`; `Input.insertText` for text key events cannot carry) | At most 4,096 characters; refused with 403 on password fields and fields with `autocomplete` `current-password` or `new-password` |
| `automation_key { keys }` | A key or chord from an allowlist (letters, digits, Enter, Tab, Escape, arrows, Page Up/Down, Home, End, Backspace, Delete, with Shift, Ctrl, Alt) | Chords in the keymap's reserved set and browser shortcuts are refused |
| `automation_scroll { ref?, dx, dy }` | Mouse wheel at the element or the viewport centre | |
| `automation_select { ref, values }` | Selects options of a `select` by value or label, through clicks and keys | |
| `automation_check { ref, checked }`, `automation_hover { ref }`, `automation_focus { ref }` | As named | |
| `automation_screenshot { area, format, max_width }` | `viewport`, an element's box, or `full_page` (at most 10,000 CSS pixels high), PNG or JPEG, scaled to at most 1,600 pixels wide (`Page.captureScreenshot`) | 1 per second; arrives as an attachment; re-encoded at lower JPEG quality, then a smaller width, until it fits in 8 MiB, otherwise 413 |
| `automation_downloads { }` | Downloads started from agent tabs: names, sizes, states | Never paths or contents |
| `automation_dialog_answer { accept, text? }` | Answers a page dialog in an agent tab | Section 7 |
| `automation_ask { question, choices }` | Asks the user in a modal framed "<plugin> asks" | One at a time; the session waits |
| `automation_session_end` | Ends the session | |

Pages receive the agent's input as trusted input, which also gives them user
activation (popups, fullscreen requests). Install links from agent tabs are ignored
([packages](packages.md), section 4.2), and permission requests from agent tabs are
always shown to the user, never answered by the agent.

## 7. Downloads, file choosers, dialogs

- **Downloads** from agent tabs follow the grant's `downloads` option: `ask` (the
  browser asks the user, naming the agent and the file), `allow` (saved to the download
  folder), `never` (canceled). The plugin gets `download_finished` with the name and size.
  It cannot read the file (open question).
- **File choosers** opened by a page in an agent tab follow the `files` option: `ask`
  shows the browser's own chooser with the title "<plugin> wants to upload a file to
  shop.example"; the user picks or cancels; the plugin gets `file_chooser` with the
  number of files chosen, never names, paths or contents. `never` cancels the chooser.
  Plugins cannot supply files.
- **Page dialogs** (`alert`, `confirm`, `prompt`, `beforeunload`) in agent tabs are shown
  to the user as usual and reported to the plugin with their kind and the first 500
  characters of their text; the plugin may answer with `automation_dialog_answer` until
  the user does.

## 8. Indicator, stop and audit

- **Indicator**: while a session is active, the top bar shows a browser-drawn pill left
  of the window buttons (or of the trailing placements): the plugin's icon, "<plugin> is
  in control", the current action ("Clicking 'Checkout'") and a **Stop** button. It is
  not a placement: plugins cannot draw there or hide it. In the compact sidebar and in
  fullscreen it stays visible as a small pill at the top of the window.
- **Agent tabs** carry the agent colour on their row and a thin ring in the agent
  colour around the page (one image per page, drawn like the rounded corners,
  `corners.rs`; cost UNVERIFIED).
- **Stop** ends the session at once (section 2). It is also reachable by a reserved
  chord (proposed `Ctrl+Shift+.`) that plugins cannot bind, and from every agent tab's
  menu.
- **User takeover**: a click or key press by the user in an agent tab pauses the session
  on that tab ("You took over. Resume <plugin>?"); the agent's operations on it fail with
  499 until the user resumes.
- **Audit log**: every operation is recorded (time, plugin, session, tab, origin, action,
  element role and name, outcome) in the bounded in-memory log ([permissions](permissions.md),
  section 7), shown live from the indicator and on the plugin's page. Typed text is
  recorded as its length, never its content.
- **Rate limits** (initial): 10 input operations per second, 2 snapshots and 1 screenshot
  per second, 30 navigations per minute per session; beyond that 429.

## 9. Implementation

- Every agent tab gets a DevTools session held by the browser process: a flattened
  child session attached from the tab's own session (`Target.attachToTarget` with
  `flatten`), as the DevTools dock does (ADR 0013), so that detaching ends what the
  session enabled. Out-of-process frames in scope are attached the same way
  (`Target.setAutoAttach`). No remote debugging port is opened.
- `plugins::automation` maps each operation to a fixed sequence of protocol methods
  (`plan(operation) -> Vec<Method>`, pure and tested). The browser sends only methods
  from a constant allowlist, each with a comment saying why it is there:

  | Method | Stable in the tip-of-tree protocol (checked 2026-11-30)? |
  |---|---|
  | `Accessibility.getFullAXTree`, `Accessibility.queryAXTree` | No: the Accessibility domain is experimental |
  | `DOMSnapshot.captureSnapshot` | The method is marked stable, its domain experimental |
  | `DOM.resolveNode`, `DOM.describeNode`, `DOM.getBoxModel`, `DOM.scrollIntoViewIfNeeded`, `DOM.focus`, `DOM.getNodeForLocation` | Stable |
  | `Input.dispatchMouseEvent`, `Input.dispatchKeyEvent` | Stable |
  | `Input.insertText` | Experimental |
  | `Page.navigate`, `Page.reload`, `Page.captureScreenshot`, `Page.setLifecycleEventsEnabled` | Stable |
  | `Target.attachToTarget`, `Target.detachFromTarget`, `Target.setAutoAttach` | Stable |

  What CEF 158 ships is UNVERIFIED against this table. Per CLAUDE.md, code using an
  experimental method checks its result and fails visibly (503 to the plugin, a warning
  in the log), and a test covers each method so a CEF bump catches changes.
- Never sent for automation: `Runtime.evaluate`, `Runtime.callFunctionOn`, `Network.*`,
  `Storage.*`, `Fetch.*`, `Emulation.*`, `Browser.*`, `Debugger.*`, `Memory.*`, or any
  method not in the table. A test drives every operation through a recording client and
  fails if a method outside the allowlist is sent.
- Downloads and file choosers use CEF's handlers (`downloads.rs`, the dialog handler),
  not the protocol.
- Protocol messages are sent where CEF requires (the UI thread) and their answers parsed
  on a worker thread; no operation blocks the UI thread while waiting.

## 10. Reference agent plugin

A minimal plugin, built later, to prove the API. Rust compiled to WASM with the SDK.

**Scope:**

- Settings: provider kind (`openai_compatible` chat completions, `anthropic` messages),
  endpoint base URL (`https`), model name, API key (a `string` setting, stored in the
  `sealed` store), "confirm every action" (off by default), maximum steps per task
  (default 30, at most 100).
- Capabilities: `automation` (sites chosen at grant time), `net:user` (the endpoint's
  host, confirmed when the user saves the setting; [permissions](permissions.md)),
  `notify`; optional `credentials.fill`.
- Interface: a `sidebar.panel` with a task field, the transcript (the model's messages
  and each step), Stop; an `icon` in `titlebar.trailing` and `sidebar.compact` to open it.
- Loop: start a session with the task as purpose; take a snapshot (and a screenshot if
  the model supports images); send the task, the snapshot and a tool list (`navigate`,
  `click`, `type`, `select`, `scroll`, `key`, `wait`, `read_text`, `ask_user`, `done`) to
  the model with streaming; carry out the tool call; repeat until `done`, the step limit,
  Stop or an error. Before submitting a form with payment fields or a button whose name
  suggests a purchase, sending or deleting, it asks the user (`automation_ask`) whatever
  the "confirm" setting says.
- Logins: only through `credentials_*` handles when granted; it never asks the model for
  a password and never types into password fields (the browser refuses it anyway).
- Not in scope: memory between tasks, several tabs in parallel, vision-only operation,
  local model servers on loopback (refused by the network rules; open question),
  multi-agent orchestration.

**Acceptance:** on a throwaway profile, with a fixture shop site and a fixture model
server that replays scripted answers (both on loopback, allowed there), the agent adds
an item to the cart and stops at the purchase confirmation; Stop ends the session within
one second and the next scripted tool call gets 499; navigation to a fixture site
outside the scope parks the tab; the audit log lists every step; the API key is not in
any log line or event.

## 11. Threats specific to automation

| Threat | Mitigation | Residual |
|---|---|---|
| Prompt injection: page text instructs the agent | Scope limits; parked tabs outside scope; confirmation of consequential actions in the reference agent; handles instead of passwords; audit; Stop | The browser cannot stop a model from following instructions within the scope; this is on the user who granted it (product decision) |
| Agent acts on the user's other tabs (bank open elsewhere) | Agent tabs only; hand-over is a user action | |
| Page redirects a click with an overlay | Topmost-node check before every click | Pages can still change between snapshot and action (409 `stale_ref`/`obscured` surface it) |
| Agent reads passwords or card numbers from fields | Values hidden in snapshots; typing into password fields refused | Screenshots show what is on screen (masked password fields show dots) |
| Agent exfiltrates page data | Only to its `net:` hosts; the install card says it can read pages and send them there | Within scope, by design |
| Agent approves permissions, installs plugins, changes settings | Prompts go to the user; install links ignored in agent tabs; no input path to the UI page | |
| Runaway agent (loops, many tabs, high CPU) | Rate limits, tab cap, step limits in the plugin, fuel, Stop | |
| A compromised plugin host uses another plugin's automation grant | Agent plugins run in dedicated hosts, so an escape in the shared host or in another plugin's host cannot reach their memory or send requests as them ([threat-model](threat-model.md), section 4); sessions need the plugin's keyring-sealed grant and show the indicator; `ask_each_session` | An escape from the agent's own instance gains only the agent's own grants |

## 12. Tests

- unit: `plan` for every operation (iterating over the enum) produces only allowlisted
  methods; scope matching with hostile hosts (trailing dots, case, IDN, `*.` matching the
  bare domain or not, ports); ref table lifetime across documents; snapshot pruning and
  limits; value hiding for every listed `autocomplete` token and `type=password`;
  refused chords;
- unit: rate limits and the session state machine (start, park, takeover, stop, revoke)
  with an injected clock;
- e2e (fixture pages): snapshot of a fixture form matches a hand-written expected tree;
  click on a covered button fails with `obscured`; typing into a password field fails;
  navigating outside scope parks the tab; Stop detaches every DevTools session (the page
  no longer reports an attached debugger); a private tab cannot become an agent tab;
  each experimental method is exercised so a CEF bump that changes it fails the test.
