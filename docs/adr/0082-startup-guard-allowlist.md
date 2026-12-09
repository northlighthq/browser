# 0082. Startup guard: an allowlist of switches on the real profile

Status: Proposed (security-sensitive: needs review by both maintainers)
Date: 2026-12-09

## Context

- The startup guard (`security::guard`) protects the real profile from a program of the
  user that starts the browser with switches that open a debugging channel, load code,
  weaken isolation or log traffic: the classic way an infostealer takes sessions from a
  Chromium-based browser. Until now it refused a list of known switches
  (`DANGEROUS_SWITCHES`) and let every other switch through.
- Chromium and CEF read hundreds of switches and add new ones with every version. The
  list missed several that CEF 158's `libcef.so` contains (each checked with
  `strings libcef.so | grep -x <name>`): `--ssl-key-log-file` (TLS secrets to a file),
  `--browser-subprocess-path` (the program CEF starts for every subprocess),
  `--disable-gpu-sandbox`, `--no-zygote`, `--disable-seccomp-filter-sandbox`,
  `--disable-namespace-sandbox`, `--disable-setuid-sandbox`, `--in-process-gpu`,
  `--enable-logging`, `--log-file`, `--v`, `--vmodule`, `--force-fieldtrials`,
  `--force-fieldtrial-params`, `--allow-file-access-from-files`,
  `--custom-devtools-frontend`, `--auto-open-devtools-for-tabs`, and
  `--password-store`, whose value `basic` makes Chromium encrypt cookies with a fixed
  key. A denylist is only as good as the last review of Chromium's switches.
- The environment has the same weakness. `SSLKEYLOGFILE` makes Chromium write the TLS
  secrets of every connection to a file: a debug build on a throwaway profile, started
  with it set and opening a local `https` page, wrote `CLIENT_HANDSHAKE_TRAFFIC_SECRET`,
  `CLIENT_TRAFFIC_SECRET_0` and the other TLS 1.3 secrets of its three connections to the
  file. Libraries the browser's processes load after `main` read other variables that
  decide which code they load (below).

## Decision

On the real profile, the guard accepts only the switches in
`guard::REAL_PROFILE_SWITCHES` and `guard::HARDENING_SWITCHES`, and refuses every other
switch. Throwaway profiles keep the earlier rule: everything but the sandbox switches
(`--no-sandbox`, `--single-process`) is accepted there.

What reaches the browser process on the real profile, and why each entry is or is not on
the list:

| Entry | Why |
| --- | --- |
| Positional arguments, and everything after a bare `--` | Links from other programs (ADR 0063). The desktop file starts the browser with `-- %u`; the parser stops at `--`, as Chromium does, so nothing after it is a switch. |
| `--user-data-dir` | Chooses the profile. A value naming the real profile (or a directory inside it) is the real profile and gets these rules. |
| `--ozone-platform` | Chooses X11 or Wayland, which a user may need. It accepts any value Chromium knows, `headless` included; a headless browser on the real profile shows nothing but opens no channel either. |
| `--safe-mode` | Takes power away from plugins, themes and Chromium features (ADR 0032, ADR 0045). |
| `--portable` | A copy started from an AppImage runs without installing itself (ADR 0058); the AppImage's container test passes it. |
| `--memory-budget-mb`, `--discard-after-minutes`, `--discard-min-tabs` | The tab governor's budget and discard rules, documented for users in `README.md`, read on every profile and checked when read. The worst a program can do with them is have background tabs discarded early. |
| `--no-experiments` (`HARDENING_SWITCHES`) | The browser adds it itself; a launcher may add it too. |
| `--portal-file-chooser` | Not on the list. The file chooser's helper is dispatched in `main` before the guard runs, and only when it is the whole command line (`system::portal::is_helper`); among other arguments it does not start the helper, and the browser has no use for it. |
| `--type=…` | Not on the list and never checked: a command line with `--type` is a CEF subprocess, which skips the browser process's preflight. |
| Restarts and installs | Add nothing new. A restart from the settings (`shell::components::restart`) passes this start's own switches, which already passed the guard; the installer's start of the installed copy (`shell::installation`) and a copy that cannot run sandboxed (`unsandboxed_appimage`) pass none or the original ones. A second start handed to a running browser runs the guard in its own process first. |
| AppImage, packages, updater | The AppImage's `AppRun` passes its arguments through; the AppImage runtime consumes its own `--appimage-*` options. The packages install the desktop file above; the updater never starts the browser. The packaging tests start it on throwaway profiles. |
| Chromium and CEF's own switches | CEF adds switches to the command line it processes, not to the browser process's `argv`; the guard never sees them. |

The documented dangerous switches stay in `DANGEROUS_SWITCHES`, now with the ones above,
each with its reason. The settings name them (`system::flags::REFUSED`), and the tests go
through them and through spelling variants (case, `-` and, on Windows, `/` prefixes, `=`
values, repeats, a `--` separator) to show each is refused.

TLS key logging works only in development. `SSLKEYLOGFILE` and `--ssl-key-log-file` are
honoured only when both hold: the executable is a debug build (`cfg(debug_assertions)`)
and the profile is a throwaway one. Otherwise the browser refuses to start with an
`error:` saying why (`guard::check_key_log`); on the real profile the switch is refused
by the allowlist first, and on a throwaway profile of a release build by this check,
although such a profile accepts every other switch but the sandbox ones. The variable is
not removed from the environment silently: a user who set it learns that it was refused.
It counts as set even when empty.

The warning about code injected through the environment (`guard::injection_env_vars`,
which already covered `LD_PRELOAD` and `LD_AUDIT`) gains the loader variables that a
traced throwaway launch showed read. Each was set to a path or name that exists nowhere,
and `strace -f` of CEF 158 recorded the process that looked it up (Arch-based Linux, glib
2.90, GTK 3.24.52, libglvnd 1.7.0, Mesa 26.3, Vulkan loader 1.4.363, on Xvfb):

| Variable | Read by |
| --- | --- |
| `GTK_MODULES`, `GTK3_MODULES` | the browser process (GTK opened `<name>.so`) |
| `GTK_PATH` | the browser process (GTK looked a module of `GTK_MODULES` up in its directories, `<dir>/modules/lib<name>.so` and versioned variants, before its own `/usr/lib/gtk-3.0`; traced without a session bus) |
| `GIO_MODULE_DIR`, `GIO_EXTRA_MODULES` | the browser process (GIO looked the directories up) |
| `GDK_PIXBUF_MODULE_FILE` | the browser process (opened) |
| `__EGL_VENDOR_LIBRARY_FILENAMES` | the GPU process when it uses EGL (`--use-angle=gl-egl`; Chromium uses EGL on Wayland, not traced) |
| `VK_DRIVER_FILES`, `VK_ICD_FILENAMES`, `VK_ADD_DRIVER_FILES`, `VK_LAYER_PATH`, `VK_ADD_LAYER_PATH` | the GPU process when it uses Vulkan (`--use-angle=vulkan --enable-features=Vulkan`); `VK_ICD_FILENAMES` and `VK_ADD_DRIVER_FILES` only showed when `VK_DRIVER_FILES` was unset, as the loader documents |

`LIBGL_DRIVERS_PATH`, `GBM_BACKENDS_PATH` and `LIBVA_DRIVERS_PATH` were set in the same
runs and never read; `__EGL_VENDOR_LIBRARY_DIRS`, set alone with `--use-angle=gl-egl`, was
not read either (libglvnd read its default directory). They are not listed.
`__GLX_VENDOR_LIBRARY_NAME` is read by the GPU process on X11 (it looked up
`libGLX_<name>.so.0`), but it names a library that the dynamic loader finds in the
system's library path, which only `LD_*` changes (`LD_PRELOAD` and `LD_AUDIT` are
reported, and `LD_LIBRARY_PATH` when it names a directory the user could change), and it
is not listed either.

`LD_PRELOAD` and `LD_AUDIT` are reported whatever their value. The loader variables name
paths, and one is reported only when a path it names is one a program running as the
user could change (`guard::injection_env_vars`): the path, resolved, or for a path that
does not exist the nearest existing directory above it, or a directory above that, does
not belong to root or is writable by its group or by others. As for `LD_LIBRARY_PATH`, a
directory above may be writable by all with the sticky bit (`/tmp`), which keeps others
from replacing what root owns in it; a file of root's in `/tmp` passes, the user's own
file there or a missing one does not. A relative or empty entry is reported. A
`GTK_MODULES` entry without a `/` is a module name that GTK looks up in `GTK_PATH`
(itself checked) and its own module directory, and counts like a library name. The
browser reports such variables as it does `LD_PRELOAD`: on standard error, and on the
real profile in the window.

## Consequences

- A switch Chromium adds in a later version is refused on the real profile until it is
  put on the list on purpose. So is any switch a user typed by habit (`--incognito`,
  `--new-window`, `--url=`): the browser does not start and says which switch was
  refused. Programs that start the browser with such switches stop working until they
  use links only.
- The allowlist is short and has a reason per entry; a review of a CEF bump no longer has
  to find every new dangerous switch.
- On a throwaway profile the sandbox-weakening switches above (`--disable-gpu-sandbox`,
  `--no-zygote`, the namespace, seccomp and setuid ones, `--in-process-gpu`) remain
  accepted, as every non-sandbox switch was before. Moving them to the switches refused
  on every profile is a separate decision.
- Distributions set several of these variables for ordinary reasons: on the machine the
  traces ran on, `/etc/environment` sets `__GLX_VENDOR_LIBRARY_NAME=mesa`, and the session
  sets `__EGL_VENDOR_LIBRARY_FILENAMES` to libglvnd's two vendor files in
  `/usr/share/glvnd/egl_vendor.d/` (hybrid graphics); `GTK_MODULES` commonly names
  `canberra-gtk-module` or `appmenu-gtk-module`. A warning for any value set would show
  at every start there and teach users to ignore it. Library and module names, and paths
  only root can change, are therefore not reported (tested with these values in
  `guard::tests::this_machines_graphics_and_gtk_settings_are_not_reported`). These
  libraries load after `main`, so a refusal would work for them where it would not for
  `LD_PRELOAD`; it would also stop the browser wherever a path is merely unusual. The
  warning is kept.
- A program running as the user that can write the environment can still point these
  variables at a root-owned file that loads something unexpected (another vendor's
  driver, a module installed for another program); that loads only code root installed.
- Windows: whether CEF's bootstrap executable passes the browser DLL a switch of its own
  was not checked; such a switch would now be refused on the real profile (UNVERIFIED).
- Revisit when a legitimate launcher needs a switch on the real profile: add it to the
  list with its reason, never by turning the list back into a denylist.
