# Patched libcef builds

The browser can run on a libcef built from source with the patches in `patches/cef/`
and `patches/chromium/` (ADR 0037, ADR 0040, ADR 0052, ADR 0073, ADR 0078). Those builds run on the project's build node, in two daily slots,
through a Jenkins controller and one build agent, each a container with resource limits
(ADR 0044). Nobody builds libcef there by hand.

## What runs when

| Job | When (Europe/Madrid) | Builds |
|---|---|---|
| `libcef-official` | 03:00-03:15 | `is_official_build=true` (ThinLTO): the build releases and measurements use |
| `libcef-dev` | 14:00-14:15 | the same arguments without `is_official_build`: quicker incremental builds for development |

Both build `main` of `https://github.com/uqlock/browser.git` only; pull requests and
forks are never built. A job builds only when something it depends on changed since its
last successful build: `patches/cef/cef-commit`, a patch in either directory, the variant's GN arguments
(`ci/libcef/args-*.gn`) or `ci/libcef/build.sh`. Otherwise it ends at once. A change
merged into `main` therefore reaches the next slot; "Build with parameters" and `FORCE`
build at once, which on the shared node should wait for the night.

A build resets the CEF tree and applies every patch in `patches/cef/` in name order. It
then puts back the Chromium files the previous build patched and applies
`patches/chromium/` in name order, recording the files it changes. A Chromium patch may
only change files that CEF's own patches leave alone (the build refuses otherwise), and
a CEF patch may add files only under `libcef/browser/embedder/`, which the reset
removes. Then the build runs `gn gen` and
`autoninja -j 8`, then checks the result as ADR 0037 asks (`__libc_free` imported, no
`malloc` or `free` of its own, every export `system/contents.rs` looks up) and packages
the runtime files with `manifest.json` (CEF commit, Chromium version, GN arguments,
patch hashes, Chromium's patches as `chromium/<name>`, the libcef Build ID and the
repository commit). Jenkins keeps the packages
of the last four builds of each job.

## Using a build

The controller listens on the node's loopback only:

```sh
ssh -N -L 18480:127.0.0.1:18480 root@<build node>   # then http://127.0.0.1:18480
```

The `admin` password is in `/services/jenkins/secrets/admin-password` on the node
(readable by root). Download a package from a build's artifacts and install it into a
`CEF_PATH` next to the stock distribution's headers:

```sh
mkdir -p ~/.cache/cef-patched/158.0.6
cp -al ~/.cache/cef/158.0.6/cef_linux_x86_64 ~/.cache/cef-patched/158.0.6/   # stock layout
zstd -dc libcef-official-*.tar.zst | tar -x -C /tmp && \
  cp --remove-destination /tmp/libcef-official-*/{libcef.so,*.pak,icudtl.dat,v8_context_snapshot.bin,chrome-sandbox} \
    ~/.cache/cef-patched/158.0.6/cef_linux_x86_64/
CEF_PATH=~/.cache/cef-patched cargo build
```

Replace the runtime files together: `*.pak`, `icudtl.dat` and the V8 snapshot must come
from the same build as `libcef.so`. Check `manifest.json` against `patches/` before
measuring with a build.

For a release, run the end-to-end test against the release's libcef with
`BROWSER_E2E_REQUIRE_PATCHED=1`: a check that would be skipped on a stock libcef (the
keyboard lock, the blocked pop-up notice) then fails, and the run fails if the browser
says on standard error that its libcef lacks any patch. Without it, a run on a stock
libcef passes with those checks skipped.

```sh
BROWSER_E2E_REQUIRE_PATCHED=1 node tools/e2e/smoke.mjs
```

On a libcef with `optional-components.patch` the check of the Widevine CDM runs in
the zygote before its sandbox: run the end-to-end check `components.mjs` on a new build
(it plants a hint and checks that no library is loaded), and play protected video once
with Widevine chosen, which needs network access and two restarts.

Run it on an `official` build, not only a `dev` one: official builds check indirect
calls (CFI, `-fsanitize=cfi-icall`) and trap on a call to a function libcef did not take
the address of itself, such as one the browser hands a patch. A patch that calls the
browser through a function pointer makes that call in a `DISABLE_CFI_ICALL` function
(`blocked-popups.patch`); the first version of that patch did not, passed on the `dev`
build and ended the official build's browser at the first pop-up blocked without a
click.

## On the node

- `/services/browser-build`: the Chromium checkout (`cef/chromium/src`), depot_tools and
  the `out/` directories; mounted at `/build` in the agent.
  `/build/ci-state/<variant>.fingerprint` records the last successful build,
  `/build/ci-state/chromium-files` the Chromium files the last build patched, and
  `/build/.build.lock` lets one build write at a time.
- `/services/jenkins`: `home/` (the controller's data), `secrets/` (admin password, the
  controller's SSH key for the agent, the agent's host key), `agent-ssh/` (mounted
  read-only into the agent) and `src/` (the copy of `ci/libcef` last installed).
- Containers `browser-ci-controller` (1 CPU, 2 GB, loopback port 18480) and
  `browser-ci-agent` (8 CPUs, 24 GB, no swap, 8192 tasks, at most 120 MB/s and 150
  reads/s, 80 MB/s and 100 writes/s on the SATA disk, only the capabilities sshd needs)
  on the network `browser-ci`. Neither has the Docker socket. The controller logs into
  the agent over SSH as `builder` (uid 2000, `install-node.sh`), which runs the builds
  and owns `/services/browser-build`; root cannot log in. Job DSL's script security is
  off because the only Job DSL is the job list in `casc.yaml` itself (see the comment
  there); a job that runs Job DSL from anywhere else needs it on.

Installing or changing the service: copy `ci/libcef` to the node and run, as root,
`JENKINS_IMAGE=jenkins/jenkins@sha256:<digest> ./install-node.sh` from it. It recreates
both containers and keeps the data and secrets. Pin a new image by its digest; update
`plugins.txt` with the versions the new controller reports.

Moving to another CEF version is not automatic: the `cef` crate is pinned and its
bindings must match libcef. Bump the crate, update the checkout with `automate-git.py`
inside the agent as `builder` (`docker exec -it -u builder browser-ci-agent bash`, with
the build lock held), write the new commit into
`patches/cef/cef-commit`, and rebase the patches; the next slot builds it.
