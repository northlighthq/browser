# 0001. Own systemd scope and one cgroup per renderer

Status: Proposed
Date: 2026-11-29

## Context

The tab governor compresses the memory of background tabs into zram by writing to cgroup
v2 `memory.reclaim`. cgroup v2 charges memory to the cgroup a process was in when it
allocated the memory; moving a process later leaves its memory behind. Two facts made
per-tab compression impossible:

- Chromium moves its browser process, and only that process, into
  `app-org.chromium.Chromium-<pid>.scope` on its first XDG portal request
  (`components/dbus/xdg/systemd.cc`, `components/dbus/xdg/portal.cc`, Chromium
  158.0.8127.89). Nothing disables it short of a Chromium patch: the only exits are a
  detected Flatpak/Snap sandbox, no systemd on the session bus, or a PID of 1 or less.
  The zygotes, the network service and every renderer, started earlier, stay in the
  cgroup the browser was launched in. Started from a terminal, that cgroup also holds
  the shell, so it is not exclusive and the governor never compressed renderer memory.
- CEF exposes no renderer process IDs.

Measured on Linux 7.1 (cgroup v2, systemd user session):

- Creating the scope unit with the exact name Chromium computes, before CEF starts,
  makes Chromium's `StartTransientUnit` fail with `UnitExists`; every browser process
  then stays in that scope. Chromium logs the failure as an error line.
- With `Delegate=yes` the browser can create cgroups below its scope. A renderer moved
  into its own cgroup a few milliseconds after the zygote forks it keeps more than 90 %
  of its anonymous memory charged there (the rest is zygote memory shared copy-on-write
  and its first allocations). Moving a renderer that runs in another user and PID
  namespace works unprivileged.
- Given the original `argv` memory, Chromium titles each renderer
  `--type=renderer ... --renderer-client-id=<n>`, and every CEF frame identifier starts
  with that client id in hex (`libcef/common/frame_util.cc`), which maps tabs to
  renderers.

## Decision

On Linux, before CEF initializes, the browser process creates the scope unit Chromium
would create (`app-org.chromium.Chromium[.<channel>]-<pid>.scope`) with `Delegate=yes`
through `busctl` (systemd's D-Bus client; no new library), moves itself into
`<scope>/browser` and enables the memory controller below the scope. A placement thread
moves each renderer into `<scope>/renderers/<pid>` when CEF announces a renderer launch.
CEF receives the process's original `argv` so that process titles carry the renderer
client id. Compression targets only the cgroups of renderers whose tabs may all be
compressed (background for at least 10 s, not loading, not playing audio); without
client ids it falls back to the whole scope.

If any step fails, the browser prints a warning and keeps its previous behaviour.

## Consequences

- Compression works wherever the browser is started, and no longer compresses the
  memory of the active tab, the browser process or the GPU process. In two benchmark
  pairs (`results/os-b-*`, `results/os-d-*`, preliminary) this read a half to a quarter
  as many pages back from swap and used less idle CPU; live tabs were equal in one pair
  and halved in the other. The cold memory of the browser, network and GPU processes is
  no longer compressed, which raises the honest total a little. Compressing the browser
  cgroup after the renderers (`results/os-c-*`) failed the governor end-to-end test
  (no discard within 30 s with a budget below the fixed cost) and was dropped.
- Compression starts only once a tab has been in the background for 10 seconds, when
  its renderer can be targeted.
- Memory sampling reads the processes from the scope's cgroups instead of scanning every
  process on the system, and skips the page-table walk while the scope's cgroup counters
  do not change (`results/os-memthread-cpu-2026-11-29`: memory thread from about 3 % to
  under 1 % of a core).
- The browser depends on the scope name Chromium computes. A Chromium change to that
  name, or to when it migrates, would move the browser out of its scope; the placement
  thread checks every two seconds and warns.
- Process titles now show each process's type, as in Chrome.
- A renderer can rewrite its own title. It is read once, right after the fork, and a
  wrong value only makes the browser compress the wrong renderer.
- Another program running as the same user can write to the delegated cgroups, as it
  could to any of the user's cgroups; defending against same-user malware is out of
  scope.
- Security-sensitive: the change affects the process environment of every browser
  process (cgroup placement, process titles). It does not change sandbox flags.
- Revisit if Chromium gains a switch to skip the scope migration, if CEF exposes
  renderer process IDs, or if systemd is not available on a target platform.
