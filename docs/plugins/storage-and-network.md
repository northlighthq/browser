# Plugins: storage and networking

Status: proposed design.

## 1. Storage

### 1.1 What a plugin can keep

| Kind | Where | Encrypted | Available |
|---|---|---|---|
| Configuration values of type `bool`, `enum`, `integer`, `hotkey` marked `persist: "plain"` | `<profile>/plugins/<id>/config.json` | No (they cannot carry browsing data, ADR 0003) | Always |
| Widget placements | Install record ([packages](packages.md), section 6.1) | No | Always |
| Store (key-value), and every other configuration value | See modes below | Depends on mode | Depends on mode |

### 1.2 Store modes

The manifest declares `"storage": { "mode": "...", "quota_mib": n }`:

| Mode | Kept | Allowed for | While the keyring is locked |
|---|---|---|---|
| `session` (default) | In the browser's memory; gone when the browser exits | Every plugin | Available |
| `local` | `<profile>/plugins/<id>/store.json`, mode 0600, written like `settings.json` | Plugins that receive no browsing data in any form: no High, Critical or sensitive capability, no `omnibox.keyword` (typed queries), no menu entry, gesture or control that `receives` context fields (`page.url`, `link.url`, `selection.text`, ...), no `page_snapshot`; the manifest is checked for all of these at install and on every update | Available |
| `sealed` | `<profile>/plugins/<id>/store.sealed`, one vault-sealed blob, context `plugin store v1|<id>|<publisher key fingerprint>` | Every plugin; required for plugins with High or higher capabilities that want persistence | Requests get 423 `locked`; the plugin may ask the user to unlock (the browser's own unlock card, naming the plugin, during a gesture) |

- The keyring used for sealed stores and sensitive grants is the plugins keyring: by
  default the Passwords keyring; the plugins page lets the user pick another keyring.
- The context binds the blob to the plugin id and its publisher key, so another plugin,
  or the same id under another key, cannot open it.
- Writes are debounced (2 s) and done on a worker thread with a temporary file and a
  rename; a sealed store is re-sealed whole (stores are small, see quotas).
- If an update's manifest adds anything that rules out `local`, the
  update asks for consent (it adds capabilities) and migrates the store to `sealed` on
  the next unlock; until then the store is read-only.

### 1.3 Requests and quotas

- `storage_get { key }`, `storage_set { key, value }`, `storage_delete { key }`,
  `storage_list { prefix?, after?, limit }` (keys only, at most 1,000 per call),
  `storage_usage`.
- Keys: 1 to 128 bytes of `[A-Za-z0-9._:/-]`. Values: JSON, at most 64 KiB serialized.
- Quota: 1 MiB by default; a manifest may declare up to 16 MiB (shown on the install card
  above 1 MiB); at most 10,000 keys. Exceeding it fails with 507 and is shown on the
  plugin's page.
- 200 storage requests per second per plugin.
- The plugin's page shows the store's mode and size and has "Clear data".
- Uninstalling deletes everything ([packages](packages.md), section 8). There is no
  export.

### 1.4 Implementation

- The store lives in `plugins::store` on the `plugin-io` thread for the browser's
  lifetime, so it outlives instances and hosts; the supervisor answers the storage
  requests. Each store of a kept mode is handed to the browser 2 s after its last
  change, and at exit, to be written.
- A `local` store answers 423 until the browser has read `store.json` (on the
  `plugin-load` thread, at most 64 MiB) and opened the store with it, so a plugin never
  sees an empty store in place of its kept one. The browser writes it, and
  `config.json`, on a `plugin-store` thread with a temporary file and a rename,
  mode 0600.
- `sealed` stores are not available yet: they answer 423 and nothing is written. The
  plugins keyring, the unlock card and sealing through the vault are still to come.
- An unpacked plugin (`--load-plugin`) keeps its files under
  `<profile>/plugins/<id>/` like an installed one.

## 2. Networking

Plugins have no network of their own: every plugin host runs in an empty network
namespace where available and its seccomp filter refuses `socket`
([process-model](process-model.md), section 3). Every request is made by the browser on a worker thread, after the checks
below. The same client serves declarative data sources, package and index downloads.

### 2.1 Client

- `ureq` on worker threads, as the filter-list downloads do (ADR 0011), so no plugin
  network work touches the UI or IO thread. CEF's `URLRequest` was considered: it would
  share Chromium's proxy and TLS settings, but delivers its callbacks on a CEF thread
  (the UI thread in practice), which would put plugin network traffic on it.
  Consequence: plugin traffic does not follow Chromium's proxy settings. The client
  uses no proxy at all, since a proxy would resolve the host itself and make the
  address rules below meaningless (section 2.4).
- A separate client for plugins (no shared connection pool with filter lists), with no
  cookie store, no HTTP cache and no stored credentials.

### 2.2 Rules for `net_fetch`

| Rule | Value |
|---|---|
| Scheme | `https` only (loopback `http` on throwaway profiles for development) |
| Host | Exactly a host in the plugin's `net:` grants; port 443 |
| Addresses | Hostnames only; the resolved address must be public (no loopback, private, link-local, unique-local, CGNAT or multicast ranges); the connection uses the address that was checked, so DNS rebinding cannot redirect it |
| Redirects | At most 5; each target must pass every rule, including the grant |
| Methods | `GET`, `HEAD`, `POST`, `PUT`, `PATCH`, `DELETE` |
| Request headers | At most 32, 8 KiB in total; refused: `cookie`, `host`, `origin`, `referer`, `proxy-*`, `sec-*`, `connection`, `upgrade`, `te`, `content-length`, `transfer-encoding`; `authorization` is allowed (a plugin's own API token) |
| User agent | One generic value for all plugin requests; plugins cannot set it |
| Request body | At most 1 MiB |
| Response | `set-cookie` removed; at most 4 MiB, or with `stream`, 64 KiB chunks and at most 64 MiB per call |
| Time | 30 s to response headers; 120 s in total without `stream`; with `stream`, 60 s without data ends the call |
| Rate | 60 requests per minute per plugin and 6 at once; 300 per minute during an agent session |
| TLS | The client's certificate verification; no option to disable it or add certificates |

Refused requests get 403 (grant, host, address) or 400 (malformed), and are counted on the
plugin's page with the host; requests to granted hosts are counted per host.

### 2.3 What is never possible

No WebSockets, raw sockets, UDP or DNS lookups (WebSockets are an open question for
agents), no requests carrying the user's cookies or HTTP authentication, no access to
the responses of pages in tabs, no network access from the host itself.

`net:lan` (`docs/adr/0034-system-capabilities-brokered-by-the-browser.md`) is the one
exception to the address rule and to the first sentence: for a host or device the user
confirmed, in a private, unique-local or link-local range, the same client allows HTTP,
HTTPS with a pinned certificate, WebSocket and TCP or TLS streams. Everything else in
this section stays as written for `net:<host>` and `net:user`.

### 2.4 Implementation

- `plugins::net` carries out `net_fetch` on a thread per fetch with its own `ureq`
  agent (already a dependency for filter lists). The agent resolves only to the
  addresses that were checked, follows no redirect itself (each one is checked against
  every rule and the grant before it is followed), keeps no cookies and uses no
  proxy: a proxy would make the address check meaningless, so plugin traffic does not
  follow a system proxy. Certificates are verified against Mozilla's roots.
- `stream` is not available yet: such a fetch answers 503. The loopback `http`
  exception for development is not implemented; plugins fetch `https` only.
- `net:user` hosts come from settings marked `grants_host` (events-and-contributions
  section 4.4); each is fetched only once the user allowed it in the plugin's settings
  category.
- Declarative data sources (widgets section 5) are not implemented yet.

## 3. Tests

- unit: store mode allowed per grade (iterating over the catalog); keys and values at
  and past limits; quota accounting; 423 while locked; contexts of another plugin or key
  refused (vault integration test);
- unit: every `net_fetch` rule with hostile input (IP literals in every notation,
  `localhost.`, IDN, ports, mixed-case schemes, refused headers in odd casing, redirects
  to ungranted hosts and to private addresses), with an injected resolver;
- integration: a fetch to a granted fixture host succeeds; to an ungranted host, a
  redirect to one, or a host resolving to `127.0.0.1` fails with 403; `set-cookie` never
  reaches the plugin; no cookie is ever sent (fixture server records headers).
