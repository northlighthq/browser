# 0004. Windows build through CEF's bootstrap executable

Status: Proposed
Date: 2026-11-29

## Context

The browser is Linux-first, but it should also build, start and browse on Windows. The
memory work (own systemd scope, per-renderer cgroups, `memory.reclaim`, zram, glibc heap
tuning) is Linux-specific; the rest (CEF Views window, UI page, tabs, tab freezing,
ad blocking, downloads) is not.

Chromium's sandbox on Windows is not set up by the browser process alone. In the CEF 158
Windows distribution the application is a DLL loaded by CEF's prebuilt `bootstrap.exe`
(`bootstrapc.exe` for console applications), which initializes the sandbox before any of
the application's code runs. The DLL exports one of the entry points declared in
`include/cef_sandbox_win.h`:

```c
int RunWinMain(HINSTANCE hInstance, LPWSTR lpCmdLine, int nCmdShow,
               void* sandbox_info, cef_version_info_t* version_info);
int RunConsoleMain(int argc, char* argv[],
                   void* sandbox_info, cef_version_info_t* version_info);
```

The `cef` crate follows this model: with its default `sandbox` feature, its Windows
bundling helper (`build_util::win`) copies `<name>.dll` from the build and installs
`bootstrap.exe` as `<name>.exe`. Building the browser as a plain executable on Windows
compiles, but Chromium then runs without its sandbox, which the project never accepts.

On Linux the executable carries pieces that only work from the executable itself: the
`.init_array` capture of the original `argv` (`argv.rs`) and the `#[link(name = "cef")]`
block that keeps `libcef.so` ahead of libc in the link order (`main.rs`). Moving them
into a library can make the linker drop them silently.

Chromium parses its command line differently on Windows (`base/command_line.cc`): `/`
is a switch prefix besides `--` and `-`, switch names are lowercased, and the command
line is split with `CommandLineToArgvW` from `GetCommandLineW()`. Windows paths are
case-insensitive and accept both `\` and `/`.

## Decision

On Windows the browser is a DLL started by CEF's `bootstrap.exe`; on Linux it stays a
single executable.

- The `app` package becomes a library (`lib.rs` holds the modules and a `run` function
  taking the CEF main arguments and the sandbox information) plus the existing `browser`
  binary. `main.rs` keeps `argv`, the libcef link attribute and the call to
  `heap::configure`, and calls `run`.
- A small Windows-only package builds `browser.dll` (`cdylib`) that exports `RunWinMain`
  and calls `run` with the `HINSTANCE` and `sandbox_info` it receives. `sandbox_info` is
  passed to both `execute_process` and `initialize`. CEF's `bootstrap.exe` is installed
  next to it as `browser.exe`.
- The `browser` binary refuses to start on Windows and says that the browser starts
  through the bootstrap, so a plain `cargo build` cannot produce an unsandboxed browser.
- Linux-only features are compiled out on Windows; they are not stubs that report
  themselves as unsupported. Freezing background tabs works on both platforms.
- On Windows the startup guard reads the command line the way Chromium does
  (`CommandLineToArgvW` over `GetCommandLineW()`), accepts `/` as a switch prefix, and
  compares `--user-data-dir` with the real profile without regard to case or separator.
- The profile lives in `%LOCALAPPDATA%\northlight-browser`.

## Consequences

- Linux behaviour is unchanged; the refactor is checked by the link order
  (`readelf -d`), renderer process titles, the unit tests and `tools/e2e/smoke.mjs`.
- Windows builds are cross-compiled with `cargo xwin` and need CEF's Windows
  distribution; the Windows bundle is `browser.exe` (CEF's bootstrap), `browser.dll` and
  CEF's runtime files.
- Security-sensitive: process model, sandbox startup, the guard and the profile location
  change on Windows. Both maintainers review before merge.
- UNVERIFIED: whether `bootstrap.exe` checks code signatures of `browser.dll` and
  `libcef.dll` (the distribution's README is not part of the minimal archive); what the
  client must do with `version_info` (it carries a sandbox compatibility hash); and that
  renderers actually run sandboxed on Windows. These are checked on a Windows machine
  before the Windows build is called working.
- No memory measurements exist for Windows; nothing about Windows memory use is
  claimed.
- Revisit if the `cef` crate or CEF drop the bootstrap model, or if Windows gets memory
  features of its own.

## Amendment (2026-11-30): features added since, on Windows

Many features landed after the first Windows build. This amendment records what each does
on Windows. Nothing here has run on a Windows machine; every Windows behaviour below is
UNVERIFIED until it has (the checks to run are listed at the end).

### Compiled out, or reported

The decision above says Linux-only features are compiled out rather than stubs. That
stays for code nobody can ask for: the systemd scope and renderer cgroups (`scope`),
memory measurement (`memstat`), glibc heap tuning (`heap`) and the `argv` capture are not
built on Windows, and the governor then freezes tabs without a memory budget. Anything the
interface offers gets an explicit message on Windows instead of disappearing silently, as
the project's platform rule requires: setting a memory budget says there is none on
Windows, and the TPM and FIDO2 unlock methods say they are not supported there yet.

### Per feature

| Feature | Windows behaviour |
|---|---|
| Vault, passwords, recovery codes, saved logins, protected containers | As on Linux (pure Rust). |
| Keyring and saved-logins directories | Created with a protected access control list for the user and SYSTEM; directories and files that other accounts can access are refused (ADR 0008, Windows amendment). |
| Master secrets in memory | `VirtualLock`ed pages; no dump exclusion (ADR 0008). |
| Other programs reading the browser's memory | `guard::deny_ptrace` sets a protected process access list instead of `PR_SET_DUMPABLE`; the vault runs only when it succeeded, as on Linux. What it does not stop is in ADR 0008. |
| FIDO2 security keys | Unavailable with a message: non-elevated programs cannot open FIDO devices on Windows 10 1903 and later, and `webauthn.dll` does not fit the method's device layer (ADR 0008). |
| TPM | Unavailable with a message, no helper started; `sealer.exe` builds and refuses to run. |
| Windows Hello | Designed only (ADR 0008). |
| Memory budget, renderer cgroups, `/proc` discovery | Compiled out (`scope`, `memstat`); setting a budget is refused with a message. |
| Keyboard shortcuts | Ctrl, Alt and Shift with Windows virtual-key codes, as everywhere. AltGr arrives as Ctrl+Alt on Windows, so a key typed with AltGr (`@`, `€` and brackets on many European layouts) never runs a Ctrl+Alt shortcut (`keymap::types_with_altgr`). Labels read `Ctrl`, which is right on Windows. |
| DevTools bridge server | `CefServer` listens on 127.0.0.1 only. Windows Defender Firewall asks the user when a program listens on a network interface; a loopback-only socket is not reachable from the network and should not prompt (by reasoning; UNVERIFIED). |
| Clipboard clearing of copied passwords | Through the UI page, as on Linux; nothing platform-specific. |
| Downloads folder, profile location, settings paths | Downloads use the user's Downloads known folder; the profile is `%LOCALAPPDATA%\northlight-browser`; a download folder in the settings must be an absolute path, which on Windows means with a drive or UNC prefix. |
| Standard error | `bootstrap.exe` is a GUI program, so `warning:` and `error:` lines are not seen on a normal launch; features that fail report in the interface. `bootstrapc.exe` (console) shows them. |

### Checks on a Windows machine before the build is called working

- The browser starts sandboxed (renderers at untrusted integrity in Process Explorer),
  renderers and the GPU process run, and pages load, with the process access list
  applied.
- Another program of the same user cannot open the browser process with
  `PROCESS_VM_READ` (for example Process Explorer's memory strings view fails), Task
  Manager still lists and ends it, and saved passwords start.
- The keyring directory's access list (`icacls <profile>\vault`) lists only the user and
  SYSTEM, and the vault refuses a directory made readable to `Users`.
- AltGr+E types `€` in a text field on a German or Spanish layout while a Ctrl+Alt+E
  shortcut is bound, and left Ctrl+Alt+E runs the shortcut.
- Opening DevTools shows no firewall prompt.
- A crash of the browser process still produces a Windows Error Reporting report, or
  the loss is recorded; a screen reader (Narrator) still reads the interface.
- The unit tests pass (`cargo xwin test --target x86_64-pc-windows-msvc`).
