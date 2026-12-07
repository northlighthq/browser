# Plugins: IPC protocol

Status: the messages, frame codec, limits and request validation are implemented in the
crate `ipc` (pure, no I/O of its own); section 10 lists the choices the implementation
made where this text left them open. Nothing sends or receives these messages yet: the
plugin host and the browser's side of the channel come later. This specification and
the crate are licensed MIT or Apache-2.0 at the user's choice.

There are two boundaries, and one set of types serves both:

- **browser and host**: frames over a Unix stream socket (this document);
- **host and guest**: a plugin's WASM instance calls the host through a small ABI that
  carries the same request and delivery types ([host-api](host-api.md)).

The host adds the instance id to what a guest sends and forwards it; it does not
interpret plugin requests beyond checking that they parse. Every decision is the
browser's.

## 1. Transport

- One `AF_UNIX`, `SOCK_STREAM` socket pair per host (the shared host and each dedicated
  host, [process-model](process-model.md), section 1.1), created by the browser, fd 3 in
  the host (process-model, section 2). No other channel exists, and hosts have none
  between them.
- The browser side of every host's socket is owned by one thread, `plugin-io`, which
  waits on all of them, reads, decodes and validates frames, writes queued outgoing
  frames, and posts work to the UI thread or hands it to the network worker. It never
  blocks the UI or IO thread, and no UI-thread code writes to a socket directly.
- Outgoing frames on either side go through a bounded queue per host (initially 1,024
  frames or 32 MiB, whichever comes first). A full queue on the browser side means the
  host is not reading: the host is treated as hung (section 7).

## 2. Framing

```
frame
  length     4   u32 little-endian: bytes after this field, 4..=MAX_FRAME
  kind       1   1 = message (JSON), 2 = attachment (bytes)
  flags      1   zero
  reserved   2   zero
  body       length - 4
```

- `MAX_FRAME` is 256 KiB for messages and 8 MiB for attachments. A frame over its limit,
  an unknown kind, non-zero flags or reserved bytes, or an attachment that no message
  announced is a protocol violation.
- An attachment carries bytes that do not belong in JSON (a module, a screenshot, a
  re-encoded image, a request or response body). The message before it announces it with
  `"attachment": { "len": <bytes>, "sha256": "<hex>" }`; the next frame must be that
  attachment, with that length and digest. A message has at most one attachment.
- Every limit elsewhere in these documents fits these frames: a JSON message never
  needs more than 256 KiB (component trees are capped at 192 KiB serialized,
  [components](components.md), section 1), and bodies, modules and images travel as
  attachments of at most 8 MiB (request bodies 1 MiB, responses 4 MiB, screenshots
  re-encoded until they fit, [automation](automation.md), section 6).
- Messages are UTF-8 JSON objects, decoded with `serde_json` into tagged enums with
  `deny_unknown_fields`. Structs refuse duplicate fields (serde's derive does); the
  protocol uses no JSON maps with free keys, so "last duplicate wins" never applies.
  Integers must fit in 53 bits; floats only where a field says so, finite. Every string
  field has a length limit in its type (`ipc::limits`), checked before use.

## 3. Identifiers

| Id | Chosen by | Form | Notes |
|---|---|---|---|
| `instance` | browser | u32, unique across all hosts, never reused while the browser runs | The browser maps it to a plugin id and to the host it was loaded in; the host never names plugins |
| `call` | guest | u32, unique among the instance's outstanding calls | At most 32 outstanding calls per instance |
| `batch` | browser | u64 | The bus's batch id; acknowledged as today |
| `seq` | browser | u64 | Heartbeat |
| `tab`, `workspace`, `group`, `download` | browser | the existing ids | Plugins see only ids their grants allow |
| element refs, login handles, session ids | browser | opaque strings, 22 to 43 characters of base64url | Unguessable (128 random bits or more), scoped as each document says |

## 4. Messages

### 4.1 Browser to host

| Message | Fields | Meaning |
|---|---|---|
| `init` | `protocol`, `limits` (inbox size, workers, `max_instances`: 1 for a dedicated host, absent for the shared host), `fuel_per_ms_hint` | First message; nothing else is accepted before it |
| `load` | `instance`, `module` (attachment), `memory_mib`, `fuel` (per invocation), `start` (`Start` value: plugin id is **not** sent; the instance's config and granted capability names are) | Instantiate and call the guest's `start` |
| `deliver` | `instance`, `delivery` (section 4.3) | Queue a delivery for the instance |
| `unload` | `instance`, `reason` (`idle`, `governor`, `disabled`, `revoked`, `uninstalled`, `failed`) | Drop the instance; no guest code runs |
| `ping` | `seq` | Heartbeat |
| `shutdown` | | Unload everything and exit |

### 4.2 Host to browser

| Message | Fields | Meaning |
|---|---|---|
| `ready` | `protocol`, `runtime` (name and version), `sandbox` (`seccomp`, `namespaces`, `landlock` as booleans) | Answer to `init`; the browser shows reduced isolation when a defence-in-depth layer is missing |
| `loaded` | `instance` | `start` returned |
| `load_failed` | `instance`, `reason` (`invalid_module`, `missing_import` with the name, `memory`, `trap`, `fuel`) | Instance not created |
| `request` | `instance`, `call`, `request` (`PluginRequest`, [host-api](host-api.md)) | A guest request, forwarded as is |
| `ack` | `instance`, `batch` | The guest processed an event batch |
| `log` | `instance`, `level` (`debug`, `info`, `warn`, `error`), `text` (at most 2,000 characters) | Guest log line, rate-limited in the host (50 per second per instance) and again in the browser |
| `trap` | `instance`, `kind` (`fuel`, `memory`, `unreachable`, `stack`, `other`), `during` (delivery kind) | An invocation ended abnormally; the instance is kept unless the kind or the count says otherwise |
| `usage` | `instance`, `memory_bytes`, `fuel_used` | Sent after each invocation, coalesced to one per second per instance |
| `busy` | `instance`, `delivery_kind` | The instance's inbox was full; the delivery was dropped |
| `pong` | `seq`, `running` (per worker: instance or none, and for how long) | Heartbeat answer |

### 4.3 Deliveries

A delivery is one invocation of the guest's `handle` export.

| Delivery | Fields | Source |
|---|---|---|
| `events` | `batch`, `events` (redacted, at most 64) | The bus; the next batch waits for `ack`, as with the earlier `Subscribe` query |
| `reply` | `call`, `result` (`ok` with a `Response`, or `err` with an `Error`) | The answer to a request |
| `command` | `command` (the plugin's command name), `context` (gesture-scoped fields the entry declared) | A menu entry, hotkey, gesture or button bound to the plugin's command |
| `component_action` | `widget`, `instance_key` (which placed copy), `key`, `value` | A control in a widget or modal |
| `timer` | `timer` | A timer the plugin set fired |
| `data` | `source`, `status`, `body` (JSON, at most 256 KiB) | A declarative data source of a logic widget refreshed |
| `modal_closed` | `modal`, `reason` (`action`, `dismissed`, `replaced`) | A modal the plugin opened closed |
| `net_chunk` | `call`, `seq`, `data` (at most 64 KiB), `done` | A streamed `net_fetch` |
| `omnibox_input` | `input`, `text`, `mode` | Address-bar input ([widgets](widgets.md), section 3.4); `mode` is `keyword` or `prefix` (the text after the plugin's keyword or prefix, needs `omnibox.keyword`) or `live` (the whole input, needs `omnibox.suggest`, ADR 0075) |
| `page_message` | `tab`, `frame` (DevTools frame id), `origin` (the frame's committed origin, as the browser knows it), `data` (at most 16,384 characters) | One of its content scripts called `nl.post` (ADR 0035); needs `page.scripts` |
| `automation` | `session`, `event` (`session_stopped` with who stopped it, `tab_parked`, `tab_resumed`, `takeover`, `tab_closed`, `download_finished`, `file_chooser`, `dialog`) | An agent session's notifications ([automation](automation.md)) |
| `widget` | `widget`, `instance_key`, `event` (`placed`, `removed`, `resized` with the size, `shown`, `hidden`) | A placed copy of its widget changed |
| `config_changed`, `grants_changed` | the new values or grant names | The user changed its configuration or grants |

### 4.4 Errors

`Error` is `{ "code": <code>, "detail": <string, at most 200 characters> }`. Codes keep
the numeric meanings of the earlier design so logs read the same:

| Code | Name | Meaning |
|---|---|---|
| 400 | `invalid` | The request does not parse, or an argument is out of range or malformed |
| 403 | `denied` | No grant, a grant revoked, a site outside scope, or the user said no |
| 404 | `not_found` | The tab, element ref, handle or key does not exist (any more) |
| 408 | `timeout` | The operation did not finish in its time limit |
| 409 | `conflict` | State changed under the request (navigation, element detached) |
| 413 | `too_large` | The message or its attachment is over its limit |
| 423 | `locked` | Needs a vault keyring the user has not unlocked |
| 429 | `rate_limited` | Over a rate limit |
| 499 | `canceled` | The user stopped it (stop button, dismissed card) |
| 503 | `unavailable` | Not supported here (platform, CEF method failed, feature off) |
| 507 | `quota` | Storage or other quota exceeded |

`detail` never contains data the plugin may not see (no URL, title or value it lacks the
grant for) and never contains secrets.

## 5. Example

```json
{"t":"request","instance":7,"call":12,
 "request":{"req":"net_fetch","url":"https://api.example.org/v1/weather?city=Oslo",
            "method":"GET","headers":[["accept","application/json"]]}}

{"t":"deliver","instance":7,
 "delivery":{"d":"reply","call":12,
             "result":{"ok":{"res":"net_response","status":200,
                             "headers":[["content-type","application/json"]]}}},
 "attachment":{"len":13,"sha256":"<64 hex>"}}
<attachment frame: the 13 bytes of the body>
```

## 6. Validation in the browser

For every message from the host, on `plugin-io`, in this order:

1. Frame limits and kind (section 2); JSON parse into `ipc::HostMessage`.
2. `instance` is loaded in the host that sent the message; its plugin is looked up in
   the browser's map. An instance that is not loaded, or is loaded in another host, is
   a protocol violation.
3. For `request`: `call` is not outstanding; at most 32 outstanding; the request's
   own argument validation (`PluginRequest::validate`: lengths, schemes, ranges,
   element-ref and handle syntax).
4. `plugins::broker::required_capability(&request)` (an exhaustive `match` without a
   wildcard arm; a unit test iterates over one value of every variant) and the grant
   check, including scope (site lists for automation, hosts for network).
5. Rate limits: a token bucket per plugin (initially 50 requests per second, burst 200)
   and the per-request limits in [host-api](host-api.md).
6. Dispatch: network requests to the network worker, automation and tab work as posted
   UI-thread tasks, storage to the storage worker; replies come back as `deliver`.

Denied, invalid and rate-limited requests get their error reply and are counted on the
plugins page. More than 100 refused requests in a minute fail the plugin.

A protocol violation (bad frame, unparseable JSON, unknown instance or another host's
instance, attachment mismatch) cannot come from a guest, since the host only forwards
typed values: it means the host itself is broken or compromised. The browser kills
that host, marks the plugin of every instance it ran with "plugin host misbehaved", and
does not restart it for 60 s. Other hosts are not affected.

The host validates browser messages with the same decoder (defence in depth); a
violation there, or a `load` beyond `max_instances`, makes the host exit with a
non-zero code.

## 7. Liveness and ordering

- Messages for one instance are processed in order. Deliveries for different instances
  are independent.
- `events` deliveries keep the bus's semantics: one batch outstanding per plugin, next
  after `ack`; a plugin that never acks fills its own queue and receives
  `plugin.events_dropped` later.
- Heartbeat and kill rules: [process-model](process-model.md), section 5.2.
- Outstanding calls of an unloaded instance are canceled in the browser (network
  requests aborted, automation steps stopped) and never delivered.

## 8. Versioning

- `protocol` (browser and host) is an integer; both sides refuse a different one. They
  ship together, so a mismatch means a broken installation. It is 2: version 2 added
  the answers that carry values (section 10.1), which a host of version 1 would refuse
  as unknown fields.
- `api` (guest) is declared in the manifest and selects the request and event types the
  guest may use; the browser supports a range and refuses others with the supported
  range named. Types are only added within an `api` version; removing or changing one
  is a new `api` version.

## 9. Tests

- unit (`ipc`): every frame field at and past its limit; truncated frames at every byte;
  attachments with wrong length or digest, unannounced, or twice; unknown fields,
  duplicate fields, wrong tag casing, integers past 2^53, non-finite floats, invalid
  UTF-8, strings at and past each limit; a round trip of one value of every message
  variant.
- unit (`plugins`): `required_capability` over every request variant; outstanding-call
  limit; rate limits with an injected clock; a protocol violation kills the host and
  marks the plugins; a message naming an instance of another host kills the sending
  host and no other.
- fuzz: the frame decoder and `HostMessage` parser (development only).
- integration: the real `plugin-host` executable fed malformed frames exits non-zero
  and answers nothing; started as a dedicated host, it exits non-zero on a second
  `load`; a host that stops reading is killed.

## 10. Implementation (`crates/ipc` in uqlock/commons)

| Module | Holds |
|---|---|
| `codec` | Frame decoder and encoder, attachment pairing, `Violation` |
| `messages` | `BrowserMessage`, `HostMessage` and their rules as a whole |
| `delivery` | `Delivery`, `Start` and their parts |
| `request` | `GuestCall`, `PluginRequest` with `validate`, `Response`, `Error`, `ErrorCode` |
| `events` | The event kinds and payloads (the wire part of the bus's events) |
| `limits` | Every limit, with the document it comes from |
| `text`, `names`, `json`, `url` | Bounded text and lists, names of fixed forms, 53-bit integers and strict free-form JSON, canonical web addresses |

The TypeScript types are generated into `crates/ipc/bindings/` by `cargo test` in
uqlock/commons. A fuzz target for both directions' decoders lives in `crates/ipc/fuzz`
there (outside the workspace; `cargo +nightly fuzz run frames` in it).

### 10.1 Where the text left a choice

Where this document was silent or ambiguous, the implementation took the stricter
reading:

- **Limits are checked while decoding.** Every string and list has its limit in its type
  and a value one past it does not decode, so the decoder refuses what section 6 step 3
  calls lengths before `validate` runs. Text is counted in characters; the limits this
  document set do not give (URLs 8,192, page titles 1,024, names 256, and others) are in
  `ipc::limits`, each marked "Not documented".
- **Frame sizes**: the length field counts the four bytes after it, so a message's JSON
  is at most 256 KiB − 4 and an attachment at most 8 MiB − 4 bytes (a module of exactly
  8 MiB does not fit, process-model section 6).
- **Attachments** are announced by an `attachment` field on the message itself (as in
  section 5) and are allowed only where a document puts bytes: `load` (the module,
  required), the `reply` to a `net_fetch` (the body, at most 4 MiB), `net_chunk` (at most
  64 KiB) and `request` carrying a `net_fetch` with `POST`, `PUT` or `PATCH` (the body,
  at most 1 MiB). Everywhere else an attachment is a violation. An attachment of zero
  bytes is never announced. The decoder knows the announced length and refuses a
  frame of another kind or length at its header, before buffering its body.
- `net_chunk` and `net_fetch` have no `data` or `body` field: the bytes are the
  attachment, never JSON.
- **Free-form JSON** (configuration, stored values, trees, data bodies) refuses
  duplicate keys, numbers beyond ±(2^53 − 1) including floats (a large integer written
  without a fraction reads as a float), and nesting deeper than 64 levels.
- **Message rules that are violations**: `init` with another protocol version, an inbox
  of 0 or over 64, 0 or more than 2 workers, a zero fuel hint, or `max_instances` other
  than absent or 1 (and 1 only with one worker); `load` with memory outside 1 to 64 MiB
  or zero fuel; `ready` with another protocol version or without seccomp (a host
  without it must exit, process-model section 3); `pong` with more entries than
  workers or one instance on two workers; HTTP statuses outside 100 to 599.
- **Gesture tokens** are carried by `command` and `component_action`; `settings_open`
  takes one, like the other requests that need a gesture.
- **`component_action`** names its widget (and optionally the placed copy) or, for a
  control in a modal, the `modal`; exactly one of them. Notice buttons (`notify`
  `actions`) run a plugin command instead of sending a component action.
- `widget` deliveries: `placed` carries no fields (the copy's placement is in `start`);
  `start.reason` is one of `event`, `command`, `component_action`, `timer`, `data`,
  `automation`. The `data` delivery's `status` is the HTTP status.
- **Answers**: `done` (nothing to return), `net_response`, and the answers that carry
  values: `value` (`storage_get`), `config`, `keys` (`storage_list`), `usage`, `tabs`
  (`tabs_list`, at most 100 per answer, the next page asked for with `after`), `tab`,
  `opened` (`tab_open`), `workspaces`, `groups` and `created` (the new workspace's or
  group's id). Tab, workspace and group descriptions are held to the protocol's limits
  like every other value. The requests of the sensitive
  capabilities (`automation_*`, `credentials_*`) are not defined and do not decode;
  they come with the automation and credentials work.
- **`validate`** checks what a request means on its own. It leaves to the browser what
  needs its state: grants, rates, gesture freshness, whether a tab, modal or key
  exists, the 60 s timer minimum outside agent sessions (the message is held to 1 s),
  the loopback `http` exception for development, and address resolution. Its refusal
  details never repeat a value from the request.
- **Addresses** are accepted only in one canonical spelling: printable ASCII, lowercase
  `http`/`https` and host, no user name or password, no backslash. `net_fetch`
  additionally needs `https`, a host name rather than an IP address in any notation the
  WHATWG URL standard accepts, and no port other than 443. Request header names are
  lowercase tokens, values printable ASCII; the refused names of storage-and-network
  section 2.2 and the `proxy-` and `sec-` prefixes are refused, and so is a name given
  twice.
- **Capability names** in `start`, `grants_changed` and `capability_request` are checked
  for their form only (catalog words, or `net:` and a host name); the catalog itself
  stays in `plugins`.
- **Events** keep their kinds and payloads in `ipc::events`; which capability a kind
  needs, redaction and coalescing stay with the bus in `plugins::events`. Events refuse
  unknown fields like every message. An address longer than 8,192 characters is not
  passed on in an event (its origin still is), and titles are cut to 1,024 characters.

### 10.2 Not done yet

- The JSON Schema export for non-Rust SDKs (host-api section 1).
- Re-serializing a message can make it larger than it arrived (`1e15` becomes
  `1000000000000000.0`), so a guest call that fits can exceed 256 KiB once the host
  wraps it in a `request`. The host must check the size after wrapping and answer 413
  (`codec::encode` refuses the message with `TooLarge`).
- The bus counts events per batch; a batch must also fit one message, so the delivery
  of batches (plugin host work) has to split them by size: 64 events with long
  addresses exceed 256 KiB.
