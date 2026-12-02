//! Manual check that a plugin host starts inside the cgroup it is given, before it
//! executes (`hosts::launch`, `CLONE_INTO_CGROUP`).
//!
//! ```sh
//! cargo build -p host && cargo build -p plugins --example cgroup_check
//! target/debug/examples/cgroup_check
//! ```
//!
//! It needs a cgroup v2 tree delegated to the user: it creates a cgroup below its own,
//! starts the real `plugin-host` (next to it in `target/<profile>/`) there, reads where
//! the host landed, kills it and removes the cgroup. Run it from a shell in the user's
//! session (a terminal's scope is delegated), not through `cargo run` or `cargo test`
//! where a process manager may move cargo's children into a cgroup the user does not
//! own. Each step prints `[ok]` or `[FAIL]`; the exit code is non-zero if any failed.

use std::process::ExitCode;

#[cfg(target_os = "linux")]
fn main() -> ExitCode {
    use ipc::limits::PROTOCOL;
    use plugins::hosts::launch::{Placement, launch};
    use std::path::Path;

    let step = |ok: bool, what: &str| {
        println!("[{}] {what}", if ok { "ok" } else { "FAIL" });
        ok
    };
    let own = match std::fs::read_to_string("/proc/self/cgroup") {
        Ok(text) => match text.lines().find_map(|l| l.strip_prefix("0::")) {
            Some(own) => own.to_string(),
            None => {
                step(false, "this process is in no cgroup v2");
                return ExitCode::FAILURE;
            }
        },
        Err(e) => {
            step(false, &format!("cannot read /proc/self/cgroup: {e}"));
            return ExitCode::FAILURE;
        }
    };
    let Some(dir) = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().and_then(Path::parent).map(Path::to_path_buf))
    else {
        step(false, "cannot find the target directory");
        return ExitCode::FAILURE;
    };
    let host = dir.join("plugin-host");
    if !step(host.is_file(), &format!("{} exists", host.display())) {
        return ExitCode::FAILURE;
    }
    let leaf = format!("plugins-check-{}", std::process::id());
    let cgroup = Path::new("/sys/fs/cgroup")
        .join(own.trim_start_matches('/'))
        .join(&leaf);
    if let Err(e) = std::fs::create_dir(&cgroup) {
        step(
            false,
            &format!(
                "cannot create {}: {e}; this check needs a cgroup tree delegated to the user",
                cgroup.display()
            ),
        );
        return ExitCode::FAILURE;
    }
    let mut ok = true;
    match launch(
        &host,
        &["--ipc-fd=3".to_string(), format!("--protocol={PROTOCOL}")],
        Some(&cgroup),
    ) {
        Ok(child) => {
            ok &= step(
                child.placement == Placement::Cloned,
                &format!("created inside the cgroup ({:?})", child.placement),
            );
            let placed =
                std::fs::read_to_string(format!("/proc/{}/cgroup", child.pid)).unwrap_or_default();
            let expected = format!("0::{own}/{leaf}");
            ok &= step(
                placed.trim() == expected,
                &format!("the host's cgroup is {expected} ({})", placed.trim()),
            );
            // SAFETY: killing and reaping the host this check started, by its exact PID.
            unsafe {
                libc::kill(child.pid, libc::SIGKILL);
                let mut status = 0;
                libc::waitpid(child.pid, &mut status, 0);
            }
        }
        Err(e) => ok &= step(false, &format!("cannot start the host: {e}")),
    }
    ok &= step(
        std::fs::remove_dir(&cgroup).is_ok(),
        &format!("removed {}", cgroup.display()),
    );
    if ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

#[cfg(not(target_os = "linux"))]
fn main() -> ExitCode {
    eprintln!(
        "error: plugin hosts are not supported on {}",
        std::env::consts::OS
    );
    ExitCode::FAILURE
}
