//! The browser: CEF startup, the window and its tabs, and the memory work. The same code
//! runs the browser process and all CEF subprocesses (renderer, GPU, utility); `--type=`
//! tells them apart. On Linux the `browser` executable calls [`run`]; on Windows CEF's
//! bootstrap executable loads a DLL that does (see `docs/adr/0004-*`).

mod backup;
mod developer;
mod diagnostics;
#[cfg(target_os = "linux")]
mod importing;
mod input;
mod installed;
mod landing;
mod media;
mod memory;
mod navigation;
mod passwords;
// Two attributes, not `all(test, ...)`: Clippy treats only a plain `cfg(test)` as test
// code, where unwrapping is allowed (clippy.toml).
#[cfg(test)]
#[cfg(target_os = "linux")]
mod profile_upgrade;
mod security;
mod settings;
mod shell;
mod syncing;
mod system;
mod ui;
mod updates;
mod workspace;

use cef::{args::Args, *};

const DEFAULT_START_URL: &str = security::relaunch::BLANK_START;

/// Process exit status for every failure the browser reports itself.
pub const FAILURE: u8 = 1;

/// Where `cargo test` writes the UI page's TypeScript types, relative to `bindings/` in
/// this crate.
#[cfg(test)]
const UI_BINDINGS: &str = "../ui/src/bindings/";

/// Tunes glibc malloc in every process type (see `heap`). Called first in `main`, before
/// anything allocates much.
pub fn configure_heap() {
    system::heap::configure();
}

/// Whether the command line `raw_args` starts the file chooser's helper process
/// instead of the browser (`system::portal`, ADR 0064).
#[cfg(target_os = "linux")]
pub fn is_portal_helper(raw_args: &[String]) -> bool {
    system::portal::is_helper(raw_args)
}

/// Runs the file chooser's helper process: one portal request from stdin, its answer
/// on stdout. Returns the process exit status.
#[cfg(target_os = "linux")]
pub fn run_portal_helper() -> u8 {
    system::portal::helper::run()
}

/// Runs a CEF subprocess to completion, or the browser process until its last window
/// closes.
///
/// `raw_args` is the command line as Chromium sees it, used for the startup checks.
/// `main_args` is what CEF gets: on Linux the original `argc`/`argv` (see `argv` in the
/// binary), `None` falling back to a copy; on Windows the module handle. `sandbox_info`
/// is the Windows sandbox information from CEF's bootstrap, null on Linux. Returns the
/// process exit status.
pub fn run(raw_args: Vec<String>, main_args: Option<MainArgs>, sandbox_info: *mut u8) -> u8 {
    let switches = security::guard::parse_switches(raw_args.iter().skip(1));
    let is_browser_process = !security::guard::is_subprocess(&switches);
    if is_browser_process {
        system::heap::no_trim_in_free();
        system::heap::check_free_hook();
    }

    // Before the profile is resolved: a copy started from an AppImage keeps a profile
    // of its own (`updates::install::portable_profile`). Only an update notice's wording
    // and the install offer depend on the kind, so environment variables the user can
    // set are good enough (`updates::install_kind`). `--test-appimage` is refused on
    // the real profile by the preflight's switch check.
    let test_appimage = is_browser_process && switches.iter().any(|s| s.name == "test-appimage");
    let install_kind = if !is_browser_process {
        updates::InstallKind::Other
    } else if test_appimage {
        updates::InstallKind::AppImage
    } else {
        updates::detect_install_kind()
    };
    let from_appimage = install_kind == updates::InstallKind::AppImage;

    // Resolve the profile and run startup checks before CEF touches anything.
    let (paths, throwaway, injection) = if is_browser_process {
        match browser_process_preflight(&switches, from_appimage) {
            Ok((paths, throwaway, injection)) => (Some(paths), throwaway, injection),
            Err(message) => {
                eprintln!("{message}");
                return FAILURE;
            }
        }
    } else {
        (None, false, None)
    };
    // Before CEF: whether Chromium will find the keyring it keeps the cookie key in.
    #[cfg(target_os = "linux")]
    let cookie_key = if is_browser_process {
        missing_cookie_keyring()
    } else {
        None
    };
    #[cfg(not(target_os = "linux"))]
    let cookie_key: Option<String> = None;
    // Refused on the real profile by the preflight's switch check.
    let plugin_dirs = if is_browser_process {
        match unpacked_plugin_dirs(&switches) {
            Ok(dirs) => dirs,
            Err(message) => {
                eprintln!("{message}");
                return FAILURE;
            }
        }
    } else {
        Vec::new()
    };
    // Refused on the real profile by the preflight's switch check.
    let import_home = if is_browser_process {
        match security::guard::import_sources_home(&switches) {
            Ok(home) => home,
            Err(message) => {
                eprintln!("error: {message}");
                return FAILURE;
            }
        }
    } else {
        None
    };
    // Refused on the real profile by the preflight's switch check.
    let sponsorblock = if is_browser_process {
        match media::sponsorblock::test_endpoint(&switches) {
            Ok(endpoint) => endpoint.unwrap_or_default(),
            Err(message) => {
                eprintln!("error: {message}");
                return FAILURE;
            }
        }
    } else {
        media::sponsorblock::Endpoint::default()
    };

    // Made non-dumpable once CEF has started its zygotes (`app`), not here: the zygote
    // sets up its user namespace in a child forked from this process, which cannot
    // write its own uid_map while it is non-dumpable, and Chromium then aborts instead
    // of running without its sandbox.
    let deny_ptrace = is_browser_process && security::guard::denies_ptrace(&switches);
    security::guard::plan_ptrace(deny_ptrace);
    if is_browser_process && !deny_ptrace {
        eprintln!(
            "warning: --allow-ptrace: other programs of this user can read the browser's \
             memory, including unlocked keyrings; use it only for debugging"
        );
    }

    // Refused on the real profile by `security::guard::check_switches`.
    if is_browser_process
        && switches
            .iter()
            .any(|s| s.name == "simulate-missing-tpm-access")
    {
        passwords::tpm_access::simulate();
    }
    // Refused on the real profile by `security::guard::check_switches`.
    if is_browser_process
        && let Some(switch) = switches
            .iter()
            .rev()
            .find(|s| s.name == "test-scriptlet-resources")
    {
        let value = switch.value.as_deref().unwrap_or_default();
        if let Err(message) = security::shield::scriptlets::use_test_source(value) {
            eprintln!("error: {message}");
            return FAILURE;
        }
    }
    // Refused on the real profile by `security::guard::check_switches`.
    if is_browser_process
        && let Some(switch) = switches
            .iter()
            .rev()
            .find(|s| s.name == "test-filter-lists")
    {
        let value = switch.value.as_deref().unwrap_or_default();
        if let Err(message) = security::shield::lists::use_test_source(value) {
            eprintln!("error: {message}");
            return FAILURE;
        }
    }
    // Refused on the real profile by `security::guard::check_switches`.
    if is_browser_process
        && let Some(switch) = switches
            .iter()
            .rev()
            .find(|s| s.name == "test-update-check")
    {
        let value = switch.value.as_deref().unwrap_or_default();
        if let Err(message) = updates::use_test_source(value) {
            eprintln!("error: {message}");
            return FAILURE;
        }
    }
    // A copy started from an AppImage runs from a file the user owns, so it gets
    // Chromium's sandbox only where unprivileged user namespaces work. Where they do
    // not, CEF cannot start at all (and the browser never runs without its sandbox):
    // the copy installs itself or starts the installed copy instead, before CEF.
    #[cfg(target_os = "linux")]
    if is_browser_process
        && from_appimage
        && let Some(status) = unsandboxed_appimage(&switches, &raw_args, test_appimage)
    {
        return status;
    }
    let install = if is_browser_process {
        install_launch(&switches, install_kind, test_appimage, paths.as_ref())
    } else {
        shell::InstallLaunch::default()
    };
    // Refused on the real profile by `security::guard::check_switches`.
    #[cfg(target_os = "linux")]
    if is_browser_process
        && let Some(switch) = switches.iter().rev().find(|s| s.name == "portal-bus")
    {
        match &switch.value {
            Some(address) => system::portal::use_bus(address.clone()),
            None => eprintln!("warning: --portal-bus needs a D-Bus address; using the session bus"),
        }
    }

    // `args` stays alive as the fallback's storage.
    let args = Args::new();
    let main_args = main_args.unwrap_or_else(|| {
        if is_browser_process {
            eprintln!("warning: the original arguments are unavailable; renderers cannot be matched to tabs");
        }
        args.as_main_args().clone()
    });
    let _ = api_hash(sys::CEF_API_VERSION_LAST, 0);

    let policy = match memory_policy(&switches) {
        Ok(policy) => policy,
        Err(message) => {
            eprintln!("error: {message}");
            return FAILURE;
        }
    };
    // Subprocesses never use the data directory; they get an empty path.
    let data_dir = paths.as_ref().map(|p| p.root.clone()).unwrap_or_default();
    // Before anything reads the profile's state (ADR 0049): an import staged last
    // session is put in place, then each plain state file is checked and a damaged one
    // restored from its newest snapshot, before the settings writer could replace it.
    let mut profile_notices: Vec<String> = Vec::new();
    let mut settings_restored = false;
    // Subprocesses draw no interface; the switch is the browser process's.
    let safe_mode_switch = is_browser_process && security::guard::safe_mode(&switches);
    // After the preflight, so that a start it refuses is not a failed one; before CEF,
    // so that one CEF cannot start is; and before anything changes the profile's files,
    // which only the run holding the profile's lock may do (`system::exits`).
    let run = paths.as_ref().map(|p| begin_run(&p.root, safe_mode_switch));
    let owns_profile = run.as_ref().is_some_and(|r| r.marker.is_some());
    if let Some(p) = paths.as_ref().filter(|_| !owns_profile) {
        eprintln!(
            "warning: this run does not hold the run lock of {}: no staged import is applied, no damaged state file restored, no container's data moved or deleted, and Chromium's history and site records are left in place",
            p.root.display()
        );
    }
    // First of what the run holding the lock changes: from here on this build's
    // formats may be in the profile.
    if let Some(p) = paths.as_ref().filter(|_| owns_profile)
        && let Err(message) = raise_generation(&p.root)
    {
        eprintln!("{message}");
        return FAILURE;
    }
    if let Some(p) = paths.as_ref().filter(|_| owns_profile) {
        let now = backup::now();
        match backup::transfer::apply_staged(&p.root, now) {
            Ok(Some(replaced)) => {
                let message = format!(
                    "the imported backup is in place; what it replaced is kept in {}",
                    replaced.display()
                );
                eprintln!("warning: {message}");
                profile_notices.push(message);
            }
            Ok(None) => {}
            Err(e) => {
                eprintln!("error: {e}");
                profile_notices.push(e);
            }
        }
        for broken in backup::snapshots::restore_broken(&p.root, now) {
            let message = broken.message();
            eprintln!("warning: {message}");
            settings_restored |=
                broken.name.as_str() == settings::FILE_NAME && broken.restored_from.is_some();
            profile_notices.push(message);
        }
    }
    // Before the settings writer or CEF could create what tells a used profile apart.
    let new_profile = paths
        .as_ref()
        .is_some_and(|p| settings::is_new_profile(&p.root));
    // Read before CEF starts, so no CEF thread waits on the disk.
    let mut settings = match paths
        .as_ref()
        .map(|p| settings::load(&settings::path(&p.root)))
    {
        Some(Err(e)) => {
            eprintln!("warning: {e}; using the default interface settings");
            settings::Settings::default()
        }
        Some(Ok(s)) => {
            let (s, warnings) = s.sanitized();
            for w in warnings {
                eprintln!("warning: {w}");
            }
            s
        }
        None => settings::Settings::default(),
    };
    // Only a new profile gets the first-run flow, shown when the window opens. Saved at
    // once: CEF creates `Default` during this run, so a profile quit before anything
    // else saved the settings would count as used next time and lose the flow.
    if let (true, Some(p)) = (new_profile, &paths) {
        settings.onboarded = false;
        if let Err(e) = settings::save(&settings::path(&p.root), &settings) {
            eprintln!(
                "warning: {e}; the first-run flow is not shown again if the browser quits before it ends"
            );
        }
    }
    // Data of containers the user deleted goes before CEF starts, while no request
    // context can use it. Unreadable settings define and delete nothing (the defaults
    // have no containers), so then every container's data is kept. Only the run holding
    // the profile's lock moves or deletes any: another browser's request contexts may be
    // using the directories.
    let reserved_containers = match &paths {
        Some(p) => {
            let defined: Vec<_> = settings.containers.iter().map(|c| c.id).collect();
            let protected: Vec<_> = settings
                .containers
                .iter()
                .filter(|c| c.keyring.is_some())
                .map(|c| c.id)
                .collect();
            if owns_profile {
                for w in workspace::session::migrate_legacy(
                    &p.root,
                    &protected,
                    &settings.deleted_containers,
                ) {
                    eprintln!("warning: {w}");
                }
            }
            // Settings restored from a snapshot may predate containers made since, or
            // list deletions that were already done: nothing is deleted this start,
            // and the next start, with the settings this one saves, does it. A run
            // without the lock leaves the deletions to the browser holding it.
            let delete_now = owns_profile && !settings_restored;
            let deleted: &[_] = if delete_now {
                &settings.deleted_containers
            } else {
                &[]
            };
            let cleanup = workspace::session::remove_leftovers(&p.root, &defined, deleted);
            for w in &cleanup.warnings {
                eprintln!("warning: {w}");
            }
            // Deletions carried out leave the list at the next save of the settings.
            if delete_now {
                settings.deleted_containers = cleanup.pending;
            }
            cleanup.reserved
        }
        None => Vec::new(),
    };
    // Removed and rewritten only by the run holding the profile's lock: another
    // browser's Chromium may be using the files.
    if let Some(p) = paths.as_ref().filter(|_| owns_profile) {
        remove_chromium_history(&p.root, &settings.containers);
        remove_chromium_site_records(&p.root, &settings.containers);
    }
    // Before CEF starts: a stock libcef loads whatever Widevine module the profile's
    // hint names, in its zygotes, as soon as it starts (`security::widevine`). Racy by
    // nature: a program that writes the hint again after this check still wins there.
    let components_patched = is_browser_process && system::contents::chooses_components();
    if is_browser_process && !components_patched {
        eprintln!("warning: {}", security::components::STOCK_WARNING);
    }
    let widevine_notice = match paths.as_ref().filter(|_| owns_profile) {
        Some(p) => security::widevine::check_profile(
            &p.root,
            settings.privacy.components.widevine,
            components_patched,
        )
        .and_then(|finding| {
            eprintln!("warning: {}", finding.warning);
            finding.notice
        }),
        None => None,
    };
    // A new default profile (`<root>/Default`, where CEF keeps the global context's
    // profile) starts with the privacy preferences, before CEF creates it (see
    // `security::privacy::first_run_preferences`). Containers are not seeded: a protected one must
    // get no directory before it is unlocked.
    if let Some(p) = &paths {
        let prefs = security::privacy::context_preferences(
            &settings.privacy,
            workspace::session::Session::Default,
        );
        let dir = p.root.join("Default");
        if let Err(e) = seed_preferences(&dir, &security::privacy::first_run_preferences(&prefs)) {
            eprintln!("warning: {e}; Chromium starts the profile with its own defaults");
        }
    }
    // The switch wins over the setting, so a test or a user can override it per launch.
    let mut policy = policy;
    if !switches.iter().any(|s| s.name == "memory-budget-mb")
        && let Some(mb) = settings.memory_budget_mb
    {
        policy.budget_bytes = mb * 1024 * 1024;
    }
    let (run_marker, last_run) = match (&paths, run) {
        (Some(p), Some(run)) => prepare_session(&p.root, run, settings.restore_session),
        _ => (None, shell::LastRun::default()),
    };
    // The addresses this start names are links from whichever program started the
    // browser, and follow the rules of links handed to a running browser. The DevTools
    // port is refused on the real profile by `security::guard::check_switches`; the
    // exception it makes is checked against the profile here too.
    let first = security::relaunch::first_start(
        &raw_args,
        throwaway && security::relaunch::opens_devtools(&switches),
    );
    let launch = shell::Launch {
        // Refused on the real profile by `security::guard::check_switches`.
        log_events: switches.iter().any(|s| s.name == "log-events"),
        // Refused on the real profile by `security::guard::check_switches`.
        sync_allow_http_loopback: switches
            .iter()
            .any(|s| s.name == "sync-allow-http-loopback"),
        throwaway,
        // Also after failed starts in a row (`system::exits`).
        safe_mode: safe_mode_switch || last_run.crash_loop.is_some(),
        plugin_dirs,
        import_home,
        sponsorblock,
        install_kind,
        install,
        last_run,
        profile_notices,
        injection,
        // The window says it on the real profile only; throwaway ones hold no sessions.
        cookie_key: cookie_key.filter(|_| !throwaway),
        first_links: first.handed,
        wayland_session: security::permissions::wayland_session(|name| {
            std::env::var_os(name).map(|v| v.to_string_lossy().into_owned())
        }),
        components: shell::ComponentsLaunch {
            patched: components_patched,
            started_with: settings.privacy.components,
            refused: security::components::plan(&settings.privacy.components, components_patched)
                .refused,
            notice: widevine_notice,
            restart_args: shell::restart_args(&raw_args),
        },
    };
    if launch.safe_mode {
        eprintln!(
            "warning: safe mode: no plugin replaces any part of the interface and no theme arranges the window"
        );
    }
    // For removing Chromium's history again after shutdown.
    let containers = settings.containers.clone();
    // For saying what a start handed to the running browser becomes.
    let program_links = settings.program_links;
    // Read before CEF starts, like the settings; the window takes them when it opens.
    if let Some(p) = &paths {
        shell::load_site_permissions(&p.root, &settings.containers);
    }
    let mut app = system::app::BrowserApp::new(
        first
            .first_tab
            .unwrap_or_else(|| DEFAULT_START_URL.to_string()),
        policy,
        data_dir,
        settings,
        reserved_containers,
        launch,
    );

    // Subprocesses run to completion here; the browser process gets -1.
    let code = execute_process(Some(&main_args), Some(&mut app), sandbox_info);
    if code >= 0 {
        return u8::try_from(code).unwrap_or(FAILURE);
    }
    let Some(paths) = paths else {
        eprintln!("error: CEF treated a subprocess as the browser process");
        return FAILURE;
    };

    // Before CEF starts its zygotes, so that every browser process stays in a cgroup
    // tree the browser owns (see `scope`).
    #[cfg(target_os = "linux")]
    if let Err(e) = system::scope::enter() {
        eprintln!(
            "warning: {e}; memory compression only reaches cgroups that hold nothing but browser processes"
        );
    }

    let settings = Settings {
        // The sandbox must stay on: never weaken Chromium's protections.
        no_sandbox: 0,
        remote_debugging_port: 0,
        root_cache_path: CefString::from(paths.root.to_string_lossy().as_ref()),
        cache_path: CefString::from(paths.cache.to_string_lossy().as_ref()),
        ..Default::default()
    };

    if initialize(
        Some(&main_args),
        Some(&settings),
        Some(&mut app),
        sandbox_info,
    ) != 1
    {
        if owns_profile {
            eprintln!("error: CEF failed to initialize (see the CEF log for details)");
        } else {
            // Chromium's process singleton handed this start to the browser running on
            // the profile, which checks its addresses (`security::relaunch`).
            eprintln!(
                "error: another browser runs on this profile; this start was handed to it, which {}",
                handed_over_outcome(program_links)
            );
        }
        return FAILURE;
    }
    run_message_loop();
    // A sync round still running ends before the vault's thread is flushed.
    shell::finish_sync();
    // Protected containers' states sealed as the window closed still reach the disk.
    if let Err(e) = passwords::keys::flush(std::time::Duration::from_secs(10)) {
        eprintln!("error: {e}");
    }
    // A change saved just before the window closed still reaches the disk.
    shell::finish_settings();
    // A backup or snapshot being written is not cut short.
    shell::finish_backups();
    #[cfg(target_os = "linux")]
    shell::stop_plugins();
    shell::finish_site_permissions();
    shutdown();
    // Chromium writes some of its site records again while the profile shuts down,
    // after the browser emptied them (`security::privacy::remove_site_records`). A run
    // without the lock leaves both to the next start that holds it.
    if owns_profile {
        remove_chromium_history(&paths.root, &containers);
        remove_chromium_site_records(&paths.root, &containers);
    }
    // Last: the run counts as closed properly only once everything else is done.
    shell::finish_session(&paths.root, run_marker.is_some());
    drop(run_marker);
    0
}

/// This run's start as recorded in the profile (`system::exits`): the marker holds the
/// profile's run lock until it is dropped; it is `None` when another browser runs on
/// the profile (CEF refuses this one then, and nothing of the other's is touched) or the
/// record cannot be kept.
struct RunStart {
    marker: Option<system::exits::Marker>,
    start: Option<system::exits::Start>,
    busy: bool,
}

/// Records this run's start in the profile and takes the profile's run lock.
fn begin_run(root: &std::path::Path, safe_mode: bool) -> RunStart {
    use system::exits::{self, Begin};
    match exits::begin(root, exits::now(), safe_mode) {
        Ok(Begin::Owned { marker, start }) => RunStart {
            marker: Some(marker),
            start: Some(start),
            busy: false,
        },
        Ok(Begin::Busy) => RunStart {
            marker: None,
            start: None,
            busy: true,
        },
        Err(e) => {
            eprintln!(
                "warning: {e}; whether the last run closed properly is unknown, so its tabs are kept"
            );
            RunStart {
                marker: None,
                start: None,
                busy: false,
            }
        }
    }
}

/// Raises the format generation of the profile at `root` to this build's, once the
/// run holds the profile's lock (`system::generation`). Checked again under the lock:
/// a newer build may have started and stopped since the preflight's check.
///
/// # Errors
/// The stamp is now a newer build's or unreadable: the message to print. A stamp that
/// cannot be written is only a warning: the browser runs as builds before the stamp did.
fn raise_generation(root: &std::path::Path) -> Result<(), String> {
    use system::generation::{self, GENERATION};
    match generation::check(root, GENERATION) {
        Err(refusal) => Err(format!("error: {refusal}")),
        Ok(found) if found < GENERATION => {
            if let Err(e) = generation::write(root, GENERATION) {
                eprintln!(
                    "warning: {e}; an older version of the browser may open this profile and lose its data"
                );
            }
            Ok(())
        }
        Ok(_) => Ok(()),
    }
}

/// Turns the session the last run left into a waiting one, or removes it
/// (`saved_session::files::prepare`), unless another browser runs on the profile.
fn prepare_session(
    root: &std::path::Path,
    run: RunStart,
    mode: workspace::saved_session::files::RestoreMode,
) -> (Option<system::exits::Marker>, shell::LastRun) {
    if run.busy {
        return (None, shell::LastRun::default());
    }
    let unclean = run.start.is_none_or(|s| s.unclean);
    let prepared = workspace::saved_session::files::prepare(root, mode, unclean);
    for warning in &prepared.warnings {
        eprintln!("warning: {warning}");
    }
    let last_run = shell::LastRun {
        recorded: run.marker.is_some(),
        unclean: run.start.is_some_and(|s| s.unclean),
        crash_loop: run.start.and_then(|s| s.crash_loop),
        waiting: prepared.waiting,
    };
    (run.marker, last_run)
}

/// Removes Chromium's history database (`security::privacy::CHROMIUM_HISTORY_FILES`) from the
/// default profile and from the containers' directories that exist; reports what it
/// cannot remove.
fn remove_chromium_history(root: &std::path::Path, containers: &[workspace::session::Container]) {
    let mut dirs = vec![root.join("Default")];
    dirs.extend(
        containers
            .iter()
            .map(|c| workspace::session::container_dir(root, c.id))
            .filter(|d| d.is_dir()),
    );
    for dir in dirs {
        for name in security::privacy::CHROMIUM_HISTORY_FILES {
            let file = dir.join(name);
            match std::fs::remove_file(&file) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => eprintln!(
                    "warning: cannot remove {}: {e}; Chromium's download records stay there",
                    file.display()
                ),
            }
        }
    }
}

/// Takes Chromium's per-site records (`security::privacy::CHROMIUM_SITE_RECORDS`) out of
/// the `Preferences` file of the default profile and of the containers' directories that
/// exist, while no Chromium code can write them; reports what it cannot clean.
fn remove_chromium_site_records(
    root: &std::path::Path,
    containers: &[workspace::session::Container],
) {
    let mut dirs = vec![root.join("Default")];
    dirs.extend(
        containers
            .iter()
            .map(|c| workspace::session::container_dir(root, c.id))
            .filter(|d| d.is_dir()),
    );
    for dir in dirs {
        let file = dir.join("Preferences");
        if let Err(e) = remove_site_records_from(&file) {
            eprintln!(
                "warning: cannot clean {}: {e}; Chromium's record of visited sites stays there",
                file.display()
            );
        }
    }
}

/// Takes the site records out of the `Preferences` file `file`, if it exists, and
/// writes it back only if one was there: through a temporary file in the same
/// directory with the file's own permissions, renamed over it.
fn remove_site_records_from(file: &std::path::Path) -> Result<(), String> {
    let bytes = match std::fs::read(file) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(format!("cannot read it: {e}")),
    };
    let mut prefs: serde_json::Value =
        serde_json::from_slice(&bytes).map_err(|e| format!("it is not JSON: {e}"))?;
    if !security::privacy::remove_site_records(&mut prefs) {
        return Ok(());
    }
    let text = serde_json::to_vec(&prefs).map_err(|e| format!("cannot serialize it: {e}"))?;
    let permissions = std::fs::metadata(file)
        .map_err(|e| format!("cannot read its permissions: {e}"))?
        .permissions();
    let mut temporary = file.as_os_str().to_owned();
    temporary.push(".tmp");
    let temporary = std::path::PathBuf::from(temporary);
    let written = (|| {
        use std::io::Write;
        match std::fs::remove_file(&temporary) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        // Private from the start; the file's own permissions follow.
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let mut handle = options.open(&temporary)?;
        handle.write_all(&text)?;
        handle.sync_all()?;
        drop(handle);
        std::fs::set_permissions(&temporary, permissions)?;
        std::fs::rename(&temporary, file)
    })();
    written.map_err(|e| {
        let _ = std::fs::remove_file(&temporary);
        format!("cannot write it: {e}")
    })
}

/// Writes `prefs` as Chromium's `Preferences` file in `dir`, unless the profile already
/// has one: Chromium owns the file once it exists, and the browser then sets its
/// preferences through `set_preference`.
pub(crate) fn seed_preferences(
    dir: &std::path::Path,
    prefs: &serde_json::Value,
) -> Result<(), String> {
    let file = dir.join("Preferences");
    if file.exists() {
        return Ok(());
    }
    std::fs::create_dir_all(dir)
        .map_err(|e| format!("cannot create profile directory {}: {e}", dir.display()))?;
    let text = serde_json::to_string(prefs)
        .map_err(|e| format!("cannot serialize the first preferences: {e}"))?;
    std::fs::write(&file, text).map_err(|e| format!("cannot write {}: {e}", file.display()))
}

/// What the window learns about installing this copy, read before CEF starts.
fn install_launch(
    switches: &[security::guard::Switch],
    kind: updates::InstallKind,
    test_appimage: bool,
    paths: Option<&system::profile::ProfilePaths>,
) -> shell::InstallLaunch {
    use updates::install::{self as inst, Layout};
    // Refused on the real profile by `security::guard::check_switches`.
    let test_root = switches
        .iter()
        .rev()
        .find(|s| s.name == "test-installation")
        .and_then(|s| s.value.as_deref())
        .filter(|v| !v.is_empty())
        .map(std::path::PathBuf::from);
    if let Some(root) = &test_root {
        eprintln!(
            "warning: --test-installation: the installation's files are read from {}",
            root.display()
        );
    }
    let layout = match test_root {
        Some(root) => Layout { root, test: true },
        None => Layout::system(),
    };
    let from_appimage = kind == updates::InstallKind::AppImage;
    let appimage = (from_appimage && !test_appimage)
        .then(|| {
            let file = std::env::var_os("APPIMAGE")?;
            let dir = std::env::var_os("APPDIR")?;
            Some((
                std::path::PathBuf::from(file),
                std::path::PathBuf::from(dir),
            ))
        })
        .flatten();
    let portable = switches.iter().any(|s| s.name == "portable");
    let chose_portable = paths.is_some_and(|p| p.root.join(inst::PORTABLE_MARKER).exists());
    let installed = layout.state().exists();
    shell::InstallLaunch {
        appimage,
        from_appimage,
        offer: from_appimage && inst::offers_install(portable, chose_portable, installed),
        layout: Some(layout),
        start_exe: std::fs::read_link("/proc/self/exe").ok(),
    }
}

/// A copy started from an AppImage whose sandbox cannot start (`updates::install`):
/// starts the installed copy, or installs this one through `pkexec` and starts it, or
/// says why it cannot run. `None` when the sandbox is available. A desktop
/// notification says what happens, since an AppImage is usually started without a
/// terminal. Test runs (`--test-appimage`, `--simulate-no-userns`) only report.
#[cfg(target_os = "linux")]
fn unsandboxed_appimage(
    switches: &[security::guard::Switch],
    raw_args: &[String],
    test: bool,
) -> Option<u8> {
    use updates::install::{self as inst, Layout, NoSandbox, Unsandboxed};
    // Refused on the real profile by `security::guard::check_switches`.
    let simulated = switches.iter().any(|s| s.name == "simulate-no-userns");
    let sandbox = if simulated {
        Err(NoSandbox::Simulated)
    } else {
        inst::namespace_sandbox(inst::read_sysctl, inst::probe_user_namespaces)
    };
    let why = sandbox.err()?;
    let portable = switches.iter().any(|s| s.name == "portable");
    let layout = Layout::system();
    let decision = inst::unsandboxed(why, portable, layout.state().exists());
    let start_installed = || -> u8 {
        use std::os::unix::process::CommandExt;
        let error = std::process::Command::new(layout.browser())
            .args(raw_args.iter().skip(1))
            .exec();
        eprintln!(
            "error: cannot start {}: {error}",
            layout.browser().display()
        );
        FAILURE
    };
    match decision {
        Unsandboxed::Refuse(message) => {
            eprintln!("error: {message}");
            if !test {
                desktop_notification("Cannot run without installing", &message);
            }
            Some(FAILURE)
        }
        _ if test || simulated => {
            eprintln!(
                "error: this copy cannot run without installing: {}; a test run installs and starts nothing",
                why.reason()
            );
            Some(FAILURE)
        }
        Unsandboxed::RunInstalled => {
            eprintln!(
                "warning: this copy cannot run sandboxed ({}); starting the installed copy",
                why.reason()
            );
            Some(start_installed())
        }
        Unsandboxed::Install => {
            let (Some(file), Some(dir)) =
                (std::env::var_os("APPIMAGE"), std::env::var_os("APPDIR"))
            else {
                eprintln!(
                    "error: this copy cannot run without installing ({}), and the AppImage's file is unknown",
                    why.reason()
                );
                return Some(FAILURE);
            };
            let message = format!(
                "{}. The browser never runs without its sandbox, so it has to be installed: enter the administrator's password to install it. It checks this file's signature with the key it carries, so it is only as trustworthy as where you downloaded it.",
                capitalized(why.reason())
            );
            eprintln!("warning: {message}");
            desktop_notification("Installing the browser", &message);
            match inst::install_appimage(
                std::path::Path::new(&file),
                std::path::Path::new(&dir),
                package::installation::Mode::Silent,
            ) {
                Ok(done) => {
                    eprintln!("warning: {done}; starting the installed copy");
                    Some(start_installed())
                }
                Err(e) => {
                    eprintln!("error: cannot install: {e}");
                    desktop_notification("The browser was not installed", &e);
                    Some(FAILURE)
                }
            }
        }
    }
}

/// `text` with its first letter in upper case.
#[cfg(target_os = "linux")]
fn capitalized(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// Shows a desktop notification (`org.freedesktop.Notifications` on the session bus),
/// before CEF starts; a failure is printed, since the same text went to stderr.
#[cfg(target_os = "linux")]
fn desktop_notification(summary: &str, body: &str) {
    let result: zbus::Result<()> = zbus::block_on(async {
        let connection = zbus::Connection::session().await?;
        let hints: std::collections::HashMap<&str, zbus::wire::Variant<'_>> =
            std::collections::HashMap::new();
        connection
            .call_method(
                Some("org.freedesktop.Notifications"),
                "/org/freedesktop/Notifications",
                Some("org.freedesktop.Notifications"),
                "Notify",
                &(
                    updates::install::NAME,
                    0u32,
                    updates::install::APP_ID,
                    summary,
                    body,
                    Vec::<&str>::new(),
                    hints,
                    -1i32,
                ),
            )
            .await?;
        Ok(())
    });
    if let Err(e) = result {
        eprintln!("warning: cannot show a desktop notification: {e}");
    }
}

/// Says on standard error, and returns for the window, that the default session's
/// cookies get only Chromium's fixed key, when the keyring service Chromium keeps the
/// key in is not on the session bus (`security::cookie_key`). `None` when it is, and
/// when the bus did not answer within `cookie_key::DEADLINE`: the start does not wait
/// longer, and says on standard error that the keyring was not checked.
#[cfg(target_os = "linux")]
fn missing_cookie_keyring() -> Option<String> {
    use security::cookie_key::{self, Finding};
    let service = cookie_key::keyring_service(|k| std::env::var(k).ok());
    match cookie_key::check(service, cookie_key::DEADLINE, session_bus_names) {
        Finding::Protected => None,
        Finding::Unchecked(warning) => {
            eprintln!("warning: {warning}");
            None
        }
        Finding::Unprotected(warning) => {
            eprintln!("warning: {warning}");
            Some(format!("{}.", capitalized(&warning)))
        }
    }
}

/// The session bus's running names and the ones it can start (a keyring started on
/// demand), or why the bus could not be asked.
#[cfg(target_os = "linux")]
fn session_bus_names() -> Result<Vec<String>, String> {
    zbus::block_on(async {
        let connection = zbus::Connection::session()
            .await
            .map_err(|e| e.to_string())?;
        let mut names = Vec::new();
        for method in ["ListNames", "ListActivatableNames"] {
            let reply = connection
                .call_method(
                    Some("org.freedesktop.DBus"),
                    "/org/freedesktop/DBus",
                    Some("org.freedesktop.DBus"),
                    method,
                    &(),
                )
                .await
                .map_err(|e| format!("{method}: {e}"))?;
            let list: Vec<String> = reply
                .body()
                .deserialize()
                .map_err(|e| format!("{method}: {e}"))?;
            names.extend(list);
        }
        Ok(names)
    })
}

/// The absolute directories of the unpacked plugins to load (`--load-plugin`).
fn unpacked_plugin_dirs(
    switches: &[security::guard::Switch],
) -> Result<Vec<std::path::PathBuf>, String> {
    let dirs = security::guard::plugin_dirs(switches).map_err(|e| format!("error: {e}"))?;
    if !dirs.is_empty() && !cfg!(target_os = "linux") {
        return Err(format!(
            "error: plugins are not supported on {}",
            std::env::consts::OS
        ));
    }
    dirs.into_iter()
        .map(|dir| {
            std::path::absolute(&dir)
                .map_err(|e| format!("error: invalid --load-plugin {}: {e}", dir.display()))
        })
        .collect()
}

/// Profile resolution and startup checks for the browser process.
/// Returns the profile paths, whether the profile is a throwaway one, and on the real
/// profile the warning about code another program may inject, for the window.
fn browser_process_preflight(
    switches: &[security::guard::Switch],
    from_appimage: bool,
) -> Result<(system::profile::ProfilePaths, bool, Option<String>), String> {
    let env = |k: &str| std::env::var(k).ok();
    let installed = system::profile::resolve(env).map_err(|e| format!("error: {e}"))?;
    let portable = updates::install::portable_profile(&installed);
    // Both real profiles are protected whichever this copy uses, and so are their
    // locations under the browser's earlier name, which hold a profile until it is
    // moved: a `--user-data-dir` naming any of them is not a throwaway one.
    let real_roots: Vec<std::path::PathBuf> = [&installed.root, &portable.root]
        .into_iter()
        .flat_map(|root| [Some(root.clone()), system::profile::legacy_root(root)])
        .flatten()
        .collect();
    for root in &real_roots {
        security::guard::check_switches(switches, root).map_err(|e| format!("error: {e}"))?;
    }
    let throwaway = real_roots
        .iter()
        .all(|root| security::guard::is_throwaway(switches, root));
    // TLS key logging, by switch or environment: only a debug build on a throwaway
    // profile may write the keys of its connections.
    security::guard::check_key_log(switches, env, cfg!(debug_assertions), throwaway)
        .map_err(|e| format!("error: {e}"))?;
    let real = if from_appimage { portable } else { installed };

    // CEF takes its profile location from Settings, not from --user-data-dir, so a
    // throwaway directory must be applied explicitly; otherwise switches allowed for
    // the throwaway profile would run against the real one.
    let paths = match security::guard::user_data_dir(switches) {
        Some(dir) => {
            // CEF requires absolute cache paths.
            let dir = std::path::absolute(&dir)
                .map_err(|e| format!("error: invalid --user-data-dir {}: {e}", dir.display()))?;
            system::profile::ProfilePaths {
                cache: dir.join("profile"),
                root: dir,
            }
        }
        None => {
            // Before anything reads or creates the profile; never for a throwaway one.
            if let Err(e) = move_legacy_profile(&real.root) {
                #[cfg(target_os = "linux")]
                desktop_notification("The browser cannot open its profile", &e);
                return Err(format!("error: {e}"));
            }
            real
        }
    };
    // Before anything in the profile is read or written, its directories included: a
    // newer build's profile is refused without a change (`system::generation`).
    if let Err(refusal) = system::generation::check(&paths.root, system::generation::GENERATION) {
        // Started from a menu, the user sees no terminal; throwaway profiles are
        // started from one.
        #[cfg(target_os = "linux")]
        if !throwaway {
            desktop_notification(refusal.summary(), &refusal.to_string());
        }
        return Err(format!("error: {refusal}"));
    }

    // A warning, not a refusal: code preloaded this way has run before `main`, so a
    // refusal would only be a tripwire for malware that sets the variable, and it would
    // break legitimate preloads. The loader variables of GTK, GIO, libglvnd and Vulkan
    // act after `main`, but several are set by distributions for ordinary reasons
    // (`GTK_MODULES` for an application menu), so refusing them would stop the browser
    // there; they are reported only when they name a path a program running as the user
    // could change (ADR 0082). Malware running as the user can start a modified browser
    // anyway (docs/security/threat-model.md, "Not covered"). On the real profile, where
    // the vault's secrets are, the window says it too.
    let injected = security::guard::injection_env_vars(
        env,
        |p| std::fs::canonicalize(p).ok(),
        library_dir_owner,
    );
    let mut causes: Vec<String> = Vec::new();
    if !injected.is_empty() {
        causes.push(format!("{} is set", injected.join(", ")));
    }
    // Library directories a program running as the user could fill, on the real profile
    // only: `cargo run`, the end-to-end test and launches from a build directory set
    // `LD_LIBRARY_PATH` to one, always with a throwaway profile.
    if cfg!(unix)
        && !throwaway
        && let Some(value) = env("LD_LIBRARY_PATH")
    {
        let dirs = security::guard::writable_library_dirs(
            &value,
            |p| std::fs::canonicalize(p).ok(),
            library_dir_owner,
        );
        if !dirs.is_empty() {
            causes.push(format!(
                "LD_LIBRARY_PATH names {}, which programs running as you can change",
                dirs.join(", ")
            ));
        }
    }
    let injection = (!causes.is_empty()).then(|| {
        format!(
            "{}; another program may be injecting code into the browser",
            causes.join(", and ")
        )
    });
    if let Some(warning) = &injection {
        eprintln!("warning: {warning}");
    }
    create_profile_dirs(&paths)?;
    Ok((paths, throwaway, injection.filter(|_| !throwaway)))
}

/// Creates the profile's root and cache directories private to the user, and makes
/// them private if they exist with access for the group or others.
///
/// Chromium writes the cookies, history and sessions below the root with the process's
/// umask, so with the common umask 022 every other user of the machine could read them
/// unless the root itself is closed. On Unix both directories end up without group and
/// other bits (`mode & 0o7700`); a missing parent is created 0700 too, and a parent that
/// exists is left as it is. Windows keeps the user's profile directory's access control
/// list, which already excludes other users.
///
/// # Errors
/// A directory that cannot be created or whose mode cannot be changed: the browser does
/// not start on a profile others could read.
fn create_profile_dirs(paths: &system::profile::ProfilePaths) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&paths.cache)
            .map_err(|e| {
                format!(
                    "error: cannot create profile directory {}: {e}",
                    paths.cache.display()
                )
            })?;
        for dir in [&paths.root, &paths.cache] {
            let mode = std::fs::metadata(dir)
                .map_err(|e| {
                    format!(
                        "error: cannot read profile directory {}: {e}",
                        dir.display()
                    )
                })?
                .permissions()
                .mode();
            if mode & 0o077 != 0 {
                std::fs::set_permissions(dir, std::fs::Permissions::from_mode(mode & 0o7700))
                    .map_err(|e| {
                        format!(
                            "error: cannot make the profile directory {} private (mode {:o}, readable by other users): {e}",
                            dir.display(),
                            mode & 0o7777
                        )
                    })?;
            }
        }
        Ok(())
    }
    #[cfg(not(unix))]
    std::fs::create_dir_all(&paths.cache).map_err(|e| {
        format!(
            "error: cannot create profile directory {}: {e}",
            paths.cache.display()
        )
    })
}

/// Moves the real profile at `root` from the location it had under the browser's
/// earlier name (`system::profile::plan_move`), with one rename on the same file
/// system: nothing is copied, so no secret is written anywhere else. The old profile's
/// run lock is held across the rename, so it does not move while a browser runs on it.
///
/// # Errors
/// An old profile that should move but cannot: the browser then does not start on a
/// new, empty profile, which would look as if the user's data were lost.
fn move_legacy_profile(root: &std::path::Path) -> Result<(), String> {
    use system::profile::{Entry, Move};
    let Some(old) = system::profile::legacy_root(root) else {
        return Ok(());
    };
    let entry = |path: &std::path::Path| match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => Ok(Entry::Link),
        Ok(meta) if meta.is_dir() => Ok(Entry::Directory),
        Ok(_) => Ok(Entry::Other),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Entry::Missing),
        Err(e) => Err(format!("cannot look at {}: {e}", path.display())),
    };
    let (old_entry, new_entry) = (entry(&old)?, entry(root)?);
    let same = matches!(
        (std::fs::canonicalize(&old), std::fs::canonicalize(root)),
        (Ok(a), Ok(b)) if a == b
    );
    match system::profile::plan_move(&old, old_entry, root, new_entry, same) {
        Move::Nothing => Ok(()),
        Move::NotAProfile { old } => {
            eprintln!(
                "warning: {} is not a directory, so it is not the browser's profile under its earlier name; it is left as it is",
                old.display()
            );
            Ok(())
        }
        Move::Both { old, new } => {
            eprintln!(
                "warning: {} holds the profile of the browser under its earlier name, and {} exists too; the browser uses {} and leaves {} as it is",
                old.display(),
                new.display(),
                new.display(),
                old.display()
            );
            Ok(())
        }
        Move::Rename { from, to } => {
            let not_moved = |why: String| {
                format!(
                    "the profile of the browser under its earlier name, {}, was not moved to {}: {why}",
                    from.display(),
                    to.display()
                )
            };
            let lock = system::exits::hold_if_present(&from).map_err(not_moved)?;
            rename_no_replace(&from, &to).map_err(|e| not_moved(e.to_string()))?;
            drop(lock);
            // The rename survives a crash only once the directory holding both is
            // written out.
            if let Some(parent) = to.parent()
                && let Err(e) = std::fs::File::open(parent).and_then(|d| d.sync_all())
            {
                eprintln!("warning: cannot flush {}: {e}", parent.display());
            }
            eprintln!(
                "warning: the browser was renamed: its profile moved from {} to {}",
                from.display(),
                to.display()
            );
            Ok(())
        }
    }
}

/// Renames `from` to `to`, failing if `to` exists. `rename(2)` alone would replace an
/// empty directory made at `to` in the meantime; `renameat2` with `RENAME_NOREPLACE`
/// refuses. File systems without the flag (`EINVAL`) get the plain rename, which still
/// never replaces a directory that has anything in it.
#[cfg(target_os = "linux")]
fn rename_no_replace(from: &std::path::Path, to: &std::path::Path) -> std::io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let c = |path: &std::path::Path| {
        std::ffi::CString::new(path.as_os_str().as_bytes()).map_err(std::io::Error::other)
    };
    let (c_from, c_to) = (c(from)?, c(to)?);
    // SAFETY: both pointers are valid NUL-terminated strings for the call's duration;
    // AT_FDCWD with absolute paths is renameat2's documented use.
    let rc = unsafe {
        libc::renameat2(
            libc::AT_FDCWD,
            c_from.as_ptr(),
            libc::AT_FDCWD,
            c_to.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    if rc == 0 {
        return Ok(());
    }
    let error = std::io::Error::last_os_error();
    if error.raw_os_error() == Some(libc::EINVAL) {
        return std::fs::rename(from, to);
    }
    Err(error)
}

/// Other platforms: `std::fs::rename`, which on Windows never replaces a directory.
#[cfg(not(target_os = "linux"))]
fn rename_no_replace(from: &std::path::Path, to: &std::path::Path) -> std::io::Result<()> {
    std::fs::rename(from, to)
}

/// The owner and mode bits of `path`, without following a final symbolic link.
#[cfg(unix)]
fn library_dir_owner(path: &std::path::Path) -> Option<(u32, u32)> {
    use std::os::unix::fs::MetadataExt;
    std::fs::symlink_metadata(path)
        .ok()
        .map(|m| (m.uid(), m.mode()))
}

/// Other platforms: unknown, so every path counts as one the user could change.
#[cfg(not(unix))]
fn library_dir_owner(_path: &std::path::Path) -> Option<(u32, u32)> {
    None
}

/// Tab governor policy, with the memory budget from `--memory-budget-mb=<MiB>` and when
/// tabs may be discarded from `--discard-after-minutes=<minutes>` (unused time) and
/// `--discard-min-tabs=<count>` (open tabs), which tests and measurements shorten.
fn memory_policy(switches: &[security::guard::Switch]) -> Result<memory::governor::Policy, String> {
    let mut policy = memory::governor::Policy::default();
    let last = |name: &str| switches.iter().rev().find(|s| s.name == name);
    if let Some(switch) = last("memory-budget-mb") {
        let value = switch.value.as_deref().unwrap_or("");
        let mib: u64 = value.parse().ok().filter(|&m| m >= 128).ok_or_else(|| {
            format!("invalid --memory-budget-mb={value:?}: expected a number of MiB >= 128")
        })?;
        policy.budget_bytes = mib * 1024 * 1024;
    }
    if let Some(switch) = last("discard-after-minutes") {
        let value = switch.value.as_deref().unwrap_or("");
        let minutes: u64 = value.parse().map_err(|_| {
            format!("invalid --discard-after-minutes={value:?}: expected a number of minutes")
        })?;
        policy.discard_unused_for = std::time::Duration::from_secs(minutes.saturating_mul(60));
    }
    if let Some(switch) = last("discard-min-tabs") {
        let value = switch.value.as_deref().unwrap_or("");
        policy.discard_min_tabs = value.parse().map_err(|_| {
            format!("invalid --discard-min-tabs={value:?}: expected a number of tabs")
        })?;
    }
    Ok(policy)
}

/// What the running browser does with the addresses of a start handed to it, as the
/// profile's "Links from other programs" setting says (`security::relaunch`).
fn handed_over_outcome(mode: security::relaunch::ProgramLinks) -> &'static str {
    use security::relaunch::ProgramLinks;
    match mode {
        ProgramLinks::Ask => {
            "asks before opening its http and https addresses and local HTML files"
        }
        ProgramLinks::Open => {
            "opens its http and https addresses in tabs marked as opened by another program, and asks before opening local HTML files"
        }
        ProgramLinks::Refuse => "refuses links from other programs and opens nothing",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_budget_switch() {
        let p =
            memory_policy(&security::guard::parse_switches(["--memory-budget-mb=512"])).unwrap();
        assert_eq!(p.budget_bytes, 512 * 1024 * 1024);
        let p = memory_policy(&security::guard::parse_switches(["--x"])).unwrap();
        assert_eq!(p, memory::governor::Policy::default());
        assert!(
            memory_policy(&security::guard::parse_switches(["--memory-budget-mb=abc"])).is_err()
        );
        assert!(
            memory_policy(&security::guard::parse_switches(["--memory-budget-mb=64"])).is_err()
        );
        assert!(memory_policy(&security::guard::parse_switches(["--memory-budget-mb"])).is_err());
    }

    #[test]
    fn discard_switches_set_when_tabs_may_be_discarded() {
        let p = memory_policy(&security::guard::parse_switches([
            "--discard-after-minutes=2",
            "--discard-min-tabs=0",
            "--discard-after-minutes=5",
        ]))
        .unwrap();
        assert_eq!(p.discard_unused_for, std::time::Duration::from_secs(300));
        assert_eq!(p.discard_min_tabs, 0);
        for bad in [
            "--discard-after-minutes=-1",
            "--discard-after-minutes=1.5",
            "--discard-after-minutes",
            "--discard-min-tabs=many",
            "--discard-min-tabs",
        ] {
            assert!(
                memory_policy(&security::guard::parse_switches([bad])).is_err(),
                "{bad}"
            );
        }
    }

    #[test]
    fn a_start_handed_over_says_what_the_running_browser_does_with_it() {
        use security::relaunch::ProgramLinks;
        assert!(handed_over_outcome(ProgramLinks::Ask).starts_with("asks"));
        assert!(handed_over_outcome(ProgramLinks::Open).starts_with("opens"));
        assert!(handed_over_outcome(ProgramLinks::Refuse).contains("opens nothing"));
    }

    #[cfg(unix)]
    fn mode_of(path: &std::path::Path) -> u32 {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(path).unwrap().permissions().mode() & 0o7777
    }

    #[cfg(unix)]
    fn scratch(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("profile-dirs-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[cfg(unix)]
    #[test]
    fn a_new_profile_is_created_private_to_the_user_and_its_parents_keep_their_mode() {
        use std::os::unix::fs::PermissionsExt;
        let base = scratch("new");
        std::fs::set_permissions(&base, std::fs::Permissions::from_mode(0o755)).unwrap();
        let root = base.join("missing-parent").join("nyzuri-browser");
        let paths = system::profile::ProfilePaths {
            cache: root.join("profile"),
            root: root.clone(),
        };
        create_profile_dirs(&paths).unwrap();
        assert_eq!(mode_of(&root), 0o700);
        assert_eq!(mode_of(&paths.cache), 0o700);
        // A missing parent is created private too; one that existed keeps its mode.
        assert_eq!(mode_of(&base.join("missing-parent")), 0o700);
        assert_eq!(mode_of(&base), 0o755);
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn an_existing_profile_open_to_others_is_made_private() {
        use std::os::unix::fs::PermissionsExt;
        for mode in [0o755, 0o777, 0o750, 0o705, 0o2775, 0o700] {
            let base = scratch("existing");
            let root = base.join("nyzuri-browser");
            let paths = system::profile::ProfilePaths {
                cache: root.join("profile"),
                root: root.clone(),
            };
            std::fs::create_dir_all(&paths.cache).unwrap();
            for dir in [&paths.cache, &paths.root] {
                std::fs::set_permissions(dir, std::fs::Permissions::from_mode(mode)).unwrap();
            }
            create_profile_dirs(&paths).unwrap();
            assert_eq!(mode_of(&paths.root), mode & 0o7700, "root from {mode:o}");
            assert_eq!(mode_of(&paths.cache), mode & 0o7700, "cache from {mode:o}");
            std::fs::remove_dir_all(&base).unwrap();
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_profile_directory_that_cannot_be_made_private_stops_the_start() {
        // A file where the profile's root should be: nothing can be created below it.
        let base = scratch("blocked");
        let root = base.join("nyzuri-browser");
        std::fs::write(&root, b"").unwrap();
        let paths = system::profile::ProfilePaths {
            cache: root.join("profile"),
            root,
        };
        let error = create_profile_dirs(&paths).unwrap_err();
        assert!(
            error.starts_with("error: cannot create profile directory "),
            "{error}"
        );
        std::fs::remove_dir_all(&base).unwrap();
    }
}
