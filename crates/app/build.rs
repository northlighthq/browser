//! Refuses to embed a missing or stale UI page, lets the Linux executable find
//! `libcef.so` beside itself, and records the commit the browser is built from and the
//! release channel it follows.
//!
//! The UI page is built by Vite from `ui/` into `ui/dist/index.html`, which `shell.rs`
//! embeds. Vite also writes `ui/dist/inputs.hash`, a fingerprint of the page's sources;
//! this script recomputes it and fails the build when they differ, so a binary never
//! ships an outdated UI.

use std::path::{Path, PathBuf};

const UI_DIR: &str = "ui";
/// Top-level files whose content determines the page; kept in sync with
/// `ui/vite.config.ts`, which also includes every file under `ui/src`.
const UI_INPUTS: &[&str] = &[
    "devtools-theme.css",
    "divider.html",
    "index.html",
    "package-lock.json",
    "tsconfig.json",
    "vite.config.ts",
    "vite.landing.config.ts",
];
const BUILD_HINT: &str =
    "build it with: npm --prefix crates/app/ui ci && npm --prefix crates/app/ui run build";

fn main() {
    // The browser executable looks for `libcef.so` in its own directory: CEF's runtime
    // files are installed beside it (`/opt/nyzuri-browser` in packages, `target/<profile>`
    // in development), so no launcher script or LD_LIBRARY_PATH is needed. `$ORIGIN` is
    // the directory of the executable's real path (a symlink to it does not change it).
    // `--enable-new-dtags` makes it a RUNPATH, which applies to the executable's own
    // NEEDED entries only and which LD_LIBRARY_PATH still overrides, rather than an
    // RPATH, which would also apply to every library's dependencies.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("linux") {
        println!("cargo::rustc-link-arg-bin=browser=-Wl,--enable-new-dtags,-rpath,$ORIGIN");
    }
    record_commit();
    record_channel();
    let ui = Path::new(UI_DIR);
    for input in UI_INPUTS.iter().chain(&[
        "src",
        "dist/index.html",
        "dist/divider.html",
        "dist/devtools-theme.css",
        "dist/landing/landing.js",
        "dist/landing/landing.css",
        "dist/inputs.hash",
    ]) {
        println!("cargo::rerun-if-changed={UI_DIR}/{input}");
    }
    let built = match std::fs::read_to_string(ui.join("dist/inputs.hash")) {
        Ok(hash) => hash.trim().to_string(),
        Err(e) => fail(&format!(
            "the UI page has not been built ({e}); {BUILD_HINT}"
        )),
    };
    if !ui.join("dist/index.html").is_file() {
        fail(&format!("ui/dist/index.html is missing; {BUILD_HINT}"));
    }
    // `vite.config.ts` empties `dist/`, so a failed new tab page build
    // (`vite.landing.config.ts`) leaves its files missing rather than stale.
    for built_file in [
        "dist/divider.html",
        "dist/devtools-theme.css",
        "dist/landing/landing.js",
        "dist/landing/landing.css",
    ] {
        if !ui.join(built_file).is_file() {
            fail(&format!("ui/{built_file} is missing; {BUILD_HINT}"));
        }
    }
    let current = fingerprint(ui);
    if built != current {
        fail(&format!(
            "the UI page is out of date with its sources (built {built}, sources {current}); {BUILD_HINT}"
        ));
    }
}

/// Sets `BROWSER_COMMIT` (12 hex digits) for the diagnostics report: from the variable
/// of that name when the build sets it (as the packaging does, for its container), else
/// from git. When neither knows, nothing is set and the report says so.
fn record_commit() {
    println!("cargo::rerun-if-env-changed=BROWSER_COMMIT");
    let commit = match std::env::var("BROWSER_COMMIT") {
        Ok(given) if !given.trim().is_empty() => Some(given.trim().to_string()),
        _ => git_commit(),
    };
    match commit {
        Some(c) if c.len() >= 12 && c.bytes().all(|b| b.is_ascii_hexdigit()) => {
            println!("cargo::rustc-env=BROWSER_COMMIT={}", &c[..12]);
        }
        Some(c) => println!("cargo::warning=ignoring BROWSER_COMMIT {c:?}: not a commit id"),
        None => {}
    }
}

/// The commit checked out, from git; `None` outside a checkout or without git. Watches
/// what a commit, checkout or reset changes: `HEAD`, its reflog (both per worktree)
/// and the branch's ref, loose or packed.
fn git_commit() -> Option<String> {
    let commit = git(&["rev-parse", "HEAD"])?;
    let git_path = |name: &str| git(&["rev-parse", "--path-format=absolute", "--git-path", name]);
    let mut watched = vec![
        git_path("HEAD"),
        git_path("logs/HEAD"),
        git_path("packed-refs"),
    ];
    if let Some(branch) = git(&["symbolic-ref", "-q", "HEAD"]) {
        watched.push(git_path(&branch));
    }
    for path in watched.into_iter().flatten() {
        // A path that does not exist would make Cargo run this script at every build.
        if Path::new(&path).exists() {
            println!("cargo::rerun-if-changed={path}");
        }
    }
    Some(commit)
}

/// The trimmed output of `git args`; `None` when git is missing or fails.
fn git(args: &[&str]) -> Option<String> {
    let out = std::process::Command::new("git").args(args).output().ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8(out.stdout).ok()?.trim().to_string();
    (!text.is_empty()).then_some(text)
}

/// The release channel this build follows (ADR 0077): `NYZURI_CHANNEL`, `stable` when it
/// is not set, handed to the code as `NYZURI_BUILD_CHANNEL` (`updates::CHANNEL_NAME`).
/// Any value that is not a channel's name fails the build rather than build a copy that
/// follows a channel nobody chose.
fn record_channel() {
    println!("cargo::rerun-if-env-changed=NYZURI_CHANNEL");
    let name = match std::env::var("NYZURI_CHANNEL") {
        Ok(name) => name,
        Err(std::env::VarError::NotPresent) => "stable".to_string(),
        Err(std::env::VarError::NotUnicode(_)) => fail("NYZURI_CHANNEL is not valid UTF-8"),
    };
    if package::releases::Channel::from_name(&name).is_none() {
        fail(&format!(
            "NYZURI_CHANNEL is {name:?}, not one of {}; leave it unset for stable",
            package::releases::CHANNELS.map(|c| c.name()).join(", ")
        ));
    }
    println!("cargo::rustc-env=NYZURI_BUILD_CHANNEL={name}");
}

fn fail(message: &str) -> ! {
    eprintln!("error: {message}");
    std::process::exit(1);
}

/// FNV-1a (64 bit) over each input file's relative path and content, in sorted path
/// order; mirrors `fingerprint` in `ui/vite.config.ts`.
fn fingerprint(ui: &Path) -> String {
    let mut files: Vec<String> = UI_INPUTS.iter().map(|f| f.to_string()).collect();
    walk(ui, &ui.join("src"), &mut files);
    files.sort();
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut feed = |bytes: &[u8]| {
        for &b in bytes {
            hash = (hash ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3);
        }
    };
    for file in &files {
        let content = std::fs::read(ui.join(file))
            .unwrap_or_else(|e| fail(&format!("cannot read ui/{file}: {e}")));
        feed(file.as_bytes());
        feed(&[0]);
        feed(&content);
        feed(&[0]);
    }
    format!("{hash:016x}")
}

fn walk(root: &Path, dir: &Path, files: &mut Vec<String>) {
    let entries = std::fs::read_dir(dir)
        .unwrap_or_else(|e| fail(&format!("cannot read {}: {e}", dir.display())));
    for entry in entries {
        let path: PathBuf = entry
            .unwrap_or_else(|e| fail(&format!("cannot read {}: {e}", dir.display())))
            .path();
        if path.is_dir() {
            walk(root, &path, files);
        } else {
            let relative = path.strip_prefix(root).unwrap_or(&path);
            files.push(relative.to_string_lossy().replace('\\', "/"));
        }
    }
}
