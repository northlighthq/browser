# 0016. TPM access through polkit

Status: Proposed
Date: 2026-11-30

This decision is security-sensitive: the browser asks the system for administrator
rights to change the user's groups. It needs review by both maintainers before it is
accepted or merged. It extends the TPM method of the key vault
(`docs/adr/0008-vault.md`, "TPM 2.0 with a PIN" and the amendment "Wiring into the
browser").

## Context

The TPM unlock method needs read and write access to `/dev/tpmrm0`, the kernel's TPM
resource manager, which the TPM helper (`sealer`) opens. tpm2-tss's udev rules
(`60-tpm-udev.rules`, shipped by Arch's `tpm2-tss` package) make it `root:tss 0660`;
tpm2-tss's documentation and ADR 0008 tell users to join group `tss`. Until now the
browser only said so in the method's error ("add your user to the tss group (sudo
usermod -aG tss $USER), then log out and back in"), and the user had to find a terminal.

Facts observed on the development machine (Arch, polkit 127, Hyprland), read-only:

- `/dev/tpmrm0` is `crw-rw---- root tss`, `/dev/tpm0` is `tss root`; the user is not in
  `tss`.
- `/usr/bin/pkexec` is set-user-ID root; it supports `--disable-internal-agent`, exits
  126 when the authentication dialog is dismissed and 127 when authorization fails or
  "No authentication agent found" (its own messages).
- `polkit-kde-agent` is installed but no graphical agent runs; only a
  `pkttyagent --fallback` started by `systemd-inhibit` under Hyprland, which asks on a
  terminal nobody sees.
- Arch's `shadow` package ships `gpasswd` but no `sg`; `/usr/bin/newgrp` comes from
  util-linux and only starts an interactive shell. The `sg` found first in `PATH` is an
  unrelated program in `~/.local/bin`.

Options considered:

- **A. Add the user to group `tss`** with `gpasswd -a <user> tss`, run by pkexec. The
  conventional fix, reversible with `gpasswd -d`, touching one line of `/etc/group` and
  `/etc/gshadow`. It takes effect at the next login and lets every process of the user
  open the TPM (as ADR 0008 already states for group `tss`).
- **B. A udev rule** `TAG+="uaccess"` for `tpmrm*`, as systemd does for FIDO keys,
  written to `/etc/udev/rules.d` and applied with `udevadm trigger`. It works without a
  new login and only for the active local session, but root must write a new file under
  `/etc` and override the distribution's rule; without a shell that means a fixed helper
  that writes fixed content, or root copying a user-writable file (a time-of-check to
  time-of-use and injection surface). It also gives the TPM to whoever sits at the seat,
  any user.
- **Collecting the administrator's password in the browser** (for `sudo -S`): refused.
  A web browser asking for the system password in its own page is what phishing looks
  like, trains users to type it into pages, and would put the password in a renderer's
  memory and CEF's message buffers.

## Decision

The browser offers option A through polkit: on Linux, when the TPM method is chosen and
the TPM cannot be opened because the user is not in group `tss`, a card explains why and
offers "Grant access", which runs

```
/usr/bin/pkexec --disable-internal-agent /usr/bin/gpasswd -a <user> tss
```

on a worker thread; the desktop's own polkit agent asks for an administrator's password.
The card always offers the same command to run in a terminal (with a copy button), and
shows only that when pkexec or a graphical agent is missing.

Details (`crates/app/src/tpm_access.rs`, `crates/app/src/shell/passwords.rs`):

- **Fixed command.** Absolute paths, no shell, no `PATH` lookup, empty environment,
  `/` as working directory, standard input and output closed. `--disable-internal-agent`
  keeps pkexec from asking on the terminal the browser was started from (the request
  would block unseen). pkexec must be a set-user-ID file owned by root and gpasswd a file
  owned by root. `gpasswd -a` adds one user to one group; `usermod -G` without `-a` would
  replace all supplementary groups.
- **The only variable argument is the user name**, taken from the process's real uid
  through `getpwuid_r` (never from `$USER`), looked up again with `getpwnam_r` to the
  same uid, and accepted only if it is ASCII letters, digits, `.`, `_`, `-`, starts with
  a letter or `_` (so never an option), has at most 32 bytes and is not root; the
  browser running as root is never offered the grant. Other names get the terminal
  command with `"$(id -un)"`.
- **Only group `tss`, only when it helps.** The grant is offered only when opening the
  device read-write fails with a permission error, the device's group is the `tss` group
  of `/etc/group`, the group may read and write it, and this session is not already in
  the group. A device of another group, without group read-write, or denied to a session
  that has the group (an access list or a security module) gets an explanation only.
- **Membership versus session.** If `/etc/group` lists the user in `tss` (or it is the
  primary group) but `getgroups()` and the effective group lack it, the card says to log
  out and back in, and offers no grant. After a successful grant the browser checks again
  and says the same.
- **No `sg`.** Starting the helper under the new group without a new login was
  rejected: Arch has no `sg`, a `sg` from `PATH` may be any program, and `sg -c` runs its
  command through `/bin/sh` (quoting the helper's path into a shell string);
  `setgid` is impossible without privileges. A new login is required, and the card says
  so.
- **Agent detection** is a hint: polkit cannot be asked whether an agent is registered
  for the session, so the browser looks for a known graphical agent among the user's
  processes (`/proc/<pid>/cmdline`, since `comm` is cut at 15 characters);
  `pkttyagent` does not count. pkexec's own "No authentication agent found" (exit 127)
  is authoritative and turns the card into the terminal command.
- **Outcomes**: granted, dismissed (126), not authorized (127), no agent (127 with that
  message), or failed with gpasswd's first error line (control characters removed, at
  most 200 characters). Closing the card kills pkexec while it waits for the dialog
  (allowed: its real uid is the user's). Only the outcome is logged, as a `warning:`;
  never the environment.
- **Events.** The new card actions are silent in the event catalog
  (`commands::announced`): plugins must not learn when the user authenticated as an
  administrator or which groups they belong to.
- **Tests.** The decision and the command are pure functions with injected facts
  (device, user, group file, session groups, programs found). The end-to-end test uses
  `--simulate-missing-tpm-access`, refused on the real profile like the debugging
  switches, which reports a missing membership and replaces pkexec with a fake that runs
  nothing and logs the command it would have run.
- **Other platforms** never offer it: the check reports nothing to fix and the grant
  says it is not supported.
- **Security keys** are unchanged: systemd's `uaccess` rules give hidraw devices to the
  active local session, and the vault already says so when it cannot open a key ("log in
  at the machine itself"); nothing is escalated for them.

## Consequences

- Users who pick the TPM get a working path without a terminal where a polkit agent
  runs; elsewhere they get the exact command. The administrator's password stays in the
  system's dialog.
- A new login is still needed after the grant, which the card cannot avoid.
- Group `tss` gives every process of the user the TPM, as before; the PIN and the TPM's
  dictionary-attack lockout protect the slot, not the device permission (ADR 0008).
- The browser now contains a path to an administrator command. Its inputs are fixed but
  for a checked user name; any change to the command, its arguments or the conditions
  that offer it needs both maintainers' review.
- UNVERIFIED: the real pkexec path (a desktop agent's dialog, gpasswd changing
  `/etc/group`) was not run during development; only the simulated path and the pure
  decisions are tested. On this machine no graphical agent runs, so the card shows the
  terminal command.
- Revisit if distributions move `/dev/tpmrm0` to `uaccess` (then no group is needed), if
  polkit gains a way to ask whether an agent serves the session, or if users report that
  the agent detection hides the button where an agent runs.
