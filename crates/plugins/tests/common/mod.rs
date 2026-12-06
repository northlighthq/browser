//! Helpers shared by the tests that load plugins and run real plugin hosts.
#![allow(
    dead_code,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "helpers shared by several test files stop at the failing line"
)]

use ipc::delivery::Theme;
use ipc::events::{Event, EventKind, Location};
use ipc::names::Locale;
use package::manifest::Vocabulary;
use plugins::capabilities::Capability;
use plugins::hosts::{self, Command, Config, Handle, Output};
use plugins::supervisor::{Appearance, PluginSpec, Timings};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

/// How long any answer may take. Generous: hosts answer in milliseconds, but tests run
/// in parallel on a loaded machine.
pub const PATIENCE: Duration = Duration::from_secs(20);

/// The browser's catalogs as far as these tests need them.
pub struct Catalog;

impl Vocabulary for Catalog {
    fn is_capability(&self, name: &str) -> bool {
        Capability::from_name(name).is_some()
    }
    fn reveals_browsing_data(&self, _: &str) -> bool {
        false
    }
    fn is_event_kind(&self, kind: &str) -> bool {
        EventKind::ALL.iter().any(|k| k.name() == kind)
    }
    fn is_menu_context(&self, _: &str) -> bool {
        false
    }
    fn check_when(&self, _: &str) -> Result<(), String> {
        Ok(())
    }
    fn check_hotkey(&self, _: &str) -> Result<(), String> {
        Ok(())
    }
    fn is_piece(&self, name: &str) -> bool {
        plugins::pieces::Piece::from_name(name).is_some()
    }
}

/// The end-to-end test's fixture plugin.
pub fn fixture_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/e2e/fixtures/plugin")
}

/// The end-to-end test's request fixture plugin, which sends fixed requests.
#[allow(dead_code, reason = "used by some of the test executables only")]
pub fn requests_fixture_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/e2e/fixtures/plugin-requests")
}

/// The directory holding the `plugin-host` executable: the target directory of this
/// test executable (`target/<profile>/deps/..`). `cargo test` of the workspace builds it.
pub fn host_dir() -> PathBuf {
    let exe = std::env::current_exe().unwrap();
    let dir = exe.parent().and_then(Path::parent).unwrap().to_path_buf();
    assert!(
        dir.join("plugin-host").is_file(),
        "{} has no plugin-host: build it first (cargo build -p host)",
        dir.display()
    );
    dir
}

/// A fresh directory under the system's temporary directory, removed on drop.
pub struct TempDir(pub PathBuf);

impl TempDir {
    pub fn new(name: &str) -> TempDir {
        // Tests run in parallel threads of one process: a number keeps their directories
        // apart.
        static COUNT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("plugins-{name}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        TempDir(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The fixture plugin under another id, listing `capabilities` as optional, read the
/// way the browser reads unpacked plugins.
pub fn plugin(id: &str, capabilities: &[&str]) -> PluginSpec {
    let dir = TempDir::new(&format!("plugin-{id}"));
    for file in ["icon.png", "logic.wasm"] {
        std::fs::copy(fixture_dir().join(file), dir.0.join(file)).unwrap();
    }
    let listed: Vec<String> = capabilities.iter().map(|c| format!("\"{c}\"")).collect();
    let scopes = if capabilities.contains(&"automation") {
        r#""scopes": {"automation": {"sites": ["example.org"]}},"#
    } else {
        ""
    };
    let manifest = format!(
        r#"{{"manifest_version": 1, "id": "{id}", "name": "Test", "version": "0.1.0",
            "api": 1, "description": "A test plugin.", "publisher": {{"name": "Test"}},
            "icon": "icon.png", "logic": {{"module": "logic.wasm"}}, {scopes}
            "capabilities": {{"optional": [{}]}},
            "events": [{{"kind": "tab.created", "wake": true}},
                       {{"kind": "tab.closed", "wake": false}}]}}"#,
        listed.join(", ")
    );
    std::fs::write(dir.0.join("plugin.json"), manifest).unwrap();
    plugins::unpacked::read(&dir.0, &Catalog)
        .unwrap()
        .spec
        .unwrap()
}

pub fn appearance() -> Appearance {
    Appearance {
        theme: Theme::Light,
        reduced_motion: false,
        locale: Locale::new("en").unwrap(),
    }
}

pub fn created(tab: u32) -> Event {
    Event::TabCreated {
        tab,
        workspace: 1,
        location: Location::default(),
        opener: None,
    }
}

/// A running `plugin-io` thread and everything it has told the browser.
pub struct Run {
    handle: Option<Handle>,
    outputs: Receiver<Output>,
    /// Every output so far, and whether a wait has matched it.
    pub seen: Vec<(Output, bool)>,
}

impl Run {
    pub fn start(directory: PathBuf, timings: Timings) -> Run {
        let (sender, outputs) = mpsc::channel();
        let handle = hosts::start(
            Config {
                directory,
                cgroups: std::sync::Arc::new(|| Err("no scope in this test".to_string())),
                timings,
                appearance: appearance(),
                net: plugins::net::Client::new(),
            },
            move |output| {
                if let Some(line) = output.line(true) {
                    eprintln!("{line}");
                }
                let _ = sender.send(output);
            },
        )
        .unwrap();
        Run {
            handle: Some(handle),
            outputs,
            seen: Vec::new(),
        }
    }

    pub fn send(&self, command: Command) {
        self.handle.as_ref().unwrap().send(command).unwrap();
    }

    pub fn add(&self, spec: PluginSpec) {
        self.send(Command::AddPlugin(spec, Default::default()));
    }

    pub fn wake(&self, plugin: &str, batch: u64) {
        self.send(Command::Events {
            plugin: plugin.to_string(),
            batch,
            events: vec![created(batch as u32)],
        });
    }

    /// The first output not matched before that `matches` accepts, waiting for it.
    pub fn wait(&mut self, what: &str, matches: impl Fn(&Output) -> bool) -> Output {
        let deadline = Instant::now() + PATIENCE;
        loop {
            if let Some((output, taken)) = self
                .seen
                .iter_mut()
                .find(|(output, taken)| !*taken && matches(output))
            {
                *taken = true;
                return output.clone();
            }
            let left = deadline.saturating_duration_since(Instant::now());
            match self.outputs.recv_timeout(left) {
                Ok(output) => self.seen.push((output, false)),
                Err(_) => panic!(
                    "no {what} within {PATIENCE:?}; outputs: {:#?}",
                    self.seen.iter().map(|(o, _)| o).collect::<Vec<_>>()
                ),
            }
        }
    }

    /// Waits for a report about `plugin` (`None`: the hosts) containing `text`.
    pub fn report(&mut self, plugin: Option<&str>, text: &str) -> String {
        let output = self.wait(&format!("report {text:?} of {plugin:?}"), |o| {
            matches!(o, Output::Report { plugin: p, text: t, .. }
                if p.as_deref() == plugin && t.contains(text))
        });
        match output {
            Output::Report { text, .. } => text,
            _ => unreachable!(),
        }
    }

    /// Waits for the next host start: its number and process id.
    pub fn started(&mut self) -> (plugins::supervisor::HostId, libc::pid_t) {
        match self.wait("a host start", |o| matches!(o, Output::Started { .. })) {
            Output::Started { host, pid, .. } => (host, pid),
            _ => unreachable!(),
        }
    }

    /// Waits for the release of `plugin`'s `batch`: the guest acknowledged it.
    pub fn released(&mut self, plugin: &str, batch: u64) {
        self.wait(&format!("release of {plugin} batch {batch}"), |o| {
            *o == Output::Release {
                plugin: plugin.to_string(),
                batch,
            }
        });
    }

    /// Every output seen so far that `matches` accepts, matched or not.
    pub fn all(&self, matches: impl Fn(&Output) -> bool) -> Vec<Output> {
        self.seen
            .iter()
            .map(|(o, _)| o)
            .filter(|o| matches(o))
            .cloned()
            .collect()
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        if let Some(handle) = self.handle.take() {
            handle.shutdown();
        }
    }
}

/// Whether `pid`, a child of this process, still exists (as a process or a zombie not
/// yet reaped).
pub fn alive(pid: libc::pid_t) -> bool {
    // SAFETY: signal 0 checks for existence and sends nothing.
    unsafe { libc::kill(pid, 0) == 0 }
}
