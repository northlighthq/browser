//! Runs the `maintainer` binary on throwaway directories: the scriptlet and release
//! manifests, checked with the `package` crate the browser verifies them with.
//! Passphrases come from files (standard input is not a terminal here); each key file
//! costs a few Argon2id runs at production costs.
#![allow(
    clippy::unwrap_used,
    reason = "test helpers stop at the failing line like the tests that call them"
)]

use package::key::SigningKey;
use package::keyfile::{self, NONCE_LEN, SALT_LEN};
use sha2::Digest;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

/// A directory under the system's temporary directory, removed when dropped.
struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Scratch {
        let dir =
            std::env::temp_dir().join(format!("maintainer-test-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Scratch(dir)
    }

    fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }

    fn write(&self, name: &str, contents: &[u8]) -> PathBuf {
        let path = self.path(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, contents).unwrap();
        path
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn maintainer(dir: &Scratch, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_maintainer"))
        .args(args)
        .current_dir(&dir.0)
        .stdin(Stdio::null())
        .output()
        .unwrap()
}

fn ok(output: Output) -> String {
    assert!(
        output.status.success(),
        "failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

fn failed(output: Output, code: i32) -> String {
    assert_eq!(
        output.status.code(),
        Some(code),
        "stdout: {}",
        String::from_utf8_lossy(&output.stdout)
    );
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(stderr.starts_with("error: "), "{stderr}");
    stderr
}

/// Writes the key file `name`, sealed with the passphrase in `passphrase` as
/// `devkit key new` seals one. The seed, salt and nonce come from the name, so each name
/// is a key of its own.
fn new_key(dir: &Scratch, name: &str) -> PathBuf {
    dir.write("passphrase", b"correct horse battery staple\n");
    let digest: [u8; 32] = sha2::Sha256::digest(name.as_bytes()).into();
    let key = SigningKey::from_seed(&digest);
    let salt: [u8; SALT_LEN] = digest[..SALT_LEN].try_into().unwrap();
    let nonce: [u8; NONCE_LEN] = digest[32 - NONCE_LEN..].try_into().unwrap();
    let sealed = keyfile::seal(&key, "correct horse battery staple", &salt, &nonce).unwrap();
    dir.write(name, &sealed)
}

fn public_key(path: &Path) -> package::key::PublicKey {
    keyfile::public_key(&fs::read(path).unwrap()).unwrap()
}

/// Runs `git` in `dir`, failing the test with git's message.
fn git(dir: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args([
            "-c",
            "user.name=test",
            "-c",
            "user.email=test@example.invalid",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        // Fails with the OS error (NotFound) where git is missing: these tests need it.
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().to_string()
}

/// A checkout in uBlock Origin's layout with hand-written modules (no uBlock Origin
/// code), committed; returns its directory and commit.
fn resource_checkout(dir: &Scratch) -> (PathBuf, String) {
    dir.write(
        "checkout/src/js/resources/base.js",
        b"export const registerScriptlet = () => {};\n",
    );
    dir.write(
        "checkout/src/js/resources/mark.js",
        b"import { registerScriptlet } from './base.js';\nimport { parse } from '../parser.js';\nfunction mark() { parse(); }\nregisterScriptlet(mark, { name: 'mark.js' });\n",
    );
    dir.write("checkout/src/js/parser.js", b"export function parse() {}\n");
    dir.write(
        "checkout/src/js/unrelated.js",
        b"export const notDownloaded = 1;\n",
    );
    let checkout = dir.path("checkout");
    git(&checkout, &["init", "-q"]);
    git(&checkout, &["add", "."]);
    git(&checkout, &["commit", "-q", "-m", "one"]);
    let commit = git(&checkout, &["rev-parse", "HEAD"]);
    (checkout, commit)
}

fn sha256_of(path: &Path) -> [u8; 32] {
    sha2::Sha256::digest(fs::read(path).unwrap()).into()
}

fn opened_manifest(dir: &Scratch, key: &Path) -> package::resources::Manifest {
    let bytes = fs::read(dir.path("out/scriptlets-manifest.json")).unwrap();
    let signature = fs::read(dir.path("out/scriptlets-manifest.json.sig")).unwrap();
    package::resources::open(&bytes, &signature, &public_key(key)).unwrap()
}

#[test]
fn scriptlets_add_signs_a_manifest_of_a_clean_checkout() {
    let dir = Scratch::new("scriptlets");
    let key = new_key(&dir, "project.key");
    let (checkout, first) = resource_checkout(&dir);
    let passphrase = dir.path("passphrase");
    let add = |version: &str, commit: &str| {
        maintainer(
            &dir,
            &[
                "scriptlets",
                "add",
                "out",
                checkout.to_str().unwrap(),
                "--version",
                version,
                "--commit",
                commit,
                "--key",
                "project.key",
                "--passphrase-file",
                passphrase.to_str().unwrap(),
            ],
        )
    };
    ok(add("1.0.0", &first));
    let manifest = opened_manifest(&dir, &key);
    assert_eq!(manifest.serial, 1);
    assert_eq!(manifest.releases.len(), 1);
    let release = &manifest.releases[0];
    assert_eq!(
        (release.version.as_str(), release.commit.as_str()),
        ("1.0.0", first.as_str())
    );
    // The resource modules and what they import, never the rest of the repository.
    let expected: Vec<(String, [u8; 32])> = [
        "src/js/parser.js",
        "src/js/resources/base.js",
        "src/js/resources/mark.js",
    ]
    .iter()
    .map(|p| (p.to_string(), sha256_of(&checkout.join(p))))
    .collect();
    assert_eq!(release.files, expected);

    // A checkout that is not at the named commit, or not clean, is refused.
    let wrong = "0".repeat(40);
    assert!(failed(add("1.0.1", &wrong), 1).contains("not the reviewed commit"));
    fs::write(
        checkout.join("src/js/parser.js"),
        "export function parse() { evil(); }\n",
    )
    .unwrap();
    assert!(failed(add("1.0.1", &first), 1).contains("has changes in src/js"));
    git(&checkout, &["commit", "-q", "-am", "two"]);
    let second = git(&checkout, &["rev-parse", "HEAD"]);
    assert_eq!(
        opened_manifest(&dir, &key).serial,
        1,
        "a refused run changed the manifest"
    );

    // A new release goes first, the serial rises, the old release stays.
    ok(add("1.0.1", &second));
    let manifest = opened_manifest(&dir, &key);
    assert_eq!(manifest.serial, 2);
    let commits: Vec<&str> = manifest
        .releases
        .iter()
        .map(|r| r.commit.as_str())
        .collect();
    assert_eq!(commits, [second.as_str(), first.as_str()]);

    // Another key cannot add to a manifest signed with the project's.
    new_key(&dir, "other.key");
    let other = maintainer(
        &dir,
        &[
            "scriptlets",
            "add",
            "out",
            checkout.to_str().unwrap(),
            "--version",
            "1.0.2",
            "--commit",
            &second,
            "--key",
            "other.key",
            "--passphrase-file",
            passphrase.to_str().unwrap(),
        ],
    );
    assert!(failed(other, 1).contains("signature"));
}

#[test]
fn scriptlets_remove_revokes_a_release_and_signs_the_rest_again() {
    let dir = Scratch::new("scriptlets-remove");
    let key = new_key(&dir, "project.key");
    let (checkout, first) = resource_checkout(&dir);
    let passphrase = dir.path("passphrase");
    let passphrase = passphrase.to_str().unwrap();
    let add = |version: &str, commit: &str| {
        maintainer(
            &dir,
            &[
                "scriptlets",
                "add",
                "out",
                checkout.to_str().unwrap(),
                "--version",
                version,
                "--commit",
                commit,
                "--key",
                "project.key",
                "--passphrase-file",
                passphrase,
            ],
        )
    };
    let remove = |commit: &str| {
        maintainer(
            &dir,
            &[
                "scriptlets",
                "remove",
                "out",
                "--commit",
                commit,
                "--key",
                "project.key",
                "--passphrase-file",
                passphrase,
            ],
        )
    };
    ok(add("1.0.0", &first));
    // The only release cannot go: a manifest lists at least one.
    assert!(failed(remove(&first), 1).contains("only release"));
    fs::write(
        checkout.join("src/js/parser.js"),
        "export function parse() { evil(); }\n",
    )
    .unwrap();
    git(&checkout, &["commit", "-q", "-am", "two"]);
    let bad = git(&checkout, &["rev-parse", "HEAD"]);
    ok(add("1.0.1", &bad));
    assert_eq!(opened_manifest(&dir, &key).serial, 2);

    // The bad release is revoked: the rest stays, the serial rises, and it verifies.
    ok(remove(&bad));
    let manifest = opened_manifest(&dir, &key);
    assert_eq!(manifest.serial, 3);
    let commits: Vec<&str> = manifest
        .releases
        .iter()
        .map(|r| r.commit.as_str())
        .collect();
    assert_eq!(commits, [first.as_str()]);

    // A commit the manifest does not list is refused, and changes nothing.
    assert!(failed(remove(&bad), 1).contains("lists no release"));
    assert!(failed(remove("not-a-commit"), 2).contains("commit"));
    assert_eq!(opened_manifest(&dir, &key).serial, 3);
}

fn opened_releases(dir: &Scratch, root: &Path) -> package::releases::Manifest {
    let bytes = fs::read(dir.path("out/releases.json")).unwrap();
    let signature = fs::read(dir.path("out/releases.json.sig")).unwrap();
    package::releases::open(&bytes, &signature, &public_key(root)).unwrap()
}

/// `maintainer release delegate out --root <root> --to <to> <extra>`.
fn release_delegate(dir: &Scratch, root: &str, to: &str, extra: &[&str]) -> Output {
    let passphrase = dir.path("passphrase");
    let mut args = vec!["release", "delegate", "out", "--root", root, "--to", to];
    args.extend_from_slice(extra);
    args.extend_from_slice(&["--passphrase-file", passphrase.to_str().unwrap()]);
    maintainer(dir, &args)
}

/// `maintainer release add out <files> --version <v> --channel stable --arch x86_64 ...`,
/// signed with `key`.
fn release_add(dir: &Scratch, key: &str, version: &str, files: &[&str]) -> Output {
    let passphrase = dir.path("passphrase");
    let mut args = vec!["release", "add", "out"];
    args.extend_from_slice(files);
    args.extend_from_slice(&[
        "--version",
        version,
        "--date",
        "2026-12-05",
        "--notes",
        "https://example.org/releases",
        "--minimum",
        "0.9.0",
        "--channel",
        "stable",
        "--arch",
        "x86_64",
        "--key",
        key,
        "--passphrase-file",
        passphrase.to_str().unwrap(),
    ]);
    maintainer(dir, &args)
}

#[test]
fn release_add_lists_built_files_with_computed_sizes_and_hashes() {
    use package::releases::{Arch, Kind};
    let dir = Scratch::new("release-add");
    let root = new_key(&dir, "root.key");
    let key = new_key(&dir, "release.key");
    let tarball = dir.write("dist/browser-1.0.0-x86_64.tar.zst", b"the install tree");
    let deb = dir.write("dist/browser_1.0.0_amd64.deb", b"a debian package, longer");
    // Nothing is signed before the root key delegates to the release key.
    let error = failed(
        release_add(&dir, "release.key", "1.0.0", &[deb.to_str().unwrap()]),
        1,
    );
    assert!(
        error.contains("delegate to the release key first"),
        "{error}"
    );
    ok(release_delegate(&dir, "root.key", "release.key", &[]));
    ok(release_add(
        &dir,
        "release.key",
        "1.0.0",
        &[deb.to_str().unwrap(), tarball.to_str().unwrap()],
    ));
    let manifest = opened_releases(&dir, &root);
    assert_eq!(manifest.serial, 1);
    assert_eq!(manifest.arch, Arch::X86_64);
    assert_eq!(manifest.channel, package::releases::Channel::Stable);
    assert_eq!(*manifest.key(), public_key(&key));
    assert_eq!(manifest.delegation.serial, 1);
    assert_eq!(manifest.expires - manifest.generated, 7 * 86_400);
    let release = manifest.newest();
    assert_eq!(release.version.to_string(), "1.0.0");
    assert_eq!(release.minimum.to_string(), "0.9.0");
    assert_eq!(release.notes, "https://example.org/releases");
    let listed: Vec<(Kind, &str, u64, [u8; 32])> = release
        .artifacts
        .iter()
        .map(|a| (a.kind, a.file.as_str(), a.size, a.sha256))
        .collect();
    assert_eq!(
        listed,
        [
            (
                Kind::Tarball,
                "browser-1.0.0-x86_64.tar.zst",
                16,
                sha256_of(&tarball)
            ),
            (Kind::Deb, "browser_1.0.0_amd64.deb", 24, sha256_of(&deb)),
        ]
    );

    // A newer release goes first, an older one after it; the serial rises each time.
    let rpm = dir.write("dist/browser-1.1.0.x86_64.rpm", b"rpm");
    ok(release_add(
        &dir,
        "release.key",
        "1.1.0",
        &[rpm.to_str().unwrap()],
    ));
    let appimage = dir.write("dist/browser-0.9.5-x86_64.AppImage", b"appimage");
    ok(release_add(
        &dir,
        "release.key",
        "0.9.5",
        &[appimage.to_str().unwrap()],
    ));
    let manifest = opened_releases(&dir, &root);
    assert_eq!(manifest.serial, 3);
    let versions: Vec<String> = manifest
        .releases
        .iter()
        .map(|r| r.version.to_string())
        .collect();
    assert_eq!(versions, ["1.1.0", "1.0.0", "0.9.5"]);

    // Refused, leaving the manifest as it was: a version already listed, a file of no
    // known kind, two files of one kind, an empty file, a key not delegated to,
    // another architecture or channel.
    let tarball = tarball.to_str().unwrap();
    let stray = dir.write("dist/SHA256SUMS", b"sums");
    let empty = dir.write("dist/browser-2.0.0.deb", b"");
    let second_deb = dir.write("dist/browser-2.0.0-alt.deb", b"another deb");
    let error = failed(release_add(&dir, "release.key", "1.0.0", &[tarball]), 1);
    assert!(error.contains("already in the manifest"), "{error}");
    let error = failed(
        release_add(&dir, "release.key", "2.0.0", &[stray.to_str().unwrap()]),
        1,
    );
    assert!(error.contains("is not a release file"), "{error}");
    let error = failed(
        release_add(
            &dir,
            "release.key",
            "2.0.0",
            &[deb.to_str().unwrap(), second_deb.to_str().unwrap()],
        ),
        1,
    );
    assert!(error.contains("more than one deb file"), "{error}");
    let error = failed(
        release_add(&dir, "release.key", "2.0.0", &[empty.to_str().unwrap()]),
        1,
    );
    assert!(error.contains("is empty"), "{error}");
    new_key(&dir, "other.key");
    let error = failed(release_add(&dir, "other.key", "2.0.0", &[tarball]), 1);
    assert!(error.contains("delegates to the key"), "{error}");
    let passphrase = dir.path("passphrase");
    let error = failed(
        maintainer(
            &dir,
            &[
                "release",
                "add",
                "out",
                tarball,
                "--version",
                "2.0.0",
                "--date",
                "2026-12-05",
                "--notes",
                "https://example.org/releases",
                "--minimum",
                "0.9.0",
                "--arch",
                "aarch64",
                "--key",
                "release.key",
                "--passphrase-file",
                passphrase.to_str().unwrap(),
            ],
        ),
        1,
    );
    assert!(error.contains("is for x86_64, not aarch64"), "{error}");
    let error = failed(
        maintainer(
            &dir,
            &[
                "release",
                "add",
                "out",
                tarball,
                "--version",
                "2.0.0",
                "--date",
                "2026-12-05",
                "--notes",
                "https://example.org/releases",
                "--minimum",
                "0.9.0",
                "--channel",
                "beta",
                "--key",
                "release.key",
                "--passphrase-file",
                passphrase.to_str().unwrap(),
            ],
        ),
        1,
    );
    assert!(
        error.contains("is for the stable channel, not beta"),
        "{error}"
    );
    assert_eq!(opened_releases(&dir, &root).serial, 3);
}

#[test]
fn a_new_release_manifest_is_for_the_channel_named_and_needs_one() {
    let dir = Scratch::new("release-channel");
    let root = new_key(&dir, "root.key");
    new_key(&dir, "release.key");
    ok(release_delegate(&dir, "root.key", "release.key", &[]));
    let deb = dir.write("dist/browser_1.0.0_amd64.deb", b"deb");
    let passphrase = dir.path("passphrase");
    let add = |channel: Option<&str>| {
        let mut args = vec![
            "release",
            "add",
            "out",
            deb.to_str().unwrap(),
            "--version",
            "1.0.0",
            "--date",
            "2026-12-05",
            "--notes",
            "https://example.org/releases",
            "--minimum",
            "0.9.0",
            "--arch",
            "x86_64",
            "--key",
            "release.key",
            "--passphrase-file",
            passphrase.to_str().unwrap(),
        ];
        if let Some(channel) = channel {
            args.extend_from_slice(&["--channel", channel]);
        }
        maintainer(&dir, &args)
    };
    let error = failed(add(None), 2);
    assert!(
        error.contains("--channel is required for a new manifest"),
        "{error}"
    );
    assert!(!dir.path("out/releases.json").exists());
    ok(add(Some("beta")));
    let manifest = opened_releases(&dir, &root);
    assert_eq!(manifest.channel, package::releases::Channel::Beta);
    // Signed again, it stays the beta channel's.
    ok(maintainer(
        &dir,
        &[
            "release",
            "sign",
            "out",
            "--key",
            "release.key",
            "--passphrase-file",
            passphrase.to_str().unwrap(),
        ],
    ));
    let manifest = opened_releases(&dir, &root);
    assert_eq!(manifest.serial, 2);
    assert_eq!(manifest.channel, package::releases::Channel::Beta);
}

#[test]
fn release_sign_renews_the_manifest_and_a_new_delegation_replaces_the_release_key() {
    let dir = Scratch::new("release-sign");
    let root = new_key(&dir, "root.key");
    let old = new_key(&dir, "old.key");
    let passphrase = dir.path("passphrase");
    let passphrase = passphrase.to_str().unwrap();
    let sign = |key: &str, extra: &[&str]| {
        let mut args = vec!["release", "sign", "out", "--key", key];
        args.extend_from_slice(extra);
        args.extend_from_slice(&["--passphrase-file", passphrase]);
        maintainer(&dir, &args)
    };
    ok(release_delegate(
        &dir,
        "root.key",
        "old.key",
        &["--days", "100"],
    ));
    let error = failed(sign("old.key", &[]), 1);
    assert!(error.contains("add a release first"), "{error}");
    let deb = dir.write("dist/browser_1.0.0_amd64.deb", b"deb");
    ok(release_add(
        &dir,
        "old.key",
        "1.0.0",
        &[deb.to_str().unwrap()],
    ));
    let first = opened_releases(&dir, &root);
    assert_eq!(*first.key(), public_key(&old));
    // Delegated a moment before the manifest was signed.
    let runs = first.delegation.expires - first.generated;
    assert!(
        (100 * 86_400 - 120..=100 * 86_400).contains(&runs),
        "{runs}"
    );
    ok(sign("old.key", &["--days", "14"]));
    let renewed = opened_releases(&dir, &root);
    assert_eq!(renewed.serial, 2);
    assert_eq!(renewed.releases, first.releases);
    assert_eq!(renewed.expires - renewed.generated, 14 * 86_400);

    // The root delegates to a new release key: the old one can sign no more, the new
    // one carries on the serials with the higher delegation.
    let new = new_key(&dir, "new.key");
    ok(release_delegate(&dir, "root.key", "new.key", &[]));
    let error = failed(sign("old.key", &[]), 1);
    assert!(error.contains("delegates to the key"), "{error}");
    ok(sign("new.key", &[]));
    let replaced = opened_releases(&dir, &root);
    assert_eq!(*replaced.key(), public_key(&new));
    assert_eq!(replaced.delegation.serial, 2);
    assert_eq!(replaced.serial, 3);
    assert_eq!(replaced.releases, first.releases);

    // Refused: a delegation by another root key, to the root key itself, and a
    // manifest that would outlive its delegation.
    new_key(&dir, "other-root.key");
    let error = failed(release_delegate(&dir, "other-root.key", "new.key", &[]), 1);
    assert!(error.contains("browsers know only one root key"), "{error}");
    let error = failed(release_delegate(&dir, "root.key", "root.key", &[]), 1);
    assert!(error.contains("only signs delegations"), "{error}");
    ok(release_delegate(
        &dir,
        "root.key",
        "new.key",
        &["--days", "3"],
    ));
    let error = failed(sign("new.key", &[]), 1);
    assert!(error.contains("before the manifest would"), "{error}");
    assert_eq!(opened_releases(&dir, &root).serial, 3);
}

#[test]
fn release_command_line_mistakes_are_usage_errors() {
    let dir = Scratch::new("release-usage");
    new_key(&dir, "release.key");
    let file = dir.write("browser_1.0.0_amd64.deb", b"deb");
    let file = file.to_str().unwrap();
    let common = ["--notes", "https://example.org/n", "--key", "release.key"];
    for (extra, why) in [
        (
            vec![
                "out",
                file,
                "--version",
                "1.0.0+build",
                "--minimum",
                "1.0.0",
                "--date",
                "2026-12-05",
            ],
            "build metadata",
        ),
        (
            vec![
                "out",
                file,
                "--version",
                "1.0.0",
                "--minimum",
                "1.1.0",
                "--date",
                "2026-12-05",
            ],
            "newer than the release",
        ),
        (
            vec!["out", file, "--minimum", "1.0.0", "--date", "2026-12-05"],
            "--version is required",
        ),
        (
            vec![
                "out",
                "--version",
                "1.0.0",
                "--minimum",
                "1.0.0",
                "--date",
                "2026-12-05",
            ],
            "at least 2",
        ),
        (
            vec![
                "out",
                file,
                "--version",
                "1.0.0",
                "--minimum",
                "1.0.0",
                "--date",
                "05/12/2026",
            ],
            "YYYY-MM-DD",
        ),
        (
            vec![
                "out",
                file,
                "--version",
                "1.0.0",
                "--minimum",
                "1.0.0",
                "--date",
                "2026-12-05",
                "--arch",
                "arm64",
            ],
            "--arch must be one of x86_64, aarch64",
        ),
        (
            vec![
                "out",
                file,
                "--version",
                "1.0.0",
                "--minimum",
                "1.0.0",
                "--date",
                "2026-12-05",
                "--channel",
                "Stable",
            ],
            "--channel must be one of stable, beta, nightly",
        ),
    ] {
        let mut args = vec!["release", "add"];
        args.extend(extra);
        args.extend(common);
        let error = failed(maintainer(&dir, &args), 2);
        assert!(
            error.contains(why) && error.contains("usage:"),
            "{why}: {error}"
        );
    }
    let error = failed(
        maintainer(
            &dir,
            &[
                "release",
                "sign",
                "out",
                "--key",
                "release.key",
                "--days",
                "15",
            ],
        ),
        2,
    );
    assert!(
        error.contains("--days must be a whole number from 1 to 14"),
        "{error}"
    );
    let error = failed(
        maintainer(
            &dir,
            &[
                "release",
                "delegate",
                "out",
                "--root",
                "release.key",
                "--to",
                "release.key",
                "--days",
                "401",
            ],
        ),
        2,
    );
    assert!(error.contains("from 1 to 400"), "{error}");
    let error = failed(
        maintainer(
            &dir,
            &["release", "delegate", "out", "--root", "release.key"],
        ),
        2,
    );
    assert!(error.contains("--to is required"), "{error}");
}

#[test]
fn release_embed_appends_the_signed_manifest_to_the_appimage_it_lists() {
    use package::releases::{Kind, embedded_tail_len, split_embedded};
    let dir = Scratch::new("release-embed");
    let root = new_key(&dir, "root.key");
    new_key(&dir, "release.key");
    let image = dir.write(
        "dist/browser-1.0.0-x86_64.AppImage",
        b"\x7fELF runtime and squashfs image",
    );
    let other = dir.write("dist/browser-1.0.1-x86_64.AppImage", b"another build");
    let image_arg = image.to_str().unwrap();
    let embed =
        |file: &str, out: &str| maintainer(&dir, &["release", "embed", "out", file, "--out", out]);
    // Nothing to embed before a delegation and a manifest exist.
    assert!(failed(embed(image_arg, "published.AppImage"), 1).contains("delegate"));
    ok(release_delegate(&dir, "root.key", "release.key", &[]));
    assert!(failed(embed(image_arg, "published.AppImage"), 1).contains("add the release first"));
    ok(release_add(&dir, "release.key", "1.0.0", &[image_arg]));
    // A file the manifest does not list is refused: the installer would refuse it.
    let error = failed(embed(other.to_str().unwrap(), "published.AppImage"), 1);
    assert!(error.contains("does not list"), "{error}");
    ok(embed(image_arg, "published.AppImage"));
    let published = fs::read(dir.path("published.AppImage")).unwrap();
    let original = fs::read(&image).unwrap();
    assert!(published.starts_with(&original));
    let tail = &published[published.len() - embedded_tail_len(published.len() as u64)..];
    let embedded = split_embedded(published.len() as u64, tail)
        .unwrap()
        .unwrap();
    assert_eq!(embedded.image_len, original.len() as u64);
    let manifest =
        package::releases::open(embedded.manifest, embedded.signature, &public_key(&root)).unwrap();
    assert!(
        manifest
            .release_of(Kind::AppImage, original.len() as u64, &sha256_of(&image))
            .is_some()
    );
    // A file that carries a manifest already is not given a second one.
    let again = dir.path("published.AppImage");
    let error = failed(embed(again.to_str().unwrap(), "twice.AppImage"), 1);
    assert!(
        error.contains("does not list") || error.contains("already"),
        "{error}"
    );
}
