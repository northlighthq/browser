# 0044. Scheduled libcef builds on the build node

Status: Proposed
Date: 2026-12-04

## Context

The browser's patched libcef (ADR 0037, ADR 0040) is built from a Chromium checkout on
the project's build node. Until now each build was started by hand in a container
without limits. That container shares the node, and its SATA disk, with other running
services. A build from scratch takes about 4 hours on 8 cores (ADR 0037). Builds by hand
leave no record of which patches and arguments made which libcef, and two people (or a
person and a script) can write to the same `out/` directory at once.

The disk's I/O scheduler is `mq-deadline`, so the container's `--blkio-weight` had no
effect: a build could take the disk from the services.

The repository is public. A GitHub Actions runner on the node would run workflows that a
pull request can change. GitHub advises against self-hosted runners for public
repositories, and the node holds other services.

## Decision

The node runs a Jenkins controller and one build agent, each a container with resource
limits. Two scheduled jobs build `main` (`ci/libcef/`, `docs/libcef-builds.md`).

- `libcef-official` at 03:00 and `libcef-dev` at 14:00, Europe/Madrid. Each builds only
  when the CEF commit, a patch, its GN arguments or the build script changed since its
  last successful build, and only `refs/heads/main`: no pull requests, no forks.
- The node pulls from GitHub; GitHub can start nothing on the node. The controller is
  reachable only on the node's loopback, with a local administrator whose password is
  made on the node and never leaves it. Anonymous users see nothing.
- The agent has 8 of 16 CPUs, 24 GB without swap, a task limit, absolute read and write
  limits on the SATA disk (bytes and operations per second, which `mq-deadline`
  honours), only the capabilities sshd needs, and `no-new-privileges`. Ninja runs 8 jobs
  at low priority. Neither container has the Docker socket.
- Each build checks its libcef as ADR 0037 asks and keeps a package with a manifest
  naming everything that made it. A lock file lets one build write to the checkout at a
  time; the old hand-run container is stopped.
- Configuration is code: the images (base pinned by digest, plugins by version), the
  Jenkins configuration and the jobs live in `ci/libcef/` and are installed by
  `install-node.sh`, which touches nothing else on the host.

## Consequences

- Patch changes reach a tested, recorded build within half a day without anyone
  starting it; every package says what it contains.
- Builds take longer than before: the disk limits slow a build from scratch, probably
  past the 4 hours measured without them (UNVERIFIED until the first such build). The
  official job has a 14-hour limit and a night to itself; an incremental build after a
  patch change recompiles a few files and relinks libcef.
- Anyone who can push to `main` can run code on the node, inside the agent's limits.
  The agent has the Chromium checkout and network access but no secrets except its own
  SSH host key. This is a security-sensitive change and needs both maintainers' review.
- Jenkins and its plugins need updates: a controller left unpatched is the usual way
  into a Jenkins server. Keeping it off the network limits that to the node's users.
- Packages stay on the node until someone downloads them; publishing them as GitHub
  releases and reporting results on commits needs a GitHub App installed by an
  organisation administrator.
- The browser's own tests (`tools/e2e`) do not run on the node: Chromium's sandbox
  needs unprivileged user namespaces, which the node's hardened kernel disables
  (`kernel.unprivileged_userns_clone = 0`), and enabling them, or loosening the
  container's seccomp profile, would weaken the host for every service. They run on
  developers' machines, against a downloaded package.
- Moving to a new CEF version stays a change by hand: the `cef` crate's bindings must
  match libcef.
- Revisit if the node stops sharing its disk, if a hosted runner can build Chromium in
  reasonable time, or if CEF publishes a way to add the exports without a source build.
