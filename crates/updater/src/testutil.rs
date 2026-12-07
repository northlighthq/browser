//! Test AppImages: a stand-in runtime, a squashfs image of a small install tree written
//! by hand (`squashfs::tests::Writer`), and a release manifest signed with throwaway
//! keys appended after it.

use crate::squashfs::tests::{Child, Writer};
use crate::{APP_ID, NAME};
use package::key::SigningKey;
use package::releases::{self, Arch, Artifact, Channel, Delegation, Kind, Manifest, Release};
use package::version::Version;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// A new empty scratch directory for one test.
pub fn scratch(name: &str) -> Scratch {
    use std::sync::atomic::{AtomicU32, Ordering};
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let dir = std::env::temp_dir().join(format!(
        "updater-test-{}-{}-{name}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    Scratch(dir)
}

/// A scratch directory, removed when the test drops it.
pub struct Scratch(PathBuf);

impl std::ops::Deref for Scratch {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.0
    }
}

impl AsRef<Path> for Scratch {
    fn as_ref(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A 256-byte stand-in for the AppImage runtime: an ELF header whose section header
/// table ends at byte 256.
pub fn runtime() -> Vec<u8> {
    let mut h = vec![0u8; 256];
    h[..4].copy_from_slice(b"\x7fELF");
    h[4] = 2;
    h[5] = 1;
    h[0x28..0x30].copy_from_slice(&128u64.to_le_bytes());
    h[0x3a..0x3c].copy_from_slice(&64u16.to_le_bytes());
    h[0x3c..0x3e].copy_from_slice(&2u16.to_le_bytes());
    h
}

/// The throwaway release root key.
pub fn root_key() -> SigningKey {
    SigningKey::from_seed(&[0x11; 32])
}

/// The throwaway release key it delegates to.
pub fn release_key() -> SigningKey {
    SigningKey::from_seed(&[0x22; 32])
}

/// The files of a small install tree of `version` (paths relative to `/`), with its
/// `MANIFEST.sha256` and `build-info.json`.
pub fn tree(version: &str) -> BTreeMap<String, Vec<u8>> {
    let opt = format!("opt/{NAME}");
    let mut files: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    for name in [
        NAME,
        "plugin-host",
        "plugin-host-js",
        "sealer",
        "updater",
        "libcef.so",
        "chrome-sandbox",
    ] {
        files.insert(
            format!("{opt}/{name}"),
            format!("{name} {version}").into_bytes(),
        );
    }
    files.insert(format!("{opt}/resources.pak"), vec![7u8; 9000]);
    files.insert(format!("{opt}/locales/en-US.pak"), b"en-US".to_vec());
    files.insert(
        format!("{opt}/build-info.json"),
        format!(r#"{{"name":"{NAME}","base_version":"{version}","version":"{version}+git"}}"#)
            .into_bytes(),
    );
    files.insert(
        format!("usr/share/applications/{APP_ID}.desktop"),
        b"[Desktop Entry]\n".to_vec(),
    );
    files.insert(
        format!("usr/share/icons/hicolor/48x48/apps/{APP_ID}.png"),
        b"png".to_vec(),
    );
    files.insert(
        format!("usr/share/icons/hicolor/scalable/apps/{APP_ID}.svg"),
        b"svg".to_vec(),
    );
    files.insert(
        format!("usr/share/metainfo/{APP_ID}.metainfo.xml"),
        b"<component/>".to_vec(),
    );
    with_manifest(files)
}

/// `files` with a `MANIFEST.sha256` listing every other file.
pub fn with_manifest(mut files: BTreeMap<String, Vec<u8>>) -> BTreeMap<String, Vec<u8>> {
    let manifest_path = format!("opt/{NAME}/MANIFEST.sha256");
    files.remove(&manifest_path);
    let text: String = files
        .iter()
        .map(|(p, b)| format!("{}  {p}\n", crate::hex(&crate::sha256(b))))
        .collect();
    files.insert(manifest_path, text.into_bytes());
    files
}

/// The AppImage scaffolding at the top of the image.
pub fn scaffolding() -> BTreeMap<String, Vec<u8>> {
    BTreeMap::from([
        ("AppRun".to_string(), b"#!/bin/sh\n".to_vec()),
        (".DirIcon".to_string(), b"png".to_vec()),
        (format!("{APP_ID}.desktop"), b"[Desktop Entry]\n".to_vec()),
        (format!("{APP_ID}.png"), b"png".to_vec()),
    ])
}

/// Writes the directory holding `files` (paths relative to it) and returns it.
fn write_dir(
    w: &mut Writer,
    files: &BTreeMap<String, Vec<u8>>,
    mode_of: &dyn Fn(&str) -> u16,
    prefix: &str,
) -> Child {
    let mut children: BTreeMap<String, BTreeMap<String, Vec<u8>>> = BTreeMap::new();
    let mut entries: Vec<(Vec<u8>, Child)> = Vec::new();
    for (path, bytes) in files {
        match path.split_once('/') {
            Some((dir, rest)) => {
                children
                    .entry(dir.to_string())
                    .or_default()
                    .insert(rest.to_string(), bytes.clone());
            }
            None => {
                let full = format!("{prefix}{path}");
                let child = if bytes.len() > 4096 && bytes.len() % 4096 != 0 {
                    w.file_with_fragment(bytes, true)
                } else {
                    w.file(bytes, mode_of(&full), true)
                };
                entries.push((path.as_bytes().to_vec(), child));
            }
        }
    }
    for (dir, inner) in &children {
        let child = write_dir(w, inner, mode_of, &format!("{prefix}{dir}/"));
        entries.push((dir.as_bytes().to_vec(), child));
    }
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    let refs: Vec<(&[u8], Child)> = entries.iter().map(|(n, c)| (n.as_slice(), *c)).collect();
    w.dir(&refs)
}

/// A squashfs image of `files` (paths relative to its root), file modes 0644.
pub fn squashfs(files: &BTreeMap<String, Vec<u8>>) -> Vec<u8> {
    squashfs_with_modes(files, &|_| 0o644)
}

/// A squashfs image of `files` with the modes `mode_of` gives.
pub fn squashfs_with_modes(
    files: &BTreeMap<String, Vec<u8>>,
    mode_of: &dyn Fn(&str) -> u16,
) -> Vec<u8> {
    let mut w = Writer::new();
    let root = write_dir(&mut w, files, mode_of, "");
    w.finish(root)
}

/// The runtime followed by an image of the scaffolding and `files`: an AppImage
/// without its manifest.
pub fn image(files: &BTreeMap<String, Vec<u8>>) -> Vec<u8> {
    let mut all = scaffolding();
    all.extend(files.iter().map(|(p, b)| (p.clone(), b.clone())));
    let mut out = runtime();
    out.extend(squashfs(&all));
    out
}

/// The delegation to [`release_key`] with `serial`, expiring at `expires`.
pub fn delegation(serial: u64, expires: i64) -> Delegation {
    Delegation::sign(&root_key(), release_key().public_key(), serial, expires)
}

/// A manifest listing `releases` (newest first): `(version, appimage bytes)`.
pub fn manifest(
    serial: u64,
    generated: i64,
    delegation: Delegation,
    releases: &[(&str, &[u8])],
) -> Manifest {
    Manifest {
        serial,
        generated,
        expires: generated + 7 * 86_400,
        channel: Channel::Stable,
        arch: Arch::from_name(std::env::consts::ARCH).unwrap(),
        delegation,
        releases: releases
            .iter()
            .map(|(v, image)| Release {
                version: Version::parse(v).unwrap(),
                date: "2026-12-05".to_string(),
                notes: format!("https://example.org/releases/{v}"),
                minimum: Version::parse("0.0.1").unwrap(),
                artifacts: vec![Artifact {
                    kind: Kind::AppImage,
                    file: format!("{NAME}-{v}-x86_64.AppImage"),
                    size: image.len() as u64,
                    sha256: crate::sha256(image),
                }],
            })
            .collect(),
    }
}

/// `image` with `manifest` signed by `key` appended.
pub fn embed(image: &[u8], manifest: &Manifest, key: &SigningKey) -> Vec<u8> {
    let bytes = manifest.to_json();
    let signature = releases::sign(&bytes, key);
    let mut out = image.to_vec();
    out.extend(releases::embedded_trailer(&bytes, &signature).unwrap());
    out
}

/// A moment while [`delegation`]s made with `NOW + 300 days` are current.
pub const NOW: i64 = 1_800_000_000;

/// A signed AppImage of `version` released alone.
pub fn release_appimage(version: &str) -> (Vec<u8>, Vec<u8>) {
    let image = image(&tree(version));
    let m = manifest(
        1,
        NOW - 3600,
        delegation(1, NOW + 300 * 86_400),
        &[(version, &image)],
    );
    (embed(&image, &m, &release_key()), image)
}

/// The source of releases the tests use: [`root_key`], HTTPS addresses, the files on
/// another host than the manifest.
pub fn source() -> crate::source::Source {
    crate::source::Source {
        root: root_key().public_key(),
        url: "https://releases.example.org/stable/releases.json".to_string(),
        files: "https://files.example.org/download/v{version}/{file}".to_string(),
        arch: Arch::from_name(std::env::consts::ARCH).unwrap(),
        channel: Channel::Stable,
        https_only: true,
    }
}

/// A system in a scratch directory, as the tests' user (no ownership changes); no
/// process runs from any directory, and `systemctl` always works.
pub fn host(root: &std::path::Path) -> crate::install::Host<'static> {
    crate::install::Host {
        layout: crate::install::Layout {
            root: root.to_path_buf(),
        },
        as_root: false,
        in_use: &|_| false,
        systemctl: &|_| Ok(()),
    }
}

/// Every entry below `root` except staging directories: its path, and its mode and
/// contents (a link's target), so that two calls show whether anything changed.
pub fn snapshot(root: &std::path::Path) -> BTreeMap<String, (u32, Vec<u8>)> {
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::MetadataExt;
    let mut out = BTreeMap::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).unwrap() {
            let entry = entry.unwrap();
            let path = entry.path();
            let rel = path
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .into_owned();
            if rel.starts_with(&format!("opt/.{NAME}-staging-")) {
                continue;
            }
            let meta = std::fs::symlink_metadata(&path).unwrap();
            let contents = if meta.file_type().is_symlink() {
                std::fs::read_link(&path)
                    .unwrap()
                    .as_os_str()
                    .as_bytes()
                    .to_vec()
            } else if meta.is_dir() {
                stack.push(path.clone());
                Vec::new()
            } else {
                std::fs::read(&path).unwrap()
            };
            out.insert(rel, (meta.mode(), contents));
        }
    }
    out
}

/// The staging directories left in `root/opt`.
pub fn staging_dirs(root: &std::path::Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(root.join("opt")) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|e| e.file_name().to_str().map(str::to_string))
        .filter(|n| n.starts_with(&format!(".{NAME}-staging-")))
        .collect()
}

/// A network of fixed answers, which records what was asked.
#[derive(Default)]
pub struct FakeNet {
    pub files: BTreeMap<String, Vec<u8>>,
    pub asked: std::cell::RefCell<Vec<String>>,
}

impl FakeNet {
    /// Serves `manifest` signed by `key` at the test source's address, and each
    /// `(file name, bytes)` at the release files' address of the release listing it.
    pub fn serving(manifest: &Manifest, key: &SigningKey, files: &[(&str, &[u8])]) -> FakeNet {
        let source = source();
        let bytes = manifest.to_json();
        let signature = releases::sign(&bytes, key);
        let mut net = FakeNet::default();
        net.files.insert(source.url.clone(), bytes);
        net.files
            .insert(format!("{}.sig", source.url), signature.to_vec());
        for (name, body) in files {
            let release = manifest
                .releases
                .iter()
                .find(|r| r.artifacts.iter().any(|a| a.file == *name))
                .expect("the manifest lists every file served");
            net.files
                .insert(source.file_url(&release.version, name), body.to_vec());
        }
        net
    }
}

impl crate::net::Net for FakeNet {
    fn get(&self, url: &str, max: u64) -> Result<Vec<u8>, String> {
        self.asked.borrow_mut().push(url.to_string());
        let body = self.files.get(url).ok_or_else(|| format!("{url}: 404"))?;
        if body.len() as u64 > max {
            return Err(format!("{url}: larger than {max} bytes"));
        }
        Ok(body.clone())
    }

    fn get_to(&self, url: &str, max: u64, out: &mut dyn std::io::Write) -> Result<u64, String> {
        let body = self.get(url, max)?;
        out.write_all(&body).map_err(|e| e.to_string())?;
        Ok(body.len() as u64)
    }
}
