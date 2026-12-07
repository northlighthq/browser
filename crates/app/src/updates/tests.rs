use super::*;
use package::index::parse_time;
use package::key::SigningKey;
use package::releases::{Artifact, Channel, Delegation, Kind, Release};
use std::cell::RefCell;
use std::path::PathBuf;

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("updates-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// The root key compiled in.
fn root() -> SigningKey {
    SigningKey::from_seed(&[2; 32])
}

/// The release key the root delegates to.
fn key() -> SigningKey {
    SigningKey::from_seed(&[3; 32])
}

fn time(text: &str) -> i64 {
    parse_time(text).unwrap()
}

fn delegation(to: &SigningKey, serial: u64) -> Delegation {
    Delegation::sign(
        &root(),
        to.public_key(),
        serial,
        time("2027-06-01T00:00:00Z"),
    )
}

fn version(text: &str) -> Version {
    Version::parse(text).unwrap()
}

fn release(v: &str, minimum: &str) -> Release {
    Release {
        version: version(v),
        date: "2026-12-05".to_string(),
        notes: format!("https://example.org/releases/{v}"),
        minimum: version(minimum),
        artifacts: vec![Artifact {
            kind: Kind::Deb,
            file: format!("browser_{v}_amd64.deb"),
            size: 1000,
            sha256: [4; 32],
        }],
    }
}

fn manifest(serial: u64, releases: Vec<Release>) -> Manifest {
    Manifest {
        serial,
        generated: time("2026-11-28T00:00:00Z"),
        expires: time("2026-12-05T00:00:00Z"),
        channel: Channel::Stable,
        arch: Arch::X86_64,
        delegation: delegation(&key(), 1),
        releases,
    }
}

const NOW: i64 = 1_796_000_000; // 2026-11-29, before the manifests' expiry

fn source(url: &str) -> Source {
    Source {
        url: url.to_string(),
        root: root().public_key(),
        arch: Arch::X86_64,
        channel: Channel::Stable,
        https_only: true,
        first_delay: FIRST_DELAY,
        period: PERIOD,
        jitter: JITTER,
        stale_after: STALE_AFTER,
        kind: None,
    }
}

/// A fake host serving `files` by URL, recording what was asked.
struct Host {
    files: RefCell<Vec<(String, Vec<u8>)>>,
    asked: RefCell<Vec<String>>,
}

impl Host {
    fn serving(m: &Manifest, signer: &SigningKey) -> Host {
        let host = Host {
            files: RefCell::new(Vec::new()),
            asked: RefCell::new(Vec::new()),
        };
        host.serve(m, signer);
        host
    }

    fn serve(&self, m: &Manifest, signer: &SigningKey) {
        let bytes = m.to_json();
        let signature = package::releases::sign(&bytes, signer).to_vec();
        *self.files.borrow_mut() = vec![
            ("https://releases.test/releases.json".to_string(), bytes),
            (
                "https://releases.test/releases.json.sig".to_string(),
                signature,
            ),
        ];
    }

    fn fetch(&self, url: &str) -> Result<Vec<u8>, String> {
        self.asked.borrow_mut().push(url.to_string());
        self.files
            .borrow()
            .iter()
            .find(|(u, _)| u == url)
            .map(|(_, b)| b.clone())
            .ok_or_else(|| format!("{url}: 404"))
    }
}

const URL: &str = "https://releases.test/releases.json";

#[test]
fn install_kind_follows_where_the_executable_is() {
    let kind = |exe: &str| install_kind(Path::new(exe), None, None);
    assert_eq!(kind("/opt/nyzuri-browser/browser"), InstallKind::System);
    assert_eq!(kind("/opt/nyzuri-browser/sub/browser"), InstallKind::Other);
    assert_eq!(kind("/opt/other-browser/browser"), InstallKind::Other);
    assert_eq!(
        kind("/home/a/src/browser/target/debug/browser"),
        InstallKind::Developer
    );
    assert_eq!(
        kind("/home/a/src/browser/target/release/browser"),
        InstallKind::Developer
    );
    assert_eq!(
        kind("/home/a/src/browser/target/x86_64-unknown-linux-gnu/release/browser"),
        InstallKind::Developer
    );
    assert_eq!(kind("/home/a/target/browser"), InstallKind::Other);
    assert_eq!(
        kind("/home/a/Downloads/nyzuri-browser/browser"),
        InstallKind::Other
    );
    assert_eq!(kind("/usr/bin/browser"), InstallKind::Other);
    assert_eq!(kind("browser"), InstallKind::Other);
}

#[test]
fn an_appimage_is_recognized_only_with_both_variables_and_the_executable_inside() {
    let exe = Path::new("/tmp/.mount_browsAbC/usr/bin/browser");
    let image = Some(OsStr::new("/home/a/Browser-1.0.0-x86_64.AppImage"));
    let dir = Some(OsStr::new("/tmp/.mount_browsAbC"));
    assert_eq!(install_kind(exe, image, dir), InstallKind::AppImage);
    assert_eq!(install_kind(exe, None, dir), InstallKind::Other);
    assert_eq!(install_kind(exe, image, None), InstallKind::Other);
    assert_eq!(
        install_kind(exe, Some(OsStr::new("")), dir),
        InstallKind::Other
    );
    assert_eq!(
        install_kind(exe, image, Some(OsStr::new("relative"))),
        InstallKind::Other
    );
    // `APPIMAGE` left in the environment of a system install does not make it one.
    assert_eq!(
        install_kind(Path::new("/opt/nyzuri-browser/browser"), image, dir),
        InstallKind::System
    );
    // A directory whose name only starts like `APPDIR` is not inside it.
    assert_eq!(
        install_kind(Path::new("/tmp/.mount_browsAbCd/browser"), image, dir),
        InstallKind::Other
    );
}

#[test]
fn every_kind_but_a_developer_build_says_how_to_update() {
    for kind in [
        InstallKind::System,
        InstallKind::AppImage,
        InstallKind::Other,
    ] {
        assert!(kind.how_to_update().is_some(), "{kind:?}");
    }
    assert!(
        InstallKind::System
            .how_to_update()
            .unwrap()
            .contains("system's updater")
    );
    assert!(
        InstallKind::AppImage
            .how_to_update()
            .unwrap()
            .contains("new AppImage")
    );
    assert_eq!(InstallKind::Developer.how_to_update(), None);
}

#[test]
fn the_check_is_off_until_both_key_and_url_are_configured() {
    // This build: a source, and requests, only once both are compiled in.
    assert_eq!(
        Source::configured().unwrap().is_some(),
        RELEASE_ROOT_KEY.is_some() && RELEASE_MANIFEST_URL.is_some()
    );
    let hex = root().public_key().to_hex();
    assert!(Source::from_config(None, None).unwrap().is_none());
    assert!(Source::from_config(Some(&hex), None).is_err());
    assert!(Source::from_config(None, Some(URL)).is_err());
    assert!(Source::from_config(Some("00"), Some(URL)).is_err());
    assert!(Source::from_config(Some(&hex), Some("http://releases.test/r.json")).is_err());
    let source = Source::from_config(Some(&hex), Some(URL)).unwrap().unwrap();
    assert!(source.https_only);
    assert_eq!(source.period, PERIOD);
    assert_eq!(source.stale_after, STALE_AFTER);
    assert_eq!(source.kind, None);
    assert_eq!(source.root, root().public_key());
    assert_eq!(source.arch.name(), std::env::consts::ARCH);
}

#[test]
fn each_channel_has_a_manifest_address_of_its_own_and_this_build_uses_its_channels() {
    // Written by hand from the release host's layout (ADR 0068, ADR 0077).
    for (channel, url) in [
        (
            Channel::Stable,
            "https://updates.uqlock.com/stable/x86_64/manifest.json",
        ),
        (
            Channel::Beta,
            "https://updates.uqlock.com/beta/x86_64/manifest.json",
        ),
        (
            Channel::Nightly,
            "https://updates.uqlock.com/nightly/x86_64/manifest.json",
        ),
    ] {
        // The compiled-in address is the one of the channel this build follows.
        if channel.name() == CHANNEL_NAME {
            assert_eq!(RELEASE_MANIFEST_URL, Some(url));
        } else {
            assert_ne!(RELEASE_MANIFEST_URL, Some(url));
        }
    }
    let channel = channel().unwrap();
    assert_eq!(channel.name(), CHANNEL_NAME);
    let hex = root().public_key().to_hex();
    assert_eq!(
        Source::from_config(Some(&hex), Some(URL))
            .unwrap()
            .unwrap()
            .channel,
        channel
    );
}

#[test]
fn the_test_source_needs_every_part() {
    let hex = root().public_key().to_hex();
    let source = Source::test(&format!(
        "http://127.0.0.1:9/r.json|{hex}|2000|40000|system"
    ))
    .unwrap();
    assert!(!source.https_only);
    assert_eq!(source.root, root().public_key());
    assert_eq!(source.period, Duration::from_millis(2000));
    assert_eq!(source.first_delay, Duration::from_millis(2000));
    assert_eq!(source.jitter, Duration::ZERO);
    assert_eq!(source.stale_after, Duration::from_millis(40000));
    assert_eq!(source.kind, Some(InstallKind::System));
    for bad in [
        format!("http://127.0.0.1:9/r.json|{hex}|2000|system"),
        format!("ftp://127.0.0.1/r.json|{hex}|2000|40000|system"),
        "http://127.0.0.1:9/r.json|00|2000|40000|system".to_string(),
        format!("http://127.0.0.1:9/r.json|{hex}|50|40000|system"),
        format!("http://127.0.0.1:9/r.json|{hex}|soon|40000|system"),
        format!("http://127.0.0.1:9/r.json|{hex}|2000|0|system"),
        format!("http://127.0.0.1:9/r.json|{hex}|2000|40000|System"),
        format!("http://127.0.0.1:9/r.json|{hex}|2000|40000|system|extra"),
    ] {
        assert!(Source::test(&bad).is_err(), "{bad}");
    }
}

#[test]
fn the_settings_name_the_manifest_host() {
    assert_eq!(
        host_of("https://releases.example.org/stable/releases.json"),
        "releases.example.org"
    );
    assert_eq!(host_of("http://127.0.0.1:8080/r.json"), "127.0.0.1:8080");
    assert_eq!(host_of("https://example.org"), "example.org");
}

#[test]
fn this_copy_has_a_version_the_manifest_can_be_compared_with() {
    assert_eq!(running_version().unwrap().to_string(), VERSION);
}

#[test]
fn the_first_check_waits_for_the_delay_and_a_day_since_the_last() {
    let s = source(URL);
    let day = PERIOD.as_secs() as i64;
    // Never checked: the first delay, plus jitter below an hour.
    assert_eq!(first_delay(NOW, None, &s, 0), FIRST_DELAY);
    assert_eq!(
        first_delay(NOW, None, &s, 3_600_000 + 1234),
        FIRST_DELAY + Duration::from_millis(1234)
    );
    // Checked two days ago: due, so the first delay.
    assert_eq!(first_delay(NOW, Some(NOW - 2 * day), &s, 0), FIRST_DELAY);
    // Checked an hour ago: 23 hours from now.
    assert_eq!(
        first_delay(NOW, Some(NOW - 3600), &s, 0),
        Duration::from_secs(23 * 3600)
    );
    // Checked in the future (clock set back): a day at most.
    assert_eq!(first_delay(NOW, Some(NOW + 5 * day), &s, 0), PERIOD);
    assert_eq!(next_delay(&s, 7), PERIOD + Duration::from_millis(7));
    let mut test = s.clone();
    test.jitter = Duration::ZERO;
    assert_eq!(next_delay(&test, 12345), PERIOD);
}

#[test]
fn a_newer_release_is_shown_once_and_a_required_one_every_time() {
    let m = manifest(
        1,
        vec![release("1.3.0", "1.2.0"), release("1.2.0", "1.0.0")],
    );
    let shown = |running: &str, kind: InstallKind, announced: Option<&str>| {
        notice(&m, &version(running), kind, announced)
    };
    let newer = shown("1.2.5", InstallKind::System, None).unwrap();
    assert_eq!(newer.version, "1.3.0");
    assert_eq!(newer.notes, "https://example.org/releases/1.3.0");
    assert!(!newer.required);
    assert_eq!(Some(newer.how), InstallKind::System.how_to_update());
    // Told once.
    assert_eq!(shown("1.2.5", InstallKind::System, Some("1.3.0")), None);
    // Told again about a release newer than the one told.
    assert!(shown("1.2.5", InstallKind::System, Some("1.2.9")).is_some());
    // Below a minimum: every time, however often told.
    let required = shown("1.1.0", InstallKind::AppImage, Some("1.3.0")).unwrap();
    assert!(required.required);
    assert_eq!(Some(required.how), InstallKind::AppImage.how_to_update());
    // Up to date, newer, or a developer build: nothing.
    assert_eq!(shown("1.3.0", InstallKind::System, None), None);
    assert_eq!(shown("1.4.0-rc.1", InstallKind::System, None), None);
    assert_eq!(shown("1.1.0", InstallKind::Developer, None), None);
}

#[test]
fn a_valid_manifest_is_stored_and_read_back() {
    let dir = temp_dir("valid");
    let m = manifest(5, vec![release("1.3.0", "1.0.0")]);
    let host = Host::serving(&m, &key());
    let (checked, seen) = check(&dir, &source(URL), None, NOW, &|u| host.fetch(u)).unwrap();
    assert_eq!(checked, m);
    assert_eq!((seen.serial, seen.delegation), (5, 1));
    assert_eq!(
        *host.asked.borrow(),
        [URL.to_string(), format!("{URL}.sig")]
    );
    let stored = read_stored(&dir, &root().public_key()).unwrap().unwrap();
    assert_eq!(stored, (m, seen));
    // A stored manifest changed by another program is refused when read.
    let path = dir.join("updates/releases.json");
    let text = std::fs::read_to_string(&path)
        .unwrap()
        .replace("1.3.0", "9.3.0");
    std::fs::write(&path, text).unwrap();
    let error = read_stored(&dir, &root().public_key()).unwrap_err();
    assert!(
        error.contains("ignoring the stored release manifest"),
        "{error}"
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn only_a_current_stored_manifest_of_this_channel_is_shown_before_the_first_check() {
    let m = manifest(5, vec![release("1.3.0", "1.0.0")]);
    let seen = Seen::of(&m, [7; 32]);
    let stored = Some((m.clone(), seen));
    assert_eq!(current_stored(stored.clone(), Channel::Stable, NOW), stored);
    // Expired, or another channel's: a profile last used by a beta copy.
    assert_eq!(
        current_stored(stored.clone(), Channel::Stable, m.expires),
        None
    );
    for channel in [Channel::Beta, Channel::Nightly] {
        assert_eq!(current_stored(stored.clone(), channel, NOW), None);
    }
    assert_eq!(current_stored(None, Channel::Stable, NOW), None);
}

#[test]
fn bad_signatures_expired_and_older_manifests_are_refused_and_not_stored() {
    let dir = temp_dir("refused");
    let s = source(URL);
    let first = manifest(5, vec![release("1.3.0", "1.0.0")]);
    let host = Host::serving(&first, &key());
    let (_, last) = check(&dir, &s, None, NOW, &|u| host.fetch(u)).unwrap();
    let stored = || std::fs::read(dir.join("updates/releases.json")).unwrap();
    let before = stored();

    // Signed by a key the root did not delegate to, or by the root key itself.
    let newer = manifest(6, vec![release("1.4.0", "1.0.0")]);
    for signer in [SigningKey::from_seed(&[9; 32]), root()] {
        host.serve(&newer, &signer);
        let error = check(&dir, &s, Some(&last), NOW, &|u| host.fetch(u)).unwrap_err();
        assert!(error.contains("signature does not verify"), "{error}");
    }
    // Delegated by another root.
    let stranger = SigningKey::from_seed(&[8; 32]);
    let foreign = Manifest {
        delegation: Delegation::sign(&stranger, key().public_key(), 1, newer.delegation.expires),
        ..newer.clone()
    };
    host.serve(&foreign, &key());
    let error = check(&dir, &s, Some(&last), NOW, &|u| host.fetch(u)).unwrap_err();
    assert!(error.contains("not signed by the root key"), "{error}");
    // For another architecture.
    let other_arch = Manifest {
        arch: Arch::Aarch64,
        ..newer.clone()
    };
    host.serve(&other_arch, &key());
    let error = check(&dir, &s, Some(&last), NOW, &|u| host.fetch(u)).unwrap_err();
    assert!(error.contains("for aarch64"), "{error}");
    // Of another channel: every channel's manifest is signed by the same keys.
    for channel in [Channel::Beta, Channel::Nightly] {
        host.serve(
            &Manifest {
                channel,
                ..newer.clone()
            },
            &key(),
        );
        let error = check(&dir, &s, Some(&last), NOW, &|u| host.fetch(u)).unwrap_err();
        assert!(
            error.contains(&format!("for the {} channel", channel.name())),
            "{error}"
        );
    }
    // Expired.
    host.serve(&newer, &key());
    let error = check(&dir, &s, Some(&last), newer.expires, &|u| host.fetch(u)).unwrap_err();
    assert!(error.contains("expired"), "{error}");
    // A lower serial, even listing a newer release.
    let older = manifest(4, vec![release("1.5.0", "1.0.0")]);
    host.serve(&older, &key());
    let error = check(&dir, &s, Some(&last), NOW, &|u| host.fetch(u)).unwrap_err();
    assert!(error.contains("older than serial 5"), "{error}");
    // The same serial with other contents.
    let same = manifest(5, vec![release("1.5.0", "1.0.0")]);
    host.serve(&same, &key());
    let error = check(&dir, &s, Some(&last), NOW, &|u| host.fetch(u)).unwrap_err();
    assert!(error.contains("different contents"), "{error}");
    // Unreachable.
    host.files.borrow_mut().clear();
    assert!(check(&dir, &s, Some(&last), NOW, &|u| host.fetch(u)).is_err());
    assert_eq!(stored(), before, "a refused manifest was stored");

    // A higher serial is accepted, even one that withdraws the newest release.
    let withdrawn = manifest(7, vec![release("1.2.0", "1.0.0")]);
    host.serve(&withdrawn, &key());
    let (m, _) = check(&dir, &s, Some(&last), NOW, &|u| host.fetch(u)).unwrap();
    assert_eq!(m.newest().version, version("1.2.0"));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_new_delegation_revokes_the_old_release_key() {
    let dir = temp_dir("delegation");
    let s = source(URL);
    let (old, new) = (key(), SigningKey::from_seed(&[5; 32]));
    let replaced = Manifest {
        delegation: delegation(&new, 2),
        ..manifest(2, vec![release("1.3.0", "1.0.0")])
    };
    let host = Host::serving(&replaced, &new);
    let (m, last) = check(&dir, &s, None, NOW, &|u| host.fetch(u)).unwrap();
    assert_eq!(*m.key(), new.public_key());
    assert_eq!(last.delegation, 2);
    // From then on, a manifest the old key signs under its old delegation is refused,
    // whatever its serial.
    let by_old = manifest(9, vec![release("1.4.0", "1.0.0")]);
    host.serve(&by_old, &old);
    let error = check(&dir, &s, Some(&last), NOW, &|u| host.fetch(u)).unwrap_err();
    assert!(error.contains("that key was replaced"), "{error}");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn the_last_serial_holds_after_the_stored_manifest_expired() {
    let dir = temp_dir("floor");
    let s = source(URL);
    let first = manifest(5, vec![release("1.3.0", "1.0.0")]);
    let host = Host::serving(&first, &key());
    let (_, seen) = check(&dir, &s, None, NOW, &|u| host.fetch(u)).unwrap();
    let mut state = State::default();
    state.accepted(NOW, seen);
    write_state(&dir, &state).unwrap();
    // Weeks later the stored manifest expired; an older one, still current then, is
    // refused because the state keeps the serial.
    let later = first.expires + 86_400;
    let old = Manifest {
        generated: later - 86_400,
        expires: later + 86_400,
        ..manifest(4, vec![release("1.5.0", "1.0.0")])
    };
    host.serve(&old, &key());
    let floor = read_state(&dir).unwrap().seen;
    let error = check(&dir, &s, floor.as_ref(), later, &|u| host.fetch(u)).unwrap_err();
    assert!(error.contains("older than serial 5"), "{error}");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn the_user_is_told_once_when_no_manifest_was_accepted_for_too_long() {
    let day = 86_400;
    let stale = STALE_AFTER;
    let seen = package::releases::Seen::of(&manifest(5, vec![release("1.3.0", "1.0.0")]), [1; 32]);
    let mut state = State::default();
    // Failing from the first check: the clock starts at the first failure.
    assert!(!state.failed(NOW, stale));
    assert_eq!(state.fresh, Some(NOW));
    assert!(!state.failed(NOW + 13 * day, stale));
    assert!(state.failed(NOW + 14 * day, stale));
    // Told once per stretch.
    assert!(!state.failed(NOW + 15 * day, stale));
    // An accepted manifest ends the stretch; the clock runs from it.
    state.accepted(NOW + 16 * day, seen);
    assert_eq!(
        (state.fresh, state.stale_told),
        (Some(NOW + 16 * day), false)
    );
    assert!(!state.failed(NOW + 29 * day, stale));
    assert!(state.failed(NOW + 30 * day, stale));
    // Turned off and on again: the time it was off does not count.
    state.restart_stale_clock();
    assert!(!state.failed(NOW + 60 * day, stale));
    assert!(!state.failed(NOW + 73 * day, stale));
    assert!(state.failed(NOW + 74 * day, stale));
    assert_eq!(state.checked, Some(NOW + 74 * day));
}

#[test]
fn the_state_is_kept_between_runs() {
    let dir = temp_dir("state");
    assert_eq!(read_state(&dir).unwrap(), State::default());
    let state = State {
        checked: Some(NOW),
        announced: Some("1.3.0".to_string()),
        seen: Some(package::releases::Seen {
            serial: 5,
            sha256: [7; 32],
            delegation: 2,
        }),
        fresh: Some(NOW - 10),
        stale_told: true,
    };
    write_state(&dir, &state).unwrap();
    assert_eq!(read_state(&dir).unwrap(), state);
    std::fs::write(dir.join("updates/state.json"), r#"{"checked":1,"extra":2}"#).unwrap();
    assert!(read_state(&dir).is_err());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn plain_http_is_refused_unless_the_source_allows_it() {
    let error = fetch("http://127.0.0.1:9/releases.json", true).unwrap_err();
    assert!(error.contains("not HTTPS"), "{error}");
}
