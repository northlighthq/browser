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
