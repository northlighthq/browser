# NNNN. Automation API for agent plugins

Status: Proposed
Date: 2026-11-30

Security-sensitive: lets plugin code act on web pages as the user. Needs review by both
maintainers.

## Context

The product owner decided that a plugin must be able to turn the browser into an AI
agent's browser (tabs, navigation and waiting, a structured page snapshot with stable
element references, click, type, scroll, select and keys on those references,
screenshots, downloads, a file-chooser policy, per-site scope, rate limits and an audit
log the user can view), granted as a sensitive permission with hold-to-confirm, after
which the responsibility is the user's, with an "agent in control" indicator and a stop
button. A minimal reference agent plugin with a user-configured LLM provider will prove
the API.

Facts:

- The browser already drives pages through browser-held DevTools sessions without a
  remote debugging port (`execute_dev_tools_method`, `send_dev_tools_message`): snapshots
  for menus (ADR 0006), freezing, site cards (ADR 0012). ADR 0013 found that what a
  client enables on a page's own session outlives the client, while a flattened child
  session (`Target.attachToTarget` with `flatten`) ends what it enabled when it detaches.
- Anything able to send arbitrary protocol messages to a page reaches its cookies,
  storage and script; that is why DevTools are offered on throwaway profiles only.
- In the tip-of-tree protocol (checked 2026-11-30) the Accessibility domain (with
  `getFullAXTree`, whose nodes carry `backendDOMNodeId`), the DOMSnapshot domain and
  `Input.insertText` are experimental; DOM, Input's dispatch methods, Page's navigation
  and screenshot methods and Target are stable. What CEF 158 ships is UNVERIFIED.
- CEF offers no isolated worlds; there is no safe way to run plugin script in pages.
- Input dispatched through the protocol is trusted by pages and gives user activation.
- Plugins run in the WASM host and have no access to DevTools or the network except
  through the browser (`docs/adr/NNNN-wasm-plugin-host.md`).

## Decision

Agent plugins get a fixed set of **mapped operations**, never protocol access. The
browser holds one flattened DevTools child session per agent tab, translates each
operation into an allowlisted sequence of protocol methods, and returns structured
results.

- **Sessions and agent tabs**: an agent acts only within a session it starts (asked by
  default), and only on tabs it opened or the user handed over; never on private tabs or
  the browser's pages.
- **Scope**: every operation checks the tab's committed origin against the granted
  sites; leaving the scope parks the tab until the user allows the site or it returns.
- **Snapshot**: an accessibility-tree view built from `Accessibility.getFullAXTree` and
  `DOMSnapshot.captureSnapshot`, pruned and bounded, with password and payment field
  values hidden. **Element refs** are opaque, stable per DOM node within a document and
  session, and die with the document.
- **Input** resolves the ref, scrolls it into view, checks that nothing covers it, and
  dispatches trusted mouse and key events; typing into password fields is refused
  (logins use handles, `docs/adr/NNNN-password-handles-for-plugins.md`); browser chords
  are refused.
- **Downloads and file choosers** follow per-grant policies (ask, allow, never); the
  plugin never receives paths or file contents. Permission prompts in agent tabs always
  go to the user; install links there are ignored.
- **Indicator and stop**: a browser-drawn pill in the top bar with the current action
  and a Stop button, a reserved chord, agent colour on tab rows and a ring around the
  page; user input in an agent tab pauses the agent there.
- **Audit and limits**: every operation is logged (typed text by length only) in a
  bounded in-memory log viewable from the indicator; per-session rate limits.
- **Experimental methods** are checked on every use, fail visibly with 503, and are
  covered by tests so a CEF bump catches changes.
- **Reference agent**: a sidebar-panel chat plugin with an OpenAI-compatible or
  Anthropic endpoint chosen by the user (`net:user`), a tool loop over these operations,
  confirmation before consequential actions, and a scripted end-to-end test.

Details: `docs/plugins/automation.md`.

## Consequences

- Agents can do what users do on the allowed sites, including purchases and messages.
  Prompt injection from page content cannot be prevented by the browser within the
  scope; scope, confirmations, the indicator, Stop and the audit log bound and expose
  it, and the grant puts the decision on the user (product decision).
- No plugin ever holds a protocol session, so cookies, storage, network and script stay
  out of reach even for a granted agent.
- The API depends on experimental protocol domains; a CEF bump may break snapshots, and
  the tests are the alarm. A fallback built only from stable DOM methods is possible but
  slower (not designed).
- Agent tabs are exempt from freezing while a session runs, which costs memory during
  agent work.
- The audit log is lost at exit unless persistence is decided (open question).
- Revisit if CEF exposes isolated worlds (a page-side helper would allow faster
  snapshots), if the Accessibility domain changes incompatibly, or if users need agents
  to act on files.
