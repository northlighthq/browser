use super::*;
use crate::testutil::{self, Scratch, scratch, tree, with_manifest};
use std::os::unix::fs::MetadataExt;

fn unpack_image(image: &[u8]) -> (Scratch, Result<Unpacked, Refusal>) {
    let dir = scratch("unpack");
    let result = unpack(image, &dir);
    (dir, result)
}

fn refusal(files: &BTreeMap<String, Vec<u8>>) -> String {
    let (_, result) = unpack_image(&testutil::image(files));
    result.unwrap_err().0
}

#[test]
fn a_release_tree_unpacks_with_every_file_and_its_version() {
    let files = tree("1.2.3");
    let (dir, result) = unpack_image(&testutil::image(&files));
    let unpacked = result.unwrap();
    assert_eq!(unpacked.version, "1.2.3");
    assert_eq!(unpacked.files, files.keys().cloned().collect::<Vec<_>>());
    for (path, bytes) in &files {
        assert_eq!(&fs::read(dir.join(path)).unwrap(), bytes, "{path}");
        // Nothing is usable before the modes are applied.
        assert_eq!(
            fs::metadata(dir.join(path)).unwrap().mode() & 0o7777,
            0o600,
            "{path}"
        );
    }
    // The AppImage's own entries are not part of the tree.
    for name in ["AppRun", ".DirIcon"] {
        assert!(!dir.join(name).exists(), "{name}");
    }
    assert!(unpacked.dirs.contains(&format!("opt/{NAME}/locales")));
}

#[test]
fn the_fixed_modes_are_applied_whatever_the_image_says() {
    let files = tree("1.2.3");
    let mut all = testutil::scaffolding();
    all.extend(files.clone());
    // Every mode in the image is something else.
    let mut image = testutil::runtime();
    image.extend(testutil::squashfs_with_modes(&all, &|_| 0o777));
    let (dir, result) = unpack_image(&image);
    let unpacked = result.unwrap();
    apply_modes(&dir, &unpacked, false).unwrap();
    let opt = format!("opt/{NAME}");
    for path in files.keys() {
        let mode = fs::metadata(dir.join(path)).unwrap().mode() & 0o7777;
        let want = match path.strip_prefix(&format!("{opt}/")) {
            Some("chrome-sandbox") => 0o4755,
            Some(n) if EXECUTABLES.contains(&n) => 0o755,
            _ => 0o644,
        };
        assert_eq!(mode, want, "{path}");
    }
    for d in &unpacked.dirs {
        assert_eq!(
            fs::metadata(dir.join(d)).unwrap().mode() & 0o7777,
            0o755,
            "{d}"
        );
    }
    // Only chrome-sandbox is ever setuid.
    let setuid: Vec<&String> = files.keys().filter(|p| mode_of(p) & 0o7000 != 0).collect();
    assert_eq!(setuid, vec![&format!("{opt}/chrome-sandbox")]);
}

#[test]
fn every_executable_of_the_tree_is_0755() {
    for name in EXECUTABLES {
        assert_eq!(mode_of(&format!("opt/{NAME}/{name}")), 0o755, "{name}");
    }
    assert_eq!(mode_of(&format!("opt/{NAME}/libcef-manifest.json")), 0o644);
    assert_eq!(mode_of(&format!("opt/{NAME}/locales/{NAME}")), 0o644);
    assert_eq!(
        mode_of(&format!("usr/share/applications/{APP_ID}.desktop")),
        0o644
    );
}

#[test]
fn a_file_the_manifest_does_not_list_is_refused() {
    let mut files = tree("1.2.3");
    files.insert(format!("opt/{NAME}/extra.so"), b"planted".to_vec());
    assert!(refusal(&files).contains("does not list"));
}

#[test]
fn a_listed_file_that_is_missing_or_changed_is_refused() {
    let mut files = tree("1.2.3");
    files.remove(&format!("opt/{NAME}/resources.pak"));
    assert!(refusal(&files).contains("does not hold"));
    let mut files = tree("1.2.3");
    files.insert(format!("opt/{NAME}/libcef.so"), b"changed".to_vec());
    assert!(refusal(&files).contains("does not match"));
}

#[test]
fn a_required_file_that_is_missing_is_refused_even_when_listed_consistently() {
    for name in REQUIRED.iter().filter(|n| **n != MANIFEST) {
        let mut files = tree("1.2.3");
        files.remove(&format!("opt/{NAME}/{name}"));
        let files = with_manifest(files);
        assert!(
            refusal(&files).contains(&format!("has no {name}")),
            "{name}"
        );
    }
    let mut files = tree("1.2.3");
    files.remove(&format!("opt/{NAME}/MANIFEST.sha256"));
    assert!(refusal(&files).contains("has no MANIFEST.sha256"));
}

#[test]
fn paths_outside_the_tree_are_refused() {
    for path in [
        "etc/passwd".to_string(),
        "usr/bin/sh".to_string(),
        format!("usr/bin/{NAME}"),
        "usr/lib/libc.so.6".to_string(),
        "usr/share/applications/other.desktop".to_string(),
        "usr/share/polkit-1/actions/x.policy".to_string(),
        format!("usr/share/icons/hicolor/48x47/apps/{APP_ID}.png"),
        "usr/share/icons/hicolor/48x48/apps/other.png".to_string(),
        format!("usr/share/icons/hicolor/scalable/apps/{APP_ID}.png"),
        format!("opt/{NAME}/sub/file"),
        format!("opt/{NAME}/locales/sub/file"),
        "opt/other/file".to_string(),
        "AppRun2".to_string(),
        "lib/x".to_string(),
    ] {
        let mut files = tree("1.2.3");
        files.insert(path.clone(), b"x".to_vec());
        let files = with_manifest(files);
        let why = refusal(&files);
        assert!(
            why.contains("not part of the browser's install tree"),
            "{path}: {why}"
        );
    }
}

#[test]
fn scaffolding_must_be_files() {
    let files = tree("1.2.3");
    let mut all: BTreeMap<String, Vec<u8>> = files.clone();
    all.insert(format!("{APP_ID}.desktop"), b"x".to_vec());
    all.insert(".DirIcon".to_string(), b"x".to_vec());
    all.insert(format!("{APP_ID}.png"), b"x".to_vec());
    // AppRun as a directory holding a file.
    all.insert("AppRun/inner".to_string(), b"x".to_vec());
    let mut image = testutil::runtime();
    image.extend(testutil::squashfs(&all));
    let (_, result) = unpack_image(&image);
    assert!(result.unwrap_err().0.contains("is not a file"));
}

#[test]
fn build_info_must_name_the_product_and_a_release_version() {
    for (text, why) in [
        (
            r#"{"name":"other","base_version":"1.2.3"}"#,
            "does not name",
        ),
        (
            format!(r#"{{"name":"{NAME}"}}"#).as_str(),
            "no base_version",
        ),
        (
            format!(r#"{{"name":"{NAME}","base_version":"1.2"}}"#).as_str(),
            "version",
        ),
        (
            format!(r#"{{"name":"{NAME}","base_version":"1.2.3-rc.01"}}"#).as_str(),
            "leading zero",
        ),
        ("not json", "not valid JSON"),
    ] {
        let mut files = tree("1.2.3");
        files.insert(
            format!("opt/{NAME}/build-info.json"),
            text.as_bytes().to_vec(),
        );
        let files = with_manifest(files);
        let got = refusal(&files);
        assert!(got.contains(why), "{text}: {got}");
    }
}

#[test]
fn the_runtime_header_is_checked() {
    let image = testutil::image(&tree("1.2.3"));
    let mut not_elf = image.clone();
    not_elf[0] = b'M';
    assert!(
        unpack_image(&not_elf)
            .1
            .unwrap_err()
            .0
            .contains("ELF header")
    );
    let mut elf32 = image.clone();
    elf32[4] = 1;
    assert!(unpack_image(&elf32).1.unwrap_err().0.contains("64-bit"));
    let mut big_endian = image.clone();
    big_endian[5] = 2;
    assert!(
        unpack_image(&big_endian)
            .1
            .unwrap_err()
            .0
            .contains("64-bit")
    );
    let mut past = image.clone();
    past[0x28..0x30].copy_from_slice(&u64::MAX.to_le_bytes());
    assert!(
        unpack_image(&past)
            .1
            .unwrap_err()
            .0
            .contains("past the file")
    );
    let mut header = [0u8; 64];
    header.copy_from_slice(&image[..64]);
    assert_eq!(elf_end(&header, image.len() as u64), Ok(256));
    assert!(elf_end(&header, 256).is_err());
    // A runtime that ends where the image should start, pointing into itself.
    let mut short = header;
    short[0x28..0x30].copy_from_slice(&0u64.to_le_bytes());
    short[0x3c..0x3e].copy_from_slice(&0u16.to_le_bytes());
    assert!(elf_end(&short, 1000).is_err());
}

#[test]
fn the_manifest_list_is_parsed_strictly() {
    let hash = "ab".repeat(32);
    assert_eq!(parse_manifest(&format!("{hash}  a/b\n")).unwrap().len(), 1);
    for text in [
        String::new(),
        format!("{hash} a/b"),
        format!("{}  a/b", "AB".repeat(32)),
        format!("{}  a/b", "ab".repeat(31)),
        format!("{hash}  a/b\n{hash}  a/b\n"),
        "zz  a".to_string(),
    ] {
        assert!(parse_manifest(&text).is_err(), "{text:?}");
    }
}

#[test]
fn shared_files_are_only_the_desktop_file_icons_and_metainfo() {
    assert!(is_shared_file(&format!(
        "usr/share/applications/{APP_ID}.desktop"
    )));
    assert!(is_shared_file(&format!(
        "usr/share/metainfo/{APP_ID}.metainfo.xml"
    )));
    assert!(is_shared_file(&format!(
        "usr/share/icons/hicolor/512x512/apps/{APP_ID}.png"
    )));
    assert!(is_shared_file(&format!(
        "usr/share/icons/hicolor/scalable/apps/{APP_ID}.svg"
    )));
    for path in [
        format!("usr/share/icons/hicolor/../apps/{APP_ID}.png"),
        format!("usr/share/icons/hicolor/x/apps/{APP_ID}.png"),
        format!("usr/share/icons/hicolor/99999x99999/apps/{APP_ID}.png"),
        format!("usr/share/applications/../../bin/{APP_ID}.desktop"),
        format!("/usr/share/applications/{APP_ID}.desktop"),
        format!("usr/share/applications/{APP_ID}.desktop/x"),
        format!("opt/{NAME}/{NAME}"),
    ] {
        assert!(!is_shared_file(&path), "{path}");
    }
}
