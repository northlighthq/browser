use super::*;

const THIS: u64 = 7;

fn file() -> PathBuf {
    PathBuf::from("/profile").join(FILE)
}

fn stamp(text: &[u8]) -> Result<u64, Refusal> {
    decide(Ok(text.to_vec()), &file(), THIS)
}

fn newer(profile: &str) -> Result<u64, Refusal> {
    Err(Refusal::Newer {
        profile: profile.to_string(),
        this: THIS,
    })
}

fn is_unreadable(result: Result<u64, Refusal>) -> bool {
    matches!(result, Err(Refusal::Unreadable { .. }))
}

/// A directory of its own, removed on drop.
struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Dir {
        let dir = std::env::temp_dir().join(format!(
            "generation-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        Dir(dir)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn a_profile_without_a_stamp_is_legacy_and_opens() {
    let missing = decide(Err(io::ErrorKind::NotFound.into()), &file(), THIS);
    assert_eq!(missing, Ok(LEGACY));
    let dir = Dir::new("missing");
    assert_eq!(check(&dir.0, THIS), Ok(LEGACY));
    // A profile directory that does not exist yet is a new profile.
    assert_eq!(check(&dir.0.join("not-yet"), THIS), Ok(LEGACY));
}

#[test]
fn the_same_or_an_older_generation_opens() {
    assert_eq!(stamp(b"7\n"), Ok(7));
    assert_eq!(stamp(b"7"), Ok(7));
    assert_eq!(stamp(b"6\n"), Ok(6));
    assert_eq!(stamp(b"0\n"), Ok(0));
    assert_eq!(stamp(b"0007\n"), Ok(7));
}

#[test]
fn a_newer_generation_is_refused_with_both_numbers() {
    assert_eq!(stamp(b"8\n"), newer("8"));
    assert_eq!(stamp(b"0008"), newer("8"));
    let message = stamp(b"12\n").unwrap_err().to_string();
    assert!(
        message.starts_with("this profile was used by a newer version of the browser (")
            && message.contains("profile format 12")
            && message.contains("format 7")
            && message.ends_with(
                "this version would lose its data, so it did not open it. Start the newer \
                 version, or use another profile with --user-data-dir."
            ),
        "{message}"
    );
}

#[test]
fn a_number_too_large_to_hold_is_a_newer_generation() {
    assert_eq!(
        stamp(b"18446744073709551615\n"),
        newer("18446744073709551615")
    );
    assert_eq!(
        stamp(b"018446744073709551616\n"),
        newer("18446744073709551616")
    );
    assert_eq!(
        stamp(b"99999999999999999999999999999\n"),
        newer("99999999999999999999999999999")
    );
}

#[test]
fn anything_but_a_decimal_number_is_refused_not_taken_for_legacy() {
    for text in [
        &b""[..],
        b"\n",
        b"-1\n",
        b"+1\n",
        b" 1\n",
        b"1 \n",
        b"1\n\n",
        b"1\r\n",
        b"\t1",
        b"one\n",
        b"0x1\n",
        b"1.0\n",
        b"1e3\n",
        b"\xd9\xa1\n", // ARABIC-INDIC DIGIT ONE: a digit, but not ASCII.
        b"1\0",
        b"{\"generation\": 1}\n",
    ] {
        assert!(is_unreadable(stamp(text)), "{text:?}");
    }
    let message = stamp(b"-1\n").unwrap_err().to_string();
    assert!(message.contains(r#"it holds "-1\n""#), "{message}");
    assert!(message.contains("/profile/profile-generation"), "{message}");
}

#[test]
fn a_malformed_stamp_is_quoted_only_in_part() {
    let long = "x".repeat(500);
    let message = stamp(long.as_bytes()).unwrap_err().to_string();
    assert!(message.contains(&"x".repeat(QUOTED)), "{message}");
    assert!(!message.contains(&"x".repeat(QUOTED + 1)), "{message}");
}

#[test]
fn a_read_error_other_than_a_missing_file_is_refused() {
    for kind in [
        io::ErrorKind::PermissionDenied,
        io::ErrorKind::InvalidData,
        io::ErrorKind::Other,
    ] {
        let result = decide(Err(kind.into()), &file(), THIS);
        assert!(is_unreadable(result), "{kind:?}");
    }
}

#[test]
#[cfg(unix)]
fn a_stamp_that_is_a_link_a_directory_or_too_large_is_refused() {
    let dir = Dir::new("odd");
    let elsewhere = dir.0.join("elsewhere");
    std::fs::write(&elsewhere, "1\n").unwrap();
    std::os::unix::fs::symlink(&elsewhere, dir.0.join(FILE)).unwrap();
    let link = check(&dir.0, THIS).unwrap_err();
    assert!(
        matches!(&link, Refusal::Unreadable { why, .. } if why == "it is a symbolic link"),
        "{link:?}"
    );
    // A link to nowhere is not a missing stamp either.
    std::fs::remove_file(&elsewhere).unwrap();
    assert!(is_unreadable(check(&dir.0, THIS)));

    std::fs::remove_file(dir.0.join(FILE)).unwrap();
    std::fs::create_dir(dir.0.join(FILE)).unwrap();
    assert!(is_unreadable(check(&dir.0, THIS)));

    std::fs::remove_dir(dir.0.join(FILE)).unwrap();
    std::fs::write(dir.0.join(FILE), "1".repeat(MAX_LEN + 1)).unwrap();
    assert!(is_unreadable(check(&dir.0, THIS)));
    std::fs::write(dir.0.join(FILE), "0".repeat(MAX_LEN - 1) + "1").unwrap();
    assert_eq!(check(&dir.0, THIS), Ok(1));
}

#[test]
#[cfg(unix)]
fn a_written_stamp_reads_back_private_to_the_user() {
    use std::os::unix::fs::PermissionsExt;
    let dir = Dir::new("write");
    // A temporary file left by an interrupted write does not stop the next one.
    std::fs::write(dir.0.join(format!("{FILE}.tmp")), "garbage").unwrap();
    write(&dir.0, 3).unwrap();
    assert_eq!(std::fs::read_to_string(dir.0.join(FILE)).unwrap(), "3\n");
    assert_eq!(check(&dir.0, 3), Ok(3));
    assert_eq!(
        check(&dir.0, 2),
        Err(Refusal::Newer {
            profile: "3".into(),
            this: 2
        })
    );
    let mode = std::fs::metadata(dir.0.join(FILE))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);
    assert!(!dir.0.join(format!("{FILE}.tmp")).exists());
}

#[test]
fn the_build_opens_its_own_stamp() {
    let dir = Dir::new("own");
    write(&dir.0, GENERATION).unwrap();
    assert_eq!(check(&dir.0, GENERATION), Ok(GENERATION));
    const { assert!(GENERATION > LEGACY) };
}
