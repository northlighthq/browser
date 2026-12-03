# 0034. System capabilities brokered by the browser

Status: Proposed
Date: 2026-12-02

Security-sensitive: gives plugins access to files, programs, the local network, devices,
the desktop session and credentials, through new helper processes. Needs review by both
maintainers before it is accepted or merged, and references
`docs/plugins/threat-model.md` and `docs/security/threat-model.md`.

## Context

The product owner decided (2026-12-02) that plugins must be far more capable than Chrome
extensions and must not depend on an external native application for system power.
The browser, or a narrow helper process holding only the one right it needs, performs
every access on the plugin's behalf: typed, per concrete resource, revocable and
audited. A native companion application remains only as a last resort.

What the design already fixes:

- Plugin logic runs in sandboxed plugin hosts with no files, no sockets, a seccomp
  allowlist, namespaces and an empty Landlock ruleset (ADR 0018,
  `docs/plugins/process-model.md` section 3). The host's filter refuses `recvmsg`,
  `sendmsg` and `close`, no descriptor ever travels to a host, and `RLIMIT_NOFILE` is 16.
  Whatever a plugin reads from the system therefore reaches it as bytes in messages.
- Every request is checked in the browser process against the plugin's grants by an
  exhaustive `match` (`plugins::broker::required_capability`). Grades decide consent:
  Low, Medium, High and Critical on the install card, Sensitive through the
  hold-to-confirm sheet, with sensitive grants sealed under a vault keyring
  (`docs/plugins/permissions.md` sections 2 and 4.4). A plugin whose manifest lists a
  Sensitive capability runs in a dedicated host.
- `sealer` (ADR 0008, amendment "TPM helper process") is the precedent for a narrow
  helper: a separate executable found next to the browser's, an empty environment, one
  bounded request format, `PR_SET_DUMPABLE` 0.
- `net_fetch` reaches only public addresses over HTTPS (`docs/plugins/storage-and-network.md`
  section 2.2); WebSockets are refused (open question 13).
- Saved passwords are filled only by the browser, on the exact origin, after a pick in
  its own dropdown; plugins hold handles, and "plugins can never be providers"
  (ADR 0023, `docs/plugins/passwords.md` section 5).
- The browser moves itself into `app-org.chromium.Chromium-<pid>.scope` so that
  Chromium's own attempt fails (CLAUDE.md, "Chromium's own systemd scope"; ADR 0001).

Facts from primary sources (checked 2026-12-02):

- **Landlock** (`https://docs.kernel.org/userspace-api/landlock.html`): ABI 4 restricts
  TCP bind and connect; ABI 6 adds `LANDLOCK_SCOPE_ABSTRACT_UNIX_SOCKET` and
  `LANDLOCK_SCOPE_SIGNAL`, scopes that rules cannot relax; ABI 9 adds
  `LANDLOCK_ACCESS_FS_RESOLVE_UNIX`, which "restricts both calls to connect(2) as well as
  calls to sendmsg(2)" to pathname UNIX sockets created outside the domain; ABI 10 adds
  UDP rights. Threads created by `clone` inherit the domain. That the domain survives
  `execve` is implied by the logging flags ("newly executed programs within the created
  Landlock domain") rather than stated in one sentence; the runner's tests must show it.
  The maintainers' machine reports ABI 9 (process-model section 3), and its installed
  kernel headers (`/usr/include/linux/landlock.h`) define
  `LANDLOCK_ACCESS_FS_RESOLVE_UNIX`. The page read is the kernel's development
  documentation, which already lists ABIs up to 12; the numbering of ABIs beyond 9 is
  taken from it and not checked against a released kernel.
- **`openat2`** (`https://man7.org/linux/man-pages/man2/openat2.2.html`, Linux 5.6):
  `RESOLVE_BENEATH` refuses any resolution that leaves the starting directory,
  `RESOLVE_NO_MAGICLINKS` refuses `/proc` magic links, `RESOLVE_NO_XDEV` refuses
  crossing mount points.
- **XDG desktop portals** (`https://flatpak.github.io/xdg-desktop-portal/docs/api-reference.html`):
  FileChooser, GlobalShortcuts (version 2: `CreateSession`, `BindShortcuts`, which the
  portal typically confirms with the user, and `Activated`/`Deactivated` signals),
  ScreenCast, RemoteDesktop (version 2: input emulation through `Notify*` methods or
  EIS with `ConnectToEIS`, `persist_mode` and single-use restore tokens), InputCapture
  (version 2: captures local input behind pointer barriers and delivers it through
  libei; it does not emulate input), Camera, Notification (version 2: `buttons`, with
  `ActionInvoked`), Background (version 2: `autostart`, `commandline`; its behaviour
  for unsandboxed applications is not documented), Settings, Network Monitor, Power
  Profile Monitor, and an experimental `org.freedesktop.portal.experimental.Credential`
  that supports WebAuthn credentials only.
- **How portals name an unsandboxed caller**: from the systemd unit of its cgroup, in
  the `app-<id>-...` form of `https://systemd.io/DESKTOP_ENVIRONMENTS/`, or from a
  registration through `org.freedesktop.host.portal.Registry` (version 1, at most once,
  before any portal call;
  `https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.host.portal.Registry.html`).
  The API reference says the registry "is expected to be deprecated". KDE's
  documentation notes that host applications can claim any application id
  (`https://develop.kde.org/docs/administration/portal-permissions/`). Because of the
  scope name above, portals are expected to see this browser as `org.chromium.Chromium`
  (UNVERIFIED), and the system's own consent dialogs to name Chromium, never a plugin.
- **BlueZ** (`https://github.com/bluez/bluez/blob/master/doc/org.bluez.GattCharacteristic.rst`,
  `org.bluez.Device.rst`): `org.bluez.Device1` (`Connect`, `Disconnect`, `Pair`, which
  needs an agent) and `org.bluez.GattCharacteristic1` (`ReadValue`, `WriteValue`,
  `StartNotify`, and `AcquireWrite`/`AcquireNotify`, which return a socket descriptor
  and an MTU). The documents do not name the bus; `org.bluez` is on the system bus by
  convention (not stated there).
- **mDNS**: Avahi offers "an extensive D-Bus interface for browsing and registering
  mDNS/DNS-SD services using avahi-daemon" (`https://avahi.org/doxygen/html/`).
- **Desktop**: MPRIS 2.2 players own `org.mpris.MediaPlayer2.<name>` and export
  `org.mpris.MediaPlayer2` and `.Player` at `/org/mpris/MediaPlayer2`
  (`https://specifications.freedesktop.org/mpris/latest/`). The StatusNotifierItem
  page states no maturity and was last edited in 2015
  (`https://wiki.freedesktop.org/Specifications/StatusNotifierItem/`); which desktops
  show such items without an extension is UNVERIFIED.
- **Gamepads** (`https://w3c.github.io/gamepad/`): `getGamepads()` returns an empty list
  for a document that is not fully active or before a gamepad gesture "with user
  attention"; the specification does not tie input updates to focus. Whether Chromium
  delivers gamepad input to the UI page while the window is unfocused is UNVERIFIED.
- **Credentials**: `credentialsd` (`https://github.com/linux-credentials/credentialsd`)
  describes itself as a "Proposal for a Linux credential management xdg portal D-Bus
  specification, including webauthn/passkey support"; it has no release, and its
  browser integrations are labelled experimental. The FIDO Alliance's Credential
  Exchange Format 1.0 is a Proposed Standard (errata of 2026-03-09); the Credential
  Exchange Protocol is a Working Draft (2024-10-03)
  (`https://fidoalliance.org/specifications/download-credential-exchange-specifications/`).

## Decision

Plugins reach the system only through **brokered capabilities**: typed requests that
the browser checks against a grant for one concrete resource (a folder, a file, a
program, a host, a device, a D-Bus method, a shortcut), then carries out itself on a
worker thread or hands to a **helper process** that holds only that resource. Plugin
hosts keep their sandbox unchanged: no descriptor, path or socket ever reaches one; data
arrives as bounded messages and attachments.

### Rules for every system capability

- **Per resource**: a grant names the resource (`files.read` on `~/Music`, `device.hid`
  on one vendor, product and serial number, `net:lan` on `192.168.1.20:8123`), never a
  category. The manifest declares what a plugin may ask for; the user grants each
  resource in a browser-drawn card or chooser, at install or during a gesture.
- **Revocable**: every grant is listed on the plugin's page and in a new settings
  section, "System access", with the resource, when it was granted and when it was last
  used. Revoking ends open handles at once: the browser closes descriptors, kills the
  helper that holds the resource and fails pending requests with 403.
- **Audited**: each use of a Critical or Sensitive system capability is an entry in the
  audit log of `docs/plugins/permissions.md` section 7 (time, plugin, capability,
  resource, outcome; never file contents, typed text or secrets). Reads of High data
  are counted.
- **Escaping the sandbox is Sensitive**: running a program, emulating input, capturing
  local input, capturing the screen, calling arbitrary D-Bus methods and acting as a
  credential provider are Sensitive: hold-to-confirm per resource, a browser-drawn
  indicator while in use ("<plugin> is running beet", "<plugin> is controlling your
  pointer", with Stop), and an audit entry. Their grants are sealed under the plugins
  keyring like every sensitive grant (permissions section 4.4), so same-user malware
  that writes the profile cannot grant them.
- **No transitivity**: a grant serves only the plugin that holds it. No request carries
  another plugin's grant, and services between plugins (ADR 0036) never let one plugin
  use another's system grant without the user's consent for that link.
- **Admin policy** can deny each capability by name (`deny_capabilities`, permissions
  section 8), besides the existing `sensitive` and `max_grade` keys.
- **Other platforms**: each request answers "<capability> is not supported on {os}"
  until a design for that platform exists; never a silent no-op.
- **The system's own consent comes second**: where a portal or the desktop asks the
  user (screen capture, global shortcuts, input emulation), the browser's card naming
  the plugin and the resource comes first, because the system's dialog names the
  browser (or Chromium), not the plugin. Restore tokens and portal sessions are kept
  per plugin by the browser, so a portal's memory of an earlier consent never serves
  another plugin.

### Catalog

Grades follow `docs/plugins/permissions.md`. "Per resource" means one grant per folder,
file, host, device, program, method or shortcut.

| Capability | Grade | Consent | Mechanism (where it runs) |
|---|---|---|---|
| `files.pick` | Medium | Install card; each use is the user's choice in the system file chooser, during a gesture | FileChooser portal through the bus helper; the browser reads the chosen file (or writes it once, for a save) on a worker thread and passes bytes |
| `files.read` | High | Per folder, in the chooser (portal, folder mode), then a browser card naming the folder | Browser worker thread: `openat2` beneath the granted folder; contents in chunks; watching for changes with inotify, delivered as relative paths, coalesced |
| `files.write` | Critical | Per folder, as above; implies `files.read` on that folder | As above, with a per-grant quota |
| `program:<id>` | Sensitive | Hold-to-confirm per declared program | `runner` helper per run (section below) |
| `net:lan` | High | Per host or device, confirmed in a card (address and port, or the discovered device's name) | Browser plugin network client on worker threads; mDNS browsing through the bus helper |
| `device.gamepad` | Low | Install card | The UI page's Gamepad API, sampled by the browser and forwarded at a bounded rate |
| `device.midi` | Medium | Per device, in a browser chooser | `device` helper per accepted device (ALSA raw MIDI node); system-exclusive messages refused |
| `device.midi.sysex` | High | Per device, as above | As above, with system-exclusive messages (device configuration and firmware) |
| `device.hid` | Critical | Per device, in a browser chooser | `device` helper per accepted device, holding that one `/dev/hidraw*` descriptor |
| `device.serial` | Critical | Per device, in a browser chooser | `device` helper per accepted device, holding that one tty descriptor |
| `device.bluetooth` | High | Per device, in a browser chooser after a scan the user started | Bus helper on the system bus, `org.bluez` only |
| `desktop.shortcuts` | Medium | Per shortcut; the portal confirms the binding | GlobalShortcuts portal through the bus helper |
| `desktop.tray` | Low | Install card | StatusNotifierItem exported by the bus helper, one item per plugin |
| `desktop.notifications` | Low | Install card | Notification portal with buttons; at most 1 per 10 s per plugin |
| `desktop.media` | Low | Install card | An MPRIS player exported by the bus helper, one per plugin; media keys reach it as the desktop routes them to MPRIS players (UNVERIFIED per desktop) |
| `desktop.autostart` | Medium | A card when the plugin asks, during a gesture | Starts the browser with the session (an XDG autostart entry written by the browser; the Background portal's behaviour for unsandboxed applications is UNVERIFIED). Never starts a plugin alone; the plugin is woken with `reason: session_start` |
| `capture.camera`, `capture.microphone` | Critical | Per use: a browser card, then the system's consent if it asks (whether Chromium's capture path goes through the Camera portal is UNVERIFIED); indicator while in use | Chromium's own capture in a hidden browser of the browser's (as `shell/passwords/site_sealing.rs` creates one), frames re-encoded and delivered at bounded rates; Chromium's media stack is reused rather than a PipeWire client of our own |
| `capture.screen` | Sensitive | Hold-to-confirm once; then per use a card and the ScreenCast portal's own picker; indicator | As above, through Chromium's screen capture, which uses the ScreenCast portal on Wayland (UNVERIFIED in CEF 158 Alloy) |
| `input.emulate` | Sensitive | Hold-to-confirm; the RemoteDesktop portal's own dialog; indicator with Stop | RemoteDesktop portal `Notify*` methods through the bus helper |
| `input.capture` | Sensitive | Hold-to-confirm; the InputCapture portal's dialog; indicator | InputCapture portal; needs libei in a helper of its own (later; not in the first phases) |
| `system.power` | Low | Install card | Battery and power profile (UPower, Power Profile Monitor portal) through the bus helper |
| `system.network` | Low | Install card | Online, metered and connectivity (Network Monitor portal); never network names or addresses |
| `system.disk` | Low | Install card | Free and total space of the volumes of the plugin's granted folders and the download folder (`statvfs` on a worker thread) |
| `dbus:<id>` | Sensitive | Hold-to-confirm per declared interface | Bus helper in its declared role, one per plugin and bus |
| `credentials.provide` | Sensitive | Hold-to-confirm | The plugin becomes a credential provider (section below) |

The colour scheme needs no capability: `Start` already carries `theme`, and the browser
follows the Settings portal itself. Compute (local inference, media processing) gets no
capability in this decision: under wasmi the measured compute benchmark ran about six
times slower than wasmtime (ADR 0018), so heavy compute needs a helper of its own, and
whether a sandboxed helper can use the GPU is UNVERIFIED (open question).

### Files

- The browser opens files with `openat2` from a descriptor of the granted folder, with
  `RESOLVE_BENEATH | RESOLVE_NO_MAGICLINKS | RESOLVE_NO_XDEV`, so symbolic links that
  lead out, `..` and other file systems mounted inside the folder are refused. Plugins
  name files by paths relative to the grant and see the grant as an opaque id and the
  folder's name; they never learn the absolute path.
- Refused as grants: `/`, the home directory itself, `/proc`, `/sys`, `/dev`, `/run`,
  `/etc`, the browser's profile and any folder that contains it, and the dot-folders
  that hold other programs' secrets and configuration (`~/.ssh`, `~/.gnupg`,
  `~/.config`, `~/.local`, `~/.mozilla`, `~/.pki`, `~/.password-store`, and the like;
  a constant list with a reason per entry).
- Limits (initial): reads of at most 4 MiB per request, streamed in 64 KiB chunks; at
  most 64 MiB per plugin per minute; writes count against a quota chosen at grant time
  (default 100 MiB per grant), shown on the plugin's page. Writes go through a
  temporary file and a rename.
- Grants persist per folder until revoked, like the File System Access API's persistent
  permissions, and are stored in the install record. A folder that disappears is shown
  as missing, never re-created.

### Declared programs (`program:<id>`)

These are declared commands in the ordinary sense; the design calls them programs
because "command" already means a plugin command, a named action invoked from menus,
hotkeys and widgets (`docs/plugins/overview.md` section 3, `contributes.commands`).

A manifest declares each program it may run: the absolute path of the binary, an
argument shape, and what the program may touch. There is no shell and no way to run an
undeclared binary.

- **Argument shape**: a list of literal strings and typed placeholders (`string` with a
  maximum length and a character class, `integer` with a range, `enum`, `file` inside a
  granted folder, resolved by the browser to the path). A placeholder value never
  starts with `-`, and placeholders may not appear before a literal `--` unless the
  declaration names the option each one is the value of.
- **Binary**: an absolute path, checked at approval and before every run to be owned by
  root and not writable by the group or others, nor any directory above it. A binary
  the user could replace is refused.
- **Approval**: the hold-to-confirm sheet shows the binary, the argument shape, the
  folders it may read and write, the sockets it may reach, whether it has network
  access, and the fixed sentence "This program runs as you. What it does with this
  access, and any bug in it, is that program's." Each program is approved on its own;
  an update that changes a declaration asks again.
- **The `runner` helper** (new crate `runner`, executable next to the browser's): the
  browser starts one per run from a worker thread, with an empty environment, stdin
  from a pipe (bounded bytes the plugin supplied, or nothing), stdout and stderr on
  pipes the browser reads, into a cgroup leaf `<scope>/plugins/run-<n>` with
  `memory.max` and `pids.max`. Before `execve` it closes every other descriptor, sets
  `PR_SET_NO_NEW_PRIVS` (so set-user-id and set-group-id bits are ignored), sets
  resource limits, builds a fresh environment (`PATH=/usr/bin:/bin`, `HOME`, the
  locale variables, nothing else; no `DISPLAY`, `WAYLAND_DISPLAY` or
  `DBUS_SESSION_BUS_ADDRESS`), and applies a Landlock ruleset derived from the
  declaration: read and execute on `/usr`, `/etc` and the library directories; read on
  the declared folders (for example `~/Music`); read and write on the declared writable
  folders and a private temporary directory; pathname sockets only those declared
  (`RESOLVE_UNIX`); abstract sockets and signals scoped to the domain; TCP and UDP
  refused unless the declaration asks for network access. Landlock also confines
  ptrace to the domain, so the program cannot attach to the browser.
- **Fail closed**: programs need Landlock ABI 9 (pathname sockets); on an older kernel
  the session bus at `/run/user/<uid>/bus` would be reachable, and with it `systemd
  --user`, which starts processes outside the ruleset. Without ABI 9, `program:`
  requests answer "programs need Landlock ABI 9; this kernel has {n}".
- **Limits**: wall-clock timeout (default 60 s, at most 1 hour, declared), output at
  most 4 MiB per stream (beyond it the program is killed and the result says so), at
  most 2 runs at once per plugin.
- **Honest limits**: the program runs as the user with the user's rights inside the
  ruleset; whatever it can do there (delete files in a writable folder, send data when
  network is declared) it may do. Landlock confines files, sockets, signals and ptrace;
  it does not confine every system call, and the program's own bugs are that program's.
  Programs that need set-group-id helpers lose them under `no_new_privs`; whether, for
  example, the 1Password CLI's desktop-app integration needs one is UNVERIFIED.

### Local network (`net:lan`)

- A grant names one host: an address in a private, unique-local or link-local range
  with a port, or a device found by mDNS (its service name, re-resolved on use; the
  resolved address must stay in those ranges). Loopback is not part of `net:lan`
  (open question 10 remains).
- Allowed over a granted host: HTTP and HTTPS, WebSocket, and a TCP or TLS byte stream
  (Chromecast's control channel is TLS on its own port, not HTTP). TLS certificates of
  LAN devices are often self-signed; the browser pins the certificate the user saw in
  the confirmation card and refuses a different one with a card.
- This inverts the address rule of `net_fetch` for these grants only; `net:<host>`
  stays public-only. Traffic uses the browser's plugin network client (`ureq` on worker
  threads), not Chromium's network stack. A WebSocket and stream client is a dependency
  decision for the implementing package.
- Discovery: the plugin declares DNS-SD service types (`_hue._tcp`, `_googlecast._tcp`,
  `_ipp._tcp`, `_home-assistant._tcp`); browsing runs only while the browser's device
  chooser is open after a gesture, through Avahi's D-Bus interface, and the plugin
  receives only the device the user picks. No mDNS traffic is sent without a user
  action (the idle check, `tools/privacy/idle-check.mjs`, must stay clean).

### Devices

- Choosers are drawn by the browser from its own enumeration (sysfs and udev
  attributes for `hidraw`, tty and ALSA nodes; BlueZ for Bluetooth) and filtered by the
  manifest's declared filters (vendor and product ids, usage pages, service UUIDs).
- Refused whatever the filters say: HID keyboards and mice, FIDO security keys (usage
  page `0xF1D0`), and Bluetooth HID over GATT; the browser's own security keys and
  input devices are never offered.
- The **`device` helper** (new crate `device`): one process per accepted device, started
  by the browser with the device's descriptor (opened by the browser after the user's
  choice) and its socket. It runs the plugin host's sandbox with a seccomp allowlist
  that adds `ioctl` only for the requests that device class needs (HID feature reports,
  terminal attributes), and a Landlock ruleset that reaches no path. Killing it revokes
  the device. A device node the user cannot open (no `uaccess` or group membership) is
  shown with the reason; the browser never asks for more privilege.
- Bluetooth LE goes through BlueZ on the system bus: scanning with a filter while the
  chooser is open, then `Connect`, GATT reads, writes and notifications of the chosen
  device. Descriptors from `AcquireNotify` and `AcquireWrite` stay in the bus helper.
  Pairing is not offered in the first version (it needs a BlueZ agent).

### The bus helper

The **`bus` helper** (new crate `bus`) is the only process that talks D-Bus for plugins.
It runs in two roles, each a separate process:

- **Integration role**, at most one per bus (session, system), owned by the browser: a
  compiled-in list of destinations and methods (the portals named above, Avahi,
  UPower, the power-profiles and network portals, BlueZ, StatusNotifierWatcher, the
  MPRIS objects it exports). It never accepts a destination from a plugin.
- **Declared role**, one per plugin and bus, for `dbus:<id>`: the manifest's exact
  destination, object path, interface, methods with their signatures and signals. The
  helper refuses everything else itself, and the browser checks every call first.
  Never declarable: `org.freedesktop.DBus` beyond what the connection needs,
  `org.freedesktop.systemd1`, `org.freedesktop.portal.*`, `org.freedesktop.secrets`,
  `org.freedesktop.PolicyKit1`, `org.freedesktop.login1`, `org.bluez`, keyrings and
  wallets, and the browser's own names; a constant list with a reason per entry.

Both roles run the plugin host's sandbox plus what D-Bus needs: `socket` for
`AF_UNIX` only, `connect`, `sendmsg` and `recvmsg` (descriptor passing, which BlueZ and
some portals use), and a Landlock rule for the one bus socket (`RESOLVE_UNIX`); without
ABI 9, a mount namespace that contains only that socket. Whether D-Bus's `EXTERNAL`
authentication works from the helper's user namespace is UNVERIFIED.

### Acting as a credential provider (`credentials.provide`)

A plugin with this capability is a source of logins for a third-party password manager,
the reverse of `credentials.fill`. It revises ADR 0023's rule that plugins can never be
providers: the provider trait of `docs/plugins/passwords.md` section 5 gains an
implementation that forwards to a plugin.

- The browser shows the plugin's entries in its own login dropdown, attributed ("from
  Bitwarden"), and fills them itself through the existing fill path, on the exact
  origin, after the user's pick. The plugin never fills, never draws the dropdown and
  never learns which entry other providers offered.
- **When the plugin learns an origin**: only when the user opens the dropdown on a
  login field of that origin, by a trusted action: a real click or key press in the
  field, or the dropdown's own control. Focus alone does not count, since pages focus
  login fields themselves; and with a provider plugin installed, the dropdown opens on
  such an action even when the built-in store has nothing for the origin, so the
  provider can be asked. Not when a login form is found: forms are found on every
  page the user visits that has a login field, so telling the plugin then would give it
  a list of the sites the user visits, without any action of the user, which is
  `tabs.origins`-grade data. The cost is latency: the plugin's entries appear in the
  open dropdown when the plugin answers (at most 2 s; later answers are dropped),
  appended below the rows already shown so nothing moves under the pointer, and each
  new row is armed 350 ms after it is drawn, like the dropdown itself; and
  the browser cannot show a hint that a provider has entries before the user asks.
- **The secret** passes from the plugin to the browser once per fill, after the user
  picked the entry: the browser asks for that item and that origin, receives the user
  name and password, fills them and zeroes them. The browser never stores it, never
  logs it, and does not offer to save it: to keep the save card quiet when that login is
  submitted, the frame keeps only a keyed digest of the filled value (a random key per
  session) until it navigates.
- Plugins with `credentials.provide` run in a dedicated host (Sensitive), and the
  browser treats the plugin's answers as untrusted: user names are plain text checked
  like other plugin text, entries for another origin are dropped, and a provider that
  answers outside a pick is a protocol error.
- Unlocking the plugin's own vault (a Bitwarden master password) is not decided: plugin
  components have no password field, and a browser-drawn field for "<plugin>'s own
  password" could be abused to phish other passwords (open question).
- Intended uses: a Bitwarden or Vaultwarden client plugin that talks to the Bitwarden
  server API over `net:user`; 1Password through its `op` command-line tool as a
  declared program; system passkey providers later, through the Credentials for Linux
  proposal (`credentialsd`) once it is more than a proposal. The experimental
  Credential portal supports WebAuthn credentials only, and Chromium's own WebAuthn
  path is outside plugins.
- The scam-prevention check for a saved password typed on another site compares typed
  text with the browser's own saved passwords; passwords of provider plugins are not in
  the vault, so that check does not cover them.

For the browser's own vault, import and export through the FIDO Alliance's Credential
Exchange Format are worth a separate decision: CXF 1.0 is a Proposed Standard, while the
protocol for exchanging between applications (CXP) is a Working Draft. Neither is a
plugin capability.

### Helper processes

| Helper | Started | Holds | Sandbox |
|---|---|---|---|
| `bus` (integration role) | On the first request that needs that bus; exits 30 s after its last use | One connection to the session or system bus | Plugin host sandbox plus `AF_UNIX` sockets and descriptor passing; Landlock reaches only the bus socket; own cgroup leaf under `<scope>/plugins` |
| `bus` (declared role) | Per plugin and bus with a granted `dbus:<id>` | One bus connection, the declared methods | As above |
| `device` | Per accepted device, while a plugin uses it | One device descriptor | Plugin host sandbox plus the device class's `ioctl` requests; no path reachable |
| `runner` | Per program run | Becomes the program at `execve` | `no_new_privs`, closed descriptors, fresh environment, resource limits, the declaration's Landlock ruleset, cgroup leaf with `memory.max` and `pids.max` |

Every helper is a separate executable found next to the browser's (never through
`PATH`), started from a worker thread with an empty environment, placed in its cgroup
before it executes, non-dumpable where the role allows (the runner leaves the program's
dumpability as the kernel sets it), killed and reaped when its grant is revoked or the
browser exits. Files, the LAN client, gamepads, capture and system disk space run in the
browser process on worker threads, never on the UI or IO thread.

### Order

Files first, then `net:lan`, then devices, on a broker extended for per-resource grants
and the "System access" settings. Desktop integration and system state follow with the
bus helper. Programs, generic D-Bus, input emulation, input capture and screen capture
come only after the broker, the indicator and the audit have shipped and been reviewed.
`credentials.provide` comes after C1 (password handles). Work packages are in
`docs/plugins/implementation-plan.md`.

Details: `docs/plugins/permissions.md`, `docs/plugins/packages.md`,
`docs/plugins/threat-model.md`.

## Consequences

- Plugins can do what native companion applications do today (sync a folder, control
  lights and speakers, drive a MIDI controller, run a command-line tool) without one,
  and every such action has a grant the user can see and revoke and, for the risky ones,
  an indicator and an audit entry.
- The plugin host's sandbox does not change. Three helper executables are added, each
  with its own seccomp list and tests; the runner's sandbox is weaker by nature, since
  it hosts arbitrary programs.
- Programs, generic D-Bus, input emulation and screen capture can do harm outside the
  browser once granted. The hold-to-confirm sheet, the indicator and the audit make
  that visible; they do not make it safe, and the sheet says so.
- The system's dialogs name the browser, probably as Chromium, so users see two
  consents for one action, and portal permissions remembered for "Chromium" are not
  per plugin; the browser keeps restore tokens per plugin to compensate.
- `credentials.provide` puts a third-party secret in a plugin host, which is the point
  of a password-manager client; a compromised provider plugin can lie about entries
  but cannot fill another site or read the browser's own vault.
- Files and LAN traffic run in the browser process: a bug in the path checks or the
  address rules is a bug in the browser. `openat2` with `RESOLVE_BENEATH` keeps the
  path rule in the kernel.
- Grants and their resources are user data: the install record gains the granted
  folders' paths and LAN hosts, in plain form like non-sensitive grants.
- Windows and macOS get explicit errors for every system capability.
- Revisit if Landlock ABI 9 is missing on the distributions users run (programs and the
  bus helper would need a mount-namespace design), if portals stop identifying
  unsandboxed applications by their systemd unit, if `credentialsd` becomes a stable
  portal, or if a helper's seccomp list has to grow beyond what its role explains.
