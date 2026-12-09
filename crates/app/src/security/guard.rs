//! Startup hardening for the browser process.
//!
//! Infostealers and targeted malware abuse Chromium command-line switches to
//! open a debugging channel, load an extension or weaken isolation on the
//! user's real profile. Chromium and CEF read hundreds of switches, and new ones
//! arrive with every version, so on the real profile only the switches in
//! [`REAL_PROFILE_SWITCHES`] are accepted and every other one is refused (ADR 0082).
//! Like Chrome 136+, the others are accepted when the browser runs on a throwaway
//! profile (`--user-data-dir` pointing somewhere other than the real profile), which
//! holds no user secrets.

use std::path::{Path, PathBuf};

/// The only switches accepted on the real profile (ADR 0082). Everything else that
/// reaches the browser process there is refused; positional arguments (links) and
/// everything after a bare `--` are not switches.
///
/// Matching is exact on the switch name (without leading dashes), which the parser
/// lowercases. [`HARDENING_SWITCHES`] are accepted too: the browser adds them itself.
pub(crate) const REAL_PROFILE_SWITCHES: &[&str] = &[
    // Chooses the profile; a value naming the real profile is the real profile.
    "user-data-dir",
    // Chooses X11 or Wayland, which the user may need on their desktop.
    "ozone-platform",
    // Takes power away from plugins, themes and Chromium features (ADR 0032, ADR 0045);
    // it is how the user gets back into a browser a choice of theirs broke.
    "safe-mode",
    // A copy started from an AppImage runs without installing itself (ADR 0058).
    "portable",
    // The tab governor's budget and discard rules, documented for users in README.md.
    // They are checked when read (`memory_policy`) and only change when background
    // tabs are frozen or discarded.
    "memory-budget-mb",
    "discard-after-minutes",
    "discard-min-tabs",
];

/// Switches known to be dangerous on the real profile, each with the reason. None is on
/// [`REAL_PROFILE_SWITCHES`], so the guard refuses each of them there like any other
/// switch it does not know; the list keeps the reasons, names them in the settings
/// (`system::flags::REFUSED`), and the tests go through it so that an entry added to
/// the allowlist by mistake is caught.
pub(crate) const DANGEROUS_SWITCHES: &[&str] = &[
    // Debugging channels (cookie theft via CDP).
    "remote-debugging-port",
    "remote-debugging-pipe",
    "remote-debugging-address",
    "remote-allow-origins",
    // Code loading.
    "load-extension",
    "disable-extensions-except",
    "renderer-cmd-prefix",
    "utility-cmd-prefix",
    "gpu-launcher",
    "js-flags",
    // Runs an unsigned plugin from a directory of the caller's choice; a program that
    // can start the browser could run its own code with the grants given to it.
    "load-plugin",
    // Isolation weakening.
    "disable-web-security",
    "disable-site-isolation-trials",
    "disable-features",
    "enable-features",
    // TLS weakening.
    "ignore-certificate-errors",
    "ignore-certificate-errors-spki-list",
    "allow-running-insecure-content",
    // Traffic redirection. `--host-resolver-rules` (the network service's resolver)
    // and `--host-rules` (its connection mapping) send any host name to an address of
    // the caller's choice: that address gets the user's plain-http traffic and, with a
    // certificate valid for the name, the user's sessions. `--proxy-server` and
    // `--proxy-pac-url` route every request through a proxy, or a PAC script that
    // picks one per request, of the caller's choice, which learns every host the user
    // visits and sees plain-http traffic. `--no-proxy-server` takes the traffic off a
    // proxy the user set in the system's settings, revealing the user's address to
    // every site. Proxies set in the system's settings, or on Linux in the
    // `*_proxy` environment variables (not checked here), still apply.
    "host-resolver-rules",
    "host-rules",
    "proxy-server",
    "proxy-pac-url",
    "no-proxy-server",
    // Activity reporting: prints tab, workspace and window events to stderr, which a
    // program that launches the browser could read.
    "log-events",
    // Network logging (Chromium's NetLog) to a file of the caller's choice. With
    // `--net-log-capture-mode=Everything` it records cookies, credentials and request
    // bodies, so a program that can start the browser could take the user's sessions;
    // even the default mode records every URL. The other two only tune the log.
    "log-net-log",
    "net-log-capture-mode",
    "net-log-max-size-mb",
    // Memory access: keeps the browser process dumpable, so other programs of the user
    // can attach a debugger or profiler, or read its memory (unlocked keyrings, saved
    // passwords being filled) through ptrace or /proc/<pid>/mem. See `deny_ptrace`.
    "allow-ptrace",
    // Permission bypass: CEF grants every camera, microphone and screen capture
    // request without asking the browser (`--enable-media-stream`, see
    // `CefPermissionHandler::OnRequestMediaAccessPermission`), and Chromium's fake
    // media UI accepts them in place of the user. Either would let a program that
    // starts the browser watch and listen through it.
    "enable-media-stream",
    "use-fake-ui-for-media-stream",
    // Test double: makes the browser report that the user cannot open the TPM and
    // replaces the administrator command that would fix it with one that runs nothing.
    // Harmless in itself, but a real profile must only ever show the system's state.
    "simulate-missing-tpm-access",
    // Test double: the importer looks for other browsers' profiles under a directory
    // of the caller's choice instead of the user's home, and never asks the system
    // keyring. It starts no import (the user still chooses one in the settings), but
    // a real profile must only ever be offered the user's own browsers.
    "import-sources-home",
    // Test double: sends file chooser requests to another D-Bus bus (`system::portal`),
    // whose owner then decides which files pages are given.
    "portal-bus",
    // Test double: replaces uBlock Origin's reviewed scriptlet code with files from a
    // URL and hashes of the caller's choice (`shield::scriptlets::Source::test`), which
    // the browser would then run in the pages of every site its lists name.
    "test-scriptlet-resources",
    // Test double: filter lists are downloaded from a URL of the caller's choice, over
    // plain http too (`shield::lists::use_test_source`). Rules downloaded in a run may
    // use uBlock Origin's trusted scriptlets, so that server would choose code run in
    // the pages of every site.
    "test-filter-lists",
    // Test double: SponsorBlock lookups go to a server of the caller's choice, over
    // plain http too, and the watch pages of a host of its choice count as YouTube's
    // (`media::sponsorblock::test_endpoint`). That server would learn which videos the
    // user watches and choose where they seek to.
    "sponsorblock-api",
    "sponsorblock-video-host",
    // Test double: lets sync's WebDAV connections use plain http to a loopback address
    // (`syncing::webdav::Address`), for the end-to-end test's local server. Any program
    // on the machine could listen there and read what sync sends: the encrypted files,
    // and the user name and app password of the connection.
    "sync-allow-http-loopback",
    // Test double: the update check fetches a release manifest from a server of the
    // caller's choice, over plain http too, trusts a root key of its choice and assumes
    // an install kind (`updates::Source::test`). That server would choose what the
    // browser tells the user about updates, and learn when it runs.
    "test-update-check",
    // Test doubles of AppImage installs (`updates::install`): behave as a copy started
    // from an AppImage, as one whose sandbox is unavailable, or as one installed by the
    // updater with its files under a directory of the caller's choice. Nothing is
    // installed or run in those runs, but a real profile must only ever show the
    // system's own state.
    "test-appimage",
    "simulate-no-userns",
    "test-installation",
    // Chromium components (`security::components`, ADR 0078). The browser sets the
    // first two itself from the user's choices: `--allowed-components` names the
    // components the patched libcef lets Chromium's component updater fetch, and
    // `--allow-widevine-cdm` lets it load a Widevine CDM. A program that can start the
    // browser could otherwise turn on requests to Google the user did not choose, or
    // have a CDM loaded into the browser's processes. `--component-updater` sends
    // update checks to a server of the caller's choice (`url-source=`), which would
    // learn when the browser runs and which components it holds.
    "allowed-components",
    "allow-widevine-cdm",
    "component-updater",
    // TLS key logging: Chromium writes the secrets of every TLS connection to the file,
    // so whoever reads it can decrypt the user's traffic and take their sessions. On a
    // throwaway profile `check_key_log` still refuses it outside debug builds, as the
    // environment variable with the same effect.
    "ssl-key-log-file",
    // Code loading: CEF starts every subprocess (renderers included) from this program.
    "browser-subprocess-path",
    // Sandbox weakening: the GPU process, the zygote's namespaces or seccomp filters,
    // or the GPU work moved into the unsandboxed browser process.
    "disable-gpu-sandbox",
    "no-zygote",
    "disable-seccomp-filter-sandbox",
    "disable-namespace-sandbox",
    "disable-setuid-sandbox",
    "in-process-gpu",
    // Logging to a file or stderr of the caller's choice, with URLs at higher levels.
    "enable-logging",
    "log-file",
    "v",
    "vmodule",
    // Field trials turn Chromium features on without `--enable-features`.
    "force-fieldtrials",
    "force-fieldtrial-params",
    // Isolation weakening: local files read other local files.
    "allow-file-access-from-files",
    // DevTools: a frontend of the caller's choice, or DevTools opened for every tab.
    "custom-devtools-frontend",
    "auto-open-devtools-for-tabs",
    // Cookie encryption: `--password-store=basic` makes Chromium encrypt cookies and
    // other secrets with a fixed key instead of one in the system's keyring.
    "password-store",
    // The file chooser's helper is dispatched before the guard when it is the whole
    // command line (`system::portal::is_helper`); among other arguments it is not the
    // helper, and the browser has no use for it.
    "portal-file-chooser",
];

/// Switches that disable the sandbox. Refused on every profile, throwaway or not:
/// running web content unsandboxed is never an acceptable debugging shortcut.
pub(crate) const SANDBOX_SWITCHES: &[&str] = &["no-sandbox", "single-process"];

/// Switches the browser process adds to its own command line on every profile, so that
/// the chrome://flags list in the profile's `Local State` adds no switch
/// [`check_switches`] never saw. Other ways a profile file might change Chromium's
/// switches or features (a planted variations seed, for one) were not examined.
pub const HARDENING_SWITCHES: &[&str] = &[
    // At every start Chromium turns the list `browser.enabled_labs_experiments` of the
    // profile's `Local State` file (what chrome://flags writes) into switches, after
    // `check_switches` read argv. A program that can write the profile could add
    // `--disable-site-isolation-trials` (`site-isolation-trial-opt-out@1`),
    // `--unsafely-treat-insecure-origin-as-secure` or `--ignore-gpu-blocklist` on the real
    // profile: all three were observed in chrome://version with CEF 158. With
    // `no-experiments` (`switches::kNoExperiments`) Chromium skips that conversion and
    // the same file adds nothing.
    "no-experiments",
];

/// Environment variables that let another process inject code, or files that decide
/// which code is loaded, into the browser's processes (ADR 0082), with what their value
/// names.
///
/// The loader variables were each seen at work by setting them to a path or name that
/// exists nowhere and tracing a throwaway launch (`strace -f`) of CEF 158 on Arch-based
/// Linux with glib 2.90, GTK 3.24.52, libglvnd 1.7.0, Mesa 26.3 and Vulkan loader
/// 1.4.363: the process named below opened or looked up the probe. Variables that were
/// also traced and never showed read (`LIBGL_DRIVERS_PATH`,
/// `GBM_BACKENDS_PATH`, `LIBVA_DRIVERS_PATH`) are not listed. Neither is
/// `__GLX_VENDOR_LIBRARY_NAME` (read by the GPU process on X11): it names a library
/// (`libGLX_<name>.so.0`) that the dynamic loader finds in the system's library path,
/// which only `LD_*` changes, and distributions set it for ordinary reasons (`mesa` in
/// `/etc/environment`).
const INJECTION_ENV_VARS: &[(&str, Names)] = &[
    // The dynamic loader: libraries loaded into every process before `main`.
    ("LD_PRELOAD", Names::Code),
    ("LD_AUDIT", Names::Code),
    // GTK 3 loads each module named here into the browser process
    // (`lib<name>.so` was looked up in `GTK_PATH`'s directories, then GTK's own).
    ("GTK_MODULES", Names::GtkModules),
    ("GTK3_MODULES", Names::GtkModules),
    ("GTK_PATH", Names::Paths),
    // GIO loads every module in these directories into the browser process (the
    // directories were looked up).
    ("GIO_MODULE_DIR", Names::Paths),
    ("GIO_EXTRA_MODULES", Names::Paths),
    // gdk-pixbuf reads its loaders, libraries it then loads, from this file (opened by
    // the browser process).
    ("GDK_PIXBUF_MODULE_FILE", Names::Paths),
    // libglvnd's EGL reads the vendor libraries to load from these files (opened by the
    // GPU process when it uses EGL, which Chromium does on Wayland and with
    // `--use-angle=gl-egl`).
    ("__EGL_VENDOR_LIBRARY_FILENAMES", Names::Paths),
    // The Vulkan loader reads the drivers and layers to load from these files and
    // directories (opened by the GPU process when it uses Vulkan). `VK_ICD_FILENAMES`
    // is the older name of `VK_DRIVER_FILES`.
    ("VK_ICD_FILENAMES", Names::Paths),
    ("VK_DRIVER_FILES", Names::Paths),
    ("VK_ADD_DRIVER_FILES", Names::Paths),
    ("VK_LAYER_PATH", Names::Paths),
    ("VK_ADD_LAYER_PATH", Names::Paths),
];

/// What the value of a variable in [`INJECTION_ENV_VARS`] names, which decides when it
/// is reported.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Names {
    /// Code to load: any value that is not empty.
    Code,
    /// Files or directories separated by `:` that code, or the list of code to load, is
    /// read from: only an entry that a program running as the user could change, or
    /// create (see [`only_root_can_change`]). An empty or relative entry counts as one:
    /// it may stand for the current directory.
    Paths,
    /// GTK modules separated by `:`: an entry with a `/` is a path, as for
    /// [`Names::Paths`]; a bare name is looked up like a library name, in `GTK_PATH`
    /// (reported on its own) and then GTK's system module directory.
    GtkModules,
}

/// The environment variable that makes Chromium write the secrets of every TLS
/// connection to the file it names (as `--ssl-key-log-file` does): whoever reads that
/// file can decrypt the user's traffic, cookies included. CEF 158 honours it: a
/// throwaway launch with it set wrote the secrets of its connections (ADR 0082).
pub const KEY_LOG_ENV_VAR: &str = "SSLKEYLOGFILE";

/// A command-line switch as parsed from `argv`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Switch {
    pub name: String,
    pub value: Option<String>,
}

/// Why the browser refused to start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    pub switches: Vec<String>,
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "refusing to start: the switch(es) --{} are not allowed on the real profile. \
             Use a throwaway profile with --user-data-dir=<empty directory> for debugging.",
            self.switches.join(", --")
        )
    }
}

/// Switch prefixes Chromium accepts, longest first (`kSwitchPrefixes` in
/// `base/command_line.cc`).
const SWITCH_PREFIXES: &[&str] = &["--", "-"];
/// On Windows Chromium also accepts `/`, so `/remote-debugging-port=9222` is a switch.
const WINDOWS_SWITCH_PREFIXES: &[&str] = &["--", "-", "/"];

/// Parses Chromium-style switches (`--name`, `--name=value`, `-name`, and on Windows
/// `/name`). Names are lowercased, as Chromium does on Windows.
///
/// Parsing stops at a bare `--`, after which everything is positional, matching
/// Chromium's `base::CommandLine`.
pub fn parse_switches<I, S>(args: I) -> Vec<Switch>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    parse_switches_for(args, cfg!(windows))
}

/// [`parse_switches`] with or without the Windows prefixes, so that both are tested on
/// every platform.
fn parse_switches_for<I, S>(args: I, windows: bool) -> Vec<Switch>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let prefixes = if windows {
        WINDOWS_SWITCH_PREFIXES
    } else {
        SWITCH_PREFIXES
    };
    let mut switches = Vec::new();
    for arg in args {
        let arg = arg.as_ref();
        if arg == "--" {
            break;
        }
        let Some(body) = prefixes.iter().find_map(|p| arg.strip_prefix(p)) else {
            continue;
        };
        if body.is_empty() {
            continue;
        }
        let (name, value) = match body.split_once('=') {
            Some((name, value)) => (name, Some(value.to_string())),
            None => (body, None),
        };
        switches.push(Switch {
            name: name.to_ascii_lowercase(),
            value,
        });
    }
    switches
}

/// Returns `true` when this invocation is a CEF/Chromium subprocess.
pub fn is_subprocess(switches: &[Switch]) -> bool {
    switches.iter().any(|s| s.name == "type")
}

/// The effective `--user-data-dir` (Chromium uses the last occurrence).
pub fn user_data_dir(switches: &[Switch]) -> Option<PathBuf> {
    switches
        .iter()
        .rev()
        .find(|s| s.name == "user-data-dir")
        .and_then(|s| s.value.as_deref())
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

/// Checks the browser-process switches against the real profile location.
pub fn check_switches(switches: &[Switch], real_profile_root: &Path) -> Result<(), Refusal> {
    check_switches_for(switches, real_profile_root, cfg!(windows))
}

/// Whether the browser runs on a throwaway profile: a `--user-data-dir` that is not
/// the real profile. Developer features (such as the page menu's "Inspect") are only
/// offered there.
pub fn is_throwaway(switches: &[Switch], real_profile_root: &Path) -> bool {
    throwaway_for(switches, real_profile_root, cfg!(windows))
}

fn throwaway_for(switches: &[Switch], real_profile_root: &Path, windows: bool) -> bool {
    user_data_dir(switches).is_some_and(|dir| !same_location(&dir, real_profile_root, windows))
}

/// [`check_switches`] with or without the Windows path rules.
fn check_switches_for(
    switches: &[Switch],
    real_profile_root: &Path,
    windows: bool,
) -> Result<(), Refusal> {
    let throwaway = throwaway_for(switches, real_profile_root, windows);

    let accepted =
        |name: &str| REAL_PROFILE_SWITCHES.contains(&name) || HARDENING_SWITCHES.contains(&name);
    let mut refused: Vec<String> = switches
        .iter()
        .filter(|s| {
            SANDBOX_SWITCHES.contains(&s.name.as_str())
                || (!throwaway && !accepted(s.name.as_str()))
        })
        .map(|s| s.name.clone())
        .collect();
    refused.sort();
    refused.dedup();

    if refused.is_empty() {
        Ok(())
    } else {
        Err(Refusal { switches: refused })
    }
}

/// Whether the browser starts in safe mode (`--safe-mode`): no plugin draws any piece of
/// the interface in place of the browser, and no theme's layout is used, so the user
/// always reaches the browser's own address bar, lock and prompts (ADR 0032); and
/// Chromium starts without the features chosen in Settings, Chromium, so a choice that
/// keeps it from starting can be undone (ADR 0045). It only
/// takes power away from plugins and themes, so it is allowed on the real profile and
/// read generously: any spelling the parser accepts and any value (`=0` too) turn it
/// on. After a bare `--` it is a positional argument, as for Chromium.
pub fn safe_mode(switches: &[Switch]) -> bool {
    switches.iter().any(|s| s.name == "safe-mode")
}

/// How many different directories `--load-plugin` may name: each unpacked plugin can
/// start a plugin host of its own, so a command line cannot start an unbounded number
/// of processes (`docs/plugins/developer-experience.md`, section 3).
pub const MAX_UNPACKED_PLUGINS: usize = 8;

/// The directories of unpacked plugins to load (`--load-plugin=<dir>`, repeatable), in
/// order, each once. [`check_switches`] refuses the switch on the real profile, so this
/// is only asked on a throwaway one. A switch without a directory, or more than
/// [`MAX_UNPACKED_PLUGINS`] different directories, is refused rather than ignored, so a
/// mistyped command line does not start without a plugin unnoticed.
pub fn plugin_dirs(switches: &[Switch]) -> Result<Vec<PathBuf>, String> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    for switch in switches.iter().filter(|s| s.name == "load-plugin") {
        let dir = switch
            .value
            .as_deref()
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .ok_or_else(|| "--load-plugin needs a directory: --load-plugin=<dir>".to_string())?;
        if !dirs.contains(&dir) {
            dirs.push(dir);
        }
    }
    if dirs.len() > MAX_UNPACKED_PLUGINS {
        return Err(format!(
            "--load-plugin names {} directories; at most {MAX_UNPACKED_PLUGINS} are allowed",
            dirs.len()
        ));
    }
    Ok(dirs)
}

/// The directory the importer treats as the home holding other browsers' profiles
/// (`--import-sources-home=<dir>`), if given; [`check_switches`] refuses the switch on
/// the real profile. A relative or empty directory, or the switch given twice with
/// different directories, is refused rather than ignored, so a test never falls back
/// to the developer's own browsers.
pub fn import_sources_home(switches: &[Switch]) -> Result<Option<PathBuf>, String> {
    let mut found: Option<PathBuf> = None;
    for switch in switches.iter().filter(|s| s.name == "import-sources-home") {
        let dir = switch
            .value
            .as_deref()
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .ok_or_else(|| {
                "--import-sources-home needs an absolute directory: --import-sources-home=<dir>"
                    .to_string()
            })?;
        match &found {
            Some(other) if *other != dir => {
                return Err(
                    "--import-sources-home is given twice with different directories".to_string(),
                );
            }
            _ => found = Some(dir),
        }
    }
    Ok(found)
}

/// Whether the browser process must shut other programs of the user out of its memory
/// ([`deny_ptrace`]): always, unless `--allow-ptrace` is given, which
/// [`check_switches`] refuses on the real profile.
pub fn denies_ptrace(switches: &[Switch]) -> bool {
    !switches.iter().any(|s| s.name == "allow-ptrace")
}

/// Whether the browser process is to be made non-dumpable ([`apply_ptrace_plan`]).
static DENY_PTRACE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// What [`apply_ptrace_plan`] did.
static PTRACE_DENIED: std::sync::OnceLock<Result<(), String>> = std::sync::OnceLock::new();

/// Records, early in the browser process, whether [`apply_ptrace_plan`] makes it
/// non-dumpable later.
pub fn plan_ptrace(deny: bool) {
    DENY_PTRACE.store(deny, std::sync::atomic::Ordering::SeqCst);
}

/// Makes the browser process non-dumpable as planned ([`plan_ptrace`]), once: after CEF
/// started its zygotes, which set up their user namespace in children forked from this
/// process and cannot write their own `uid_map` while it is non-dumpable (Chromium then
/// aborts rather than run without its sandbox). `Ok` when the process is non-dumpable
/// now; the error says why not (including `--allow-ptrace`).
pub fn apply_ptrace_plan() -> &'static Result<(), String> {
    PTRACE_DENIED.get_or_init(|| {
        if DENY_PTRACE.load(std::sync::atomic::Ordering::SeqCst) {
            let result = deny_ptrace();
            if let Err(e) = &result {
                eprintln!("error: {e}");
            }
            result
        } else {
            Err("--allow-ptrace was given".into())
        }
    })
}

/// Makes the calling process non-dumpable (`PR_SET_DUMPABLE` 0).
///
/// A process of the same user can otherwise attach with `ptrace` or read
/// `/proc/<pid>/mem`, which is how an infostealer running as the user would read an
/// unlocked keyring out of the browser. Yama's `ptrace_scope` 1 (the default on many
/// distributions) already stops attaching to non-descendants, but not a process the
/// adversary started itself (a launcher or wrapper is an ancestor), nor systems with
/// `ptrace_scope` 0; non-dumpable covers both. It also means no core dump of the browser
/// process (unless `fs.suid_dumpable` is 2, when the kernel writes one readable only by
/// root), and `/proc/<pid>` files of the browser process belong to root.
///
/// The flag is reset by `execve`, so the zygote, renderers, GPU and utility processes
/// that Chromium starts by `fork` and `exec` are not affected. It is inherited by
/// `fork`, so it must not be set before Chromium has set up its namespace sandbox (see
/// [`apply_ptrace_plan`]).
///
/// # Errors
/// The kernel refused. Windows has its own version below; other platforms report that it
/// is not done.
#[cfg(target_os = "linux")]
pub fn deny_ptrace() -> Result<(), String> {
    use std::os::raw::{c_int, c_ulong};
    unsafe extern "C" {
        fn prctl(
            option: c_int,
            arg2: c_ulong,
            arg3: c_ulong,
            arg4: c_ulong,
            arg5: c_ulong,
        ) -> c_int;
    }
    const PR_SET_DUMPABLE: c_int = 4;
    // SAFETY: PR_SET_DUMPABLE takes one integer and touches no memory of ours; the unused
    // arguments are zero as prctl(2) asks.
    if unsafe { prctl(PR_SET_DUMPABLE, 0, 0, 0, 0) } != 0 {
        return Err(format!(
            "cannot keep other programs out of the browser's memory (PR_SET_DUMPABLE): {}",
            std::io::Error::last_os_error()
        ));
    }
    Ok(())
}

/// Replaces the access control list of the calling process so that other processes of
/// the user can no longer open it to read or write its memory, inject a thread or
/// duplicate its handles: the Windows counterpart of the Linux version.
///
/// By default a process grants its user full access, so any program the user runs can
/// call `ReadProcessMemory` on the browser and read unlocked keyrings. The new, protected
/// list grants the process's owner (the user, through the `OWNER RIGHTS` entry) only
/// `PROCESS_QUERY_LIMITED_INFORMATION`, `SYNCHRONIZE`, `PROCESS_TERMINATE` and
/// `READ_CONTROL`, so Task Manager still lists and ends the browser. `OWNER RIGHTS`
/// also takes away the owner's implicit right to rewrite the list (`WRITE_DAC`), which
/// would otherwise undo it. SYSTEM keeps full access. `PROCESS_DUP_HANDLE` is withheld
/// as well: with it, a program could duplicate a full-access handle to the process.
///
/// What it does not stop: a program holding a handle opened before (the program that
/// started the browser keeps the full-access handle `CreateProcess` returned),
/// administrators and `SeDebugPrivilege`, DLL injection through window hooks
/// (`SetWindowsHookEx`), UI Automation, synthetic input and keyloggers, and a replaced
/// `browser.dll` where the browser is installed in a directory the user can write.
/// Chromium's sandbox does not protect the browser process, which is its broker. The
/// processes Chromium starts get the default access control list of the user's token,
/// so renderers, the GPU process and utilities are not affected.
///
/// # Errors
/// The security descriptor cannot be built or applied.
#[cfg(windows)]
pub fn deny_ptrace() -> Result<(), String> {
    use std::ffi::c_void;
    use std::ptr;
    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn ConvertStringSecurityDescriptorToSecurityDescriptorW(
            text: *const u16,
            revision: u32,
            descriptor: *mut *mut c_void,
            length: *mut u32,
        ) -> i32;
        fn GetSecurityDescriptorDacl(
            descriptor: *mut c_void,
            present: *mut i32,
            dacl: *mut *mut c_void,
            defaulted: *mut i32,
        ) -> i32;
        fn SetSecurityInfo(
            handle: *mut c_void,
            object: i32,
            info: u32,
            owner: *mut c_void,
            group: *mut c_void,
            dacl: *mut c_void,
            sacl: *mut c_void,
        ) -> u32;
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcess() -> *mut c_void;
        fn LocalFree(memory: *mut c_void) -> *mut c_void;
    }
    // Values from the Windows SDK (sddl.h, accctrl.h, winnt.h).
    const SDDL_REVISION_1: u32 = 1;
    const SE_KERNEL_OBJECT: i32 = 6;
    const DACL_SECURITY_INFORMATION: u32 = 0x4;
    const PROTECTED_DACL_SECURITY_INFORMATION: u32 = 0x8000_0000;
    // Owner (OW = OWNER RIGHTS): READ_CONTROL | SYNCHRONIZE |
    // PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_TERMINATE. SYSTEM (SY): all access.
    const DACL: &str = "D:P(A;;0x121001;;;OW)(A;;0x1fffff;;;SY)";

    let failed = |what: &str, err: std::io::Error| {
        format!("cannot keep other programs out of the browser's memory ({what}): {err}")
    };
    let text: Vec<u16> = DACL.encode_utf16().chain(Some(0)).collect();
    let mut descriptor: *mut c_void = ptr::null_mut();
    // SAFETY: `text` is a NUL-terminated SDDL string; on success `descriptor` is
    // allocated for us and freed with LocalFree below.
    if unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            text.as_ptr(),
            SDDL_REVISION_1,
            &mut descriptor,
            ptr::null_mut(),
        )
    } == 0
    {
        return Err(failed(
            "security descriptor",
            std::io::Error::last_os_error(),
        ));
    }
    let (mut present, mut dacl, mut defaulted) = (0, ptr::null_mut(), 0);
    // SAFETY: `descriptor` is valid until freed below; the out pointers are valid, and
    // `dacl` points into `descriptor`.
    let status = unsafe {
        if GetSecurityDescriptorDacl(descriptor, &mut present, &mut dacl, &mut defaulted) == 0
            || present == 0
            || dacl.is_null()
        {
            Err(std::io::Error::last_os_error())
        } else {
            // The pseudo handle of the current process has every access right,
            // WRITE_DAC included.
            match SetSecurityInfo(
                GetCurrentProcess(),
                SE_KERNEL_OBJECT,
                DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
                ptr::null_mut(),
                ptr::null_mut(),
                dacl,
                ptr::null_mut(),
            ) {
                0 => Ok(()),
                code => Err(std::io::Error::from_raw_os_error(code as i32)),
            }
        }
    };
    // SAFETY: allocated by ConvertStringSecurityDescriptorToSecurityDescriptorW and
    // freed exactly once; `dacl` is not used after this.
    unsafe { LocalFree(descriptor) };
    status.map_err(|err| failed("process access control list", err))
}

/// See the Linux version: other platforms say it is not done.
#[cfg(not(any(target_os = "linux", windows)))]
pub fn deny_ptrace() -> Result<(), String> {
    Err(format!(
        "keeping other programs out of the browser's memory is not supported on {}",
        std::env::consts::OS
    ))
}

/// The switch that makes Chromium write the secrets of every TLS connection to the file
/// it names, like [`KEY_LOG_ENV_VAR`].
pub const KEY_LOG_SWITCH: &str = "ssl-key-log-file";

/// How TLS key logging was asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyLogAsk {
    /// `--ssl-key-log-file` ([`KEY_LOG_SWITCH`]).
    Switch,
    /// `SSLKEYLOGFILE` ([`KEY_LOG_ENV_VAR`]).
    Env,
}

/// Why the browser refused to start: TLS key logging was asked for where it is not
/// allowed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyLogRefusal {
    /// A release build, on any profile.
    ReleaseBuild(KeyLogAsk),
    /// A debug build on the real profile.
    RealProfile(KeyLogAsk),
}

impl std::fmt::Display for KeyLogRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (ask, why) = match self {
            KeyLogRefusal::ReleaseBuild(ask) => (ask, "this is not a debug build"),
            KeyLogRefusal::RealProfile(ask) => (ask, "this is the real profile"),
        };
        let (asked, fix) = match ask {
            KeyLogAsk::Switch => (format!("--{KEY_LOG_SWITCH} was given"), "leave it out"),
            KeyLogAsk::Env => (format!("{KEY_LOG_ENV_VAR} is set"), "unset it"),
        };
        write!(
            f,
            "refusing to start: {asked}, which would make the browser write the keys of \
             every TLS connection to a file, and {why}. TLS key logging works only in a \
             debug build on a throwaway profile (--user-data-dir=<empty directory>); {fix} \
             to start the browser."
        )
    }
}

/// Refuses TLS key logging, by [`KEY_LOG_SWITCH`] or [`KEY_LOG_ENV_VAR`], unless the
/// browser is a debug build running on a throwaway profile. The switch is found however
/// [`parse_switches`] accepts it, with or without a value; the variable counts as set
/// even when empty: refusing costs nothing there, and whether Chromium ignores an empty
/// value was not checked. `lookup` reads the environment. On the real profile
/// [`check_switches`] already refuses the switch, as every switch off the allowlist.
pub fn check_key_log(
    switches: &[Switch],
    lookup: impl Fn(&str) -> Option<String>,
    debug_build: bool,
    throwaway: bool,
) -> Result<(), KeyLogRefusal> {
    let ask = if switches.iter().any(|s| s.name == KEY_LOG_SWITCH) {
        KeyLogAsk::Switch
    } else if lookup(KEY_LOG_ENV_VAR).is_some() {
        KeyLogAsk::Env
    } else {
        return Ok(());
    };
    match (debug_build, throwaway) {
        (true, true) => Ok(()),
        (false, _) => Err(KeyLogRefusal::ReleaseBuild(ask)),
        (true, false) => Err(KeyLogRefusal::RealProfile(ask)),
    }
}

/// Returns the names of the code-injection environment variables that are set in a
/// way another program could have used ([`INJECTION_ENV_VARS`]): one that loads code
/// whatever its value, or one that names a path a program running as the user could
/// change. `lookup` reads the environment, `resolve` canonicalizes a path (`None` when
/// it does not exist) and `owner_mode` gives a path's owner and mode bits.
pub fn injection_env_vars(
    lookup: impl Fn(&str) -> Option<String>,
    resolve: impl Fn(&Path) -> Option<PathBuf>,
    owner_mode: impl Fn(&Path) -> Option<(u32, u32)>,
) -> Vec<&'static str> {
    let changeable = |entry: &str| {
        let path = Path::new(entry);
        !path.is_absolute() || !only_root_can_change(path, &resolve, &owner_mode)
    };
    INJECTION_ENV_VARS
        .iter()
        .filter(|(name, names)| {
            let Some(value) = lookup(name).filter(|v| !v.is_empty()) else {
                return false;
            };
            match names {
                Names::Code => true,
                Names::Paths => value.split(':').any(changeable),
                Names::GtkModules => value
                    .split(':')
                    .filter(|entry| entry.contains('/'))
                    .any(changeable),
            }
        })
        .map(|(name, _)| *name)
        .collect()
}

/// Whether only root can change `path` or create it: the path, resolved, or for a path
/// that does not exist the nearest directory above it that does, passes
/// [`changeable_by_user`]'s rule. Nothing resolving at all counts as changeable.
fn only_root_can_change(
    path: &Path,
    resolve: &impl Fn(&Path) -> Option<PathBuf>,
    owner_mode: &impl Fn(&Path) -> Option<(u32, u32)>,
) -> bool {
    let mut candidate = Some(path);
    while let Some(p) = candidate {
        if let Some(real) = resolve(p) {
            return !changeable_by_user(&real, owner_mode);
        }
        candidate = p.parent();
    }
    false
}

/// Whether a program running as the user could change the resolved path `path`: it or
/// a directory above it does not belong to root, or is writable by its group or by
/// others, except that a directory above may be writable by all with the sticky bit
/// (`/tmp`), which keeps others from renaming what root owns in it. An unknown owner
/// counts as changeable.
fn changeable_by_user(path: &Path, owner_mode: &impl Fn(&Path) -> Option<(u32, u32)>) -> bool {
    const GROUP_OR_OTHER_WRITE: u32 = 0o022;
    const STICKY: u32 = 0o1000;
    let mut current = Some(path);
    while let Some(p) = current {
        match owner_mode(p) {
            Some((0, mode))
                if mode & GROUP_OR_OTHER_WRITE == 0 || (p != path && mode & STICKY != 0) => {}
            _ => return true,
        }
        current = p.parent();
    }
    false
}

/// The entries of `LD_LIBRARY_PATH` (`value`) from which a program running as the user
/// could have had a library loaded into the browser before `main`: an empty entry (the
/// dynamic loader reads it as the current directory) or a relative one, and an existing
/// directory that the user could change. A directory counts as safe when it and every
/// directory above it belong to root and are writable by nobody else, except that a
/// directory above may be writable by all with the sticky bit (`/tmp`), which keeps
/// others from renaming what root owns in it. `resolve` canonicalizes a path (`None`
/// when it does not exist: nothing was loaded from it); `owner_mode` gives a path's
/// owner and mode bits.
pub fn writable_library_dirs(
    value: &str,
    resolve: impl Fn(&Path) -> Option<PathBuf>,
    owner_mode: impl Fn(&Path) -> Option<(u32, u32)>,
) -> Vec<String> {
    if value.is_empty() {
        return Vec::new();
    }
    value
        .split(':')
        .filter(|entry| {
            let path = Path::new(entry);
            if entry.is_empty() || !path.is_absolute() {
                return true;
            }
            resolve(path).is_some_and(|dir| changeable_by_user(&dir, &owner_mode))
        })
        .map(|entry| {
            if entry.is_empty() {
                "the current directory".to_string()
            } else {
                entry.to_string()
            }
        })
        .collect()
}

/// Whether `a` is `b` or inside it, resolving symlinks and `..` when both exist.
///
/// When they do not (the real profile before the first start), Windows paths are
/// compared the way Windows resolves them: without regard to case, with `/` and `\`
/// alike, `.` and `..` applied, and trailing dots and spaces of each component dropped
/// (`nyzuri-browser.` opens `nyzuri-browser`).
fn same_location(a: &Path, b: &Path, windows: bool) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b || a.starts_with(&b),
        _ if windows => {
            let (a, b) = (
                windows_components(&a.to_string_lossy()),
                windows_components(&b.to_string_lossy()),
            );
            a.starts_with(&b)
        }
        _ => a == b || a.starts_with(b),
    }
}

/// The components of a Windows path as Windows resolves them (see [`same_location`]).
/// `..` never climbs above the first component (the drive), as `C:\..` is `C:\`.
fn windows_components(path: &str) -> Vec<String> {
    let path = path.strip_prefix(r"\\?\").unwrap_or(path);
    let mut parts: Vec<String> = Vec::new();
    for raw in path.split(['\\', '/']) {
        if raw == ".." {
            if parts.len() > 1 {
                parts.pop();
            }
            continue;
        }
        // "", "." and runs of dots or spaces name the current directory.
        let part = raw.trim_end_matches(['.', ' ']);
        if !part.is_empty() {
            parts.push(part.to_lowercase());
        }
    }
    parts
}

#[cfg(test)]
mod tests {
    use super::*;

    fn real_root() -> PathBuf {
        PathBuf::from("/nonexistent/home/user/.local/share/nyzuri-browser")
    }

    #[test]
    fn parses_long_short_and_valued_switches() {
        let parsed = parse_switches([
            "browser",
            "--No-Sandbox",
            "-type=renderer",
            "--url=x=y",
            "https://a.b",
        ]);
        assert_eq!(
            parsed,
            vec![
                Switch {
                    name: "no-sandbox".into(),
                    value: None
                },
                Switch {
                    name: "type".into(),
                    value: Some("renderer".into())
                },
                Switch {
                    name: "url".into(),
                    value: Some("x=y".into())
                },
            ]
        );
    }

    #[test]
    fn stops_parsing_at_double_dash() {
        let parsed = parse_switches(["browser", "--", "--remote-debugging-port=9222"]);
        assert!(parsed.is_empty());
    }

    #[test]
    fn refuses_every_dangerous_switch_on_real_profile() {
        for name in DANGEROUS_SWITCHES {
            let switches = parse_switches([format!("--{name}=1")]);
            let result = check_switches(&switches, &real_root());
            assert_eq!(
                result,
                Err(Refusal {
                    switches: vec![(*name).to_string()]
                }),
                "switch --{name} must be refused"
            );
        }
    }

    #[test]
    fn the_browsers_own_hardening_switches_pass_the_guard_on_the_real_profile() {
        // The browser adds them itself; a launcher may add them too without being refused.
        assert!(HARDENING_SWITCHES.contains(&"no-experiments"));
        for name in HARDENING_SWITCHES {
            assert!(!DANGEROUS_SWITCHES.contains(name) && !SANDBOX_SWITCHES.contains(name));
            let switches = parse_switches([format!("--{name}")]);
            assert_eq!(check_switches(&switches, &real_root()), Ok(()), "--{name}");
            assert!(!name.starts_with('-') && !name.contains('='), "{name}");
        }
    }

    #[test]
    fn refuses_sandbox_switches_on_every_profile() {
        for name in SANDBOX_SWITCHES {
            for profile in ["", "--user-data-dir=/tmp/throwaway"] {
                let switches = parse_switches([profile.to_string(), format!("--{name}")]);
                assert_eq!(
                    check_switches(&switches, &real_root()),
                    Err(Refusal {
                        switches: vec![(*name).to_string()]
                    }),
                    "--{name} must be refused with profile {profile:?}"
                );
            }
        }
    }

    #[test]
    fn refuses_network_logging_on_the_real_profile_however_it_is_written() {
        for args in [
            vec!["--log-net-log=/tmp/n.json"],
            vec!["--log-net-log"],
            vec!["-log-net-log=/tmp/n.json"],
            vec!["--LOG-NET-LOG=/tmp/n.json"],
            vec!["--log-net-log=", "--log-net-log=/tmp/n.json"],
            vec!["--net-log-capture-mode=Everything"],
            vec!["--net-log-max-size-mb=1"],
            vec!["--user-data-dir=", "--log-net-log=/tmp/n.json"],
        ] {
            let switches = parse_switches(&args);
            assert!(
                check_switches(&switches, &real_root()).is_err(),
                "{args:?} must be refused"
            );
        }
        // After `--` it is a positional argument (a URL), as in Chromium.
        let switches = parse_switches(["--", "--log-net-log=/tmp/n.json"]);
        assert_eq!(check_switches(&switches, &real_root()), Ok(()));
        // A throwaway profile may record its own traffic (the privacy audit does).
        let switches = parse_switches([
            "--user-data-dir=/tmp/throwaway",
            "--log-net-log=/tmp/n.json",
            "--net-log-capture-mode=Everything",
        ]);
        assert_eq!(check_switches(&switches, &real_root()), Ok(()));
    }

    #[test]
    fn refuses_traffic_redirection_on_the_real_profile_however_it_is_written() {
        for args in [
            vec!["--host-resolver-rules=MAP * 127.0.0.1"],
            vec!["--host-rules=MAP example.org 127.0.0.1"],
            vec!["-host-rules=MAP * 127.0.0.1"],
            vec!["--HOST-RESOLVER-RULES=MAP * 127.0.0.1"],
            vec!["--proxy-server=socks5://127.0.0.1:1080"],
            vec!["--PROXY-SERVER=http://127.0.0.1:8080"],
            vec!["--proxy-server=", "--proxy-server=socks5://127.0.0.1:1080"],
            vec!["--proxy-pac-url=file:///tmp/p.pac"],
            vec!["--no-proxy-server"],
            vec!["--user-data-dir=", "--host-resolver-rules=MAP * 127.0.0.1"],
        ] {
            let switches = parse_switches(&args);
            assert!(
                check_switches(&switches, &real_root()).is_err(),
                "{args:?} must be refused"
            );
        }
        // After `--` it is a positional argument (a URL), as in Chromium.
        let switches = parse_switches(["--", "--proxy-server=socks5://127.0.0.1:1080"]);
        assert_eq!(check_switches(&switches, &real_root()), Ok(()));
        // A throwaway profile may map names to local servers (the end-to-end test does).
        let switches = parse_switches([
            "--user-data-dir=/tmp/throwaway",
            "--host-resolver-rules=MAP chromewebstore.google.com 127.0.0.1:8443",
        ]);
        assert_eq!(check_switches(&switches, &real_root()), Ok(()));
    }

    #[test]
    fn repeated_switches_are_reported_once() {
        let switches = parse_switches(["--no-sandbox", "--js-flags=x", "--no-sandbox"]);
        assert_eq!(
            check_switches(&switches, &real_root()),
            Err(Refusal {
                switches: vec!["js-flags".into(), "no-sandbox".into()]
            })
        );
    }

    #[test]
    fn allows_dangerous_switches_on_throwaway_profile() {
        let switches = parse_switches([
            "--user-data-dir=/tmp/throwaway",
            "--remote-debugging-port=9222",
        ]);
        assert_eq!(check_switches(&switches, &real_root()), Ok(()));
    }

    #[test]
    fn only_another_user_data_dir_is_a_throwaway_profile() {
        let throwaway = |args: &[String]| is_throwaway(&parse_switches(args), &real_root());
        let real = real_root().display().to_string();
        assert!(throwaway(&["--user-data-dir=/tmp/throwaway".into()]));
        assert!(!throwaway(&[]));
        assert!(!throwaway(&[format!("--user-data-dir={real}")]));
        assert!(!throwaway(&[format!("--user-data-dir={real}/profile")]));
        // The last occurrence wins, as for the checks.
        assert!(!throwaway(&[
            "--user-data-dir=/tmp/throwaway".into(),
            format!("--user-data-dir={real}")
        ]));
    }

    #[test]
    fn user_data_dir_inside_real_profile_is_still_real() {
        let inside = real_root().join("profile");
        let switches = parse_switches([
            format!("--user-data-dir={}", inside.display()),
            "--load-extension=/tmp/evil".to_string(),
        ]);
        assert!(check_switches(&switches, &real_root()).is_err());
    }

    #[test]
    fn last_user_data_dir_wins() {
        let switches = parse_switches([
            "--user-data-dir=/tmp/throwaway".to_string(),
            format!("--user-data-dir={}", real_root().display()),
            "--no-sandbox".to_string(),
        ]);
        assert!(check_switches(&switches, &real_root()).is_err());
    }

    #[test]
    fn empty_user_data_dir_means_real_profile() {
        let switches = parse_switches(["--user-data-dir=", "--no-sandbox"]);
        assert_eq!(user_data_dir(&switches), None);
        assert!(check_switches(&switches, &real_root()).is_err());
    }

    /// Every switch the guard must refuse on the real profile: the documented dangerous
    /// ones, and others Chromium or CEF read that the browser never needs there.
    fn hostile_switches() -> Vec<&'static str> {
        let mut list: Vec<&'static str> = DANGEROUS_SWITCHES.to_vec();
        list.extend([
            "ssl-key-log-file",
            "browser-subprocess-path",
            "disable-gpu-sandbox",
            "no-zygote",
            "disable-seccomp-filter-sandbox",
            "disable-namespace-sandbox",
            "disable-setuid-sandbox",
            "in-process-gpu",
            "enable-logging",
            "log-file",
            "v",
            "vmodule",
            "force-fieldtrials",
            "force-fieldtrial-params",
            "allow-file-access-from-files",
            "custom-devtools-frontend",
            "auto-open-devtools-for-tabs",
            "password-store",
            "portal-file-chooser",
            // Never named anywhere in the browser: refused because it is not accepted.
            "url",
            "renderer-process-limit",
            "enable-unsafe-swiftshader",
            "type-x",
            "user-data-dir-x",
        ]);
        list
    }

    #[test]
    fn the_hostile_switches_and_the_allowlist_do_not_meet() {
        for name in hostile_switches() {
            assert!(!REAL_PROFILE_SWITCHES.contains(&name), "{name}");
            assert!(!HARDENING_SWITCHES.contains(&name), "{name}");
        }
        // These names are documented with their reasons.
        for name in [
            "ssl-key-log-file",
            "browser-subprocess-path",
            "disable-gpu-sandbox",
            "no-zygote",
            "disable-seccomp-filter-sandbox",
            "disable-namespace-sandbox",
            "disable-setuid-sandbox",
            "in-process-gpu",
            "enable-logging",
            "log-file",
            "v",
            "vmodule",
            "force-fieldtrials",
            "force-fieldtrial-params",
            "allow-file-access-from-files",
            "custom-devtools-frontend",
            "auto-open-devtools-for-tabs",
        ] {
            assert!(DANGEROUS_SWITCHES.contains(&name), "{name}");
        }
    }

    #[test]
    fn refuses_every_switch_off_the_allowlist_on_the_real_profile_however_it_is_written() {
        let real = real_root().display().to_string();
        let real_dir = format!("--user-data-dir={real}");
        let inside = format!("--user-data-dir={real}/profile");
        for name in hostile_switches() {
            let upper = name.to_ascii_uppercase();
            for args in [
                vec![format!("--{name}")],
                vec![format!("--{name}=1")],
                vec![format!("--{name}=")],
                vec![format!("-{name}=/tmp/x")],
                vec![format!("--{upper}=1")],
                vec![format!("-{upper}")],
                vec![format!("--{name}=a=b")],
                // Repeated, and among accepted switches and links.
                vec![format!("--{name}=1"), format!("--{name}=2")],
                vec![
                    "--safe-mode".into(),
                    "https://example.org".into(),
                    format!("--{name}"),
                    "--ozone-platform=x11".into(),
                ],
                // The real profile named explicitly, or a directory inside it.
                vec![real_dir.clone(), format!("--{name}=1")],
                vec![inside.clone(), format!("--{name}=1")],
                vec!["--user-data-dir=".into(), format!("--{name}=1")],
                // The last `--user-data-dir` wins: the real profile.
                vec![
                    "--user-data-dir=/tmp/x".into(),
                    format!("--{name}=1"),
                    real_dir.clone(),
                ],
                // A switch before a `--` separator is still a switch.
                vec![
                    format!("--{name}"),
                    "--".into(),
                    "https://example.org".into(),
                ],
            ] {
                for windows in [false, true] {
                    let switches = parse_switches_for(&args, windows);
                    let refused = check_switches_for(&switches, &real_root(), false)
                        .expect_err(&format!("{args:?} must be refused"));
                    assert_eq!(
                        refused.switches,
                        [name],
                        "{args:?} (Windows parsing: {windows})"
                    );
                }
            }
            // Windows also takes `/` as a prefix.
            let switches = parse_switches_for([format!("/{upper}=1")], true);
            assert!(
                check_switches_for(&switches, &windows_root(), true).is_err(),
                "/{upper}"
            );
            // After `--` it is a positional argument (a link), as in Chromium.
            for windows in [false, true] {
                let args = ["--".to_string(), format!("--{name}=1"), format!("/{name}")];
                let switches = parse_switches_for(&args, windows);
                assert_eq!(check_switches_for(&switches, &real_root(), windows), Ok(()));
            }
        }
    }

    #[test]
    fn accepts_every_allowlisted_switch_on_the_real_profile() {
        let real = real_root().display().to_string();
        for name in REAL_PROFILE_SWITCHES.iter().chain(HARDENING_SWITCHES) {
            for args in [
                vec![format!("--{name}")],
                vec![format!("--{name}=1")],
                vec![format!("-{}", name.to_ascii_uppercase())],
                vec![format!("--{name}=1"), format!("--{name}=2")],
                vec![
                    format!("--user-data-dir={real}"),
                    format!("--{name}=x11"),
                    "https://example.org".into(),
                    "--".into(),
                    "--remote-debugging-port=9222".into(),
                ],
            ] {
                let switches = parse_switches(&args);
                assert_eq!(check_switches(&switches, &real_root()), Ok(()), "{args:?}");
                // A value of `--user-data-dir` other than the real profile is a throwaway
                // one, where everything passes; every other switch is checked on the
                // real profile here.
                if *name != "user-data-dir" {
                    assert!(!is_throwaway(&switches, &real_root()), "{args:?}");
                }
            }
            let switches = parse_switches_for([format!("/{name}")], true);
            assert_eq!(check_switches_for(&switches, &windows_root(), true), Ok(()));
        }
        // Links alone, as the desktop file passes them (`-- %u`), or without `--`.
        for args in [
            &["https://example.org"][..],
            &["--", "https://example.org"],
            &["--", "-not-a-switch", "--remote-debugging-port=1"],
            &[],
        ] {
            let switches = parse_switches(args);
            assert_eq!(check_switches(&switches, &real_root()), Ok(()), "{args:?}");
        }
    }

    #[test]
    fn a_throwaway_profile_still_accepts_every_switch_but_the_sandbox_ones() {
        for name in hostile_switches() {
            let switches = parse_switches([
                "--user-data-dir=/tmp/throwaway".to_string(),
                format!("--{name}=1"),
            ]);
            assert_eq!(check_switches(&switches, &real_root()), Ok(()), "--{name}");
        }
    }

    #[test]
    fn unknown_switches_are_refused_on_the_real_profile_only() {
        let switches = parse_switches(["--url=https://example.org", "--ozone-platform=wayland"]);
        assert_eq!(
            check_switches(&switches, &real_root()),
            Err(Refusal {
                switches: vec!["url".into()]
            })
        );
        let switches = parse_switches([
            "--user-data-dir=/tmp/throwaway",
            "--url=https://example.org",
            "--ozone-platform=wayland",
        ]);
        assert_eq!(check_switches(&switches, &real_root()), Ok(()));
    }

    #[test]
    fn key_logging_through_the_environment_needs_a_debug_build_and_a_throwaway_profile() {
        let set = |value: &'static str| {
            move |name: &str| (name == "SSLKEYLOGFILE").then(|| value.to_string())
        };
        let unset = |_: &str| None;
        let env = KeyLogAsk::Env;
        for value in ["/tmp/keys.txt", ""] {
            assert_eq!(
                check_key_log(&[], set(value), true, true),
                Ok(()),
                "{value:?}"
            );
            assert_eq!(
                check_key_log(&[], set(value), true, false),
                Err(KeyLogRefusal::RealProfile(env)),
                "{value:?}"
            );
            assert_eq!(
                check_key_log(&[], set(value), false, true),
                Err(KeyLogRefusal::ReleaseBuild(env)),
                "{value:?}"
            );
            assert_eq!(
                check_key_log(&[], set(value), false, false),
                Err(KeyLogRefusal::ReleaseBuild(env)),
                "{value:?}"
            );
        }
        for (debug, throwaway) in [(true, true), (true, false), (false, true), (false, false)] {
            assert_eq!(check_key_log(&[], unset, debug, throwaway), Ok(()));
        }
        // Another variable of a similar name is not the one Chromium reads.
        let other = |name: &str| (name == "SSLKEYLOGFILE_X").then(|| "/tmp/k".to_string());
        assert_eq!(check_key_log(&[], other, false, false), Ok(()));
        let text = KeyLogRefusal::ReleaseBuild(env).to_string();
        assert!(
            text.starts_with("refusing to start: SSLKEYLOGFILE is set")
                && text.contains("debug build"),
            "{text}"
        );
    }

    #[test]
    fn the_key_log_switch_needs_a_debug_build_and_a_throwaway_profile_too() {
        let unset = |_: &str| None;
        let sw = KeyLogAsk::Switch;
        for args in [
            &["browser", "--ssl-key-log-file=/tmp/keys.txt"][..],
            &["browser", "--SSL-Key-Log-File=/tmp/keys.txt"],
            &["browser", "-ssl-key-log-file=/tmp/keys.txt"],
            &["browser", "--ssl-key-log-file"],
            &["browser", "--ssl-key-log-file="],
            &[
                "browser",
                "https://a.b",
                "--ssl-key-log-file=/a",
                "--ssl-key-log-file=/b",
            ],
        ] {
            let switches = parse_switches(args.iter().copied());
            assert_eq!(
                check_key_log(&switches, unset, true, true),
                Ok(()),
                "{args:?}"
            );
            assert_eq!(
                check_key_log(&switches, unset, false, true),
                Err(KeyLogRefusal::ReleaseBuild(sw)),
                "{args:?}"
            );
            assert_eq!(
                check_key_log(&switches, unset, false, false),
                Err(KeyLogRefusal::ReleaseBuild(sw)),
                "{args:?}"
            );
            assert_eq!(
                check_key_log(&switches, unset, true, false),
                Err(KeyLogRefusal::RealProfile(sw)),
                "{args:?}"
            );
        }
        // After `--` it is a link, not a switch.
        let switches = parse_switches(["browser", "--", "--ssl-key-log-file=/tmp/k"]);
        assert_eq!(check_key_log(&switches, unset, false, true), Ok(()));
        let text = KeyLogRefusal::ReleaseBuild(sw).to_string();
        assert!(
            text.starts_with("refusing to start: --ssl-key-log-file was given")
                && text.contains("debug build"),
            "{text}"
        );
    }

    fn windows_root() -> PathBuf {
        PathBuf::from(r"C:\Users\u\AppData\Local\nyzuri-browser")
    }

    #[test]
    fn windows_accepts_slash_prefixed_switches_in_any_case() {
        for name in DANGEROUS_SWITCHES {
            for arg in [
                format!("/{name}=1"),
                format!("/{}=1", name.to_uppercase()),
                format!("-{name}=1"),
                format!("--{}", name.to_uppercase()),
            ] {
                let switches = parse_switches_for([arg.as_str()], true);
                assert_eq!(
                    check_switches_for(&switches, &windows_root(), true),
                    Err(Refusal {
                        switches: vec![(*name).to_string()]
                    }),
                    "{arg} must be refused on Windows"
                );
            }
        }
        for name in SANDBOX_SWITCHES {
            let switches = parse_switches_for([format!("/{name}")], true);
            assert!(check_switches_for(&switches, &windows_root(), true).is_err());
        }
    }

    #[test]
    fn slash_is_not_a_prefix_outside_windows() {
        assert!(parse_switches_for(["/remote-debugging-port=9222"], false).is_empty());
        assert!(parse_switches_for(["--", "/no-sandbox"], true).is_empty());
    }

    #[test]
    fn windows_spellings_of_the_real_profile_are_the_real_profile() {
        for dir in [
            r"C:\Users\u\AppData\Local\nyzuri-browser",
            r"c:\users\U\appdata\local\NYZURI-BROWSER",
            "C:/Users/u/AppData/Local/nyzuri-browser",
            r"C:\Users\u\AppData\Local\nyzuri-browser\",
            r"C:\Users\u\AppData\Local\nyzuri-browser. .",
            r"C:\Users\u\AppData\Local\.\nyzuri-browser",
            r"C:\Users\u\AppData\Local\x\..\nyzuri-browser",
            r"C:\..\Users\u\AppData\Local\nyzuri-browser",
            r"C:\\Users\\u\AppData\Local\nyzuri-browser",
            r"\\?\C:\Users\u\AppData\Local\nyzuri-browser",
            r"C:\Users\u\AppData\Local\nyzuri-browser\profile",
        ] {
            let switches = parse_switches_for(
                [
                    format!("--user-data-dir={dir}"),
                    "/remote-debugging-port=1".into(),
                ],
                true,
            );
            assert!(
                check_switches_for(&switches, &windows_root(), true).is_err(),
                "{dir} must count as the real profile"
            );
        }
    }

    #[test]
    fn windows_other_directories_are_throwaway() {
        for dir in [
            r"C:\Users\u\AppData\Local\nyzuri-browser-dev",
            r"C:\Users\u\AppData\Local\Temp\nyzuri-browser",
            r"D:\Users\u\AppData\Local\nyzuri-browser",
        ] {
            let switches = parse_switches_for(
                [
                    format!("--user-data-dir={dir}"),
                    "/remote-debugging-port=1".into(),
                ],
                true,
            );
            assert_eq!(
                check_switches_for(&switches, &windows_root(), true),
                Ok(()),
                "{dir}"
            );
        }
    }

    /// A made-up file system for the loader variables: root's system directories, a
    /// group-writable one, a user's home and a sticky `/tmp` with files of root's and of
    /// the user's in it.
    fn loader_fs(path: &Path) -> Option<(u32, u32)> {
        let entries: &[(&str, u32, u32)] = &[
            ("/", 0, 0o755),
            ("/usr", 0, 0o755),
            ("/usr/share", 0, 0o755),
            ("/usr/share/glvnd", 0, 0o755),
            ("/usr/share/glvnd/egl_vendor.d", 0, 0o755),
            ("/usr/share/glvnd/egl_vendor.d/10_nvidia.json", 0, 0o644),
            ("/usr/share/glvnd/egl_vendor.d/50_mesa.json", 0, 0o644),
            ("/usr/share/vulkan", 0, 0o755),
            ("/usr/share/vulkan/icd.d", 0, 0o755),
            ("/usr/share/vulkan/icd.d/radeon_icd.json", 0, 0o644),
            ("/usr/lib", 0, 0o755),
            ("/usr/lib/gtk-3.0", 0, 0o755),
            ("/usr/lib/gtk-3.0/modules", 0, 0o755),
            (
                "/usr/lib/gtk-3.0/modules/libcanberra-gtk-module.so",
                0,
                0o755,
            ),
            ("/opt", 0, 0o775),
            ("/opt/icd.json", 0, 0o644),
            ("/home", 0, 0o755),
            ("/home/user", 1000, 0o700),
            ("/home/user/evil.so", 1000, 0o644),
            ("/home/user/rootfile.json", 0, 0o644),
            ("/tmp", 0, 0o1777),
            ("/tmp/evil.json", 1000, 0o644),
            ("/tmp/root.json", 0, 0o644),
            ("/usr/share/open", 0, 0o666),
        ];
        entries
            .iter()
            .find(|(p, _, _)| Path::new(p) == path)
            .map(|&(_, uid, mode)| (uid, mode))
    }

    fn injected(env: &[(&str, &str)]) -> Vec<&'static str> {
        let resolve = |p: &Path| loader_fs(p).map(|_| p.to_path_buf());
        injection_env_vars(
            |name| {
                env.iter()
                    .find(|(k, _)| *k == name)
                    .map(|(_, v)| v.to_string())
            },
            resolve,
            loader_fs,
        )
    }

    #[test]
    fn detects_injection_env_vars() {
        let found = injected(&[("LD_PRELOAD", "/tmp/evil.so"), ("LD_AUDIT", "")]);
        assert_eq!(found, vec!["LD_PRELOAD"]);
        // Whatever the value names: the loader runs it before `main`.
        for value in ["/usr/lib/libc.so.6", "libfoo.so", "x"] {
            assert_eq!(injected(&[("LD_AUDIT", value)]), ["LD_AUDIT"], "{value}");
        }
    }

    #[test]
    fn this_machines_graphics_and_gtk_settings_are_not_reported() {
        // As set by a distribution: vendor files and modules only root can change, and
        // library or module names that resolve in the system's directories.
        assert!(
            injected(&[
                (
                    "__EGL_VENDOR_LIBRARY_FILENAMES",
                    "/usr/share/glvnd/egl_vendor.d/10_nvidia.json:/usr/share/glvnd/egl_vendor.d/50_mesa.json"
                ),
                ("__GLX_VENDOR_LIBRARY_NAME", "mesa"),
                ("GTK_MODULES", "canberra-gtk-module:appmenu-gtk-module"),
                ("GTK3_MODULES", "/usr/lib/gtk-3.0/modules/libcanberra-gtk-module.so"),
                ("VK_ICD_FILENAMES", "/usr/share/vulkan/icd.d/radeon_icd.json"),
            ])
            .is_empty()
        );
    }

    /// The variables whose value is a list of paths, or of GTK modules that may be paths.
    fn path_variables() -> Vec<&'static str> {
        INJECTION_ENV_VARS
            .iter()
            .filter(|(_, names)| *names != Names::Code)
            .map(|(name, _)| *name)
            .collect()
    }

    #[test]
    fn loader_paths_only_root_can_change_are_not_reported() {
        for name in path_variables() {
            for value in [
                "/usr/share/glvnd/egl_vendor.d/50_mesa.json",
                "/usr/share/vulkan/icd.d",
                // Root's file in a sticky directory: others cannot replace it.
                "/tmp/root.json",
                // Not there, but only root can create it.
                "/usr/share/glvnd/egl_vendor.d/20_missing.json",
                "/usr/share/vulkan/icd.d/missing/deeper.json",
            ] {
                assert!(injected(&[(name, value)]).is_empty(), "{name}={value}");
            }
        }
    }

    #[test]
    fn loader_paths_a_program_of_the_user_could_change_are_reported() {
        for name in path_variables() {
            for value in [
                // The user's own file, in /tmp and in the home directory.
                "/tmp/evil.json",
                "/home/user/evil.so",
                // Root's file, but in the user's directory, which can rename it.
                "/home/user/rootfile.json",
                // Not there, and anyone may create it.
                "/tmp/missing.json",
                "/home/user/missing/module.so",
                // Root's file in a group-writable directory.
                "/opt/icd.json",
                // A directory writable by others, though root's.
                "/usr/share/open",
                // Relative: resolved against the current directory.
                "./evil.so",
                // One bad entry among good ones.
                "/usr/share/glvnd/egl_vendor.d/50_mesa.json:/tmp/evil.json",
            ] {
                assert_eq!(injected(&[(name, value)]), [name], "{name}={value}");
            }
            assert!(injected(&[(name, "")]).is_empty(), "{name} set but empty");
        }
        // For the plain path lists, an empty entry may stand for the current directory.
        for (name, names) in INJECTION_ENV_VARS {
            if *names == Names::Paths {
                let value = "/usr/share/vulkan/icd.d::/usr/share/glvnd";
                assert_eq!(injected(&[(name, value)]), [*name], "{name}={value}");
            }
        }
    }

    #[test]
    fn a_bare_gtk_module_name_is_a_library_name() {
        for name in ["GTK_MODULES", "GTK3_MODULES"] {
            assert!(injected(&[(name, "evil-module")]).is_empty(), "{name}");
            assert_eq!(injected(&[(name, "ok:/tmp/evil.so")]), [name]);
        }
        // Where GTK looks those names up first is reported on its own.
        assert_eq!(
            injected(&[("GTK_MODULES", "evil-module"), ("GTK_PATH", "/home/user")]),
            ["GTK_PATH"]
        );
    }

    #[test]
    fn every_loader_variable_that_was_seen_read_is_checked() {
        let names: Vec<&str> = INJECTION_ENV_VARS.iter().map(|(n, _)| *n).collect();
        for name in [
            "LD_PRELOAD",
            "LD_AUDIT",
            "GTK_MODULES",
            "GTK3_MODULES",
            "GTK_PATH",
            "GIO_MODULE_DIR",
            "GIO_EXTRA_MODULES",
            "GDK_PIXBUF_MODULE_FILE",
            "__EGL_VENDOR_LIBRARY_FILENAMES",
            "VK_ICD_FILENAMES",
            "VK_DRIVER_FILES",
            "VK_ADD_DRIVER_FILES",
            "VK_LAYER_PATH",
            "VK_ADD_LAYER_PATH",
        ] {
            assert!(names.contains(&name), "{name}");
        }
        // A library name resolved in the system's library path.
        assert!(!names.contains(&"__GLX_VENDOR_LIBRARY_NAME"));
        let all: Vec<(&str, &str)> = names.iter().map(|n| (*n, "/tmp/evil.json")).collect();
        assert_eq!(injected(&all), names);
    }

    /// A made-up file system: root-owned system directories, a user's home, a sticky
    /// `/tmp`, and `/tmp/root-lib` that root owns inside it.
    fn library_fs(path: &Path) -> Option<(u32, u32)> {
        let entries: &[(&str, u32, u32)] = &[
            ("/", 0, 0o755),
            ("/usr", 0, 0o755),
            ("/usr/lib", 0, 0o755),
            ("/usr/lib/browser", 0, 0o755),
            ("/opt", 0, 0o775),
            ("/opt/lib", 0, 0o755),
            ("/home", 0, 0o755),
            ("/home/user", 1000, 0o700),
            ("/home/user/lib", 1000, 0o755),
            ("/home/user/rootlib", 0, 0o755),
            ("/tmp", 0, 0o1777),
            ("/tmp/root-lib", 0, 0o755),
            ("/tmp/open", 0, 0o1777),
        ];
        entries
            .iter()
            .find(|(p, _, _)| Path::new(p) == path)
            .map(|&(_, uid, mode)| (uid, mode))
    }

    fn writable(value: &str) -> Vec<String> {
        let resolve = |p: &Path| library_fs(p).map(|_| p.to_path_buf());
        writable_library_dirs(value, resolve, library_fs)
    }

    #[test]
    fn library_directories_only_root_can_change_are_not_reported() {
        // An empty value is no search path at all for the dynamic loader.
        assert!(writable("").is_empty());
        assert!(writable("/usr/lib/browser").is_empty());
        assert!(writable("/usr/lib:/usr/lib/browser").is_empty());
        // Writable by all, but sticky: others cannot rename root's directory in it.
        assert!(writable("/tmp/root-lib").is_empty());
        // Nothing can have been loaded from a directory that does not exist.
        assert!(writable("/usr/lib/missing").is_empty());
    }

    #[test]
    fn library_directories_the_user_can_change_are_reported() {
        // Owned by the user.
        assert_eq!(writable("/usr/lib:/home/user/lib"), ["/home/user/lib"]);
        // Root's, but inside the user's own directory, which can rename it.
        assert_eq!(writable("/home/user/rootlib"), ["/home/user/rootlib"]);
        // Root's, but its parent is group-writable without the sticky bit.
        assert_eq!(writable("/opt/lib"), ["/opt/lib"]);
        // Writable by all, sticky or not, as the directory itself.
        assert_eq!(writable("/tmp"), ["/tmp"]);
        assert_eq!(writable("/tmp/open"), ["/tmp/open"]);
        // Empty entries (a leading, trailing or doubled colon) and relative ones name
        // the current directory.
        assert_eq!(
            writable(":/usr/lib::target/debug:"),
            [
                "the current directory",
                "the current directory",
                "target/debug",
                "the current directory"
            ]
        );
    }

    #[test]
    fn safe_mode_is_on_for_every_spelling_and_value_of_the_switch() {
        for args in [
            &["browser", "--safe-mode"][..],
            &["browser", "-safe-mode"],
            &["browser", "--SAFE-MODE"],
            &["browser", "--Safe-Mode"],
            &["browser", "-SAFE-mode"],
            &["browser", "--safe-mode=0"],
            &["browser", "--safe-mode=false"],
            &["browser", "--safe-mode="],
            &["browser", "https://example.org", "--safe-mode"],
            &["browser", "--safe-mode", "--safe-mode=off"],
            &[
                "browser",
                "--user-data-dir=/tmp/x",
                "--safe-mode",
                "--",
                "--other",
            ],
        ] {
            assert!(safe_mode(&parse_switches_for(args, false)), "{args:?}");
            assert!(
                safe_mode(&parse_switches_for(args, true)),
                "{args:?} (Windows)"
            );
        }
        // Windows also takes `/` as a prefix, in any case.
        for arg in ["/safe-mode", "/SAFE-MODE", "/safe-mode=0"] {
            assert!(
                safe_mode(&parse_switches_for(["browser", arg], true)),
                "{arg}"
            );
            assert!(
                !safe_mode(&parse_switches_for(["browser", arg], false)),
                "{arg}"
            );
        }
    }

    #[test]
    fn safe_mode_is_off_without_the_exact_switch() {
        for args in [
            &["browser"][..],
            &["browser", "safe-mode"],
            &["browser", "--safe_mode"],
            &["browser", "--safemode"],
            &["browser", "--safe-modes"],
            &["browser", "--safe-mode-off"],
            &["browser", "---safe-mode"],
            &["browser", "-- safe-mode"],
            &["browser", "--no-safe-mode"],
            // After `--` everything is positional, as for Chromium.
            &["browser", "--", "--safe-mode"],
            &["browser", "--", "/safe-mode"],
        ] {
            assert!(!safe_mode(&parse_switches_for(args, false)), "{args:?}");
            assert!(
                !safe_mode(&parse_switches_for(args, true)),
                "{args:?} (Windows)"
            );
        }
    }

    #[test]
    fn safe_mode_is_allowed_on_the_real_profile() {
        for arg in ["--safe-mode", "--SAFE-MODE", "--safe-mode=1"] {
            let switches = parse_switches(["browser", arg]);
            assert_eq!(check_switches(&switches, &real_root()), Ok(()), "{arg}");
            assert!(!is_throwaway(&switches, &real_root()));
        }
        let switches = parse_switches_for(["browser", "/safe-mode"], true);
        assert_eq!(check_switches_for(&switches, &windows_root(), true), Ok(()));
    }

    #[test]
    fn loading_a_plugin_is_refused_on_the_real_profile_however_it_is_written() {
        let real = real_root().display().to_string();
        let real_dir = format!("--user-data-dir={real}");
        let inside = format!("--user-data-dir={real}/profile");
        for args in [
            vec!["--load-plugin=/tmp/p"],
            vec!["-load-plugin=/tmp/p"],
            vec!["--LOAD-PLUGIN=/tmp/p"],
            vec!["--Load-Plugin=/tmp/p"],
            vec!["--load-plugin"],
            vec!["--load-plugin="],
            vec!["--load-plugin=/tmp/p", "--load-plugin=/tmp/q"],
            vec!["https://example.org", "--load-plugin=/tmp/p"],
            vec!["--user-data-dir=", "--load-plugin=/tmp/p"],
            vec![real_dir.as_str(), "--load-plugin=/tmp/p"],
            vec![inside.as_str(), "--load-plugin=/tmp/p"],
            // The last `--user-data-dir` wins: the real profile.
            vec![
                "--user-data-dir=/tmp/x",
                real_dir.as_str(),
                "--load-plugin=/tmp/p",
            ],
        ] {
            for windows in [false, true] {
                let switches = parse_switches_for(&args, windows);
                assert_eq!(
                    check_switches_for(&switches, &real_root(), false),
                    Err(Refusal {
                        switches: vec!["load-plugin".into()]
                    }),
                    "{args:?} must be refused (Windows parsing: {windows})"
                );
            }
        }
        for arg in ["/load-plugin=C:\\p", "/LOAD-PLUGIN=C:\\p", "/load-plugin"] {
            let switches = parse_switches_for([arg], true);
            assert!(
                check_switches_for(&switches, &windows_root(), true).is_err(),
                "{arg} must be refused on Windows"
            );
        }
        // After `--` it is a positional argument, as in Chromium: nothing is loaded.
        let switches = parse_switches(["--", "--load-plugin=/tmp/p"]);
        assert_eq!(check_switches(&switches, &real_root()), Ok(()));
        assert_eq!(plugin_dirs(&switches), Ok(vec![]));
    }

    #[test]
    fn a_throwaway_profile_may_load_plugins_and_gets_every_directory_once_in_order() {
        let switches = parse_switches([
            "--user-data-dir=/tmp/throwaway",
            "--load-plugin=/tmp/b",
            "-LOAD-PLUGIN=/tmp/a",
            "--load-plugin=/tmp/b",
            "--load-plugin=relative/dir",
        ]);
        assert_eq!(check_switches(&switches, &real_root()), Ok(()));
        assert_eq!(
            plugin_dirs(&switches),
            Ok(vec![
                PathBuf::from("/tmp/b"),
                PathBuf::from("/tmp/a"),
                PathBuf::from("relative/dir"),
            ])
        );
    }

    #[test]
    fn the_import_sources_home_is_one_absolute_directory() {
        assert_eq!(
            import_sources_home(&parse_switches(["--user-data-dir=/tmp/x"])),
            Ok(None)
        );
        let switches = parse_switches([
            "--user-data-dir=/tmp/x",
            "--import-sources-home=/tmp/home",
            "--IMPORT-SOURCES-HOME=/tmp/home",
        ]);
        assert_eq!(check_switches(&switches, &real_root()), Ok(()));
        assert_eq!(
            import_sources_home(&switches),
            Ok(Some(PathBuf::from("/tmp/home")))
        );
        for bad in [
            &["--import-sources-home"][..],
            &["--import-sources-home="],
            &["--import-sources-home=relative"],
            &[
                "--import-sources-home=/tmp/a",
                "--import-sources-home=/tmp/b",
            ],
        ] {
            assert!(
                import_sources_home(&parse_switches(bad)).is_err(),
                "{bad:?}"
            );
        }
        // After `--` it is a positional argument: no test home.
        assert_eq!(
            import_sources_home(&parse_switches(["--", "--import-sources-home=/tmp/h"])),
            Ok(None)
        );
    }

    #[test]
    fn at_most_eight_different_plugin_directories_are_loaded() {
        let args = |n: usize| {
            let mut args = vec!["--user-data-dir=/tmp/x".to_string()];
            args.extend((0..n).map(|i| format!("--load-plugin=/tmp/p{i}")));
            args
        };
        assert_eq!(
            plugin_dirs(&parse_switches(args(8))).map(|d| d.len()),
            Ok(8)
        );
        let error = plugin_dirs(&parse_switches(args(9))).unwrap_err();
        assert!(error.contains("9 directories; at most 8"), "{error}");
        // The same directory named again does not count twice.
        let mut repeated = args(8);
        repeated.push("--load-plugin=/tmp/p0".to_string());
        assert_eq!(
            plugin_dirs(&parse_switches(repeated)).map(|d| d.len()),
            Ok(8)
        );
    }

    #[test]
    fn a_load_plugin_switch_without_a_directory_is_refused() {
        for args in [
            &["--user-data-dir=/tmp/x", "--load-plugin"][..],
            &["--user-data-dir=/tmp/x", "--load-plugin="],
            &[
                "--user-data-dir=/tmp/x",
                "--load-plugin=/tmp/p",
                "--load-plugin",
            ],
        ] {
            let error = plugin_dirs(&parse_switches(args)).unwrap_err();
            assert!(error.contains("--load-plugin=<dir>"), "{args:?}: {error}");
        }
    }

    #[test]
    fn ptrace_is_denied_unless_allowed_and_the_switch_needs_a_throwaway_profile() {
        assert!(denies_ptrace(&parse_switches([
            "browser",
            "--user-data-dir=/tmp/x"
        ])));
        assert!(!denies_ptrace(&parse_switches([
            "browser",
            "--allow-ptrace"
        ])));
        assert!(!denies_ptrace(&parse_switches([
            "browser",
            "--ALLOW-PTRACE"
        ])));
        // After `--` it is a positional argument, not a switch.
        assert!(denies_ptrace(&parse_switches([
            "browser",
            "--",
            "--allow-ptrace"
        ])));
        let refused = check_switches(&parse_switches(["browser", "--allow-ptrace"]), &real_root());
        assert_eq!(refused.unwrap_err().switches, ["allow-ptrace"]);
    }

    /// Run as a child by the test below: optionally makes itself non-dumpable, says so on
    /// stdout and waits to be killed.
    #[cfg(target_os = "linux")]
    #[test]
    fn child_that_waits() {
        let Ok(mode) = std::env::var("GUARD_TEST_CHILD") else {
            return;
        };
        if mode == "deny" {
            deny_ptrace().unwrap();
        }
        println!("ready");
        use std::io::Write;
        std::io::stdout().flush().unwrap();
        std::thread::sleep(std::time::Duration::from_secs(30));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_non_dumpable_process_keeps_same_user_processes_out_of_its_memory() {
        use std::io::{BufRead, BufReader};
        use std::process::{Command, Stdio};
        let spawn = |mode: &str| {
            let mut child = Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "security::guard::tests::child_that_waits",
                    "--nocapture",
                ])
                .env("GUARD_TEST_CHILD", mode)
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            let mut line = String::new();
            let mut out = BufReader::new(child.stdout.take().unwrap());
            while !line.contains("ready") {
                line.clear();
                assert!(
                    out.read_line(&mut line).unwrap() > 0,
                    "the child exited early"
                );
            }
            child
        };
        let read = |pid: u32| {
            std::fs::File::open(format!("/proc/{pid}/mem"))
                .map(|_| ())
                .and_then(|()| std::fs::read(format!("/proc/{pid}/environ")).map(|_| ()))
        };
        let mut open = spawn("allow");
        let mut closed = spawn("deny");
        let (open_result, closed_result) = (read(open.id()), read(closed.id()));
        let _ = open.kill();
        let _ = closed.kill();
        let _ = open.wait();
        let _ = closed.wait();
        // Our own child: Yama's ptrace_scope 1 lets a parent in, so the open child
        // shows the access that non-dumpable removes.
        assert!(open_result.is_ok(), "control child: {open_result:?}");
        let err = closed_result.unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::PermissionDenied, "{err}");
    }

    /// Run as a child by the test below: optionally closes its memory to other
    /// processes, says so on stdout and waits to be killed.
    #[cfg(windows)]
    #[test]
    fn child_that_waits_closed() {
        let Ok(mode) = std::env::var("GUARD_TEST_CHILD") else {
            return;
        };
        if mode == "deny" {
            deny_ptrace().unwrap();
        }
        println!("ready");
        use std::io::Write;
        std::io::stdout().flush().unwrap();
        std::thread::sleep(std::time::Duration::from_secs(30));
    }

    #[cfg(windows)]
    #[test]
    fn a_closed_process_keeps_same_user_processes_out_of_its_memory() {
        use std::ffi::c_void;
        use std::io::{BufRead, BufReader};
        use std::process::{Command, Stdio};
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn OpenProcess(access: u32, inherit: i32, pid: u32) -> *mut c_void;
            fn CloseHandle(handle: *mut c_void) -> i32;
        }
        const PROCESS_VM_READ: u32 = 0x0010;
        const PROCESS_DUP_HANDLE: u32 = 0x0040;
        const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
        const WRITE_DAC: u32 = 0x0004_0000;
        let spawn = |mode: &str| {
            let mut child = Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "security::guard::tests::child_that_waits_closed",
                    "--nocapture",
                ])
                .env("GUARD_TEST_CHILD", mode)
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            let mut line = String::new();
            let mut out = BufReader::new(child.stdout.take().unwrap());
            while !line.contains("ready") {
                line.clear();
                assert!(
                    out.read_line(&mut line).unwrap() > 0,
                    "the child exited early"
                );
            }
            child
        };
        // Opens by process id, as another program would; the handles `spawn` holds
        // from CreateProcess are not used.
        let opens = |pid: u32, access: u32| {
            // SAFETY: OpenProcess takes plain values and returns a new handle or null.
            let handle = unsafe { OpenProcess(access, 0, pid) };
            if handle.is_null() {
                return false;
            }
            // SAFETY: `handle` was just opened and is closed exactly once.
            unsafe { CloseHandle(handle) };
            true
        };
        let mut open = spawn("allow");
        let mut closed = spawn("deny");
        let results = [
            opens(open.id(), PROCESS_VM_READ),
            opens(closed.id(), PROCESS_VM_READ),
            opens(closed.id(), PROCESS_DUP_HANDLE),
            opens(closed.id(), WRITE_DAC),
            opens(closed.id(), PROCESS_QUERY_LIMITED_INFORMATION),
        ];
        let _ = open.kill();
        let _ = closed.kill();
        let _ = open.wait();
        let _ = closed.wait();
        assert_eq!(
            results,
            [true, false, false, false, true],
            "control child readable; closed child: no memory, no handles, no new access \
             list, but still listed"
        );
    }

    #[test]
    fn detects_subprocess() {
        assert!(is_subprocess(&parse_switches(["--type=gpu-process"])));
        assert!(!is_subprocess(&parse_switches(["--url=https://a.b"])));
    }
}
