# 0036. Services between plugins, and data-only library packages

Status: Proposed
Date: 2026-12-02

Security-sensitive: adds a path for data and actions between plugins, which could
otherwise pass grants from one plugin to another. Needs review by both maintainers
before it is accepted or merged.

## Context

With plugins far more capable than extensions (ADR 0034, ADR 0035), several plugins
will need the same thing: one model provider used by a summariser, a translator and an
agent; one home-automation bridge used by several widgets. Today each plugin would have
to hold the same grants and the same API keys, and the user would configure the same
endpoint several times.

Facts:

- Plugins reach nothing except through the browser: every request is checked against
  the plugin's own grants (ADR 0018). There is no channel between plugin hosts, and a
  host that names another host's instance is killed (`docs/plugins/ipc.md` section 6).
- A High, Critical or Sensitive reading capability together with a `net:` capability is
  shown on the install card as one sentence, because the plugin can send what it reads
  (`docs/plugins/permissions.md` section 2). A service between two plugins can recreate
  that pair across plugins: one reads, the other sends.
- A plugin's logic is one module, WebAssembly or JavaScript, from its signed package
  (ADR 0018, ADR 0030); the host loads only modules the browser read from a verified
  package, and JavaScript has `eval` and dynamic import removed.
- Plugins already use versioned contracts: `api` in the manifest, semver versions of
  packages (`docs/plugins/packages.md` section 1).
- Themes are data-only packages that need no capability and never load in a host
  (ADR 0029).

## Decision

Plugins may offer **services**: named, versioned interfaces with schemas, called only
through the browser, with the caller's identity known to the callee and the data they
carry labelled. Code is never shared at run time. Shared assets travel as signed
**library packages** that contain data only.

### Interfaces

- A provider declares `exports` in its manifest: an interface name made of the
  publisher's reverse-DNS prefix and a name (`com.acme.llm/chat`), a semver version of
  the interface (`1.2.0`), and a schema file describing each method's request, reply
  and optional stream items. The schema language is a closed subset (objects with
  declared fields, arrays with a maximum length, strings with a maximum length, numbers
  and integers with ranges, booleans, enumerations; no references outside the file, no
  patterns), validated by the browser in both directions.
- A caller declares `uses`: an interface name, a version range (`^1.2`) and whether it
  is required or optional. The install card shows each link: "Summariser uses
  com.acme.llm/chat, provided by LLM provider (installed)" or "(not installed)".
- Calls go through the broker: `service_call { interface, method, args, stream? }` from
  the caller, delivered to the provider as `service_request { call, caller, method,
  args }`, answered with `service_reply` (or `service_chunk` items for a stream, such
  as model tokens), each checked against the schema before it is passed on. A reply
  that does not validate is a provider error, never forwarded.
- The callee sees the caller's identity: plugin id, name and publisher key fingerprint,
  and, when the caller is itself serving a call, the whole chain of callers.

### Labels and the confused deputy

- Every exported interface carries a **label**: the capabilities its results may derive
  from. The browser computes it, conservatively, as the provider's granted reading
  capabilities (High, Critical and Sensitive ones, `files.read`, `page.scripts`, ...),
  plus the labels of the interfaces the provider itself uses; a provider cannot declare
  a smaller label, since nothing could check it.
- It also carries **effects**: the provider's granted capabilities that act on the
  user's behalf (`tabs.write`, `automation`, `program:<id>`, `input.emulate`, ...).
- A link from a caller to a provider is active only if the caller holds every
  capability in the label and the effects, or the user consented to that link. The
  consent card states both directions in fixed sentences: "Summariser will receive
  data LLM provider derives from the addresses of your tabs" (label) and "Summariser
  will send data to LLM provider, which can send it to api.example.com" (the caller's
  reading capabilities against the provider's `net:` grants). A link whose effects
  include a Sensitive capability needs the hold-to-confirm sheet.
- A grant change on either side re-evaluates the link at once; a link that no longer
  holds fails calls with 403 until the user consents again.
- No transitivity of grants: a provider acts only with its own grants, and a call never
  lends the caller's grants to the provider or the reverse. Labels propagate through
  chains so that the consent covers what actually flows.

### Versions and compatibility

- Interface versions follow semver. Within one major version a provider may add
  optional fields and methods, never remove or tighten one; the browser compares the
  schemas when an update arrives and refuses an update that breaks a major version it
  keeps exporting.
- A provider may export several major versions side by side (`chat@1` and `chat@2`).
  The browser matches each caller to the highest version in its range.
- Several providers of the same interface: the user picks one per caller on the
  caller's page; until then calls fail with 424 ("choose a provider").
- A missing provider: a required interface with no provider shows the caller's
  features that need it as unavailable and offers to find a provider in the configured
  marketplaces; calls fail with 424. When a provider is uninstalled or disabled,
  callers receive `service_unavailable { interface }` and pending calls fail with 503.

### Limits and failure isolation

- Per link (initial values): 8 outstanding calls, 120 calls per minute, 256 KiB per
  message, 8 MiB per attachment, 30 s per call without a stream, 10 minutes and 64 MiB
  per stream. Beyond them, 429 or 413 to the caller, counted on both plugins' pages.
- A call wakes the provider like any wake-up, within the per-plugin wake-up rate.
- A provider that traps, runs out of fuel or crashes fails the calls in flight with 502;
  its failures count against the provider, never the caller. A caller that floods a
  provider is throttled per link, so one caller cannot starve the others.
- Providers and callers run wherever `host_for` places them; calls cross hosts only
  through the browser, so the shared host's isolation argument is unchanged.

### No shared code at run time

A plugin cannot load another plugin's code, import its modules or call into its
instance. Loading foreign code at run time would break the rule that everything a plugin
runs is in its own signed package, and an instance holding two publishers' code would
hold both plugins' trust. Code is shared at build time instead, through npm packages
and crates bundled into each plugin's module; the cost is the duplicated code's memory
per instance.

### Data-only library packages

- A library is a signed package with `kind: "library"`, no `logic`, no capabilities,
  no events and no `exports`. It may carry component fragments, icons (PNG, re-encoded
  by the browser), themes and theme layouts, each validated by the same validators as
  in a plugin.
- Plugins and themes reference a library by id and version range (`libraries:
  [{ "id": "com.acme.icons", "version": "^2.0" }]`) and its items by name
  (`lib:com.acme.icons/arrow`). The browser resolves references when it validates the
  dependent package; component fragments are inlined into the dependent's trees before
  validation, so the result is checked as a whole.
- Libraries are installed through the same signed flow, with their own pinned publisher
  key, and listed on the dependent's install card. Several versions may be installed
  side by side. Uninstalling a library that installed packages use is refused with the
  list of dependents. An update of a library needs no consent (it adds no power), but
  the dependent's look may change within the range it accepted.

### Example

An LLM provider plugin holds `net:user` (the endpoint the user enters) and keeps the API
key in its sealed store. It exports `com.example.llm/chat@1` with `complete` (a prompt
and options in, a stream of text out). A summariser with `page.read`, a translator with
`page.scripts` on a few sites and an agent with `automation` each declare `uses` on it.
None of them needs the API key or a `net:` grant. The provider holds no reading
capability, so the interface's label is empty; each caller's link still needs consent,
because each sends what it reads to a plugin that can send it to the endpoint. The
provider sees which plugin asks and may refuse callers it does not serve.

## Consequences

- One plugin can serve many: one place for an API key, one endpoint grant, one
  configuration; callers become smaller and need fewer grants.
- The user sees every link and what flows across it; the read-plus-network sentence
  that protects one plugin now protects pairs and chains.
- Labels are conservative: a provider with broad reading grants makes every link to it
  ask for consent, which pushes providers to hold only what they need.
- Interfaces become compatibility promises between third parties; the browser enforces
  the schema rules, not the meaning of a method.
- Calls cost a browser round trip and, when the provider is unloaded, a wake-up; chatty
  interfaces will feel slow, which the limits make visible.
- Libraries remove duplicated assets but not duplicated code.
- Revisit if label computation proves too coarse for useful providers (a verifiable
  narrower label would need information-flow tracking the browser does not have), if
  authors need run-time code sharing for size reasons, or if link consent becomes
  noise that users click through.
