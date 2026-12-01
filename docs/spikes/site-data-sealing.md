# Spike: sealing site data of a protected container

Date: 2026-12-01. Status: evidence for a decision, not a design. Probes in
`tools/spike-sitedata/`, raw results in `results/site-data-spike-2026-12-01/`.

**Security-sensitive.** This concerns a protected container's site data, the profile and
sealed storage (`docs/adr/0025-protected-container-encryption-levels.md`,
`docs/adr/0008-vault.md`). Any design that follows needs review by both maintainers.

## Question

Protected containers at level `cookies` use a memory-only request context (empty
`cache_path`) and seal cookies and the tab list on lock. A level "site data" would keep
that context and also export local storage, IndexedDB and, if feasible, Cache Storage on
lock, seal them under the container's keyring, and restore them into the fresh
memory-only context on unlock. Nothing of that data may reach the disk unsealed.

## Verdict

**Go with limits.** Every storage type tested stays in memory in a memory-only context
of CEF 158, and local storage, IndexedDB, Cache Storage and the origin private file
system can be exported and restored through an isolated world of a document the browser
serves itself, with the exceptions listed below. The mechanism fits the 5 s lock
deadline for a few MB per container (0.3-0.4 s measured) but not for tens of MB (3.7 s
export alone for 75 MB), so the level needs a size limit, its own sealed file and
periodic snapshots.

| Storage type | Memory only in a memory-only context | Export | Restore | Verdict |
|---|---|---|---|---|
| localStorage | yes | yes, exact | yes, exact | **go** |
| sessionStorage | yes | possible, per tab | not meaningful: it belongs to a tab, and locking closes the tabs | **no-go** (not kept) |
| IndexedDB | yes (also a 64 MiB Blob) | yes, all structured-clone types tested, schema, versions, indexes, key generators | yes, identical fingerprints | **go with limits**: a non-extractable `CryptoKey` is lost |
| Cache Storage | yes | yes, bodies, status, headers, request headers | yes, `Vary` respected | **go with limits**: opaque responses dropped; `type` becomes `default`, `url` empty |
| Service worker registrations | yes (registration and script) | no API to recreate one without running site code | no | **no-go** (the site registers again on its next visit) |
| Origin private file system (OPFS) | yes | yes | yes, identical content | **go with limits**: file timestamps not restored |
| HTTP cache | yes | not attempted | not attempted | not kept (by design) |
| WebSQL | not present (`typeof openDatabase` is `"undefined"`) | n/a | n/a | n/a |
| File System Access (user-picked files) | not tested; writes go to files the user chose | n/a | n/a | out of scope |
| Partitioned third-party storage (any type) | yes (in memory) | **not reachable** from a top-level document of the frame's origin | no | **no-go** (not covered) |

## Method

- Build: debug build of `spike/site-data-sealing` (CEF 158.0.6, Chrome/158.0.8127.89,
  DevTools protocol 1.3). Machine: Arch Linux, kernel 7.1.9-arch1-2, AMD Ryzen AI 7 350,
  30 GiB RAM, swap on zram only (`/dev/zram0`, 15.2 GiB), zswap off, CPU governor
  `performance`, on AC power.
- The browser runs on a fresh throwaway `--user-data-dir` under `/tmp` with a DevTools
  port, on a private Xvfb display; the probes drive the UI command channel and the tabs
  over DevTools, as `tools/e2e` does.
- A **private tab** stands in for a level-`cookies` container: `cache_path_of`
  (`crates/app/src/shell/tab_views.rs`) returns `None` for both, and both contexts are
  created by the same `request_context_create_context` call with an empty `cache_path`.
- Fixture origins are `http://sd<random>-<n>.localhost:<port>` on one loopback server.
  Chromium resolves `*.localhost` to loopback and treats it as a secure context
  (`isSecureContext` was `true`), so service workers, Cache Storage and OPFS work over
  HTTP. The random labels double as markers for "which site was visited".
  `http://127.0.0.1:<port>` is a different site, used for a cross-site iframe.
- Every stored value contains or is a random marker. Searches look for each marker in
  ASCII and UTF-16LE. Probes record paths, counts, digests and timings, never values.

Reproduce (from the repository root, after `cargo build`):

```sh
node tools/spike-sitedata/drive.mjs disk memory <out dir> [--strace]
node tools/spike-sitedata/drive.mjs disk default <out dir>          # positive control
node tools/spike-sitedata/drive.mjs roundtrip <out dir> --label run1 # 5 origins x ~600 KB
node tools/spike-sitedata/drive.mjs roundtrip <out dir> --bulk 4000000 --blob 3000000 --ab 3000000 --big 5000000
```

Timings below are spike measurements over a loopback DevTools WebSocket, an
approximation of the in-process `execute_dev_tools_method` the browser would use. They
were not taken with the memory benchmark protocol of `results/README.md`.

## 1. Does each storage type stay in memory?

A page in the memory-only context wrote: localStorage, sessionStorage, IndexedDB
(records, Blobs, a 64 MiB Blob), Cache Storage (three entries, one opaque), an OPFS
file, a service worker registration, and a script with `Cache-Control: max-age=86400`
(HTTP cache). All writes succeeded, and reading back found every item, the 64 MiB Blob
with its full 67,108,882 bytes (`readBack` in `disk-memory.json`).
`Storage.getUsageAndQuota` reported 6.0 MB (IndexedDB 5.8 MB, which does not count
the large Blob; Cache Storage 0.18 MB, varying between runs with the random padding
Chromium adds to opaque responses; OPFS 334 B; service workers 1.2 KB).

**Positive control** (same fixture in the on-disk default context, `disk-default.json`):
every marker was found on disk 15 s after the writes and after exit:

| Marker | File |
|---|---|
| localStorage | `Default/Local Storage/leveldb/000003.log` |
| sessionStorage | `Default/Session Storage/000003.log` |
| IndexedDB value | `Default/IndexedDB/http_<host>_<port>.indexeddb.leveldb/000003.log` |
| IndexedDB Blob | `Default/IndexedDB/http_<host>_<port>.indexeddb.blob/1/00/3`, `.../6` |
| Cache Storage body | `Default/Service Worker/CacheStorage/<hash>/<uuid>/f408fbd6bbd6a941_0` |
| OPFS file | `Default/File System/000/t/00/00000001` |
| HTTP cache body | `Default/Cache/Cache_Data/4618e11110dd1333_0` |
| host name | the above plus `Service Worker/Database`, `Service Worker/ScriptCache`, `Preferences`, `WebStorage/QuotaManager` |

**Memory-only context** (`disk-memory.json`, and `disk-memory-strace.json` for a
second run under `strace -f`):

- Searched: the whole profile (158 files live, 154 after exit), every file under
  `/tmp` changed since launch, `$XDG_RUNTIME_DIR`, `/dev/shm` and `~/.cache`. **No
  marker and no host name in any file**, live or after exit.
- `strace -f` over every browser process (open/openat/creat/rename/link/mkdir/truncate/
  memfd_create): 94 distinct paths opened for writing or created. None is under
  `IndexedDB`, `Service Worker`, `File System`, `blob_storage`, `Session Storage` or
  `WebStorage`. `Default/Local Storage/leveldb/{LOCK,LOG}` belong to the default
  context's own database (the UI page and the default tab). Chromium created
  `/tmp/org.chromium.Chromium.<random>` (mode 0700) at start and opened nothing in it.
  The 64 MiB Blob was stored (read back) and created no file: blob paging to disk did
  not happen at that size (whether it can happen under memory pressure is UNVERIFIED).
- 151 `memfd_create("shared-memory-region")` calls: shared memory is anonymous RAM,
  which can be swapped like any other memory (see section 5).

## 2. Can the browser process read it?

### Through the DevTools storage domains

From a page target showing origin 5, asking about origin 1 (no frame of it in the page),
then about origin 5 (`roundtrip-5x600000-run1.json`, `cdp`):

| Method | Other origin, no frame | The page's own origin |
|---|---|---|
| `Storage.getUsageAndQuota` | works | works |
| `Storage.getStorageKeyForFrame` | n/a | works |
| `DOMStorage.getDOMStorageItems` / `setDOMStorageItem` | error "Frame not found for the given storage id" | works |
| `IndexedDB.requestDatabaseNames` / `requestDatabase` / `requestData` | error "No document for given frame found" | works |
| `CacheStorage.requestCacheNames` / `requestEntries` | error "No frame found for given storage key" | works |
| `CacheStorage.requestCachedResponse` | (needs the cache id above) | works, also for the opaque entry (22-byte body returned) |

- **Every storage domain except `Storage` needs a live frame of that origin** in the
  target it is asked through.
- `IndexedDB.requestData` returns `Runtime.RemoteObject`s, not values: a Blob is
  `object/Blob` with no way to read its bytes through that domain, a `CryptoKey` is a
  remote object. Exporting through it means walking remote objects one call at a time
  and still cannot read Blob content. CDP export of IndexedDB is lossy by construction.
- No DevTools command lists the storage keys of a context. The protocol of this build
  has, in `Storage`: `getStorageKeyForFrame`, `getStorageKey`, `clearDataForOrigin`,
  `clearDataForStorageKey`, `overrideQuotaForOrigin`, the `track*`/`untrack*` methods
  and bucket methods; nothing that enumerates. CEF has no such API either.

### Through an isolated world of a document of the origin

`tools/spike-sitedata/codec.js` runs in `Page.createIsolatedWorld` on a document of the
origin and reads everything with web APIs: localStorage; every IndexedDB database
(`indexedDB.databases()`) in one read-only transaction over all its stores, with
version, key paths, `autoIncrement`, indexes (`unique`, `multiEntry`, compound key
paths) and each key generator's next value (read with an `add` in a transaction that is
then aborted, which reverts the generator per the IndexedDB specification); every
Cache Storage entry with request headers; the OPFS tree. Values are encoded as JSON with
tagged arrays, keeping identity and cycles within a value.

Round trip result (five origins, `compare` in both roundtrip files): the restored
context's fingerprints (taken with native APIs in the main world of a site page,
independent of the codec) are **identical** for localStorage, the database list and
versions, every store's schema, all keys (including Date, array and binary keys), bulk
strings, ArrayBuffers, Blobs (150 KB and 5 MB), a record of every value kind (string,
numbers including NaN, -0 and -Infinity, BigInt, Date and invalid Date, RegExp, Map
with object keys, Set, ArrayBuffer with a Uint8Array and DataView sharing it,
Float64Array, Blob, File with name and lastModified, sparse array with an extra
property, boxed String, RangeError, a self-reference and a shared Map), an extractable
AES key that still decrypts, the compound and multiEntry index lookups, both key
generators (with deleted keys 16-20, the next key stays 21), Cache Storage entries,
status, status text, headers and `Vary` matching, and the OPFS file.

What differed, in every origin:

| Item | Source | Restored | Why |
|---|---|---|---|
| Non-extractable `CryptoKey` in IndexedDB | decrypts | missing | Neither web APIs nor DevTools can export it. Sites use these to keep keys out of reach of scripts (end-to-end encrypted mail and chat, WebAuthn-like flows). |
| Opaque (cross-origin `no-cors`) cache entry | present | dropped | DevTools can read its body, but restoring it as a readable response would hand the origin another site's data; script cannot construct an opaque response. |
| Same-origin cache entry | `type` basic, `url` set | `type` default, `url` empty | A constructed `Response` has no URL list and is `default`. |
| Service worker registrations | 1 | 0 | Not exported. |
| sessionStorage | 1 key | 0 | Per tab; not exported. |

Not tested, so UNVERIFIED: storage buckets other than the default one
(`navigator.storageBuckets`, not exported by the codec), `FileSystemHandle`s stored in
IndexedDB (expected lost: not serializable), Cache Storage entries with a non-GET
request (not storable), OPFS files open through a sync access handle during export.

## 3. Restore, and the security of the internal document

There is no DevTools method that writes IndexedDB, Cache Storage or OPFS, so restore
runs the codec in an isolated world of a document of the exact origin, as export does.

**The prototype.** On a browser it created, the browser (here the Node driver, in
production `execute_dev_tools_method`, which the browser already uses for
`Storage.getUsageAndQuota` in `shell/site_cards/site_data.rs`) enables
`Fetch.enable({patterns: [*/__nl_*]})` and `Network.setBypassServiceWorker(true)` before
the first navigation, then navigates to `https://<origin>/__nl_<kind>_<128-bit random>`.
`Fetch.requestPaused` is answered with `Fetch.fulfillRequest`: an empty HTML document
with `Content-Security-Policy: default-src 'none'`, `Cache-Control: no-store` and a
fresh nonce in a `<meta>`. The browser creates an isolated world, checks the nonce from
it, and only then passes the origin's data, as a `Runtime.evaluate` argument into that
world. Navigation to the internal document took 20-40 ms per origin.

**Findings** (`swInterception` and `reach` in each `roundtrip-*.json`):

- **The site's service worker wins without the bypass.** With a worker of origin 1
  answering `/__nl_*` itself, the navigation got the worker's document; the Fetch
  domain never saw the request. The nonce check detected it (`"service worker's"`). With
  `Network.setBypassServiceWorker(true)` the document was ours and the worker did not
  see the request (its log listed only the earlier, unbypassed path). So the bypass is
  required and the nonce check must stay as the guard.
- **Nothing reached the network.** The fixture server never received a `/__nl_*` path
  in any run, so no request and no cookie of the container left the browser for it.
- **The path is not a secret.** While the internal document was open, the site's
  service worker listed it with `clients.matchAll({includeUncontrolled: true})`
  (`windows: ["/__nl_reach_…", "/page.html"]`). Security must not depend on the path.
  The worker cannot navigate the document (it is not controlled) and has no listener
  to talk to: the document has no script.
- **Same-origin documents see the writes.** A site page of the same origin and context,
  open at the same time, received a `storage` event for a key the isolated world set
  and a `BroadcastChannel` message it posted. That is inherent: the data is the
  origin's. So restore must finish before any page of the container exists, and
  export must run after the container's pages closed.
- **Page scripts cannot reach the isolated world.** A global set in the isolated world
  was `undefined` in the internal document's main world; the document runs no script of
  its own (CSP `default-src 'none'`); the popup had no opener. Built-ins of the isolated
  world are its own, so a page cannot patch what the codec calls.

**Assessment.**

- Within the origin, nothing new is exposed: the data restored into origin A's storage
  is what A's scripts will read anyway. The risks are (a) data of one origin reaching
  another, (b) a site's code taking over the internal document, (c) a site feeding the
  export. (a) is avoided by labelling each export with the origin of the document the
  browser created, never with anything the page returns, and by passing each document
  only its origin's data. (b) is prevented by the bypass plus the nonce check (verified
  above) and by Fetch interception being enabled only on the browser's own hidden
  browser, so a site that navigates a tab to `/__nl_*` gets the network. (c) is
  unavoidable and harmless for its own origin, but the export output must be parsed
  strictly in Rust (tags, nesting, sizes) because a compromised renderer controls it.
- A renderer hosting the internal document of origin A may also host other origins of
  the same site; a compromised renderer of that site can read their data in transit.
  That is the same boundary as site isolation today.
- During export the context may still run the origin's service worker, which can write
  storage at the same time. Each database is read in one transaction, so each database
  is consistent; different databases and storage types are not one snapshot.
- Origins must be tracked by the browser (committed main frames of the container's
  tabs plus the origins restored at unlock), then filtered with
  `Storage.getUsageAndQuota`, which needs no frame. An origin missed is data lost; the
  lock notice must say how many origins were not saved.
- UNVERIFIED: how to create the hidden browser. CEF creates a Views browser only when
  its view joins the window (see CLAUDE.md), and windowless rendering is not enabled.
  The tab governor must never freeze or discard it. Not tested either: serving the
  document from a CEF resource handler instead of the Fetch domain (whether a service
  worker also wins there is UNVERIFIED; the bypass would be needed the same way).

## 4. Lock semantics, timings and sizes

| Data set | Plaintext (JSON) | Export, all origins | Restore, all origins |
|---|---|---|---|
| 5 origins x ~600 KB (300 KB strings, 150 KB Blob, 150 KB ArrayBuffers, small records) | 3.55 MB (3,553,126 B; 3,555,328 B padded to 4 KiB) | 279-396 ms over three runs; 54-105 ms per origin | 334-352 ms; 63-76 ms per origin |
| 5 origins x ~15 MB (4 MB strings, 3 MB Blob, 3 MB ArrayBuffers, 5 MB Blob) | 93.5 MB | 3,731 ms; 688-795 ms per origin | 2,599 ms; 465-581 ms per origin |

Binary data travels as base64 (+33 %). Sealing time is UNVERIFIED (the vault seals the
whole plaintext in one XChaCha20-Poly1305 call; the sealed blob is the padded plaintext
plus a fixed header, a 24-byte nonce and a 16-byte tag). A memory-only context gave each
origin a quota of about 2.0 GB, so a single site can hold far more than either set.

How it fits the lock path (`lock_keyrings` in `shell/passwords/sealed.rs`):

- Today a lock starts the cookie snapshot, closes the container's tabs at once, and
  releases the context when the cookie visit returned; a `LockDeadlineTask` locks the
  keyrings after 5 s regardless, releases the contexts and shows "The keyrings were
  locked, but the latest tabs and cookies of a protected container could not be saved
  first." From reading the code (`LockDeadlineTask`, `forget_sealed`, the order of the
  vault's jobs), not exercised in this spike: a snapshot that finishes after the
  keyring locked cannot be sealed, so the previous sealed file stays and a partial or
  late export never replaces it (UNVERIFIED).
- Site data needs the context alive after the tabs closed: snapshot cookies and tabs,
  close the tabs, export each tracked origin through the hidden internal document,
  then release the context. The 3.5 MB set takes well under a second; the 93.5 MB set
  alone takes 3.7 s plus sealing, too close to the deadline and above the 16 MiB
  plaintext limit `container_state` inherits from `logins::record::MAX_PLAINTEXT_LEN`.
- If the deadline is hit with site data in the same file as cookies and tabs, the
  cookies and tabs of that lock are lost too. Hence: seal site data into a separate
  file (for example `<keyring>.container-<id>.sitedata` under the context
  `container site data v1|container-<id>`), so a timeout loses only site-data changes.
- 4 KiB padding hides nothing at MB scale: the size of the site-data file tells
  roughly how much the container stores. A coarser bucketing (powers of two) would.
- A 93 MB DevTools result arrives on the UI thread in one piece; parsing it there would
  block the UI. The result bytes must be handed to a worker thread at once.
- The restore gate must extend the existing one: tabs of the container get browsers
  only after cookies are set **and** every origin was restored, or a site page could
  observe or race the restore.

## 5. Residue after the context is gone

Memory of every browser process was searched for all 31 markers
(`memory` in every roundtrip file, same result in all four runs): with both contexts
live, then 3 s and 43 s after their last tabs closed, when the browser had dropped its
references to both contexts (whether Chromium destroyed their storage partitions was
not observed), the browser still running with one default tab.

| Process | Live | 3 s and 43 s after close |
|---|---|---|
| browser | not readable (`EACCES`: not dumpable, ADR 0008) | not readable: **UNVERIFIED** |
| renderers of the sites | localStorage, sessionStorage, IndexedDB, Blob, cache and OPFS markers | exited |
| storage service (`StorageService`) | localStorage and sessionStorage of all 5 origins, and the iframe's | **still there** (11/31 markers) |
| network service | the iframe's marker (it was in the frame's URL fragment) | still there |
| GPU, zygotes, other renderers | none | none |

- The storage service keeps localStorage and sessionStorage values in its memory after
  the context is released, at least 43 s. Whether the partition is still alive or its
  freed pages were not overwritten was not determined. A same-user program that can
  read the storage service's memory (it is dumpable, ADR 0008's amendment) gets them
  after a lock.
- IndexedDB, Cache Storage, Blob and OPFS markers were found only in renderers, never
  in a utility process, which suggests their back ends run in the browser process
  (inferred, UNVERIFIED). Its memory could not be searched.
- Swap: on this machine swap is zram (compressed RAM) and zswap is off, so no page went
  to disk here. On a machine with disk swap, any of these pages, unlocked or residual,
  can be written to swap unencrypted unless the swap is encrypted. A hibernation image
  holds all of memory. systemd-coredump writes a crashed dumpable process's memory
  (renderer, storage or network service) to `/var/lib/systemd/coredump`. None of this
  is specific to level "site data"; level `cookies` has the same exposure for cookies
  in the network service.

## Recommendation

Level "site data" can honestly promise:

> The local storage, IndexedDB, Cache Storage and private files of the sites you open
> in this container are kept when it locks or the browser closes, sealed with the
> container's key, and come back when you unlock it. The browser does not write them
> to disk unencrypted.

It must list what it does not cover:

1. Storage of embedded third-party frames (partitioned storage), of every type.
2. Keys a site stored as non-extractable `CryptoKey`s; sites that rely on them (some
   end-to-end encrypted mail and chat clients) lose their keys at every lock.
3. Service workers: offline support and push are re-established only when the site
   registers its worker again.
4. Cached cross-origin responses the site could not read itself (opaque responses).
5. sessionStorage, back/forward history and form state of open tabs.
6. The HTTP cache, site permissions and storage buckets other than the default one.
7. Sites the browser did not record as visited in the container, and sites whose data
   is above the level's size limit (a per-container limit is needed; the limit and the
   origins left out must be shown).
8. Changes since the last snapshot when the browser crashes or a lock hits its
   deadline.
9. While unlocked, and for some time after a lock: the data is in the memory of the
   browser, the storage service and the network service, readable by a program running
   as the user (dumpable utility processes), and can reach disk through unencrypted
   swap, hibernation or a core dump of a crashed process.

Before building it, decide:

- the hidden-browser mechanism in CEF (UNVERIFIED above) and how the tab governor
  excludes it;
- a separate sealed file for site data, its size limit (and chunked sealing if the
  limit is above the vault's single-shot comfort), periodic snapshots like the cookie
  snapshots, and the notice when origins are left out or the deadline is hit;
- whether `Storage.overrideQuotaForOrigin` should cap each origin's quota in the
  container so the limit is enforced up front instead of at lock time.

ADR 0025 should record, whichever level ships: that a memory-only context of CEF 158
kept every tested storage type off the disk (this spike), and that memory pages,
including those the storage and network services keep after a lock, can reach disk
through unencrypted swap, hibernation or core dumps.
