use super::*;
use base64::Engine;
use ring::rand::SystemRandom;
use ring::signature::{RSA_PKCS1_SHA256, RsaKeyPair};

/// Google's metadata of the Widevine CDM 4.10.3112.0 for Linux, as the component updater
/// unpacked it (`_metadata/verified_contents.json`).
const GOOGLE_METADATA: &[u8] = include_bytes!("testdata/verified_contents-4.10.3112.0.json");
/// The tree hash root that metadata gives `libwidevinecdm.so` (x86-64).
const GOOGLE_LIBRARY_ROOT: &str = "dGO1ezh4XNdVLQPU3KM5yy7F41tfewV1HxlxARBcya4";
const X64_LIBRARY: &str = "_platform_specific/linux_x64/libwidevinecdm.so";

/// Two 2048-bit RSA keys made for these tests only (PKCS#8): stand-ins for the publisher's
/// and the store's keys.
const TEST_PUBLISHER: &[u8] = include_bytes!("testdata/test-only-publisher.pk8");
const TEST_WEBSTORE: &[u8] = include_bytes!("testdata/test-only-webstore.pk8");
const TEST_ID: &str = "abcdefghijklmnopabcdefghijklmnop";

struct Keys {
    publisher: RsaKeyPair,
    webstore: RsaKeyPair,
}

fn keys() -> Keys {
    Keys {
        publisher: RsaKeyPair::from_pkcs8(TEST_PUBLISHER).unwrap(),
        webstore: RsaKeyPair::from_pkcs8(TEST_WEBSTORE).unwrap(),
    }
}

fn anchors(keys: &Keys) -> Anchors<'_> {
    Anchors {
        publisher: keys.publisher.public().as_ref(),
        publisher_algorithm: &RSA_PKCS1_2048_8192_SHA256,
        webstore: keys.webstore.public().as_ref(),
        webstore_algorithm: &RSA_PKCS1_2048_8192_SHA256,
        item_id: TEST_ID,
    }
}

fn b64(data: &[u8]) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(data)
}

fn sign(key: &RsaKeyPair, input: &str) -> String {
    let mut signature = vec![0; key.public().modulus_len()];
    key.sign(
        &RSA_PKCS1_SHA256,
        &SystemRandom::new(),
        input.as_bytes(),
        &mut signature,
    )
    .unwrap();
    b64(&signature)
}

/// A library of `len` bytes that are not all alike, so that every block hashes apart.
fn pattern(len: usize) -> Vec<u8> {
    (0..len).map(|i| ((i * 31 + 7) % 251) as u8).collect()
}

/// The payload of a metadata file listing `files` (path, contents) for `item`.
fn payload(item: &str, files: &[(&str, &[u8])]) -> serde_json::Value {
    let files: Vec<_> = files
        .iter()
        .map(|(path, data)| serde_json::json!({"path": path, "root_hash": b64(&tree_hash_root(data))}))
        .collect();
    serde_json::json!({
        "content_hashes": [{"block_size": 4096, "digest": "sha256", "files": files,
            "format": "treehash", "hash_block_size": 4096}],
        "item_id": item,
        "item_version": "1.2.3.4",
        "protected_version": 1,
    })
}

/// A metadata file with `payload` signed by `signers` (kid, key), as Google writes it.
fn metadata(payload: &serde_json::Value, signers: &[(&str, &RsaKeyPair)]) -> Vec<u8> {
    let encoded = b64(payload.to_string().as_bytes());
    let protected = b64(br#"{"alg":"RS256"}"#);
    let signatures: Vec<_> = signers
        .iter()
        .map(|(kid, key)| {
            serde_json::json!({
                "header": {"kid": kid},
                "protected": protected,
                "signature": sign(key, &format!("{protected}.{encoded}")),
            })
        })
        .collect();
    serde_json::to_vec(&serde_json::json!([{
        "description": "treehash per file",
        "signed_content": {"payload": encoded, "signatures": signatures},
    }]))
    .unwrap()
}

/// Metadata for `library` at `LIBRARY`, signed by both test keys for `TEST_ID`.
fn good_metadata(keys: &Keys, library: &[u8]) -> Vec<u8> {
    metadata(
        &payload(TEST_ID, &[("manifest.json", b"{}"), (LIBRARY, library)]),
        &[("publisher", &keys.publisher), ("webstore", &keys.webstore)],
    )
}

#[test]
fn googles_own_metadata_holds_both_signatures_with_the_compiled_in_keys() {
    // Both signatures are checked before the library is: a mismatch, not a refusal of
    // the signature, says that both held.
    assert_eq!(
        verify(&GOOGLE, GOOGLE_METADATA, X64_LIBRARY, b"not the library"),
        Err(Verdict::Mismatch)
    );
    let top: serde_json::Value = serde_json::from_slice(GOOGLE_METADATA).unwrap();
    let payload = top[0]["signed_content"]["payload"].as_str().unwrap();
    let payload: serde_json::Value = serde_json::from_slice(&decode(payload).unwrap()).unwrap();
    assert_eq!(payload["item_id"], WIDEVINE_ID);
    assert_eq!(payload["item_version"], "4.10.3112.0");
    let files = payload["content_hashes"][0]["files"].as_array().unwrap();
    let library = files.iter().find(|f| f["path"] == X64_LIBRARY).unwrap();
    assert_eq!(library["root_hash"], GOOGLE_LIBRARY_ROOT);
}

#[test]
fn googles_metadata_does_not_hold_for_another_item_or_with_one_key_swapped() {
    let other_item = Anchors {
        item_id: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        ..GOOGLE
    };
    assert_eq!(
        verify(&other_item, GOOGLE_METADATA, X64_LIBRARY, b""),
        Err(Verdict::Unsigned)
    );
    let swapped = Anchors {
        publisher: GOOGLE.webstore,
        publisher_algorithm: GOOGLE.webstore_algorithm,
        webstore: GOOGLE.publisher,
        webstore_algorithm: GOOGLE.publisher_algorithm,
        ..GOOGLE
    };
    assert_eq!(
        verify(&swapped, GOOGLE_METADATA, X64_LIBRARY, b""),
        Err(Verdict::Unsigned)
    );
}

#[test]
fn the_publisher_key_is_the_one_chromium_checks_the_widevine_crx_against() {
    // `kWidevineSha2Hash`, widevine_cdm_component_installer.cc (Chromium 158.0.8127.89).
    const WIDEVINE_SHA2_HASH: [u8; 32] = [
        0xe8, 0xce, 0xcf, 0x42, 0x06, 0xd0, 0x93, 0x49, 0x6d, 0xd9, 0x89, 0xe1, 0x41, 0x04, 0x86,
        0x4a, 0x8f, 0xbd, 0x86, 0x12, 0xb9, 0x58, 0x9b, 0xfb, 0x4f, 0xbb, 0x1b, 0xa9, 0xd3, 0x85,
        0x37, 0xef,
    ];
    let hash = sha256(&WIDEVINE_PUBLISHER_SPKI);
    assert_eq!(hash, WIDEVINE_SHA2_HASH);
    // The CRX id: the first 16 bytes, each nibble a letter from `a`.
    let id: String = hash[..16]
        .iter()
        .flat_map(|b| [b >> 4, b & 15])
        .map(|n| char::from(b'a' + n))
        .collect();
    assert_eq!(id, WIDEVINE_ID);
}

#[test]
fn the_store_key_is_chromiums_webstore_signatures_key() {
    // SHA-256 of `kWebstoreSignaturesPublicKeyData`, extensions/common/constants.cc
    // (Chromium 158.0.8127.89), computed from the source's bytes.
    let hash: String = sha256(&WEBSTORE_SPKI)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    assert_eq!(
        hash,
        "b5e4096227b83f82101fc2aa49f2a251accde3d98471464dd17d1819b43786b0"
    );
}

#[test]
fn the_anchors_are_the_rsa_keys_inside_the_subject_public_key_infos() {
    assert_eq!(WIDEVINE_PUBLISHER_SPKI[..22], SPKI_1024_HEADER);
    assert_eq!(WEBSTORE_SPKI[..24], SPKI_2048_HEADER);
    // An RSAPublicKey is a SEQUENCE that fills the rest of the BIT STRING.
    assert_eq!(GOOGLE.publisher[0], 0x30);
    assert_eq!(GOOGLE.publisher.len(), 162 - 22);
    assert_eq!(GOOGLE.webstore[0], 0x30);
    assert_eq!(GOOGLE.webstore.len(), 294 - 24);
}

#[test]
fn tree_hash_roots_match_chromiums_algorithm() {
    // Computed by an independent implementation of `ComputeTreeHashRoot` and
    // `ComputedHashes::GetHashesForContent` (Python, hashlib): an empty file has one
    // block, 129 blocks make two parents.
    for (len, root) in [
        (
            0,
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
        ),
        (
            1,
            "ca358758f6d27e6cf45272937977a748fd88391db679ceda7dc7bf1f005ee879",
        ),
        (
            4096,
            "5ab775379b00e0ca28b6ee8c0b71b2e54307875de77c156356740d946a181be6",
        ),
        (
            4097,
            "3b7900e68403e37a68eec505145cdcd39d5c6627757bc97fc5d796051a181896",
        ),
        (
            128 * 4096,
            "672be62f8bd46fdce6f013b76f7d7b0594f1ddc7eb3986854d6c28fd0f6783c2",
        ),
        (
            128 * 4096 + 1,
            "c8f1b93bcee9c347feaefd68deea7b538755f3ca00f1f03e91dde15d1bfa968b",
        ),
    ] {
        let hex: String = tree_hash_root(&pattern(len))
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        assert_eq!(hex, root, "{len} bytes");
    }
}

#[test]
fn a_library_both_keys_signed_is_accepted() {
    let keys = keys();
    let library = pattern(3 * 4096 + 5);
    let m = good_metadata(&keys, &library);
    assert_eq!(
        verify(&anchors(&keys), &m, LIBRARY, &library),
        Ok("1.2.3.4".to_string())
    );
}

#[test]
fn a_changed_library_is_refused() {
    let keys = keys();
    let library = pattern(3 * 4096 + 5);
    let m = good_metadata(&keys, &library);
    let a = anchors(&keys);
    let mut flipped = library.clone();
    flipped[4096] ^= 1;
    let mut longer = library.clone();
    longer.push(0);
    for (what, bytes) in [
        ("truncated", &library[..library.len() - 1]),
        ("one block short", &library[..2 * 4096]),
        ("empty", &[][..]),
        ("one bit flipped", &flipped[..]),
        ("one byte longer", &longer[..]),
    ] {
        assert_eq!(
            verify(&a, &m, LIBRARY, bytes),
            Err(Verdict::Mismatch),
            "{what}"
        );
    }
}

#[test]
fn metadata_missing_a_signature_or_signed_by_the_wrong_key_is_refused() {
    let keys = keys();
    let library = pattern(5000);
    let a = anchors(&keys);
    let p = payload(TEST_ID, &[(LIBRARY, &library)]);
    for (what, signers) in [
        ("publisher only", vec![("publisher", &keys.publisher)]),
        ("store only", vec![("webstore", &keys.webstore)]),
        ("no signature", vec![]),
        (
            "keys swapped",
            vec![("publisher", &keys.webstore), ("webstore", &keys.publisher)],
        ),
        (
            "the store's key twice",
            vec![("publisher", &keys.webstore), ("webstore", &keys.webstore)],
        ),
    ] {
        assert_eq!(
            verify(&a, &metadata(&p, &signers), LIBRARY, &library),
            Err(Verdict::Unsigned),
            "{what}"
        );
    }
}

#[test]
fn a_payload_changed_after_signing_is_refused() {
    let keys = keys();
    let library = pattern(5000);
    let a = anchors(&keys);
    let mut m: serde_json::Value = serde_json::from_slice(&good_metadata(&keys, &library)).unwrap();
    // Another library's hash in the payload, with the signatures over the old one.
    let other = payload(TEST_ID, &[(LIBRARY, &pattern(10))]);
    m[0]["signed_content"]["payload"] = b64(other.to_string().as_bytes()).into();
    let m = serde_json::to_vec(&m).unwrap();
    assert_eq!(
        verify(&a, &m, LIBRARY, &pattern(10)),
        Err(Verdict::Unsigned)
    );
}

#[test]
fn signed_metadata_for_another_item_or_file_or_format_is_refused() {
    let keys = keys();
    let library = pattern(5000);
    let a = anchors(&keys);
    let both = [("publisher", &keys.publisher), ("webstore", &keys.webstore)];
    // Another component's item, signed by the same keys.
    let m = metadata(
        &payload("bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb", &[(LIBRARY, &library)]),
        &both,
    );
    assert_eq!(verify(&a, &m, LIBRARY, &library), Err(Verdict::Unsigned));
    // The library listed under another path only (another architecture).
    let m = metadata(
        &payload(
            TEST_ID,
            &[("_platform_specific/other/libwidevinecdm.so", &library)],
        ),
        &both,
    );
    assert_eq!(verify(&a, &m, LIBRARY, &library), Err(Verdict::Unsigned));
    // Another block size, which Chromium does not accept either.
    let mut p = payload(TEST_ID, &[(LIBRARY, &library)]);
    p["content_hashes"][0]["block_size"] = 1024.into();
    p["content_hashes"][0]["hash_block_size"] = 1024.into();
    assert_eq!(
        verify(&a, &metadata(&p, &both), LIBRARY, &library),
        Err(Verdict::Unsigned)
    );
    // Another digest.
    let mut p = payload(TEST_ID, &[(LIBRARY, &library)]);
    p["content_hashes"][0]["digest"] = "sha1".into();
    assert_eq!(
        verify(&a, &metadata(&p, &both), LIBRARY, &library),
        Err(Verdict::Unsigned)
    );
    // No version.
    let mut p = payload(TEST_ID, &[(LIBRARY, &library)]);
    p.as_object_mut().unwrap().remove("item_version");
    assert_eq!(
        verify(&a, &metadata(&p, &both), LIBRARY, &library),
        Err(Verdict::Unsigned)
    );
}

#[test]
fn any_signed_hash_listed_for_the_library_is_enough() {
    // Chromium's `TreeHashRootEquals` accepts any of the roots listed for a path.
    let keys = keys();
    let library = pattern(5000);
    let a = anchors(&keys);
    let p = payload(
        TEST_ID,
        &[(LIBRARY, &pattern(1)), (LIBRARY, &library), (LIBRARY, &[])],
    );
    let m = metadata(
        &p,
        &[("publisher", &keys.publisher), ("webstore", &keys.webstore)],
    );
    assert!(verify(&a, &m, LIBRARY, &library).is_ok());
}

#[test]
fn malformed_metadata_is_refused() {
    let keys = keys();
    let a = anchors(&keys);
    let good: serde_json::Value = serde_json::from_slice(&good_metadata(&keys, b"x")).unwrap();
    let mut no_description = good.clone();
    no_description[0]["description"] = "something else".into();
    let mut bad_signature = good.clone();
    bad_signature[0]["signed_content"]["signatures"][0]["signature"] = "%%%".into();
    let mut payload_not_base64 = good.clone();
    payload_not_base64[0]["signed_content"]["payload"] = "%%%".into();
    let mut signatures_not_a_list = good.clone();
    signatures_not_a_list[0]["signed_content"]["signatures"] = serde_json::json!({});
    for (what, bytes) in [
        ("empty", Vec::new()),
        ("not JSON", b"\x00\xff{".to_vec()),
        ("an object", b"{}".to_vec()),
        ("an empty list", b"[]".to_vec()),
        ("a list of numbers", b"[1,2]".to_vec()),
        (
            "another description",
            serde_json::to_vec(&no_description).unwrap(),
        ),
        (
            "a signature not in base64",
            serde_json::to_vec(&bad_signature).unwrap(),
        ),
        (
            "a payload not in base64",
            serde_json::to_vec(&payload_not_base64).unwrap(),
        ),
        (
            "signatures not a list",
            serde_json::to_vec(&signatures_not_a_list).unwrap(),
        ),
    ] {
        assert_eq!(
            verify(&a, &bytes, LIBRARY, b"x"),
            Err(Verdict::Unsigned),
            "{what}"
        );
    }
}

#[test]
fn verdicts_round_trip_through_the_libcef_codes() {
    for code in 0..7 {
        let verdict = Verdict::from_code(code).unwrap();
        assert!(!verdict.reason().is_empty());
        assert_eq!(verdict.refused(), code >= 3, "code {code} is {verdict:?}");
    }
    for code in [-1, 7, 255, i32::MIN, i32::MAX] {
        assert_eq!(Verdict::from_code(code), None, "{code}");
    }
}

#[test]
fn hints_name_an_absolute_directory() {
    assert_eq!(
        parse_hint(r#"{"Path":"/p/WidevineCdm/4.10.3112.0"}"#),
        Some(PathBuf::from("/p/WidevineCdm/4.10.3112.0"))
    );
    assert_eq!(
        parse_hint(r#"{"Path":"/p/WidevineCdm/1.0","LastBundledVersion":"1.0"}"#),
        Some(PathBuf::from("/p/WidevineCdm/1.0"))
    );
    for bad in [
        "",
        "not json",
        "[]",
        "{}",
        r#"{"Path":1}"#,
        r#"{"Path":null}"#,
        r#"{"Path":"relative/4.10"}"#,
        r#"{"Path":""}"#,
        r#"{"path":"/p/WidevineCdm/1.0"}"#,
    ] {
        assert_eq!(parse_hint(bad), None, "{bad:?}");
    }
}

#[test]
fn only_a_version_directory_directly_in_the_profiles_cdm_directory_is_inside() {
    let root = Path::new("/home/u/.local/share/nyzuri/WidevineCdm");
    assert!(inside(&root.join("4.10.3112.0"), root));
    assert!(inside(&root.join("4"), root));
    for outside in [
        "/tmp/evil/4.10.3112.0",
        "/home/u/.local/share/nyzuri/WidevineCdm",
        "/home/u/.local/share/nyzuri/WidevineCdm/4.10.3112.0/inner",
        "/home/u/.local/share/nyzuri/WidevineCdm/../WidevineCdm/4.10",
        "/home/u/.local/share/nyzuri/WidevineCdm/./4.10",
        "/home/u/.local/share/nyzuri/WidevineCdm//4.10",
        "/home/u/.local/share/nyzuri//WidevineCdm/4.10",
        "/home/u/.local/share/nyzuri/WidevineCdm/4.10/",
        "/home/u/.local/share/nyzuri/WidevineCdm/evil",
        "/home/u/.local/share/nyzuri/WidevineCdm/..",
        "/home/u/.local/share/nyzuri/WidevineCdm/...",
        "/home/u/.local/share/nyzuri/WidevineCdm/4.10 ",
        "/home/u/.local/share/nyzuri/widevinecdm/4.10",
        "/home/u/.local/share/other/WidevineCdm/4.10",
        "4.10",
    ] {
        assert!(!inside(Path::new(outside), root), "{outside}");
    }
}

/// A directory of its own under the system's temporary directory, removed when dropped.
struct TempDir(PathBuf);

impl TempDir {
    fn new() -> TempDir {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "widevine-test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        TempDir(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A profile with a CDM directory `version` holding `library` and `metadata`, and a hint
/// naming `named` (the CDM directory when `None`). Returns the profile.
fn profile_with(
    version: &str,
    library: &[u8],
    metadata: Option<&[u8]>,
    named: Option<&Path>,
) -> TempDir {
    let profile = TempDir::new();
    let dir = profile.path().join(CDM_DIR).join(version);
    std::fs::create_dir_all(dir.join(LIBRARY).parent().unwrap()).unwrap();
    std::fs::write(dir.join(LIBRARY), library).unwrap();
    if let Some(m) = metadata {
        std::fs::create_dir_all(dir.join(METADATA).parent().unwrap()).unwrap();
        std::fs::write(dir.join(METADATA), m).unwrap();
    }
    write_hint(profile.path(), named.unwrap_or(&dir));
    profile
}

fn write_hint(profile: &Path, dir: &Path) {
    let text = serde_json::json!({ "Path": dir }).to_string();
    std::fs::write(profile.join(CDM_DIR).join(HINT_FILE), text).unwrap();
}

fn hint_kept(profile: &Path) -> bool {
    profile.join(CDM_DIR).join(HINT_FILE).exists()
}

fn set_aside_kept(profile: &Path) -> bool {
    profile.join(CDM_DIR).join(SET_ASIDE).exists()
}

#[test]
fn no_hint_means_nothing_to_check() {
    let profile = TempDir::new();
    for widevine in [false, true] {
        for patched in [false, true] {
            assert_eq!(check_profile(profile.path(), widevine, patched), None);
        }
    }
}

#[test]
fn a_stock_libcef_keeps_a_signed_cdm_while_widevine_is_on() {
    let keys = keys();
    let library = pattern(9000);
    let profile = profile_with(
        "1.2.3.4",
        &library,
        Some(&good_metadata(&keys, &library)),
        None,
    );
    assert_eq!(
        check_profile_with(&anchors(&keys), profile.path(), true, false),
        None
    );
    assert!(hint_kept(profile.path()));
}

#[test]
fn a_stock_libcef_sets_a_signed_cdm_aside_quietly_while_widevine_is_off() {
    // The hint the updater left when Widevine was on: no sign of tampering, so no notice.
    let keys = keys();
    let library = pattern(9000);
    let profile = profile_with(
        "1.2.3.4",
        &library,
        Some(&good_metadata(&keys, &library)),
        None,
    );
    let finding = check_profile_with(&anchors(&keys), profile.path(), false, false).unwrap();
    assert!(finding.notice.is_none(), "{finding:?}");
    assert!(finding.warning.contains("set aside"), "{}", finding.warning);
    assert!(!hint_kept(profile.path()) && set_aside_kept(profile.path()));
}

#[test]
fn a_stock_libcef_sets_aside_and_reports_a_cdm_google_did_not_sign() {
    let keys = keys();
    let library = pattern(9000);
    let mut changed = library.clone();
    changed[0] ^= 0x80;
    for widevine in [false, true] {
        for (what, profile, refusal) in [
            (
                "a changed library",
                profile_with(
                    "1.2.3.4",
                    &changed,
                    Some(&good_metadata(&keys, &library)),
                    None,
                ),
                Verdict::Mismatch,
            ),
            (
                "no metadata",
                profile_with("1.2.3.4", &library, None, None),
                Verdict::Unsigned,
            ),
            (
                "metadata of other keys",
                profile_with(
                    "1.2.3.4",
                    &library,
                    Some(&metadata(
                        &payload(TEST_ID, &[(LIBRARY, &library)]),
                        &[("publisher", &keys.webstore), ("webstore", &keys.publisher)],
                    )),
                    None,
                ),
                Verdict::Unsigned,
            ),
        ] {
            let finding =
                check_profile_with(&anchors(&keys), profile.path(), widevine, false).unwrap();
            let notice = finding.notice.unwrap_or_default();
            assert!(notice.contains(refusal.reason()), "{what}: {notice}");
            assert!(
                !hint_kept(profile.path()) && set_aside_kept(profile.path()),
                "{what}"
            );
        }
    }
}

#[test]
fn a_hint_outside_the_profile_is_set_aside_and_reported_on_any_libcef_while_widevine_is_off() {
    let keys = keys();
    let library = pattern(9000);
    // A copy of a correctly signed CDM, but outside the profile: its location alone is
    // reason enough, since only another program writes such a hint.
    let elsewhere = TempDir::new();
    let outside = elsewhere.path().join("1.2.3.4");
    std::fs::create_dir_all(outside.join(LIBRARY).parent().unwrap()).unwrap();
    std::fs::create_dir_all(outside.join(METADATA).parent().unwrap()).unwrap();
    std::fs::write(outside.join(LIBRARY), &library).unwrap();
    std::fs::write(outside.join(METADATA), good_metadata(&keys, &library)).unwrap();
    for patched in [false, true] {
        let profile = profile_with("1.2.3.4", &library, None, Some(&outside));
        let finding = check_profile_with(&anchors(&keys), profile.path(), false, patched).unwrap();
        let notice = finding.notice.unwrap_or_default();
        assert!(notice.contains(Verdict::Outside.reason()), "{notice}");
        assert!(!hint_kept(profile.path()), "patched: {patched}");
    }
    // While Widevine is on, the stock libcef's tripwire refuses it too.
    let profile = profile_with("1.2.3.4", &library, None, Some(&outside));
    let finding = check_profile_with(&anchors(&keys), profile.path(), true, false).unwrap();
    assert!(finding.notice.unwrap().contains(Verdict::Outside.reason()));
}

#[test]
fn a_hint_that_is_not_a_hint_counts_as_outside() {
    for patched in [false, true] {
        let profile = profile_with("1.2.3.4", b"x", None, None);
        std::fs::write(
            profile.path().join(CDM_DIR).join(HINT_FILE),
            b"\xff\xfe garbage",
        )
        .unwrap();
        let finding = check_profile(profile.path(), false, patched).unwrap();
        assert!(
            finding.notice.unwrap().contains(Verdict::Outside.reason()),
            "patched: {patched}"
        );
        assert!(!hint_kept(profile.path()));
    }
}

#[test]
fn the_patched_libcef_is_left_the_hints_it_ignores_or_checks_itself() {
    let library = pattern(9000);
    // Widevine on: the libcef checks the CDM and reports after start.
    let profile = profile_with("1.2.3.4", &library, None, None);
    assert_eq!(check_profile(profile.path(), true, true), None);
    assert!(hint_kept(profile.path()));
    // Widevine off and a hint inside the profile (left from when it was on): ignored by
    // the libcef, left in place for when Widevine is turned on again.
    assert_eq!(check_profile(profile.path(), false, true), None);
    assert!(hint_kept(profile.path()));
}

#[cfg(unix)]
#[test]
fn a_cdm_directory_or_library_reached_through_a_symlink_is_judged_by_its_bytes() {
    let keys = keys();
    let library = pattern(9000);
    let mut changed = library.clone();
    changed[100] ^= 1;
    let elsewhere = TempDir::new();
    // The version directory is a symlink to a directory elsewhere holding a changed
    // library: the path is inside, the bytes are not Google's.
    let profile = TempDir::new();
    let target = elsewhere.path().join("cdm");
    std::fs::create_dir_all(target.join(LIBRARY).parent().unwrap()).unwrap();
    std::fs::create_dir_all(target.join(METADATA).parent().unwrap()).unwrap();
    std::fs::write(target.join(LIBRARY), &changed).unwrap();
    std::fs::write(target.join(METADATA), good_metadata(&keys, &library)).unwrap();
    std::fs::create_dir_all(profile.path().join(CDM_DIR)).unwrap();
    let dir = profile.path().join(CDM_DIR).join("1.2.3.4");
    std::os::unix::fs::symlink(&target, &dir).unwrap();
    write_hint(profile.path(), &dir);
    let finding = check_profile_with(&anchors(&keys), profile.path(), true, false).unwrap();
    assert!(finding.notice.unwrap().contains(Verdict::Mismatch.reason()));
    // A library that is a symlink to the signed bytes is the signed library.
    std::fs::write(target.join(LIBRARY), &library).unwrap();
    let profile = profile_with(
        "1.2.3.4",
        b"replaced",
        Some(&good_metadata(&keys, &library)),
        None,
    );
    let real = profile.path().join(CDM_DIR).join("1.2.3.4").join(LIBRARY);
    std::fs::remove_file(&real).unwrap();
    std::os::unix::fs::symlink(target.join(LIBRARY), &real).unwrap();
    assert_eq!(
        check_profile_with(&anchors(&keys), profile.path(), true, false),
        None
    );
}

#[cfg(unix)]
#[test]
fn a_hint_that_is_a_symlink_is_read_like_a_file() {
    let keys = keys();
    let library = pattern(9000);
    let profile = profile_with("1.2.3.4", &library, None, None);
    let elsewhere = TempDir::new();
    let planted = elsewhere.path().join("hint");
    std::fs::write(&planted, r#"{"Path":"/tmp/evil/1.0"}"#).unwrap();
    let hint = profile.path().join(CDM_DIR).join(HINT_FILE);
    std::fs::remove_file(&hint).unwrap();
    std::os::unix::fs::symlink(&planted, &hint).unwrap();
    let finding = check_profile_with(&anchors(&keys), profile.path(), false, true).unwrap();
    assert!(finding.notice.unwrap().contains(Verdict::Outside.reason()));
    // The symlink is set aside, not the file it points to.
    assert!(planted.exists());
    assert!(std::fs::symlink_metadata(&hint).is_err());
}
