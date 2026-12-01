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
- KDE's `kdesu` is installed at `/usr/lib/kf6/kdesu` (Arch `kde-cli-tools`, not in
  `PATH`); `zenity` and `kdialog` are installed; no sudo askpass helper is installed,
  `SUDO_ASKPASS` is unset and `/etc/sudo.conf` names no `Path askpass`. `/usr/bin/sudo`
  is sudo 1.9.17 (set-user-ID root).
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
- **Other programs that ask for the password in their own window**, for desktops
  without a running polkit agent (the owner's Hyprland session among them, where pkexec
  answers "No authentication agent found"):
  - KDE's `kdesu`, a window that asks for a password and hands it to `su`, `sudo` or
    `doas` through a pseudo-terminal. Which one is a build default overridable in
    `kdesurc`: Arch builds it with `su` (root's password), Debian and Fedora with `sudo`
    (`KDESU_USE_SUDO_DEFAULT`; Arch `kdesu` PKGBUILD, Debian `kf6-kdesu`
    `debian/rules`, Fedora `kde-cli-tools.spec`). It runs the command through `/bin/sh
    -c` (KDESu `kdesu_stub.c`) and passes sudo no `-k` (KDESu `suprocess.cpp`).
    `kdesurc` also names the path of `su`/`sudo` and of the stub, and the user's own
    `~/.config/kdesurc` overrides `/etc/xdg/kdesurc`.
  - `sudo -A` with a graphical askpass helper (`ksshaskpass`, `gnome-ssh-askpass`,
    `lxqt-openssh-askpass`, `x11-ssh-askpass`, or the one `/etc/sudo.conf` names).
    `SUDO_ASKPASS` overrides sudo.conf (sudo(8), sudo.conf(5)). `-k` with a command
    "will not update the user's cached credentials" (sudo(8)).
  - Starting an installed polkit agent (here `polkit-kde-authentication-agent-1`) for
    one request.
  - `sudo` in a terminal window: the user types the password into sudo there.
  - An askpass wrapper script around `zenity --password` or `kdialog --password` (both
    installed here): not done by the browser. The wrapper would be a file the browser
    writes and sudo then executes: anything able to change it between writing and
    running (or a predictable path) plants code that receives the password. A wrapper
    installed by the administrator as a root-owned file and named in
    `/etc/sudo.conf` (`Path askpass`) is used like any other askpass helper; shipping
    such a wrapper as a package file is proposed for later, not implemented.
- **Collecting the administrator's password in the browser** (for `sudo -S`): refused.
  A web browser asking for the system password in its own page is what phishing looks
  like, trains users to type it into pages, and would put the password in a renderer's
  memory and CEF's message buffers.

## Decision

The browser offers option A: on Linux, when the TPM method is chosen and the TPM cannot
be opened because the user is not in group `tss`, a card explains why and offers "Grant
access", which asks a program of the system to run

```
/usr/bin/gpasswd -a <user> tss
```

as root. That program, never the browser, asks for the password in its own window. The
card names the way it is about to use and, while it runs, says which window to look
for. The ways, best first (`crates/app/src/passwords/tpm_access.rs`, `requests`):

1. **polkit** (when a graphical agent runs): `/usr/bin/pkexec --disable-internal-agent
   /usr/bin/gpasswd -a <user> tss`; the desktop's agent asks.
2. **kdesu**: `<kdesu> -n --noignorebutton -c "/usr/bin/gpasswd -a <user> tss"`. `-n`
   hides "keep password" (kdesu's daemon never holds it), `--noignorebutton` removes the
   button that runs the command without rights. kdesu gets `XDG_CONFIG_HOME=/etc/xdg`,
   so the user-writable `~/.config/kdesurc` cannot point it at another `sudo`, `su` or
   stub; only the administrator's `/etc/xdg/kdesurc` and the build default decide
   (with the side effect that the window ignores the user's KDE theme). The card says
   that kdesu may ask for root's password rather than the user's.
3. **sudo with an askpass helper**: `/usr/bin/sudo -A -k -p <prompt> -- /usr/bin/gpasswd
   -a <user> tss` with `SUDO_ASKPASS` set to the helper. The helper is the one
   sudo.conf names (only when sudo.conf is root's) or the first installed of a fixed
   list; the browser's own `SUDO_ASKPASS` is never used.
4. **A polkit agent started for this request**: only when no known agent runs. pkexec
   runs first; only when polkit answers "No authentication agent found" does the browser
   start the first installed agent of a fixed list, then repeat the same pkexec command
   (backing off from 200 ms to 1 s, for at most 10 s) until it is no longer refused for
   lack of an agent. polkit offers no call to ask whether an agent is registered, and
   the repeated pkexec shows nothing until the agent is there, so the first request
   that reaches the agent is the real one. The browser then stops that agent (its own
   child, by its pid) and never touches an agent it did not start.
5. **A terminal**: `<terminal> <args> /usr/bin/sudo -k -p <prompt> -- /usr/bin/gpasswd
   -a <user> tss`. It is also offered next to the command while another way is the
   first. `xdg-terminal-exec` when installed, otherwise the first installed of kitty,
   konsole, gnome-terminal, kgx, foot, alacritty, wezterm and xterm. The browser does
   not trust the terminal's exit status: it reads the group file every second until the
   user is listed, the terminal window (one that ran at least 5 s) closes, or 10 minutes
   pass. Terminals that hand the window to a running instance exit at once with status
   0, which is not an end.

**Moving to the next way.** A way is dropped, and the card offers the next one with
the reason, only when it could not ask at all: pkexec reported no agent (exit 127 with
pkexec's own "No authentication agent found"; pkexec runs with an empty environment, so
the message is untranslated), a program would not start, or a started agent did not
register in time. After the user dismissed a window, polkit refused, or a password was
wrong, the card shows that and stays on the same way: every way is a new click, and a
canceled dialog is never followed by another one. The user may skip the way the card
proposes for the next one ("Use … instead"), for example when kdesu asks for root's
password and root has none.

**Success** is the group file listing the user afterwards, never an exit status alone
(kdesu's and sudo's statuses do not tell a dismissed window from a failure, and their
messages are translated). The browser checks again and says that a new login is needed.

Details (`crates/app/src/passwords/tpm_access.rs`, `crates/app/src/shell/passwords/tpm_grant.rs`):

- **Trusted programs.** Every program is a fixed absolute path that must resolve,
  through every symlink and directory, to a file owned by root and writable by neither
  group nor others, in directories with the same property (`trusted_program`); pkexec
  and sudo must also be set-user-ID. Executing the path later reaches the same file,
  since only root can change anything along the way. The lists, with the package each
  path comes from (Arch, Debian trixie or sid, Fedora file lists), are `AGENT_PATHS`,
  `KDESU_PATHS`, `ASKPASS_PATHS` and `TERMINALS`.
- **No shell for our arguments**, no `PATH` lookup for our programs. kdesu's stub runs
  its command line through `/bin/sh`; that line is built from fixed parts and the
  checked user name, whose characters are inert in a shell. Terminals get the command
  as separate arguments after their documented separator (`-e`, `--`, `start --`), and
  always more than one argument: xterm, konsole and kgx treat a lone argument as a
  shell line.
- **Environment.** pkexec runs with an empty environment, as before. The windows (kdesu,
  sudo and its helper, the agent, the terminal) need the session: they get only
  `DISPLAY`, `WAYLAND_DISPLAY`, `XAUTHORITY`, `XDG_RUNTIME_DIR`,
  `DBUS_SESSION_BUS_ADDRESS`, `XDG_SESSION_TYPE`, `XDG_CURRENT_DESKTOP`, `HOME`, `LANG`,
  `LC_ALL` and `LC_MESSAGES` from the browser's environment (without control
  characters; the path variables only when absolute), and `PATH=/usr/bin:/bin`, so kdesu
  finds the system's `sudo` or `su` and never one in the user's directories. No `LD_*`,
  toolkit plugin paths or `SUDO_ASKPASS` pass through.
- **Credential caching.** sudo runs with `-k` and a command, so it neither uses nor
  writes the user's cached credentials, and no other process of the user can run sudo
  without a password because of this request. kdesu cannot be told so: it runs sudo in
  a pseudo-terminal of its own, and with sudoers' default `timestamp_type=tty` the
  record it leaves belongs to that terminal's session, which ends with kdesu (from
  sudoers(5); UNVERIFIED in practice). With `timestamp_type=global` an administrator
  configured, other processes of the user could run sudo without a password for the
  timeout (5 minutes by default). With `su`, nothing is cached. The
  browser does not run `sudo -K` afterwards: it would remove the user's other records
  too.
- **`$TERMINAL` is not honoured.** It is an informal convention (a shell word list such
  as `kitty -1`, with no defined way to pass a command), and any program that starts the
  browser can set it. The program it names would receive the administrator's password.
  `xdg-terminal-exec` is used because it implements the XDG proposal for the user's
  preferred terminal, but it has the same trust level: it reads `xdg-terminals.list` and
  desktop entries from the user's own directories, so a program of the user can choose
  the terminal. This is accepted because the program then shown is a terminal the user
  chose in their own configuration, and the same program could already replace the
  user's terminal or shell configuration; it needs both maintainers' review.
- **The only variable argument is the user name**, taken from the process's real uid
  through `getpwuid_r` (never from `$USER`), looked up again with `getpwnam_r` to the
  same uid, and accepted only if it is ASCII letters, digits, `.`, `_`, `-`, starts with
  a letter or `_` (so never an option), has at most 32 bytes and is not root; the
  browser running as root is never offered the grant. Other names get no way to ask,
  only the terminal command with `"$(id -un)"`.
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
  `pkttyagent` does not count. Every agent the browser may start is one the hint
  recognises, so it never starts a second one next to a running one.
- **Outcomes**: granted, dismissed (pkexec 126), not authorized (pkexec 127), unavailable
  (the next way is offered), canceled, or failed with the program's first error line
  (control characters removed, at most 200 characters). Closing the card stops the
  running way: pkexec, sudo, kdesu or the terminal the browser started, and the agent
  it started (allowed: their real uid is the user's). Only the way and the outcome are
  logged, as a `warning:`; never the environment.
- **Events.** The card actions (`grant_access`, `open_terminal`, `other_way`,
  `copy_command`) are silent in the event catalog (`commands::announced`): plugins must
  not learn when the user authenticated as an administrator or which groups they belong
  to.
- **Tests.** The decisions are pure functions with injected facts: which ways exist
  (device, user, group file, session groups, programs found), the commands of every way
  with hostile user names, program trust through symlinks, owners and writable files
  or directories, the terminal choice, sudo.conf parsing, the environment passed on,
  pkexec's outcomes, and when a terminal way ends. The end-to-end test uses
  `--simulate-missing-tpm-access`, refused on the real profile like the debugging
  switches, which reports a missing membership on a system with a running agent and a
  terminal, and replaces every way with a fake that runs nothing and logs the command
  it would have run.
- **Other platforms** never offer it: the check reports nothing to fix and the grant
  says it is not supported.
- **Security keys** are unchanged: systemd's `uaccess` rules give hidraw devices to the
  active local session, and the vault already says so when it cannot open a key ("log in
  at the machine itself"); nothing is escalated for them.

## Consequences

- Users who pick the TPM get a working path without typing a command where any of
  polkit, kdesu or a sudo askpass helper is available, or an agent is installed; else a
  terminal opens with sudo; else they get the exact command. The administrator's
  password stays in the system's window or the terminal.
- Risk: a way the browser starts shows a system window the user did not open
  themselves (kdesu, an askpass helper, an agent's dialog, a terminal). Users learn that
  a browser click can lead to a password window; each window is the system's own
  program, named on the card before the click, and appears only after that click.
- Risk: on Arch, kdesu asks for root's password; where root has no password, it cannot
  succeed, and the user has to choose the next way on the card.
- Risk: `xdg-terminal-exec` lets the user's own configuration choose the program that
  shows the sudo prompt (see "`$TERMINAL` is not honoured").
- A new login is still needed after the grant, which the card cannot avoid.
- Group `tss` gives every process of the user the TPM, as before; the PIN and the TPM's
  dictionary-attack lockout protect the slot, not the device permission (ADR 0008).
- The browser now contains a path to an administrator command. Its inputs are fixed but
  for a checked user name; any change to the command, its arguments or the conditions
  that offer it needs both maintainers' review.
- UNVERIFIED: no way was run for real during development (no pkexec, kdesu, sudo,
  askpass helper, agent or terminal elevation, no change to `/etc/group`); only the
  simulated path, the pure decisions, and the program checks against this machine's
  files (`trusted_program` accepts its pkexec, sudo, gpasswd, kdesu, agent and kitty)
  are tested. Also UNVERIFIED: that kdesu with `-n` starts no `kdesud`, that agents
  register within 10 s, that every listed terminal keeps the arguments as given (kitty's
  parser was checked with `kitty +runpy`; the others from their documentation or
  source), and sudo-rs:
  it supports `-A`, `-k` and `-p`, but whether `-k` with a command leaves no record is
  not documented. Arch ships sudo-rs as `/usr/bin/sudo-rs`, which is not used.
- Revisit if distributions move `/dev/tpmrm0` to `uaccess` (then no group is needed), if
  polkit gains a way to ask whether an agent serves the session, if users report that
  the agent detection hides the polkit way where an agent runs, or if a package ships a
  root-owned askpass wrapper around zenity or kdialog.
