use super::*;
use crate::system::profile::ProfilePaths;
use std::collections::HashMap;

fn sysctls(values: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
    let map: HashMap<String, String> = values
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    move |name| map.get(name).cloned()
}

#[test]
fn the_kernels_settings_decide_before_the_probe_runs() {
    let cases = [
        (
            vec![("kernel/apparmor_restrict_unprivileged_userns", "1")],
            NoSandbox::AppArmor,
        ),
        (
            vec![("kernel/unprivileged_userns_clone", "0")],
            NoSandbox::UsernsCloneOff,
        ),
        (
            vec![("user/max_user_namespaces", "0")],
            NoSandbox::NoUserNamespaces,
        ),
        // AppArmor's restriction wins even where the others allow namespaces.
        (
            vec![
                ("kernel/apparmor_restrict_unprivileged_userns", "1"),
                ("kernel/unprivileged_userns_clone", "1"),
                ("user/max_user_namespaces", "63000"),
            ],
            NoSandbox::AppArmor,
        ),
    ];
    for (values, want) in cases {
        // A probe that would succeed (as it does under AppArmor's restriction) is not
        // trusted, and not even run.
        let mut probed = false;
        assert_eq!(
            namespace_sandbox(sysctls(&values), || {
                probed = true;
                true
            }),
            Err(want),
            "{values:?}"
        );
        assert!(!probed, "{values:?}");
    }
}

#[test]
fn where_the_settings_allow_namespaces_the_probe_decides() {
    let allowing = [
        vec![],
        vec![("kernel/apparmor_restrict_unprivileged_userns", "0")],
        vec![
            ("kernel/unprivileged_userns_clone", "1"),
            ("user/max_user_namespaces", "1"),
        ],
    ];
    for values in allowing {
        assert_eq!(
            namespace_sandbox(sysctls(&values), || true),
            Ok(()),
            "{values:?}"
        );
        assert_eq!(
            namespace_sandbox(sysctls(&values), || false),
            Err(NoSandbox::ProbeFailed),
            "{values:?}"
        );
    }
}

#[test]
fn every_reason_says_why_in_words() {
    for why in [
        NoSandbox::AppArmor,
        NoSandbox::UsernsCloneOff,
        NoSandbox::NoUserNamespaces,
        NoSandbox::ProbeFailed,
        NoSandbox::Simulated,
    ] {
        assert!(why.reason().contains("sandbox") || why.reason().contains("namespaces"));
    }
}

#[test]
fn without_a_sandbox_a_portable_run_is_refused_and_otherwise_installed() {
    let why = NoSandbox::AppArmor;
    match unsandboxed(why, true, false) {
        Unsandboxed::Refuse(message) => {
            assert!(message.contains(why.reason()), "{message}");
            assert!(
                message.contains("never runs without its sandbox"),
                "{message}"
            );
        }
        other => panic!("{other:?}"),
    }
    // --portable is refused even where an installation exists: it was asked for.
    assert!(matches!(
        unsandboxed(why, true, true),
        Unsandboxed::Refuse(_)
    ));
    assert_eq!(unsandboxed(why, false, true), Unsandboxed::RunInstalled);
    assert_eq!(unsandboxed(why, false, false), Unsandboxed::Install);
}

#[test]
fn the_install_offer_appears_only_for_an_uninstalled_copy_not_asked_to_be_portable() {
    assert!(offers_install(false, false, false));
    for (portable, chose, installed) in [
        (true, false, false),
        (false, true, false),
        (false, false, true),
        (true, true, true),
    ] {
        assert!(
            !offers_install(portable, chose, installed),
            "{portable} {chose} {installed}"
        );
    }
}

#[test]
fn a_portable_copy_never_uses_the_installed_copys_profile() {
    let real = ProfilePaths {
        root: PathBuf::from("/home/u/.local/share/northlight-browser"),
        cache: PathBuf::from("/home/u/.local/share/northlight-browser/profile"),
    };
    let portable = portable_profile(&real);
    assert_eq!(
        portable.root,
        PathBuf::from("/home/u/.local/share/northlight-browser-portable")
    );
    assert!(portable.cache.starts_with(&portable.root));
    assert!(!portable.root.starts_with(&real.root));
    assert!(!real.root.starts_with(&portable.root));
}

#[test]
fn an_executable_moved_or_replaced_since_the_start_means_restart() {
    let start = Path::new("/opt/northlight-browser/northlight-browser");
    assert!(!moved(start, Some(start)));
    assert!(!moved(start, None));
    assert!(moved(
        start,
        Some(Path::new(
            "/opt/.northlight-browser-staging-1-2-0/tree/opt/northlight-browser/northlight-browser"
        ))
    ));
    assert!(moved(
        start,
        Some(Path::new(
            "/opt/northlight-browser/northlight-browser (deleted)"
        ))
    ));
}

#[test]
fn the_updater_is_given_fixed_words_only() {
    for mode in Mode::ALL {
        assert_eq!(
            verb_args(Verb::SetMode(mode)),
            vec!["set-mode", mode.name()]
        );
    }
    assert_eq!(verb_args(Verb::Update), vec!["update"]);
    assert_eq!(verb_args(Verb::Uninstall), vec!["uninstall"]);
}

#[test]
fn pkexecs_outcomes_are_told_apart() {
    assert_eq!(
        pkexec_outcome(Some(0), "updated 1.0.0 to 1.1.0\n", ""),
        Ok("updated 1.0.0 to 1.1.0".to_string())
    );
    assert!(
        pkexec_outcome(Some(126), "", "")
            .unwrap_err()
            .contains("password was not given")
    );
    assert!(
        pkexec_outcome(Some(127), "", "")
            .unwrap_err()
            .contains("not authorized")
    );
    assert_eq!(
        pkexec_outcome(
            Some(1),
            "",
            "warning: x\nerror: the AppImage is not a release\n"
        ),
        Err("the AppImage is not a release".to_string())
    );
    assert!(
        pkexec_outcome(Some(3), "", "")
            .unwrap_err()
            .contains("status 3")
    );
    assert!(pkexec_outcome(None, "", "").is_err());
}

#[test]
fn a_package_managers_installation_is_described_by_whether_the_repository_was_added() {
    assert!(package_manager_updates(true).contains("repository"));
    assert!(package_manager_updates(false).contains("downloaded package"));
    for path in repository_files() {
        assert!(path.to_string_lossy().contains(NAME));
    }
}

/// A test installation's layout in a scratch directory, removed when dropped.
struct Scratch(Layout);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0.root);
    }
}

fn test_layout(name: &str) -> Scratch {
    let root = std::env::temp_dir().join(format!("app-install-test-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    Scratch(Layout { root, test: true })
}

fn write(path: &Path, bytes: &[u8]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, bytes).unwrap();
}

#[test]
fn an_installation_is_read_from_its_state_and_mode() {
    let scratch = test_layout("read");
    let layout = &scratch.0;
    assert_eq!(read_installation(layout), Ok(None));
    let state = State {
        version: "1.2.3".into(),
        installed: 10,
        seen: None,
        delegation: 1,
        checked: Some(20),
        error: Some("cannot download".into()),
        newest: Some("1.2.4".into()),
    };
    write(&layout.state(), &installation::state_bytes(&state).unwrap());
    // A state without its mode is reported, not defaulted.
    assert!(read_installation(layout).unwrap_err().contains("missing"));
    write(
        &layout.config(),
        installation::config_text(Mode::Ask).as_bytes(),
    );
    assert_eq!(
        read_installation(layout),
        Ok(Some(Installed {
            mode: Mode::Ask,
            state: state.clone()
        }))
    );
    write(&layout.config(), b"mode = loud\n");
    assert!(read_installation(layout).is_err());
    write(
        &layout.config(),
        installation::config_text(Mode::Ask).as_bytes(),
    );
    write(&layout.state(), &vec![b' '; installation::MAX_FILE + 1]);
    assert!(
        read_installation(layout)
            .unwrap_err()
            .contains("larger than")
    );
}

#[test]
fn nothing_is_run_against_a_test_installation() {
    let scratch = test_layout("verbs");
    let layout = &scratch.0;
    for verb in [Verb::Update, Verb::Uninstall, Verb::SetMode(Mode::Notify)] {
        assert!(
            run_verb(layout, verb)
                .unwrap_err()
                .contains("test installation")
        );
    }
}
