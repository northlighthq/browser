use super::*;
use crate::install::Layout;
use crate::testutil::{
    self, FakeNet, NOW, Scratch, delegation, embed, host, image, manifest, release_appimage,
    release_key, root_key, scratch, snapshot, source, staging_dirs, tree,
};
use crate::{APP_ID, NAME};
use package::key::SigningKey;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

fn install(root: &Path, appimage: &[u8], mode: Mode) -> Result<(Outcome, Vec<String>), String> {
    install_from(&host(root), &source(), &mut &appimage[..], mode, NOW)
}

fn mode_of(path: &Path) -> u32 {
    fs::symlink_metadata(path).unwrap().mode() & 0o7777
}

/// A system with release `version` installed from its AppImage, in the silent mode.
fn installed(version: &str) -> Scratch {
    let root = scratch("installed");
    install(&root, &release_appimage(version).0, Mode::Silent).unwrap();
    root
}

fn state(root: &Path) -> State {
    install::read_state(&host(root).layout).unwrap().unwrap()
}

/// The installed version, from the tree's `build-info.json`.
fn tree_version(root: &Path) -> String {
    let text = fs::read_to_string(root.join(format!("opt/{NAME}/build-info.json"))).unwrap();
    appimage::build_version(&text).unwrap()
}

/// What an install or update may change outside the updater's own state file.
fn installation(root: &Path) -> std::collections::BTreeMap<String, (u32, Vec<u8>)> {
    let mut all = snapshot(root);
    all.remove(&format!("var/lib/{NAME}/state.json"));
    all
}

#[test]
fn a_first_install_puts_the_tree_and_its_files_in_place_with_the_fixed_modes() {
    let root = scratch("first");
    let (appimage, _) = release_appimage("1.2.3");
    let (outcome, _) = install(&root, &appimage, Mode::Ask).unwrap();
    assert_eq!(
        outcome,
        Outcome::Installed {
            version: "1.2.3".into(),
            from: None
        }
    );
    let opt = root.join(format!("opt/{NAME}"));
    for (path, bytes) in tree("1.2.3") {
        let target = root.join(&path);
        assert_eq!(fs::read(&target).unwrap(), bytes, "{path}");
        assert_eq!(mode_of(&target), appimage::mode_of(&path), "{path}");
    }
    assert_eq!(mode_of(&opt.join("chrome-sandbox")), 0o4755);
    assert_eq!(mode_of(&opt), 0o755);
    assert_eq!(mode_of(&opt.join("locales")), 0o755);
    // The AppImage's own scaffolding is not installed.
    assert!(!opt.join("AppRun").exists());
    assert!(!root.join("AppRun").exists());
    assert_eq!(
        fs::read_link(root.join(format!("usr/bin/{NAME}"))).unwrap(),
        Path::new("/opt").join(NAME).join(NAME)
    );
    assert!(
        root.join(format!("usr/share/metainfo/{APP_ID}.metainfo.xml"))
            .is_file()
    );
    let layout = Layout {
        root: root.to_path_buf(),
    };
    assert_eq!(
        fs::read_to_string(layout.policy()).unwrap(),
        install::policy_text()
    );
    assert_eq!(
        fs::read_to_string(layout.timer()).unwrap(),
        install::timer_text()
    );
    assert_eq!(
        fs::read_to_string(layout.service()).unwrap(),
        install::service_text()
    );
    assert_eq!(
        fs::read_link(layout.timer_wants()).unwrap(),
        Layout::system().timer()
    );
    assert_eq!(install::read_mode(&layout), Ok(Mode::Ask));
    let state = state(&root);
    assert_eq!(state.version, "1.2.3");
    assert_eq!(state.installed, NOW);
    assert_eq!(state.delegation, 1);
    assert_eq!(state.seen, None);
    // Nothing of the staging directory is left once nothing runs from it.
    assert_eq!(staging_dirs(&root), Vec::<String>::new());
}

#[test]
fn a_newer_appimage_installs_over_the_updaters_own_installation() {
    let root = installed("1.2.3");
    let (appimage, _) = release_appimage("1.3.0");
    let (outcome, _) = install(&root, &appimage, Mode::Notify).unwrap();
    assert_eq!(
        outcome,
        Outcome::Installed {
            version: "1.3.0".into(),
            from: Some("1.2.3".into())
        }
    );
    assert_eq!(tree_version(&root), "1.3.0");
    assert_eq!(
        fs::read(root.join(format!("opt/{NAME}/{NAME}"))).unwrap(),
        format!("{NAME} 1.3.0").into_bytes()
    );
    assert_eq!(install::read_mode(&host(&root).layout), Ok(Mode::Notify));
    assert_eq!(state(&root).version, "1.3.0");
    assert_eq!(staging_dirs(&root), Vec::<String>::new());
}

#[test]
fn a_browser_still_running_keeps_the_old_tree_without_its_setuid_helper() {
    let root = installed("1.2.3");
    let running = crate::install::Host {
        in_use: &|_| true,
        ..host(&root)
    };
    let (appimage, _) = release_appimage("1.3.0");
    install_from(&running, &source(), &mut &appimage[..], Mode::Silent, NOW).unwrap();
    let staging = staging_dirs(&root);
    assert_eq!(staging.len(), 1, "{staging:?}");
    let old = root
        .join("opt")
        .join(&staging[0])
        .join(format!("tree/opt/{NAME}"));
    assert_eq!(
        fs::read(old.join(NAME)).unwrap(),
        format!("{NAME} 1.2.3").into_bytes()
    );
    assert_eq!(mode_of(&old.join("chrome-sandbox")), 0o755);
    assert_eq!(
        mode_of(&root.join(format!("opt/{NAME}/chrome-sandbox"))),
        0o4755
    );
    // Its directories can be entered again, and the copy of the AppImage is gone.
    for dir in [root.join("opt").join(&staging[0]), old.clone()] {
        assert_eq!(mode_of(&dir), 0o755, "{}", dir.display());
    }
    assert!(!root.join("opt").join(&staging[0]).join("image").exists());
    // Once nothing runs from it, the next run removes it.
    let (appimage, _) = release_appimage("1.4.0");
    install(&root, &appimage, Mode::Silent).unwrap();
    assert_eq!(staging_dirs(&root), Vec::<String>::new());
}

/// Installs `appimage` over release 1.2.3 and returns why it was refused, after
/// checking that nothing of the installation changed and no staging is left.
fn refused_over_installed(appimage: &[u8]) -> String {
    let root = installed("1.2.3");
    let before = snapshot(&root);
    let err = install(&root, appimage, Mode::Notify).unwrap_err();
    assert_eq!(snapshot(&root), before, "{err}");
    assert_eq!(staging_dirs(&root), Vec::<String>::new(), "{err}");
    err
}

/// Installs `appimage` on an empty system and returns why it was refused, after
/// checking that nothing was installed.
fn refused_first(appimage: &[u8]) -> String {
    let root = scratch("refused");
    let err = install(&root, appimage, Mode::Silent).unwrap_err();
    let left: Vec<String> = snapshot(&root).into_keys().filter(|p| p != "opt").collect();
    assert_eq!(left, Vec::<String>::new(), "{err}");
    assert_eq!(staging_dirs(&root), Vec::<String>::new(), "{err}");
    err
}

#[test]
fn an_appimage_changed_after_it_was_signed_is_refused_before_it_is_unpacked() {
    let (appimage, image) = release_appimage("1.3.0");
    // Every part of the image is covered: the runtime, the file system, its end.
    for at in [0, 300, image.len() / 2, image.len() - 1] {
        let mut changed = appimage.clone();
        changed[at] ^= 0x40;
        let err = refused_over_installed(&changed);
        assert!(
            err.contains("changed after it was signed") || err.contains("not an AppImage"),
            "{at}: {err}"
        );
        refused_first(&changed);
    }
    // Bytes added before the trailer change the image too.
    let m = manifest(
        1,
        NOW - 3600,
        delegation(1, NOW + 300 * 86_400),
        &[("1.3.0", &image)],
    );
    let mut longer = image.clone();
    longer.extend_from_slice(b"extra");
    let err = refused_first(&embed(&longer, &m, &release_key()));
    assert!(err.contains("changed after it was signed"), "{err}");
}

#[test]
fn an_appimage_without_a_valid_signature_is_refused() {
    let (_, image) = release_appimage("1.3.0");
    let m = manifest(
        1,
        NOW - 3600,
        delegation(1, NOW + 300 * 86_400),
        &[("1.3.0", &image)],
    );
    // Not signed at all.
    let err = refused_first(&image);
    assert!(err.contains("carries no signed release manifest"), "{err}");
    // Signed by another key than the delegated one: the root key itself, a stranger.
    for key in [root_key(), SigningKey::from_seed(&[0x33; 32])] {
        let err = refused_over_installed(&embed(&image, &m, &key));
        assert!(
            err.contains("refusing the AppImage's release manifest"),
            "{err}"
        );
        refused_first(&embed(&image, &m, &key));
    }
    // A delegation signed by another root key.
    let stranger = SigningKey::from_seed(&[0x44; 32]);
    let forged = Delegation::sign(&stranger, release_key().public_key(), 9, NOW + 86_400);
    let m = manifest(1, NOW - 3600, forged, &[("1.3.0", &image)]);
    let err = refused_first(&embed(&image, &m, &release_key()));
    assert!(
        err.contains("refusing the AppImage's release manifest"),
        "{err}"
    );
}

use package::releases::{Arch, Delegation};

#[test]
fn an_appimage_whose_release_key_is_expired_replaced_or_overlong_is_refused() {
    let (_, image) = release_appimage("1.3.0");
    let cases = [
        (delegation(1, NOW), "no longer delegated"),
        (delegation(1, NOW - 86_400), "no longer delegated"),
        (
            delegation(1, NOW + 401 * 86_400),
            "delegated for more than 400 days",
        ),
    ];
    for (d, want) in cases {
        let m = manifest(1, NOW - 3600, d, &[("1.3.0", &image)]);
        let err = refused_over_installed(&embed(&image, &m, &release_key()));
        assert!(err.contains(want), "{err}");
    }
    // The installation saw delegation 3; an AppImage under delegation 2 is refused.
    let root = scratch("replaced");
    let (_, first) = release_appimage("1.2.3");
    let m = manifest(
        1,
        NOW - 3600,
        delegation(3, NOW + 86_400),
        &[("1.2.3", &first)],
    );
    install(&root, &embed(&first, &m, &release_key()), Mode::Silent).unwrap();
    assert_eq!(state(&root).delegation, 3);
    let before = snapshot(&root);
    let m = manifest(
        1,
        NOW - 3600,
        delegation(2, NOW + 86_400),
        &[("1.3.0", &image)],
    );
    let err = install(&root, &embed(&image, &m, &release_key()), Mode::Silent).unwrap_err();
    assert!(err.contains("was replaced"), "{err}");
    assert_eq!(snapshot(&root), before);
}

#[test]
fn an_appimage_that_is_not_newer_than_the_installed_release_is_refused() {
    for version in ["1.2.3", "1.2.2", "0.9.0"] {
        let err = refused_over_installed(&release_appimage(version).0);
        assert!(
            err.contains("only a newer release is installed"),
            "{version}: {err}"
        );
    }
}

#[test]
fn an_appimage_for_another_architecture_is_refused() {
    let (_, image) = release_appimage("1.3.0");
    let mut m = manifest(
        1,
        NOW - 3600,
        delegation(1, NOW + 86_400),
        &[("1.3.0", &image)],
    );
    m.arch = if m.arch == Arch::X86_64 {
        Arch::Aarch64
    } else {
        Arch::X86_64
    };
    let err = refused_first(&embed(&image, &m, &release_key()));
    assert!(err.contains("this system is"), "{err}");
}

#[test]
fn a_tree_of_another_version_than_its_manifest_names_is_refused() {
    // The image holds release 1.2.4's tree, signed as 1.3.0.
    let image = image(&tree("1.2.4"));
    let m = manifest(
        1,
        NOW - 3600,
        delegation(1, NOW + 86_400),
        &[("1.3.0", &image)],
    );
    let err = refused_over_installed(&embed(&image, &m, &release_key()));
    assert!(err.contains("lists it as 1.3.0"), "{err}");
}

#[test]
fn an_installation_the_updater_did_not_make_is_never_touched() {
    let root = scratch("package-owned");
    let opt = root.join(format!("opt/{NAME}"));
    fs::create_dir_all(&opt).unwrap();
    fs::write(opt.join(NAME), b"a package's browser").unwrap();
    let before = snapshot(&root);
    let err = install(&root, &release_appimage("1.3.0").0, Mode::Silent).unwrap_err();
    assert!(err.contains("not installed by this updater"), "{err}");
    assert_eq!(snapshot(&root), before);
    assert_eq!(staging_dirs(&root), Vec::<String>::new());
    let net = FakeNet::default();
    let err = update(&host(&root), &source(), &net, NOW, false).unwrap_err();
    assert!(err.contains("a package manager updates it"), "{err}");
    assert!(net.asked.borrow().is_empty());
    assert!(set_mode(&host(&root), Mode::Ask).is_err());
    assert_eq!(snapshot(&root), before);
}

// ------------------------------------------------------------------ the network

/// A manifest with `serial` listing release `version` (newest) and 1.2.3, served with
/// the new release's AppImage.
fn net_with(serial: u64, generated: i64, version: &str) -> (FakeNet, Vec<u8>) {
    let (appimage, image) = release_appimage(version);
    let (_, old) = release_appimage("1.2.3");
    let m = manifest(
        serial,
        generated,
        delegation(1, NOW + 300 * 86_400),
        &[(version, &image), ("1.2.3", &old)],
    );
    let file = format!("{NAME}-{version}-x86_64.AppImage");
    (
        FakeNet::serving(&m, &release_key(), &[(&file, &appimage)]),
        appimage,
    )
}

#[test]
fn an_update_installs_the_newest_release_from_the_network() {
    let root = installed("1.2.3");
    let (net, _) = net_with(5, NOW - 3600, "1.3.0");
    let (outcome, _) = update(&host(&root), &source(), &net, NOW, true).unwrap();
    assert_eq!(
        outcome,
        Outcome::Installed {
            version: "1.3.0".into(),
            from: Some("1.2.3".into())
        }
    );
    assert_eq!(tree_version(&root), "1.3.0");
    let state = state(&root);
    assert_eq!(state.version, "1.3.0");
    assert_eq!(state.seen.map(|s| s.serial), Some(5));
    assert_eq!(state.newest.as_deref(), Some("1.3.0"));
    assert_eq!(state.checked, Some(NOW));
    assert_eq!(state.error, None);
    // The mode the user chose stays.
    assert_eq!(install::read_mode(&host(&root).layout), Ok(Mode::Silent));
    assert_eq!(staging_dirs(&root), Vec::<String>::new());
    // Asked again, the same manifest finds nothing newer.
    let (outcome, _) = update(&host(&root), &source(), &net, NOW + 60, false).unwrap();
    assert_eq!(
        outcome,
        Outcome::UpToDate {
            version: "1.3.0".into()
        }
    );
}

#[test]
fn the_timer_installs_nothing_and_asks_nothing_unless_the_mode_is_silent() {
    for mode in [Mode::Ask, Mode::Notify] {
        let root = installed("1.2.3");
        set_mode(&host(&root), mode).unwrap();
        let before = snapshot(&root);
        let (net, _) = net_with(5, NOW - 3600, "1.3.0");
        let (outcome, _) = update(&host(&root), &source(), &net, NOW, true).unwrap();
        assert_eq!(outcome, Outcome::NotSilent { mode });
        assert!(net.asked.borrow().is_empty());
        assert_eq!(snapshot(&root), before);
        // The user's own request installs in every mode.
        let (outcome, _) = update(&host(&root), &source(), &net, NOW, false).unwrap();
        assert!(matches!(outcome, Outcome::Installed { .. }), "{outcome:?}");
    }
}

/// Runs an update over release 1.2.3 with `net` and returns why it was refused, after
/// checking that the installation did not change and the state records the error.
fn update_refused(root: &Path, net: &FakeNet, now: i64) -> String {
    let before = installation(root);
    let version = state(root).version;
    let err = update(&host(root), &source(), net, now, false).unwrap_err();
    assert_eq!(installation(root), before, "{err}");
    assert_eq!(staging_dirs(root), Vec::<String>::new(), "{err}");
    let after = state(root);
    assert_eq!(after.version, version);
    assert_eq!(after.error.as_deref(), Some(err.as_str()));
    assert_eq!(after.checked, Some(now));
    err
}

#[test]
fn a_tampered_or_cut_release_file_is_refused() {
    let root = installed("1.2.3");
    let (mut net, appimage) = net_with(5, NOW - 3600, "1.3.0");
    let url = source().file_url(
        &version("1.3.0").unwrap(),
        &format!("{NAME}-1.3.0-x86_64.AppImage"),
    );
    let mut changed = appimage.clone();
    changed[1000] ^= 1;
    net.files.insert(url.clone(), changed);
    let err = update_refused(&root, &net, NOW);
    assert!(err.contains("does not match the SHA-256"), "{err}");
    net.files
        .insert(url.clone(), appimage[..appimage.len() / 2].to_vec());
    let err = update_refused(&root, &net, NOW);
    assert!(err.contains("bytes, not the"), "{err}");
    // A file longer than its size and a trailer together is cut off and refused.
    let mut longer = appimage.clone();
    longer.extend(vec![0u8; MAX_EMBEDDED_TRAILER + 1]);
    net.files.insert(url, longer);
    let err = update_refused(&root, &net, NOW);
    assert!(err.contains("larger than"), "{err}");
}

#[test]
fn a_manifest_with_a_wrong_signature_is_refused() {
    let root = installed("1.2.3");
    let (mut net, _) = net_with(5, NOW - 3600, "1.3.0");
    let sig = format!("{}.sig", source().url);
    for key in [root_key(), SigningKey::from_seed(&[0x55; 32])] {
        let signature = releases::sign(&net.files[&source().url], &key);
        net.files.insert(sig.clone(), signature.to_vec());
        let err = update_refused(&root, &net, NOW);
        assert!(err.contains("refusing the release manifest"), "{err}");
    }
    // A manifest changed after it was signed.
    let (mut net, _) = net_with(5, NOW - 3600, "1.3.0");
    let mut bytes = net.files[&source().url].clone();
    let at = bytes.len() - 3;
    bytes[at] = b' ';
    net.files.insert(source().url, bytes);
    let err = update_refused(&root, &net, NOW);
    assert!(err.contains("refusing the release manifest"), "{err}");
}

#[test]
fn an_expired_manifest_is_refused() {
    let root = installed("1.2.3");
    // Generated eight days ago, it expired a day ago (manifests here last seven).
    let (net, _) = net_with(5, NOW - 8 * 86_400, "1.3.0");
    let err = update_refused(&root, &net, NOW);
    assert!(err.contains("expired"), "{err}");
}

#[test]
fn a_manifest_of_another_channel_is_refused() {
    let root = installed("1.2.3");
    let (_, image) = release_appimage("1.3.0");
    for (channel, name) in [
        (releases::Channel::Beta, "beta"),
        (releases::Channel::Nightly, "nightly"),
    ] {
        let mut m = manifest(
            5,
            NOW - 3600,
            delegation(1, NOW + 300 * 86_400),
            &[("1.3.0", &image)],
        );
        m.channel = channel;
        let net = FakeNet::serving(&m, &release_key(), &[]);
        let err = update_refused(&root, &net, NOW);
        assert!(
            err.contains(&format!(
                "the manifest is for the {name} channel, and this copy follows stable"
            )),
            "{err}"
        );
        // Nothing was fetched past the manifest and its signature.
        assert_eq!(net.asked.borrow().len(), 2, "{:?}", net.asked.borrow());
    }
    // The same manifest for the channel this updater follows installs.
    let (net, _) = net_with(5, NOW - 3600, "1.3.0");
    let (outcome, _) = update(&host(&root), &source(), &net, NOW, false).unwrap();
    assert!(matches!(outcome, Outcome::Installed { .. }), "{outcome:?}");
}

#[test]
fn a_manifest_older_than_the_last_one_accepted_is_refused() {
    let root = installed("1.2.3");
    // Serial 5 lists nothing newer, and is accepted.
    let (_, old) = release_appimage("1.2.3");
    let m = manifest(
        5,
        NOW - 3600,
        delegation(1, NOW + 300 * 86_400),
        &[("1.2.3", &old)],
    );
    let net = FakeNet::serving(&m, &release_key(), &[]);
    update(&host(&root), &source(), &net, NOW, false).unwrap();
    assert_eq!(state(&root).seen.map(|s| s.serial), Some(5));
    // Serial 4 lists a newer release, and is refused.
    let (net, _) = net_with(4, NOW - 1800, "1.3.0");
    let err = update_refused(&root, &net, NOW);
    assert!(err.contains("older than serial 5"), "{err}");
}

#[test]
fn a_manifest_under_a_release_key_older_than_an_installed_appimages_is_refused() {
    // The AppImage installed was signed under delegation 3; no manifest was fetched
    // yet, and the first one, under delegation 2, is refused.
    let root = scratch("delegation-floor");
    let (_, first) = release_appimage("1.2.3");
    let m = manifest(
        1,
        NOW - 3600,
        delegation(3, NOW + 86_400),
        &[("1.2.3", &first)],
    );
    install(&root, &embed(&first, &m, &release_key()), Mode::Silent).unwrap();
    let (net, _) = net_with(5, NOW - 3600, "1.3.0");
    let err = update_refused(&root, &net, NOW);
    assert!(err.contains("that key was replaced"), "{err}");
}

#[test]
fn a_manifest_whose_newest_release_is_older_installs_nothing() {
    let root = installed("1.3.0");
    let before = installation(&root);
    let (net, _) = net_with(5, NOW - 3600, "1.2.9");
    let (outcome, _) = update(&host(&root), &source(), &net, NOW, false).unwrap();
    assert_eq!(
        outcome,
        Outcome::UpToDate {
            version: "1.3.0".into()
        }
    );
    assert_eq!(installation(&root), before);
    // Only the manifest and its signature were fetched.
    assert_eq!(net.asked.borrow().len(), 2);
}

#[test]
fn the_update_mode_changes_only_on_the_updaters_installation() {
    let root = installed("1.2.3");
    for mode in Mode::ALL {
        set_mode(&host(&root), mode).unwrap();
        assert_eq!(install::read_mode(&host(&root).layout), Ok(mode));
    }
    let empty = scratch("no-install");
    assert!(set_mode(&host(&empty), Mode::Ask).is_err());
    assert!(!host(&empty).layout.config().exists());
}

#[test]
fn testutil_images_are_what_the_manifest_lists() {
    // The helpers above rely on this: the embedded manifest names the image's hash.
    let (appimage, image) = release_appimage("1.2.3");
    assert!(appimage.starts_with(&image));
    assert_eq!(testutil::source().arch.name(), std::env::consts::ARCH);
}
