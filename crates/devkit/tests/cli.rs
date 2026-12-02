//! Runs the `devkit` binary on throwaway directories: keys, rotation, packing and
//! signing, checked with the `package` crate the browser verifies packages with.
//! Passphrases come from files (standard input is not a terminal here); each key file
//! costs a few Argon2id runs at production costs.
#![allow(
    clippy::unwrap_used,
    reason = "test helpers stop at the failing line like the tests that call them"
)]

use package::container;
use package::keyfile;
use package::rotation::{KeyDecision, accept_key};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

/// A directory under the system's temporary directory, removed when dropped.
struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Scratch {
        let dir = std::env::temp_dir().join(format!("devkit-test-{}-{name}", std::process::id()));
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

fn devkit(dir: &Scratch, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_devkit"))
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

const MANIFEST: &str = r#"{
  "manifest_version": 1,
  "id": "org.example.weather",
  "name": "Weather",
  "version": "1.2.0",
  "api": 1,
  "description": "Current weather.",
  "publisher": { "name": "Example Org" },
  "icon": "icon.png"
}"#;

fn plugin_dir(dir: &Scratch) -> PathBuf {
    dir.write("plugin/plugin.json", MANIFEST.as_bytes());
    dir.write("plugin/icon.png", b"PNG");
    dir.write("plugin/widgets/now.json", b"{}");
    dir.write("plugin/licence.txt", b"MIT");
    dir.path("plugin")
}

fn new_key(dir: &Scratch, name: &str) -> PathBuf {
    let passphrase = dir.write("passphrase", b"correct horse battery staple\n");
    ok(devkit(
        dir,
        &[
            "key",
            "new",
            name,
            "--passphrase-file",
            passphrase.to_str().unwrap(),
        ],
    ));
    dir.path(name)
}

fn public_key(path: &Path) -> package::key::PublicKey {
    keyfile::public_key(&fs::read(path).unwrap()).unwrap()
}

#[test]
fn makes_a_key_and_shows_it() {
    let dir = Scratch::new("key");
    let key = new_key(&dir, "publisher.key");
    let file = fs::read(&key).unwrap();
    assert_eq!(file.len(), keyfile::KEY_FILE_LEN);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(&key).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    let public = public_key(&key);
    let shown = ok(devkit(&dir, &["key", "show", "publisher.key"]));
    assert!(shown.contains(&public.to_hex()), "{shown}");
    assert!(shown.contains(&public.fingerprint().to_string()), "{shown}");
    // The trailing line break of the passphrase file is not part of the passphrase.
    assert!(keyfile::open(&file, "correct horse battery staple").is_ok());

    // A key file is never overwritten.
    let error = failed(
        devkit(
            &dir,
            &[
                "key",
                "new",
                "publisher.key",
                "--passphrase-file",
                "passphrase",
            ],
        ),
        1,
    );
    assert!(error.contains("already exists"), "{error}");
    assert_eq!(fs::read(&key).unwrap(), file);
}

#[test]
fn packs_and_signs_a_plugin_directory() {
    let dir = Scratch::new("pack");
    plugin_dir(&dir);
    let key = new_key(&dir, "publisher.key");
    let out = ok(devkit(&dir, &["pack", "plugin"]));
    assert!(out.contains("not signed"), "{out}");
    let package_path = dir.path("org.example.weather-1.2.0.nlplugin");
    let unsigned = fs::read(&package_path).unwrap();
    assert!(container::read(&unsigned).unwrap().is_unsigned());

    ok(devkit(
        &dir,
        &[
            "sign",
            "--key",
            "publisher.key",
            "org.example.weather-1.2.0.nlplugin",
            "--passphrase-file",
            "passphrase",
        ],
    ));
    let signed = fs::read(&package_path).unwrap();
    let package = container::read(&signed).unwrap().verify().unwrap();
    assert_eq!(package.key(), &public_key(&key));
    assert_eq!(package.manifest(), MANIFEST.as_bytes());
    let paths: Vec<&str> = package.entries().iter().map(|e| e.path()).collect();
    assert_eq!(
        paths,
        ["plugin.json", "icon.png", "licence.txt", "widgets/now.json"]
    );
}

#[test]
fn a_wrong_passphrase_leaves_the_package_unsigned() {
    let dir = Scratch::new("wrong");
    plugin_dir(&dir);
    new_key(&dir, "publisher.key");
    ok(devkit(&dir, &["pack", "plugin", "--out", "out.nlplugin"]));
    let before = fs::read(dir.path("out.nlplugin")).unwrap();
    dir.write("wrong", b"incorrect");
    let error = failed(
        devkit(
            &dir,
            &[
                "sign",
                "--key",
                "publisher.key",
                "out.nlplugin",
                "--passphrase-file",
                "wrong",
            ],
        ),
        1,
    );
    assert!(error.contains("passphrase is wrong"), "{error}");
    assert_eq!(fs::read(dir.path("out.nlplugin")).unwrap(), before);
}

#[test]
fn pack_refuses_what_a_package_cannot_hold() {
    let dir = Scratch::new("refuse");
    plugin_dir(&dir);
    for (name, expected) in [
        ("plugin/Cargo.toml", "Cargo.toml"),
        ("plugin/src/lib.rs", "lib.rs"),
        ("plugin/Icon.png", "Icon.png"),
        ("plugin/a/b/c/d/e.json", "segments"),
        ("plugin/two.wasm", "more than one .wasm"),
    ] {
        let extra = dir.write(name, b"x");
        if name.ends_with(".wasm") {
            dir.write("plugin/one.wasm", b"x");
        }
        let error = failed(devkit(&dir, &["pack", "plugin", "--out", "x.nlplugin"]), 1);
        assert!(error.contains(expected), "{name}: {error}");
        fs::remove_file(&extra).unwrap();
        let _ = fs::remove_file(dir.path("plugin/one.wasm"));
        let _ = fs::remove_dir_all(dir.path("plugin/src"));
        let _ = fs::remove_dir_all(dir.path("plugin/a"));
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink("icon.png", dir.path("plugin/link.png")).unwrap();
        let error = failed(devkit(&dir, &["pack", "plugin", "--out", "x.nlplugin"]), 1);
        assert!(error.contains("link"), "{error}");
        fs::remove_file(dir.path("plugin/link.png")).unwrap();
    }
    fs::remove_file(dir.path("plugin/plugin.json")).unwrap();
    let error = failed(devkit(&dir, &["pack", "plugin", "--out", "x.nlplugin"]), 1);
    assert!(error.contains("plugin.json"), "{error}");
    assert!(!dir.path("x.nlplugin").exists());
}

#[test]
fn rotation_lets_a_new_key_sign_updates() {
    let dir = Scratch::new("rotate");
    let plugin = plugin_dir(&dir);
    let first = new_key(&dir, "first.key");
    let second = new_key(&dir, "second.key");
    let third = new_key(&dir, "third.key");
    let statement = plugin.join("key-rotation.json");
    let statement_arg = statement.to_str().unwrap();
    for (old, new) in [("first.key", "second.key"), ("second.key", "third.key")] {
        ok(devkit(
            &dir,
            &[
                "key",
                "rotate",
                "--old",
                old,
                "--new",
                new,
                "--id",
                "org.example.weather",
                "--out",
                statement_arg,
                "--passphrase-file",
                "passphrase",
            ],
        ));
    }
    ok(devkit(
        &dir,
        &["pack", "plugin", "--out", "update.nlplugin"],
    ));

    // Signing with a key the chain does not end at fails.
    let error = failed(
        devkit(
            &dir,
            &[
                "sign",
                "--key",
                "second.key",
                "update.nlplugin",
                "--passphrase-file",
                "passphrase",
            ],
        ),
        1,
    );
    assert!(error.contains("rotation"), "{error}");

    ok(devkit(
        &dir,
        &[
            "sign",
            "--key",
            "third.key",
            "update.nlplugin",
            "--passphrase-file",
            "passphrase",
        ],
    ));
    let bytes = fs::read(dir.path("update.nlplugin")).unwrap();
    let package = container::read(&bytes).unwrap().verify().unwrap();
    for pinned in [&first, &second] {
        assert_eq!(
            accept_key(&public_key(pinned), "org.example.weather", &package),
            Ok(KeyDecision::Rotated {
                from: public_key(pinned),
                to: public_key(&third)
            })
        );
    }

    // A statement that does not continue the chain is refused, and the file is kept.
    let before = fs::read(&statement).unwrap();
    let error = failed(
        devkit(
            &dir,
            &[
                "key",
                "rotate",
                "--old",
                "first.key",
                "--new",
                "third.key",
                "--id",
                "org.example.weather",
                "--out",
                statement_arg,
                "--passphrase-file",
                "passphrase",
            ],
        ),
        1,
    );
    assert!(error.contains("statement"), "{error}");
    assert_eq!(fs::read(&statement).unwrap(), before);
}

#[test]
fn command_line_mistakes_are_usage_errors() {
    let dir = Scratch::new("usage");
    for args in [
        &[][..],
        &["frobnicate"],
        &["key"],
        &["key", "show"],
        &["key", "show", "a", "b"],
        &["key", "new", "k", "--passphrase", "secret"],
        &["key", "new", "k", "--passphrase-file"],
        &["sign", "p.nlplugin"],
        &["sign", "--key", "a", "--key", "b", "p.nlplugin"],
        &["key", "rotate", "--old", "a", "--new", "b", "--out", "c"],
    ] {
        let error = failed(devkit(&dir, args), 2);
        assert!(error.contains("usage:"), "{args:?}: {error}");
    }
}

#[test]
fn without_a_terminal_or_passphrase_file_nothing_is_asked() {
    let dir = Scratch::new("tty");
    let error = failed(devkit(&dir, &["key", "new", "k.key"]), 1);
    assert!(error.contains("--passphrase-file"), "{error}");
    assert!(!dir.path("k.key").exists());
}
