use super::*;
use crate::testutil::{NOW, host, release_appimage, scratch, snapshot, source, staging_dirs};
use crate::update;
use std::os::unix::fs::MetadataExt;

fn mode_of(path: &Path) -> u32 {
    fs::symlink_metadata(path).unwrap().mode() & 0o7777
}

fn install(root: &Path, version: &str) {
    let appimage = release_appimage(version).0;
    update::install_from(
        &host(root),
        &source(),
        &mut &appimage[..],
        Mode::Silent,
        NOW,
    )
    .unwrap();
}

#[test]
fn staging_directories_are_new_private_and_on_the_file_system_of_opt() {
    let root = scratch("staging");
    let layout = Layout {
        root: root.to_path_buf(),
    };
    let a = Staging::create(&layout).unwrap();
    let b = Staging::create(&layout).unwrap();
    assert_ne!(a.dir, b.dir);
    for staging in [&a, &b] {
        assert_eq!(staging.dir.parent(), Some(root.join("opt").as_path()));
        assert_eq!(mode_of(&staging.dir), 0o700);
    }
}

#[test]
fn a_staging_directory_never_reuses_what_another_process_placed() {
    let root = scratch("staging-planted");
    let layout = Layout {
        root: root.to_path_buf(),
    };
    let first = Staging::create(&layout).unwrap();
    // The image path already exists (planted, or left by a run): copying fails rather
    // than writing through it.
    fs::write(first.image(), b"planted").unwrap();
    assert!(first.copy_image(&mut &b"bytes"[..], 100).is_err());
    assert_eq!(fs::read(first.image()).unwrap(), b"planted");
    let other = scratch("staging-planted-target");
    let target = other.join("target");
    fs::write(&target, b"keep").unwrap();
    let second = Staging::create(&layout).unwrap();
    std::os::unix::fs::symlink(&target, second.image()).unwrap();
    assert!(second.copy_image(&mut &b"bytes"[..], 100).is_err());
    assert_eq!(fs::read(&target).unwrap(), b"keep");
}

#[test]
fn copying_an_image_larger_than_the_limit_is_refused() {
    let root = scratch("copy-limit");
    let staging = Staging::create(&Layout {
        root: root.to_path_buf(),
    })
    .unwrap();
    let err = staging.copy_image(&mut &[7u8; 101][..], 100).unwrap_err();
    assert!(err.contains("larger than 100 bytes"), "{err}");
    let staging = Staging::create(&staging_layout(&staging)).unwrap();
    assert_eq!(staging.copy_image(&mut &[7u8; 100][..], 100), Ok(100));
}

fn staging_layout(staging: &Staging) -> Layout {
    Layout {
        root: staging
            .dir
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .to_path_buf(),
    }
}

#[test]
fn the_sweep_removes_only_unused_staging_directories_and_never_follows_links() {
    let root = scratch("sweep");
    let layout = Layout {
        root: root.to_path_buf(),
    };
    let used = Staging::create(&layout).unwrap();
    let unused = Staging::create(&layout).unwrap();
    // A link with a staging directory's name, pointing at something to keep.
    let elsewhere = scratch("sweep-elsewhere");
    fs::write(elsewhere.join("keep"), b"keep").unwrap();
    let link = root.join("opt").join(format!(".{NAME}-staging-link"));
    std::os::unix::fs::symlink(&elsewhere, &link).unwrap();
    // Another directory of /opt.
    fs::create_dir(root.join("opt/other")).unwrap();
    let used_dir = used.dir.clone();
    let in_use = move |dir: &Path| dir == used_dir;
    let host = Host {
        layout: layout.clone(),
        as_root: false,
        in_use: &in_use,
        systemctl: &|_| Ok(()),
    };
    assert_eq!(sweep(&host, None, false), Vec::<String>::new());
    assert!(used.dir.exists());
    assert!(!unused.dir.exists());
    assert!(link.symlink_metadata().is_ok());
    assert!(elsewhere.join("keep").exists());
    assert!(root.join("opt/other").exists());
    // Forced (uninstalling), the one in use goes too, and still not the link.
    sweep(&host, None, true);
    assert!(!used.dir.exists());
    assert!(elsewhere.join("keep").exists());
}

#[test]
fn the_polkit_policy_asks_for_the_administrator_every_time_for_the_fixed_updater() {
    let policy = policy_text();
    assert_eq!(
        policy.matches("<allow_any>auth_admin</allow_any>").count(),
        1
    );
    assert_eq!(
        policy
            .matches("<allow_inactive>auth_admin</allow_inactive>")
            .count(),
        1
    );
    assert_eq!(
        policy
            .matches("<allow_active>auth_admin</allow_active>")
            .count(),
        1
    );
    assert!(!policy.contains("auth_admin_keep"));
    assert!(!policy.contains("yes"));
    assert!(policy.contains(&format!(
        "<annotate key=\"org.freedesktop.policykit.exec.path\">/opt/{NAME}/updater</annotate>"
    )));
    assert!(policy.contains(&format!("<action id=\"{POLKIT_ACTION}\">")));
    // polkit action ids allow lowercase letters, digits, '-' and '.'.
    assert!(
        POLKIT_ACTION
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'.')
    );
}

#[test]
fn the_timer_runs_the_fixed_updater_daily_in_the_silent_mode_only() {
    let service = service_text();
    assert!(service.contains(&format!("ExecStart=/opt/{NAME}/updater timer\n")));
    assert!(service.contains("Type=oneshot"));
    // setuid modes must stay possible: the install sets chrome-sandbox 4755.
    assert!(!service.contains("RestrictSUIDSGID"));
    let timer = timer_text();
    assert!(timer.contains("OnCalendar=daily"));
    assert!(timer.contains("RandomizedDelaySec="));
    assert!(timer.contains("Persistent=true"));
}

#[test]
fn a_failure_after_the_swap_puts_the_previous_tree_back() {
    let root = scratch("undo");
    install(&root, "1.2.3");
    let layout = Layout {
        root: root.to_path_buf(),
    };
    // The policy's place is taken by a directory that cannot be replaced.
    fs::remove_file(layout.policy()).unwrap();
    fs::create_dir_all(layout.policy().join("blocker")).unwrap();
    let before = snapshot(&root);
    let appimage = release_appimage("1.3.0").0;
    let err = update::install_from(&host(&root), &source(), &mut &appimage[..], Mode::Ask, NOW)
        .unwrap_err();
    assert!(err.contains("the installation was left as it was"), "{err}");
    assert_eq!(
        fs::read(root.join(format!("opt/{NAME}/{NAME}"))).unwrap(),
        format!("{NAME} 1.2.3").into_bytes()
    );
    assert_eq!(read_state(&layout).unwrap().unwrap().version, "1.2.3");
    assert_eq!(read_mode(&layout), Ok(Mode::Silent));
    // Shared files the new tree wrote before the failure are the same bytes (the test
    // trees' shared files do not change between versions); the tree is the old one.
    let after = snapshot(&root);
    let opt = format!("opt/{NAME}/");
    for (path, entry) in &before {
        if path.starts_with(&opt) {
            assert_eq!(after.get(path), Some(entry), "{path}");
        }
    }
    assert_eq!(staging_dirs(&root), Vec::<String>::new());
}

#[test]
fn uninstalling_removes_everything_the_installer_put_on_the_system() {
    let root = scratch("uninstall");
    // Something of the system's own beside the installation stays.
    fs::create_dir_all(root.join("usr/bin")).unwrap();
    fs::write(root.join("usr/bin/other"), b"other").unwrap();
    install(&root, "1.2.3");
    let warnings = uninstall(&host(&root)).unwrap();
    assert_eq!(warnings, Vec::<String>::new());
    // Empty system directories may stay; no file or link does, nor anything named
    // after the browser.
    let left: Vec<String> = snapshot(&root)
        .into_keys()
        .filter(|path| {
            !fs::symlink_metadata(root.join(path)).unwrap().is_dir() || path.contains(NAME)
        })
        .collect();
    assert_eq!(left, vec!["usr/bin/other".to_string()]);
    assert_eq!(staging_dirs(&root), Vec::<String>::new());
    // Nothing installed by the updater: nothing to remove.
    assert!(uninstall(&host(&root)).is_err());
}

#[test]
fn uninstalling_refuses_an_installation_the_updater_did_not_make() {
    let root = scratch("uninstall-foreign");
    let opt = root.join(format!("opt/{NAME}"));
    fs::create_dir_all(&opt).unwrap();
    fs::write(opt.join(NAME), b"a package's browser").unwrap();
    let before = snapshot(&root);
    let err = uninstall(&host(&root)).unwrap_err();
    assert!(err.contains("not installed by this updater"), "{err}");
    assert_eq!(snapshot(&root), before);
}

#[test]
fn files_are_written_whole_and_never_through_a_link() {
    let root = scratch("write-file");
    let target = root.join("target");
    fs::write(&target, b"keep").unwrap();
    let path = root.join("dir/file");
    fs::create_dir_all(root.join("dir")).unwrap();
    std::os::unix::fs::symlink(&target, &path).unwrap();
    write_file(&path, b"new", 0o644, false).unwrap();
    // The link was replaced by the new file; its target is untouched.
    assert!(
        !fs::symlink_metadata(&path)
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert_eq!(fs::read(&path).unwrap(), b"new");
    assert_eq!(fs::read(&target).unwrap(), b"keep");
    assert_eq!(mode_of(&path), 0o644);
    assert_eq!(fs::metadata(&path).unwrap().nlink(), 1);
}
