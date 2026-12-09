use super::*;
use vault::OsRandom;

struct TempDir(PathBuf);
impl TempDir {
    fn new(tag: &str) -> TempDir {
        let dir = std::env::temp_dir().join(format!(
            "backup-transfer-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        private_dir(&dir).unwrap();
        TempDir(dir)
    }
}
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

const MARKER: &str = "https://bookmarked-marker.test/page";
const PASSPHRASE: &str = "correct horse battery staple";

fn name(n: &str) -> EntryName {
    EntryName::parse(n).unwrap()
}

fn settings_text() -> String {
    format!(
        r#"{{"bookmarks":[{{"url":"{MARKER}","title":"Marked"}}],
            "workspaces":[{{"name":"Work","icon":"home","color":"blue"}}],
            "containers":[{{"id":3,"name":"Bank","color":"green","keyring":"0123456789abcdef0123456789abcdef"}}]}}"#
    )
}

/// A profile with settings, a keyring, a sealed store and Chromium's own data.
fn profile(dir: &Path) -> Vec<u8> {
    fs::write(dir.join("settings.json"), settings_text()).unwrap();
    let mut random = OsRandom;
    let mut password = Password::new(Zeroizing::new("profile keyring".into()));
    let keyring = Keyring::create(&mut random, &mut password).unwrap();
    fs::create_dir_all(dir.join("vault")).unwrap();
    let keyring_bytes = keyring.to_bytes();
    fs::write(
        dir.join("vault").join(format!("{}.keyring", keyring.id())),
        &keyring_bytes,
    )
    .unwrap();
    fs::create_dir_all(dir.join("passwords").join("k.queue")).unwrap();
    fs::write(
        dir.join("passwords").join("k.default.logins"),
        b"sealed logins",
    )
    .unwrap();
    fs::write(
        dir.join("passwords").join("k.queue").join("0001.item"),
        b"item",
    )
    .unwrap();
    fs::write(dir.join("passwords").join("k.default.logins.tmp"), b"half").unwrap();
    fs::create_dir_all(dir.join("Default")).unwrap();
    fs::write(dir.join("Default").join("Cookies"), b"chromium").unwrap();
    fs::create_dir_all(dir.join("container-3")).unwrap();
    fs::write(
        dir.join("container-3").join("Cookies"),
        b"container cookies",
    )
    .unwrap();
    keyring_bytes
}

fn archive_of(files: Vec<(EntryName, Vec<u8>)>) -> Archive {
    Archive {
        created: 1_800_000_000,
        browser: BROWSER.into(),
        entries: files,
    }
}

#[test]
fn collect_takes_the_state_and_nothing_of_chromium() {
    let dir = TempDir::new("collect");
    profile(&dir.0);
    fs::create_dir_all(dir.0.join("plugins").join("org.example.a")).unwrap();
    fs::write(
        dir.0
            .join("plugins")
            .join("org.example.a")
            .join("config.json"),
        b"{",
    )
    .unwrap();
    fs::write(dir.0.join("vault").join("stray file"), b"x").unwrap();
    let (files, left_out) = collect(&dir.0).unwrap();
    let names: Vec<&str> = files.iter().map(|(n, _)| n.as_str()).collect();
    assert!(names.contains(&"settings.json"));
    assert!(names.contains(&"passwords/k.default.logins"));
    assert!(names.contains(&"passwords/k.queue/0001.item"));
    assert!(
        names
            .iter()
            .any(|n| n.starts_with("vault/") && n.ends_with(".keyring"))
    );
    assert!(!names.iter().any(|n| n.ends_with(".tmp")), "{names:?}");
    assert!(!names.iter().any(|n| n.contains("Cookies")), "{names:?}");
    // A file that would make the import refused is left out and said so.
    assert!(!names.contains(&"plugins/org.example.a/config.json"));
    assert_eq!(left_out.len(), 2, "{left_out:?}");
    assert!(left_out.iter().any(|l| l.contains("config.json")));
    assert!(left_out.iter().any(|l| l.contains("stray file")));
}

#[test]
fn a_backup_opens_with_its_passphrase_and_holds_nothing_in_plain_form() {
    let dir = TempDir::new("roundtrip");
    profile(&dir.0);
    let (files, _) = collect(&dir.0).unwrap();
    let archive = archive_of(files);
    let (file, code) = seal(
        &archive,
        Protection::Passphrase(Zeroizing::new(PASSPHRASE.into())),
        &mut OsRandom,
    )
    .unwrap();
    assert!(code.is_none());
    for needle in [MARKER.as_bytes(), b"sealed logins", b"Marked", b"Bank"] {
        assert!(
            !file.windows(needle.len()).any(|w| w == needle),
            "{} in plain form",
            String::from_utf8_lossy(needle)
        );
    }
    let opened = open(&file, PASSPHRASE).unwrap();
    assert_eq!(opened, archive);
    let summary = summary(&opened);
    assert_eq!(
        (
            summary.bookmarks,
            summary.workspaces,
            summary.containers,
            summary.protected_containers,
            summary.keyrings,
            summary.login_stores
        ),
        (1, 1, 1, 1, 1, 1)
    );
    assert_eq!(summary.created, "2027-01-15 08:00 UTC");
    // A wrong or empty passphrase opens nothing.
    assert_eq!(
        open(&file, "correct horse battery stapler"),
        Err(OpenError::Wrong)
    );
    assert_eq!(open(&file, ""), Err(OpenError::Wrong));
}

#[test]
fn a_recovery_code_backup_opens_with_the_code_as_typed_and_nothing_else() {
    let archive = archive_of(vec![(name("settings.json"), b"{}".to_vec())]);
    let (file, code) = seal(&archive, Protection::RecoveryCode, &mut OsRandom).unwrap();
    let code = code.unwrap();
    let keyring = Keyring::parse(format::parse_outer(&file).unwrap().keyring).unwrap();
    assert_eq!(
        keyring.slots().len(),
        1,
        "the passphrase it was created with is gone"
    );
    let typed = code.to_display().to_lowercase();
    assert_eq!(open(&file, &typed).unwrap(), archive);
    assert_eq!(
        open(&file, "0000-0000-0000-0000-0000-0000-0000"),
        Err(OpenError::Wrong)
    );
}

#[test]
fn short_passphrases_are_refused() {
    let archive = archive_of(Vec::new());
    let short = "x".repeat(MIN_PASSPHRASE_CHARS - 1);
    assert!(
        seal(
            &archive,
            Protection::Passphrase(Zeroizing::new(short)),
            &mut OsRandom
        )
        .is_err()
    );
}

fn sealed_backup() -> Vec<u8> {
    let archive = archive_of(vec![
        (name("settings.json"), settings_text().into_bytes()),
        (name("sealed/k.container-3.state"), vec![7; 64]),
    ]);
    seal(
        &archive,
        Protection::Passphrase(Zeroizing::new(PASSPHRASE.into())),
        &mut OsRandom,
    )
    .unwrap()
    .0
}

#[test]
fn every_truncation_and_extension_is_refused_before_any_key_derivation() {
    let file = sealed_backup();
    let started = std::time::Instant::now();
    for len in 0..file.len() {
        assert!(
            matches!(open(&file[..len], PASSPHRASE), Err(OpenError::Format(_))),
            "{len} bytes"
        );
    }
    let mut longer = file.clone();
    longer.push(0);
    assert!(matches!(
        open(&longer, PASSPHRASE),
        Err(OpenError::Format(_))
    ));
    // Thousands of refusals without Argon2id: each would take a noticeable time.
    assert!(started.elapsed() < std::time::Duration::from_secs(20));
}

#[test]
fn changed_bytes_never_open() {
    let file = sealed_backup();
    let outer = format::parse_outer(&file).unwrap();
    let keyring_start = format::HEADER_LEN;
    let sealed_start = keyring_start + outer.keyring.len() + 8;
    for at in [
        8,                  // version
        keyring_start + 20, // the keyring's id
        sealed_start - 1,   // the sealed part's length
        sealed_start + 40,  // the sealed archive
        file.len() - 1,     // its tag
    ] {
        let mut changed = file.clone();
        changed[at] ^= 0x01;
        assert!(
            open(&changed, PASSPHRASE).is_err(),
            "changed byte {at} opened"
        );
    }
}

#[test]
fn a_newer_format_is_named_as_such() {
    let mut file = sealed_backup();
    file[8..10].copy_from_slice(&2u16.to_le_bytes());
    assert_eq!(
        open(&file, PASSPHRASE),
        Err(OpenError::Format(FormatError::Version(2)))
    );
    assert_eq!(
        open(b"not a backup at all", PASSPHRASE),
        Err(OpenError::Format(FormatError::NotABackup))
    );
}

/// A backup file around `plain`, sealed as `seal` does, so tests can seal what `seal`
/// would never write.
fn sealed_raw(plain: &[u8], extra_slots: usize) -> Vec<u8> {
    let mut random = OsRandom;
    let mut password = Password::new(Zeroizing::new(PASSPHRASE.into()));
    let mut keyring = Keyring::create(&mut random, &mut password).unwrap();
    for i in 0..extra_slots {
        let mut other = Password::new(Zeroizing::new(format!("another passphrase {i}")));
        keyring.add_slot(&mut random, &mut other).unwrap();
    }
    let bytes = keyring.to_bytes();
    let header = format::header(bytes.len()).unwrap();
    let sealed = keyring
        .seal(&mut random, &format::seal_context(&header), plain)
        .unwrap();
    format::encode_outer(&header, &bytes, &sealed).unwrap()
}

#[test]
fn entry_names_that_leave_the_profile_are_refused_after_opening() {
    for hostile in ["../outside", "vault/../../x", "Default/Cookies", "/abs"] {
        let mut plain = b"NLBKLIST".to_vec();
        plain.extend_from_slice(&0u64.to_le_bytes());
        plain.push(0);
        plain.extend_from_slice(&1u32.to_le_bytes());
        plain.extend_from_slice(&(hostile.len() as u16).to_le_bytes());
        plain.extend_from_slice(hostile.as_bytes());
        plain.extend_from_slice(&1u64.to_le_bytes());
        plain.push(b'x');
        let file = sealed_raw(&plain, 0);
        assert!(
            matches!(
                open(&file, PASSPHRASE),
                Err(OpenError::Format(FormatError::Malformed(_)))
            ),
            "{hostile}"
        );
    }
}

#[test]
fn files_the_browser_would_not_read_are_refused_after_opening() {
    let archive = archive_of(vec![(
        name("settings.json"),
        br#"{"history":["x"]}"#.to_vec(),
    )]);
    let file = sealed_raw(&archive.encode().unwrap(), 0);
    assert!(matches!(
        open(&file, PASSPHRASE),
        Err(OpenError::Refused(_))
    ));
}

#[test]
fn a_keyring_that_is_not_a_backups_is_refused_before_deriving_keys() {
    let archive = archive_of(Vec::new());
    let file = sealed_raw(&archive.encode().unwrap(), 2);
    let started = std::time::Instant::now();
    assert!(matches!(open(&file, "anything"), Err(OpenError::Format(_))));
    assert!(started.elapsed() < std::time::Duration::from_millis(50));
}

#[cfg(unix)]
#[test]
fn a_file_larger_than_any_backup_is_refused_unread() {
    let dir = TempDir::new("big");
    let path = dir.0.join("big.backup");
    let f = fs::File::create(&path).unwrap();
    // Sparse: nothing is written or read.
    f.set_len(format::MAX_FILE + 1).unwrap();
    assert!(read_backup_file(&path).unwrap_err().contains("larger"));
    assert!(read_backup_file(&dir.0).is_err(), "a directory");
}

fn staged_archive() -> Archive {
    archive_of(vec![
        (name("settings.json"), settings_text().into_bytes()),
        (
            name("passwords/k.default.logins"),
            b"imported logins".to_vec(),
        ),
        (
            name("sealed/k.container-3.state"),
            b"imported state".to_vec(),
        ),
    ])
}

#[test]
fn a_staged_import_replaces_the_state_and_keeps_the_old_one() {
    let dir = TempDir::new("apply");
    let root = &dir.0;
    let old_keyring = profile(root);
    fs::write(root.join("site-permissions.json"), b"old permissions").unwrap();
    // Tabs sealed for the next start under the old keyrings, which the import replaces.
    fs::create_dir_all(root.join("session")).unwrap();
    fs::write(root.join("session").join("current"), b"old session").unwrap();
    stage(root, &staged_archive()).unwrap();
    assert!(staged(root));
    // Nothing changed until the next start applies it.
    assert!(
        fs::read_to_string(root.join("settings.json"))
            .unwrap()
            .contains(MARKER)
    );
    assert!(root.join("container-3").exists());
    let replaced = apply_staged(root, 1_900_000_000).unwrap().unwrap();
    assert_eq!(replaced, root.join(DIR).join(REPLACED).join("1900000000"));
    assert_eq!(
        fs::read(root.join("passwords").join("k.default.logins")).unwrap(),
        b"imported logins"
    );
    assert_eq!(
        fs::read(root.join("sealed").join("k.container-3.state")).unwrap(),
        b"imported state"
    );
    // What was there is kept, all of it, and the containers' Chromium data with it.
    assert!(!root.join("vault").exists());
    assert!(!root.join("site-permissions.json").exists());
    assert!(!root.join("container-3").exists());
    let kept_keyring = fs::read_dir(replaced.join("vault"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap();
    assert_eq!(fs::read(kept_keyring.path()).unwrap(), old_keyring);
    assert_eq!(
        fs::read(replaced.join("site-permissions.json")).unwrap(),
        b"old permissions"
    );
    assert!(replaced.join("container-3").join("Cookies").exists());
    assert!(!root.join("session").exists());
    assert_eq!(
        fs::read(replaced.join("session").join("current")).unwrap(),
        b"old session"
    );
    // Chromium's own profile stays.
    assert!(root.join("Default").join("Cookies").exists());
    assert!(!staged(root));
    assert_eq!(apply_staged(root, 1_900_000_001), Ok(None));
}

#[test]
fn an_interrupted_import_resumes_where_it_stopped() {
    let dir = TempDir::new("resume");
    let root = &dir.0;
    profile(root);
    stage(root, &staged_archive()).unwrap();
    // As if the last start stopped after moving the old settings aside.
    let stage = stage_dir(root);
    write_private(&stage.join(STAGE_TARGET), b"1900000000").unwrap();
    let replaced = root.join(DIR).join(REPLACED).join("1900000000");
    private_dir(&replaced).unwrap();
    fs::rename(root.join("settings.json"), replaced.join("settings.json")).unwrap();
    let applied = apply_staged(root, 1_900_000_500).unwrap().unwrap();
    assert_eq!(
        applied, replaced,
        "the same directory as the interrupted start"
    );
    assert!(
        fs::read_to_string(root.join("settings.json"))
            .unwrap()
            .contains(MARKER)
    );
    assert!(
        fs::read_to_string(replaced.join("settings.json"))
            .unwrap()
            .contains(MARKER)
    );
    assert_eq!(
        fs::read(root.join("passwords").join("k.default.logins")).unwrap(),
        b"imported logins"
    );
    assert!(!staged(root));
}

#[test]
fn a_stage_changed_on_disk_is_refused_and_nothing_else_changes() {
    let dir = TempDir::new("tampered-stage");
    let root = &dir.0;
    profile(root);
    stage(root, &staged_archive()).unwrap();
    fs::write(stage_dir(root).join(STAGE_FILES).join("settings.json"), "{").unwrap();
    let error = apply_staged(root, 1_900_000_000).unwrap_err();
    assert!(error.contains("not applied"), "{error}");
    assert!(
        fs::read_to_string(root.join("settings.json"))
            .unwrap()
            .contains(MARKER)
    );
    assert!(root.join("vault").exists() && root.join("container-3").exists());
    assert!(!staged(root));
    assert!(
        root.join(DIR)
            .join(format!("{REFUSED}-1900000000"))
            .exists()
    );
    // A file planted in the stage under a name outside the grammar is refused too.
    stage(root, &staged_archive()).unwrap();
    fs::write(
        stage_dir(root).join(STAGE_FILES).join("vault"),
        "not a directory",
    )
    .unwrap();
    assert!(apply_staged(root, 1_900_000_001).is_err());
}

#[test]
fn a_planted_stage_that_claims_to_be_resumed_is_checked_and_refused() {
    let dir = TempDir::new("planted-resume");
    let root = &dir.0;
    profile(root);
    // Another program writes a stage of its own, with the mark of an interrupted start
    // and a file the browser would not read.
    let stage = stage_dir(root);
    private_dir(&stage.join(STAGE_FILES)).unwrap();
    write_private(&stage.join(STAGE_FILES).join("settings.json"), b"{").unwrap();
    write_private(&stage.join(STAGE_TARGET), b"1900000000").unwrap();
    let error = apply_staged(root, 1_900_000_500).unwrap_err();
    assert!(error.contains("not applied"), "{error}");
    assert!(
        fs::read_to_string(root.join("settings.json"))
            .unwrap()
            .contains(MARKER)
    );
    assert!(root.join("vault").exists() && root.join("container-3").exists());
    assert!(!root.join(DIR).join(REPLACED).exists());
    assert!(!staged(root));
    assert!(
        root.join(DIR)
            .join(format!("{REFUSED}-1900000500"))
            .exists()
    );
}

#[cfg(unix)]
#[test]
fn a_planted_stage_with_a_link_in_place_of_a_file_is_refused() {
    let dir = TempDir::new("planted-link");
    let root = &dir.0;
    profile(root);
    let outside = root.join("elsewhere.json");
    fs::write(&outside, b"{}").unwrap();
    for resumed in [false, true] {
        let stage = stage_dir(root);
        private_dir(&stage.join(STAGE_FILES)).unwrap();
        std::os::unix::fs::symlink(&outside, stage.join(STAGE_FILES).join("settings.json"))
            .unwrap();
        if resumed {
            write_private(&stage.join(STAGE_TARGET), b"1900000000").unwrap();
        }
        let error = apply_staged(root, 1_900_000_500 + u64::from(resumed)).unwrap_err();
        assert!(error.contains("not applied"), "{error}");
        assert!(
            fs::symlink_metadata(root.join("settings.json"))
                .unwrap()
                .is_file(),
            "resumed: {resumed}"
        );
        assert!(!staged(root));
    }
}

#[test]
fn an_interrupted_import_whose_rest_was_changed_stops_and_says_where_the_old_files_are() {
    let dir = TempDir::new("resume-tampered");
    let root = &dir.0;
    profile(root);
    stage(root, &staged_archive()).unwrap();
    // The last start moved the old settings aside and the new ones in, then stopped;
    // another program changed what still waits in the stage.
    let stage = stage_dir(root);
    write_private(&stage.join(STAGE_TARGET), b"1900000000").unwrap();
    let replaced = root.join(DIR).join(REPLACED).join("1900000000");
    private_dir(&replaced).unwrap();
    fs::rename(root.join("settings.json"), replaced.join("settings.json")).unwrap();
    fs::rename(
        stage.join(STAGE_FILES).join("settings.json"),
        root.join("settings.json"),
    )
    .unwrap();
    fs::write(stage.join(STAGE_FILES).join("vault"), "not a directory").unwrap();
    let error = apply_staged(root, 1_900_000_500).unwrap_err();
    assert!(error.contains("not applied"), "{error}");
    assert!(error.contains(&replaced.display().to_string()), "{error}");
    assert!(
        root.join("vault").is_dir(),
        "the old keyrings stay in place"
    );
    assert!(!staged(root));
}

#[test]
fn an_import_interrupted_after_its_last_move_finishes() {
    let dir = TempDir::new("resume-done");
    let root = &dir.0;
    profile(root);
    stage(root, &staged_archive()).unwrap();
    let stage = stage_dir(root);
    write_private(&stage.join(STAGE_TARGET), b"1900000000").unwrap();
    // Every file was moved; the start stopped before removing the stage.
    let replaced = root.join(DIR).join(REPLACED).join("1900000000");
    private_dir(&replaced).unwrap();
    for item in replaced_items(root) {
        if fs::symlink_metadata(root.join(&item)).is_ok() {
            fs::rename(root.join(&item), replaced.join(&item)).unwrap();
        }
        if fs::symlink_metadata(stage.join(STAGE_FILES).join(&item)).is_ok() {
            fs::rename(stage.join(STAGE_FILES).join(&item), root.join(&item)).unwrap();
        }
    }
    assert_eq!(apply_staged(root, 1_900_000_500), Ok(Some(replaced)));
    assert_eq!(
        fs::read(root.join("passwords").join("k.default.logins")).unwrap(),
        b"imported logins"
    );
    assert!(!staged(root));
}

#[test]
fn a_new_stage_replaces_the_old_and_cancel_removes_it() {
    let dir = TempDir::new("restage");
    let root = &dir.0;
    stage(root, &staged_archive()).unwrap();
    let second = archive_of(vec![(name("settings.json"), b"{}".to_vec())]);
    stage(root, &second).unwrap();
    assert!(!stage_dir(root).join(STAGE_FILES).join("passwords").exists());
    cancel(root).unwrap();
    assert!(!staged(root));
    assert_eq!(apply_staged(root, 1), Ok(None));
}

#[test]
fn a_stage_whose_writing_was_interrupted_is_removed_at_start() {
    let dir = TempDir::new("partial");
    let root = &dir.0;
    stage(root, &staged_archive()).unwrap();
    // A crash while staging leaves `import.partial`, never renamed to `import`.
    let partial = root.join(DIR).join(format!("{STAGE}.partial"));
    fs::rename(stage_dir(root), &partial).unwrap();
    assert!(!staged(root));
    assert_eq!(apply_staged(root, 1), Ok(None));
    assert!(!partial.exists());
    assert!(!root.join("vault").exists());
}
