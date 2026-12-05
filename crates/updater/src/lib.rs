//! The root-owned installer and updater of the browser's AppImage installs
//! (`docs/adr/0056-distribution-and-updates.md`, ADR 0058).
//!
//! One executable, `/opt/<name>/updater`, does every root step: the first install from
//! an AppImage (through `pkexec`, run from a copy the browser makes outside the
//! AppImage's mount, which root cannot read), later installs from a newer AppImage,
//! updates started by a systemd timer (the "silent" mode) or by the user through polkit
//! (`auth_admin`, never kept), changing the update mode, and uninstalling. It is kept
//! apart from the browser (no CEF, no browser code) and small enough to read whole.
//!
//! Every path ends in [`install::place`], one implementation of the root step: the
//! AppImage is copied into a staging directory that only root can enter, made on the
//! file system of `/opt`; its SHA-256 is checked against a release manifest whose
//! delegation and signature verify with the release root key compiled in, *before*
//! its file system image is parsed ([`appimage`]); the image is read as hostile input
//! anyway ([`squashfs`]); every file is checked against the tree's `MANIFEST.sha256`
//! and the set of files must match it exactly; owners and modes come from a fixed list
//! (only `chrome-sandbox` is setuid); and the tree is swapped into place in one rename.
//! Updates keep the last accepted manifest serials in a root-owned state file and
//! refuse anything older than the installed version.
//!
//! What it takes from the user's processes: the verb and the update mode on its
//! command line (fixed words, nothing else), and for an install the AppImage's bytes on
//! standard input. It reads no environment (it clears it), no path, URL or key from
//! its caller, and runs nothing it downloaded.

pub mod appimage;
pub mod install;
pub mod net;
pub mod source;
pub mod squashfs;
pub mod state;
pub mod update;

/// The product's name: the install directory `/opt/<NAME>`, the command, the desktop
/// file and the configuration and state directories. `packaging/stage.sh` refuses to
/// build when it differs from `packaging/name.env`.
pub const NAME: &str = "northlight-browser";

/// The name people see, in the polkit prompt.
pub const DISPLAY_NAME: &str = "Northlight Browser";

/// The reverse-DNS application ID (a placeholder until the project owns a domain),
/// which names the AppStream file and the polkit action.
pub const APP_ID: &str = "org.northlight_browser.Browser";

/// `text` in double quotes, with control characters and non-ASCII escaped, for error
/// messages that name untrusted values.
pub fn quoted(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars().take(200) {
        match c {
            '"' | '\\' => {
                out.push('\\');
                out.push(c);
            }
            ' '..='~' => out.push(c),
            other => out.push_str(&format!("\\u{{{:x}}}", other as u32)),
        }
    }
    if text.chars().count() > 200 {
        out.push_str("...");
    }
    out.push('"');
    out
}

/// SHA-256 of `bytes`.
pub fn sha256(bytes: &[u8]) -> [u8; 32] {
    use sha2::Digest;
    sha2::Sha256::digest(bytes).into()
}

/// Lowercase hex of `bytes`.
pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
pub(crate) mod testutil;
