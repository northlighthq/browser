//! Putting an unpacked tree in place, and taking an installation away: the one root
//! step every install and update ends in.
//!
//! The new tree is unpacked into a staging directory on the file system of `/opt`
//! (`/opt/.<name>-staging-<id>`, mode 0700, made with `mkdir`, which fails if anything
//! exists there) and swapped with the installed one by `renameat2(RENAME_EXCHANGE)`, so
//! `/opt/<name>` is always one whole tree. The old tree stays in the staging directory,
//! which is opened up (0755) after the swap: a browser still running from it keeps
//! finding its libraries and helpers there (Linux resolves a running executable's
//! directory to where it was moved), and it is removed by a later run once no process
//! runs from it. Its `chrome-sandbox` loses the setuid bit at once. Outside the tree the installer writes the `/usr/bin` symlink, the
//! desktop file, icons and AppStream file the tree lists, the polkit policy that lets
//! the browser start this updater, the systemd timer of the silent mode, the update
//! mode and its own state, each by writing a new file and renaming it over the old.

use crate::appimage::{self, MANIFEST, Unpacked};
use crate::{DISPLAY_NAME, NAME};
use package::installation::{self as state, Mode, State};
use std::fs;
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

/// The polkit action that lets the browser run the updater (with the administrator's
/// password every time). polkit action ids allow lowercase letters, digits, `-` and
/// `.` only, so it is not derived from the application ID.
pub const POLKIT_ACTION: &str = "org.northlight-browser.updater";

/// The systemd units of the silent mode.
pub fn service_name() -> String {
    format!("{NAME}-update.service")
}

/// The timer that starts [`service_name`] daily.
pub fn timer_name() -> String {
    format!("{NAME}-update.timer")
}

/// Where a system's files are: `/` in production, a scratch directory in tests.
#[derive(Debug, Clone)]
pub struct Layout {
    pub root: PathBuf,
}

impl Layout {
    /// The real system.
    pub fn system() -> Layout {
        Layout {
            root: PathBuf::from("/"),
        }
    }

    /// `rel` (relative to `/`) on this system.
    pub fn path(&self, rel: &str) -> PathBuf {
        self.root.join(rel)
    }

    /// The installed tree.
    pub fn opt(&self) -> PathBuf {
        self.path(&format!("opt/{NAME}"))
    }

    /// The updater's own executable, as the polkit policy and the timer name it.
    pub fn updater(&self) -> PathBuf {
        self.opt().join("updater")
    }

    /// The update mode the user chose.
    pub fn config(&self) -> PathBuf {
        self.path(&format!("etc/{NAME}/update.conf"))
    }

    /// The updater's state, which marks the installation as the updater's own.
    pub fn state(&self) -> PathBuf {
        self.path(&format!("var/lib/{NAME}/state.json"))
    }

    /// The command users run.
    pub fn command(&self) -> PathBuf {
        self.path(&format!("usr/bin/{NAME}"))
    }

    /// The polkit policy.
    pub fn policy(&self) -> PathBuf {
        self.path(&format!(
            "usr/share/polkit-1/actions/{POLKIT_ACTION}.policy"
        ))
    }

    pub fn service(&self) -> PathBuf {
        self.path(&format!("etc/systemd/system/{}", service_name()))
    }

    pub fn timer(&self) -> PathBuf {
        self.path(&format!("etc/systemd/system/{}", timer_name()))
    }

    /// The link that enables the timer (what `systemctl enable` makes).
    pub fn timer_wants(&self) -> PathBuf {
        self.path(&format!(
            "etc/systemd/system/timers.target.wants/{}",
            timer_name()
        ))
    }
}

/// What the installer needs from the system, injected so that tests run as a user in
/// a scratch directory.
pub struct Host<'a> {
    pub layout: Layout,
    /// Give every file to root (false in tests, which cannot).
    pub as_root: bool,
    /// Whether any process runs an executable inside a directory.
    pub in_use: &'a dyn Fn(&Path) -> bool,
    /// Runs `systemctl` with these arguments, when systemd runs the system.
    pub systemctl: &'a dyn Fn(&[&str]) -> Result<(), String>,
}

/// Whether any process runs an executable from inside `dir`, from `/proc/<pid>/exe`
/// (which names where a running executable is now, or ends in " (deleted)").
pub fn in_use(dir: &Path) -> bool {
    let Ok(entries) = fs::read_dir("/proc") else {
        // Without /proc, assume the worst: the directory stays until a later run.
        return true;
    };
    entries.flatten().any(|entry| {
        let name = entry.file_name();
        name.to_str()
            .is_some_and(|n| n.bytes().all(|b| b.is_ascii_digit()))
            && fs::read_link(entry.path().join("exe")).is_ok_and(|exe| exe.starts_with(dir))
    })
}

/// Runs `/usr/bin/systemctl` (or `/bin/systemctl`) with fixed arguments and an empty
/// environment, when systemd runs the system (`/run/systemd/system` exists).
pub fn systemctl(args: &[&str]) -> Result<(), String> {
    if !Path::new("/run/systemd/system").is_dir() {
        return Ok(());
    }
    let program = ["/usr/bin/systemctl", "/bin/systemctl"]
        .into_iter()
        .find(|p| Path::new(p).is_file())
        .ok_or("systemd runs, but systemctl is not in /usr/bin or /bin")?;
    let status = std::process::Command::new(program)
        .args(args)
        .env_clear()
        .status()
        .map_err(|e| format!("cannot run {program}: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("systemctl {} failed ({status})", args.join(" ")))
    }
}

/// A staging directory: `/opt/.<name>-staging-<id>`, 0700, root's.
pub struct Staging {
    pub dir: PathBuf,
}

/// The prefix of staging directories' names in `/opt`.
fn staging_prefix() -> String {
    format!(".{NAME}-staging-")
}

impl Staging {
    /// Makes a new staging directory next to the installed tree. `mkdir` fails if the
    /// name exists, so nothing placed there before is ever used.
    pub fn create(layout: &Layout) -> Result<Staging, String> {
        let parent = layout.path("opt");
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o755)
            .create(&parent)
            .map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.subsec_nanos())
            .unwrap_or(0);
        for attempt in 0..100u32 {
            let dir = parent.join(format!(
                "{}{}-{nanos:08x}-{attempt}",
                staging_prefix(),
                std::process::id()
            ));
            match fs::DirBuilder::new().mode(0o700).create(&dir) {
                Ok(()) => {
                    // The mode passed to mkdir is reduced by the umask; set it exactly.
                    fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))
                        .map_err(|e| format!("cannot set the mode of {}: {e}", dir.display()))?;
                    return Ok(Staging { dir });
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(format!("cannot create {}: {e}", dir.display())),
            }
        }
        Err(format!(
            "cannot find a free staging directory in {}",
            parent.display()
        ))
    }

    /// Where the AppImage is copied.
    pub fn image(&self) -> PathBuf {
        self.dir.join("image")
    }

    /// Where the tree is unpacked (a root of its own: `tree/opt/<name>`, `tree/usr`).
    pub fn tree(&self) -> PathBuf {
        self.dir.join("tree")
    }

    /// Copies at most `max` bytes from `input` into [`Staging::image`]; the number of
    /// bytes copied.
    pub fn copy_image(&self, input: &mut dyn std::io::Read, max: u64) -> Result<u64, String> {
        let path = self.image();
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&path)
            .map_err(|e| format!("cannot create {}: {e}", path.display()))?;
        let mut limited = <&mut dyn std::io::Read as std::io::Read>::take(input, max + 1);
        let copied = std::io::copy(&mut limited, &mut file)
            .map_err(|e| format!("cannot copy the AppImage: {e}"))?;
        if copied > max {
            return Err(format!("the AppImage is larger than {max} bytes"));
        }
        file.sync_all()
            .map_err(|e| format!("cannot write {}: {e}", path.display()))?;
        Ok(copied)
    }
}

/// Removes staging directories left by earlier runs that no process runs from
/// (`force` removes them all, when uninstalling). Failures are reported, not fatal.
pub fn sweep(host: &Host<'_>, keep: Option<&Path>, force: bool) -> Vec<String> {
    let mut warnings = Vec::new();
    let parent = host.layout.path("opt");
    let Ok(entries) = fs::read_dir(&parent) else {
        return warnings;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let is_staging = entry
            .file_name()
            .to_str()
            .is_some_and(|n| n.starts_with(&staging_prefix()));
        // Only directories this installer made: never follow a link.
        let is_dir = entry.file_type().is_ok_and(|t| t.is_dir());
        if !is_staging || !is_dir || Some(path.as_path()) == keep {
            continue;
        }
        if !force && (host.in_use)(&path) {
            continue;
        }
        if let Err(e) = fs::remove_dir_all(&path) {
            warnings.push(format!("cannot remove {}: {e}", path.display()));
        }
    }
    warnings
}

/// Writes `bytes` to `path` as a new file renamed over the old one, mode `mode`, given
/// to root when `as_root`. Makes missing parent directories (0755).
pub fn write_file(path: &Path, bytes: &[u8], mode: u32, as_root: bool) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or_else(|| format!("{} has no parent directory", path.display()))?;
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o755)
        .create(parent)
        .map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| format!("{} has no file name", path.display()))?;
    let tmp = parent.join(format!(".{name}.new-{}", std::process::id()));
    let _ = fs::remove_file(&tmp);
    let result = (|| {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&tmp)
            .map_err(|e| format!("cannot create {}: {e}", tmp.display()))?;
        file.write_all(bytes)
            .and_then(|()| file.sync_all())
            .map_err(|e| format!("cannot write {}: {e}", tmp.display()))?;
        if as_root {
            std::os::unix::fs::fchown(&file, Some(0), Some(0))
                .map_err(|e| format!("cannot give {} to root: {e}", tmp.display()))?;
        }
        file.set_permissions(fs::Permissions::from_mode(mode))
            .map_err(|e| format!("cannot set the mode of {}: {e}", tmp.display()))?;
        fs::rename(&tmp, path)
            .map_err(|e| format!("cannot rename {} to {}: {e}", tmp.display(), path.display()))
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

/// Points `link` at `target`, replacing what was there in one rename.
fn write_symlink(link: &Path, target: &Path, as_root: bool) -> Result<(), String> {
    if fs::read_link(link).is_ok_and(|t| t == target) {
        return Ok(());
    }
    let parent = link
        .parent()
        .ok_or_else(|| format!("{} has no parent directory", link.display()))?;
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o755)
        .create(parent)
        .map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
    let tmp = parent.join(format!(".{NAME}.link-{}", std::process::id()));
    let _ = fs::remove_file(&tmp);
    std::os::unix::fs::symlink(target, &tmp)
        .map_err(|e| format!("cannot create {}: {e}", tmp.display()))?;
    if as_root {
        std::os::unix::fs::lchown(&tmp, Some(0), Some(0))
            .map_err(|e| format!("cannot give {} to root: {e}", tmp.display()))?;
    }
    fs::rename(&tmp, link).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("cannot rename {} to {}: {e}", tmp.display(), link.display())
    })
}

/// Removes `path` if it exists.
fn remove_file(path: &Path) -> Result<(), String> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("cannot remove {}: {e}", path.display())),
    }
}

/// The polkit policy: one action, the updater by its fixed path, the administrator's
/// password every time.
pub fn policy_text() -> String {
    let path = Layout::system().updater();
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE policyconfig PUBLIC "-//freedesktop//DTD PolicyKit Policy Configuration 1.0//EN"
 "http://www.freedesktop.org/standards/PolicyKit/1/policyconfig.dtd">
<!-- Written by {NAME}'s updater (/opt/{NAME}/updater). -->
<policyconfig>
  <vendor>{DISPLAY_NAME}</vendor>
  <action id="{POLKIT_ACTION}">
    <description>Install, update or remove {DISPLAY_NAME}</description>
    <message>Authentication is required to change the installation of {DISPLAY_NAME}</message>
    <defaults>
      <allow_any>auth_admin</allow_any>
      <allow_inactive>auth_admin</allow_inactive>
      <allow_active>auth_admin</allow_active>
    </defaults>
    <annotate key="org.freedesktop.policykit.exec.path">{}</annotate>
  </action>
</policyconfig>
"#,
        path.display()
    )
}

/// The service the timer starts: the updater's `timer` verb, which installs a new
/// release only in the silent mode. Hardened where that cannot stop an install: the
/// file system stays writable, since the install writes `/opt`, `/usr/share` and
/// `/etc`, and setuid modes must stay possible (no `RestrictSUIDSGID`).
pub fn service_text() -> String {
    format!(
        "# Written by {NAME}'s updater (/opt/{NAME}/updater).
[Unit]
Description=Install {DISPLAY_NAME} updates
After=network-online.target
Wants=network-online.target
ConditionPathExists=/opt/{NAME}/updater

[Service]
Type=oneshot
ExecStart=/opt/{NAME}/updater timer
NoNewPrivileges=yes
PrivateTmp=yes
PrivateDevices=yes
ProtectHome=yes
ProtectKernelTunables=yes
ProtectKernelModules=yes
ProtectControlGroups=yes
RestrictAddressFamilies=AF_INET AF_INET6 AF_UNIX
RestrictNamespaces=yes
LockPersonality=yes
MemoryDenyWriteExecute=yes
SystemCallArchitectures=native
"
    )
}

/// The timer: daily, at a random time of the day (up to six hours late), caught up
/// after the machine was off.
pub fn timer_text() -> String {
    format!(
        "# Written by {NAME}'s updater (/opt/{NAME}/updater).
[Unit]
Description=Daily check for {DISPLAY_NAME} updates

[Timer]
OnCalendar=daily
RandomizedDelaySec=6h
Persistent=true

[Install]
WantedBy=timers.target
"
    )
}

/// Reads the installed tree's `MANIFEST.sha256`: the files it holds outside `/opt`.
fn shared_files(opt: &Path) -> Result<Vec<String>, String> {
    let path = opt.join(MANIFEST);
    let text =
        fs::read_to_string(&path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    let listed = appimage::parse_manifest(&text).map_err(|e| e.0)?;
    Ok(listed
        .into_keys()
        .filter(|p| appimage::is_shared_file(p))
        .collect())
}

/// Reads the state file; `Ok(None)` when it does not exist (nothing installed by the
/// updater).
pub fn read_state(layout: &Layout) -> Result<Option<State>, String> {
    let path = layout.state();
    match fs::read(&path) {
        Ok(bytes) => state::parse_state(&bytes).map(Some),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("cannot read {}: {e}", path.display())),
    }
}

/// Reads the update mode.
pub fn read_mode(layout: &Layout) -> Result<Mode, String> {
    let path = layout.config();
    let text =
        fs::read_to_string(&path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    state::parse_config(&text)
}

/// Writes the state file.
pub fn write_state(host: &Host<'_>, state: &State) -> Result<(), String> {
    write_file(
        &host.layout.state(),
        &state::state_bytes(state)?,
        0o644,
        host.as_root,
    )
}

/// Writes the update mode.
pub fn write_mode(host: &Host<'_>, mode: Mode) -> Result<(), String> {
    write_file(
        &host.layout.config(),
        state::config_text(mode).as_bytes(),
        0o644,
        host.as_root,
    )
}

/// Swaps two paths with `renameat2(RENAME_EXCHANGE)`.
fn exchange(a: &Path, b: &Path) -> Result<(), String> {
    use std::os::unix::ffi::OsStrExt;
    let ca = std::ffi::CString::new(a.as_os_str().as_bytes())
        .map_err(|_| format!("{} holds a NUL", a.display()))?;
    let cb = std::ffi::CString::new(b.as_os_str().as_bytes())
        .map_err(|_| format!("{} holds a NUL", b.display()))?;
    // SAFETY: both pointers are valid NUL-terminated strings for the call's duration;
    // AT_FDCWD with absolute or cwd-relative paths is renameat2's documented use.
    let rc = unsafe {
        libc::renameat2(
            libc::AT_FDCWD,
            ca.as_ptr(),
            libc::AT_FDCWD,
            cb.as_ptr(),
            libc::RENAME_EXCHANGE,
        )
    };
    if rc == 0 {
        Ok(())
    } else {
        Err(format!(
            "cannot swap {} and {}: {}",
            a.display(),
            b.display(),
            std::io::Error::last_os_error()
        ))
    }
}

/// Puts the tree unpacked in `staging` (checked, its modes applied) in place as the
/// installation of `version`, and the files outside `/opt` with it. `previous` is the
/// installed state, `None` for a first install, in which case `/opt/<name>` must not
/// exist. `mode` is written when given (always on a first install). Returns warnings
/// that did not stop the install.
pub fn place(
    host: &Host<'_>,
    staging: &Staging,
    unpacked: &Unpacked,
    previous: Option<&State>,
    mode: Option<Mode>,
    new_state: &State,
) -> Result<Vec<String>, String> {
    let layout = &host.layout;
    let opt = layout.opt();
    let new_tree = staging.tree().join(format!("opt/{NAME}"));
    // Unreadable, the previous release's files outside /opt that the new one lacks stay
    // (reported as a warning); the install itself does not depend on them.
    let old_shared = match previous {
        Some(_) => shared_files(&opt),
        None => {
            if fs::symlink_metadata(&opt).is_ok() {
                return Err(format!(
                    "{} exists but was not installed by this updater (a package may own it); \
                     remove that installation first",
                    opt.display()
                ));
            }
            Ok(Vec::new())
        }
    };
    if previous.is_none() && mode.is_none() {
        return Err("a first install needs an update mode".to_string());
    }

    // The tree, in one step.
    let swapped = previous.is_some();
    if swapped {
        exchange(&new_tree, &opt)?;
    } else {
        fs::rename(&new_tree, &opt)
            .map_err(|e| format!("cannot move the new tree to {}: {e}", opt.display()))?;
    }
    let undo = |why: String| -> String {
        let back = if swapped {
            exchange(&new_tree, &opt)
        } else {
            fs::rename(&opt, &new_tree).map_err(|e| e.to_string())
        };
        match back {
            Ok(()) => format!("{why}; the installation was left as it was"),
            Err(e) => format!("{why}; and putting the previous tree back failed too: {e}"),
        }
    };

    let result = (|| -> Result<Vec<String>, String> {
        let mut warnings = Vec::new();
        // Files outside /opt the tree lists: written anew, and the old ones the new
        // tree no longer has removed.
        let tree = staging.tree();
        for file in unpacked
            .files
            .iter()
            .filter(|f| appimage::is_shared_file(f))
        {
            let bytes = fs::read(tree.join(file))
                .map_err(|e| format!("cannot read the new {file}: {e}"))?;
            write_file(&layout.path(file), &bytes, 0o644, host.as_root)?;
        }
        match &old_shared {
            Ok(old) => {
                for file in old.iter().filter(|f| !unpacked.files.contains(f)) {
                    if let Err(e) = remove_file(&layout.path(file)) {
                        warnings.push(e);
                    }
                }
            }
            Err(e) => warnings.push(format!(
                "{e}; files of the previous release outside {} were not removed",
                opt.display()
            )),
        }
        write_symlink(
            &layout.command(),
            &Layout::system().opt().join(NAME),
            host.as_root,
        )?;
        write_file(
            &layout.policy(),
            policy_text().as_bytes(),
            0o644,
            host.as_root,
        )?;
        write_file(
            &layout.service(),
            service_text().as_bytes(),
            0o644,
            host.as_root,
        )?;
        write_file(
            &layout.timer(),
            timer_text().as_bytes(),
            0o644,
            host.as_root,
        )?;
        write_symlink(
            &layout.timer_wants(),
            &Layout::system().timer(),
            host.as_root,
        )?;
        if let Some(mode) = mode {
            write_mode(host, mode)?;
        }
        write_state(host, new_state)?;
        if let Err(e) = (host.systemctl)(&["daemon-reload"]) {
            warnings.push(e);
        }
        if let Err(e) = (host.systemctl)(&["start", &timer_name()]) {
            warnings.push(e);
        }
        Ok(warnings)
    })();
    let mut warnings = result.map_err(undo)?;

    // The previous tree's setuid sandbox helper loses its setuid bit: a browser still
    // running from that tree needs it no more (Chromium starts its sandboxed zygote
    // through it once, at start, and forks every later renderer from the zygote), and
    // an old helper left setuid would stay usable by anyone until the tree is removed.
    if swapped {
        let old_sandbox = new_tree.join(appimage::SANDBOX);
        if let Err(e) = fs::set_permissions(&old_sandbox, fs::Permissions::from_mode(0o755)) {
            warnings.push(format!(
                "cannot clear the setuid bit of {}: {e}",
                old_sandbox.display()
            ));
        }
    }

    // The old tree (now in the staging directory) stays reachable for a browser still
    // running from it; the AppImage copy and the unpacking's leftovers go.
    if let Err(e) = remove_file(&staging.image()) {
        warnings.push(e);
    }
    let leftovers = staging.tree().join("usr");
    if leftovers.exists()
        && let Err(e) = fs::remove_dir_all(&leftovers)
    {
        warnings.push(format!("cannot remove {}: {e}", leftovers.display()));
    }
    for dir in [
        staging.dir.clone(),
        staging.tree(),
        staging.tree().join("opt"),
    ] {
        if dir.exists()
            && let Err(e) = fs::set_permissions(&dir, fs::Permissions::from_mode(0o755))
        {
            warnings.push(format!("cannot open up {}: {e}", dir.display()));
        }
    }
    warnings.extend(sweep(host, None, false));
    Ok(warnings)
}

/// Removes everything the installer put on the system: the tree, the files outside
/// `/opt` it lists, the command, the policy, the timer, the mode and the state. Users'
/// profiles are theirs and stay. Returns warnings for what could not be removed.
pub fn uninstall(host: &Host<'_>) -> Result<Vec<String>, String> {
    let layout = &host.layout;
    if read_state(layout)?.is_none() {
        return Err(format!(
            "{} was not installed by this updater; nothing is removed",
            layout.opt().display()
        ));
    }
    let mut warnings = Vec::new();
    let _ = (host.systemctl)(&["stop", &timer_name()]);
    let shared = shared_files(&layout.opt()).unwrap_or_else(|e| {
        warnings.push(e);
        Vec::new()
    });
    for file in &shared {
        if let Err(e) = remove_file(&layout.path(file)) {
            warnings.push(e);
        }
    }
    if fs::read_link(layout.command()).is_ok_and(|t| t == Layout::system().opt().join(NAME))
        && let Err(e) = remove_file(&layout.command())
    {
        warnings.push(e);
    }
    for path in [
        layout.policy(),
        layout.timer_wants(),
        layout.timer(),
        layout.service(),
    ] {
        if let Err(e) = remove_file(&path) {
            warnings.push(e);
        }
    }
    if let Err(e) = (host.systemctl)(&["daemon-reload"]) {
        warnings.push(e);
    }
    // The tree goes into a staging directory first, so /opt/<name> disappears at once.
    let staging = Staging::create(layout)?;
    let opt = layout.opt();
    if fs::symlink_metadata(&opt).is_ok() {
        fs::rename(&opt, staging.dir.join(NAME))
            .map_err(|e| format!("cannot move {} away: {e}", opt.display()))?;
    }
    for dir in [
        layout.path(&format!("etc/{NAME}")),
        layout.path(&format!("var/lib/{NAME}")),
    ] {
        if dir.exists()
            && let Err(e) = fs::remove_dir_all(&dir)
        {
            warnings.push(format!("cannot remove {}: {e}", dir.display()));
        }
    }
    warnings.extend(sweep(host, None, true));
    Ok(warnings)
}

#[cfg(test)]
mod tests;
