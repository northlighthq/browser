//! Where downloaded files are saved.
//!
//! The file name suggested by a website comes from the network, so it is reduced to a
//! single safe path component before use. Downloads get ids of the browser's own
//! ([`DownloadIds`]), since CEF's repeat across sessions.

use crate::workspace::session::Session;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// Name used when a website suggests nothing usable.
const FALLBACK_NAME: &str = "download";
/// Longest file name kept, in bytes (common Linux file systems allow 255).
const MAX_NAME_BYTES: usize = 200;

/// The download directory: `XDG_DOWNLOAD_DIR` from the environment or from
/// `user-dirs.dirs` (the xdg-user-dirs configuration), else `$HOME/Downloads`.
#[cfg(any(not(windows), test))]
pub fn directory(
    lookup: impl Fn(&str) -> Option<String>,
    user_dirs: Option<&str>,
) -> Option<PathBuf> {
    let home = lookup("HOME").filter(|h| !h.is_empty())?;
    let configured = lookup("XDG_DOWNLOAD_DIR")
        .or_else(|| user_dirs.and_then(parse_user_dirs))
        .map(|dir| dir.replace("$HOME", &home))
        // Absolute in the Unix sense, checked on the string so that the rule is the same,
        // and tested, on every platform.
        .filter(|dir| dir.starts_with('/'))
        .map(PathBuf::from);
    Some(configured.unwrap_or_else(|| PathBuf::from(home).join("Downloads")))
}

/// The `XDG_DOWNLOAD_DIR="..."` value from a `user-dirs.dirs` file.
#[cfg(any(not(windows), test))]
fn parse_user_dirs(contents: &str) -> Option<String> {
    contents.lines().find_map(|line| {
        let value = line.trim().strip_prefix("XDG_DOWNLOAD_DIR=")?;
        Some(value.trim_matches('"').to_string())
    })
}

/// Turns a suggested file name into one safe path component.
pub fn sanitize(suggested: &str) -> String {
    sanitize_for(suggested, cfg!(windows))
}

/// Characters Windows does not allow in file names. `:` would otherwise name an
/// alternate data stream (`a.txt:payload` writes a hidden stream of `a.txt`).
const WINDOWS_FORBIDDEN: &[char] = &['<', '>', ':', '"', '|', '?', '*'];

/// Device names that Windows resolves to devices instead of files, whatever the
/// extension (`nul.txt` is the null device). The superscript digits are reserved too.
const WINDOWS_DEVICES: &[&str] = &[
    "con",
    "prn",
    "aux",
    "nul",
    "com1",
    "com2",
    "com3",
    "com4",
    "com5",
    "com6",
    "com7",
    "com8",
    "com9",
    "com\u{b9}",
    "com\u{b2}",
    "com\u{b3}",
    "lpt1",
    "lpt2",
    "lpt3",
    "lpt4",
    "lpt5",
    "lpt6",
    "lpt7",
    "lpt8",
    "lpt9",
    "lpt\u{b9}",
    "lpt\u{b2}",
    "lpt\u{b3}",
];

/// Every character of Unicode's "Format" category (Cf), as inclusive ranges in order,
/// from the Unicode 16.0 character database. They draw nothing, yet they change how a
/// name reads: the bidirectional marks, embeddings, overrides and isolates (U+200E,
/// U+200F, U+202A-U+202E, U+2066-U+2069, U+061C) reorder it, so that
/// `invoice<U+202E>fdp.exe` shows as `invoiceexe.pdf` in the downloads list and in file
/// managers; the zero-width characters (U+200B-U+200D, U+2060, U+FEFF), the soft
/// hyphen and the tags hide characters or pad a name. Chromium's own file name rules
/// (`base::i18n::ReplaceIllegalCharactersInPath`) replace the whole category too, at
/// the cost of the joiners some scripts and emoji sequences use.
const FORMAT_CHARACTERS: &[(char, char)] = &[
    ('\u{00AD}', '\u{00AD}'),
    ('\u{0600}', '\u{0605}'),
    ('\u{061C}', '\u{061C}'),
    ('\u{06DD}', '\u{06DD}'),
    ('\u{070F}', '\u{070F}'),
    ('\u{0890}', '\u{0891}'),
    ('\u{08E2}', '\u{08E2}'),
    ('\u{180E}', '\u{180E}'),
    ('\u{200B}', '\u{200F}'),
    ('\u{202A}', '\u{202E}'),
    ('\u{2060}', '\u{2064}'),
    ('\u{2066}', '\u{206F}'),
    ('\u{FEFF}', '\u{FEFF}'),
    ('\u{FFF9}', '\u{FFFB}'),
    ('\u{110BD}', '\u{110BD}'),
    ('\u{110CD}', '\u{110CD}'),
    ('\u{13430}', '\u{1343F}'),
    ('\u{1BCA0}', '\u{1BCA3}'),
    ('\u{1D173}', '\u{1D17A}'),
    ('\u{E0001}', '\u{E0001}'),
    ('\u{E0020}', '\u{E007F}'),
];

/// Whether `c` is a format character ([`FORMAT_CHARACTERS`]).
fn is_format(c: char) -> bool {
    FORMAT_CHARACTERS
        .iter()
        .any(|&(first, last)| (first..=last).contains(&c))
}

/// [`sanitize`] with or without the Windows file name rules, so that both are tested on
/// every platform.
fn sanitize_for(suggested: &str, windows: bool) -> String {
    let cleaned: String = suggested
        .chars()
        .map(|c| match c {
            '/' | '\\' | '\0' => '_',
            c if c.is_control() || is_format(c) => '_',
            c if windows && WINDOWS_FORBIDDEN.contains(&c) => '_',
            c => c,
        })
        .collect();
    // No hidden files and no "." or "..".
    let mut name = cleaned.trim().trim_start_matches('.').trim().to_string();
    while name.len() > MAX_NAME_BYTES {
        name.pop();
    }
    if windows {
        // Windows drops trailing dots and spaces, so "a.exe." would become "a.exe".
        name.truncate(name.trim_end_matches(['.', ' ']).len());
    }
    if name.is_empty() {
        return FALLBACK_NAME.to_string();
    }
    if windows && is_windows_device(&name) {
        name.insert(0, '_');
    }
    name
}

fn is_windows_device(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or(name).trim_end();
    WINDOWS_DEVICES
        .iter()
        .any(|device| stem.to_lowercase() == *device)
}

/// The user's Downloads folder (`FOLDERID_Downloads`), which the user may have moved
/// away from `%USERPROFILE%\Downloads`.
#[cfg(windows)]
pub fn windows_downloads_folder() -> Result<PathBuf, String> {
    use std::ffi::{OsString, c_void};
    use std::os::windows::ffi::OsStringExt;

    #[repr(C)]
    struct Guid {
        data1: u32,
        data2: u16,
        data3: u16,
        data4: [u8; 8],
    }
    /// `FOLDERID_Downloads`, {374DE290-123F-4565-9164-39C4925E467B} in `KnownFolders.h`.
    const FOLDERID_DOWNLOADS: Guid = Guid {
        data1: 0x374D_E290,
        data2: 0x123F,
        data3: 0x4565,
        data4: [0x91, 0x64, 0x39, 0xC4, 0x92, 0x5E, 0x46, 0x7B],
    };
    #[link(name = "shell32")]
    unsafe extern "system" {
        fn SHGetKnownFolderPath(
            id: *const Guid,
            flags: u32,
            token: *mut c_void,
            path: *mut *mut u16,
        ) -> i32;
    }
    #[link(name = "ole32")]
    unsafe extern "system" {
        fn CoTaskMemFree(memory: *mut c_void);
    }

    let mut raw: *mut u16 = std::ptr::null_mut();
    // SAFETY: the GUID and the out pointer are valid for the call; a null token means
    // the current user.
    let hr =
        unsafe { SHGetKnownFolderPath(&FOLDERID_DOWNLOADS, 0, std::ptr::null_mut(), &mut raw) };
    let result = if hr >= 0 && !raw.is_null() {
        // SAFETY: on success `raw` is a NUL-terminated UTF-16 string owned by us until
        // it is freed below.
        let wide = unsafe {
            let len = (0..).take_while(|&i| *raw.add(i) != 0).count();
            std::slice::from_raw_parts(raw, len)
        };
        Ok(PathBuf::from(OsString::from_wide(wide)))
    } else {
        Err(format!(
            "cannot locate the Downloads folder (HRESULT {hr:#010x})"
        ))
    };
    // SAFETY: the shell allocates the buffer with the COM allocator and documents that
    // the caller frees it, even when the call fails; freeing null is allowed.
    unsafe { CoTaskMemFree(raw.cast()) };
    result
}

/// A path in `dir` for `name` that does not exist yet: `name`, then `stem (1).ext`, ...
pub fn unique_path(dir: &Path, name: &str, exists: impl Fn(&Path) -> bool) -> PathBuf {
    let candidate = dir.join(name);
    if !exists(&candidate) {
        return candidate;
    }
    let (stem, ext) = match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => (stem, format!(".{ext}")),
        _ => (name, String::new()),
    };
    (1..)
        .map(|n| dir.join(format!("{stem} ({n}){ext}")))
        .find(|p| !exists(p))
        .unwrap_or(candidate)
}

/// The `file:` URL of a downloaded file at the absolute path `path`, for opening it in a
/// tab: every byte other than letters, digits, `-._~/()` (and the drive's `:` on Windows)
/// is percent-encoded, so no character of a file name can change what the URL points
/// to. `None` for a relative path.
pub fn file_url(path: &Path) -> Option<String> {
    let text = path.to_str()?;
    #[cfg(windows)]
    let text = text.replace('\\', "/");
    let absolute = text.starts_with('/') || text.as_bytes().get(1) == Some(&b':');
    if !absolute {
        return None;
    }
    let mut url = String::from(if text.starts_with('/') {
        "file://"
    } else {
        "file:///"
    });
    for (i, byte) in text.bytes().enumerate() {
        let keep = byte.is_ascii_alphanumeric()
            || matches!(byte, b'-' | b'.' | b'_' | b'~' | b'/' | b'(' | b')')
            || (i == 1 && byte == b':');
        if keep {
            url.push(char::from(byte));
        } else {
            url.push_str(&format!("%{byte:02X}"));
        }
    }
    Some(url)
}

/// Folders whose trees never hold downloads, though some are writable (`/dev/shm`) or
/// writable to an administrator: the system's own. A file a website named does not
/// belong beside the system's programs, libraries, configuration and devices. In order:
/// programs; libraries; the boot loader and kernels; system configuration; devices and
/// shared memory (`/dev/shm` is writable to everyone); the kernel's views of processes
/// and devices.
#[cfg(not(windows))]
pub const SYSTEM_DIRS: &[&str] = &[
    "/bin", "/sbin", "/usr", "/lib", "/lib32", "/lib64", "/libx32", "/boot", "/etc", "/dev",
    "/proc", "/sys",
];

/// Folders whose trees never hold downloads: the system's own programs and files.
#[cfg(windows)]
pub const SYSTEM_DIRS: &[&str] = &[
    // The system's own files.
    "C:\\Windows",
    // Installed programs.
    "C:\\Program Files",
    "C:\\Program Files (x86)",
];

/// Why `dir` cannot be a download folder, judged from its spelling alone: it must be
/// absolute, without `..`, not the root of the file system and not inside a system
/// folder (`SYSTEM_DIRS`). `None` when it can. Checked on the folder as the user gave
/// it and again where it really is, once links are resolved (`folder_problem`).
pub fn spelling_problem(dir: &Path) -> Option<String> {
    if !dir.is_absolute() {
        return Some("not an absolute path".to_string());
    }
    if dir
        .components()
        .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return Some("the path goes up with \"..\"".to_string());
    }
    if dir.parent().is_none() {
        return Some("it is the root of the file system".to_string());
    }
    SYSTEM_DIRS
        .iter()
        .find(|system| dir.starts_with(system))
        .map(|system| format!("it is inside the system folder {system}"))
}

/// Why `dir` cannot be a download folder: [`spelling_problem`], or it is the browser's
/// profile `profile` or inside it, where a website's file could stand in for one the
/// browser reads (its settings, plugins, filter lists). `None` when it can. Both paths
/// are compared as given: the caller resolves links first.
pub fn folder_problem(dir: &Path, profile: &Path) -> Option<String> {
    spelling_problem(dir).or_else(|| {
        dir.starts_with(profile)
            .then(|| "it is inside the browser's profile".to_string())
    })
}

/// Ids from here up name files the browser saves itself (pages, prints), which share
/// the downloads list with downloads, whose ids ([`DownloadIds`]) stay below.
pub const FIRST_SAVED_ID: u32 = 1 << 31;

/// The browser's own download ids, one per download whatever its session. CEF numbers
/// downloads from 1 in each request context, and every container and private session
/// has a context of its own, so CEF's ids repeat across sessions: a container's first
/// download and the profile's first are both 1.
#[derive(Debug, Default)]
pub struct DownloadIds {
    ids: HashMap<(Session, u32), u32>,
    last: u32,
}

impl DownloadIds {
    /// The id of CEF download `cef_id` of `session`'s request context: a new one the
    /// first time it is asked, the same one after. Ids count from 1 and stay below
    /// [`FIRST_SAVED_ID`]; past it (2^31 downloads in one run) they start again at 1.
    pub fn id(&mut self, session: Session, cef_id: u32) -> u32 {
        if let Some(&id) = self.ids.get(&(session, cef_id)) {
            return id;
        }
        self.last = if self.last + 1 >= FIRST_SAVED_ID {
            1
        } else {
            self.last + 1
        };
        self.ids.insert((session, cef_id), self.last);
        self.last
    }

    /// Forgets `session`'s CEF ids, when it gets a new request context (a container
    /// opened again after a lock), which counts from 1 again: its next downloads get new
    /// ids, and those of its old context keep theirs.
    pub fn forget(&mut self, session: Session) {
        self.ids.retain(|&(s, _), _| s != session);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn equal_cef_ids_of_different_sessions_are_different_downloads() {
        let mut ids = DownloadIds::default();
        let sessions = [
            Session::Default,
            Session::Container { id: 3 },
            Session::Private { id: 1 },
            Session::Private { id: 2 },
        ];
        let first: Vec<u32> = sessions.iter().map(|&s| ids.id(s, 1)).collect();
        assert_eq!(first.iter().collect::<HashSet<_>>().len(), sessions.len());
        assert!(first.iter().all(|&id| (1..FIRST_SAVED_ID).contains(&id)));
        // Asked again, in any order, each download keeps its id.
        for (&session, &id) in sessions.iter().zip(&first).rev() {
            assert_eq!(ids.id(session, 1), id);
        }
        // Another download of a session gets an id of its own.
        let second = ids.id(Session::Container { id: 3 }, 2);
        assert!(!first.contains(&second));
    }

    #[test]
    fn a_session_with_a_new_context_gets_new_ids_and_keeps_others() {
        let mut ids = DownloadIds::default();
        let container = Session::Container { id: 3 };
        let old = ids.id(container, 1);
        let default = ids.id(Session::Default, 1);
        ids.forget(container);
        let new = ids.id(container, 1);
        assert_ne!(new, old);
        assert_ne!(new, default);
        assert_eq!(ids.id(Session::Default, 1), default);
    }

    #[test]
    fn file_urls_encode_every_unsafe_byte() {
        assert_eq!(
            file_url(Path::new("/home/u/Downloads/a b#c?d%.pdf")).as_deref(),
            Some("file:///home/u/Downloads/a%20b%23c%3Fd%25.pdf")
        );
        assert_eq!(
            file_url(Path::new("/d/caf\u{e9}.txt")).as_deref(),
            Some("file:///d/caf%C3%A9.txt")
        );
        assert_eq!(file_url(Path::new("relative/a.txt")), None);
    }

    #[test]
    fn a_windows_drive_path_becomes_a_file_url() {
        assert_eq!(
            file_url(Path::new("C:/Users/u/Downloads/r e.pdf")).as_deref(),
            Some("file:///C:/Users/u/Downloads/r%20e.pdf")
        );
        // A colon anywhere but after the drive letter is encoded.
        assert_eq!(
            file_url(Path::new("C:/a:b")).as_deref(),
            Some("file:///C:/a%3Ab")
        );
    }

    fn env(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let map: Vec<(String, String)> = pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        move |key| map.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone())
    }

    #[test]
    fn prefers_environment_then_user_dirs_then_home() {
        let user_dirs = "# comment\nXDG_DOWNLOAD_DIR=\"$HOME/Descargas\"\n";
        assert_eq!(
            directory(
                env(&[("HOME", "/h"), ("XDG_DOWNLOAD_DIR", "/dl")]),
                Some(user_dirs)
            ),
            Some(PathBuf::from("/dl"))
        );
        assert_eq!(
            directory(env(&[("HOME", "/h")]), Some(user_dirs)),
            Some(PathBuf::from("/h/Descargas"))
        );
        assert_eq!(
            directory(env(&[("HOME", "/h")]), None),
            Some(PathBuf::from("/h/Downloads"))
        );
        assert_eq!(directory(env(&[]), None), None);
    }

    #[test]
    fn ignores_relative_configured_directories() {
        assert_eq!(
            directory(env(&[("HOME", "/h"), ("XDG_DOWNLOAD_DIR", "rel")]), None),
            Some(PathBuf::from("/h/Downloads"))
        );
    }

    #[test]
    fn strips_path_traversal_and_hidden_names() {
        assert_eq!(sanitize("../../.bashrc"), "_.._.bashrc");
        assert_eq!(sanitize("/etc/passwd"), "_etc_passwd");
        assert_eq!(sanitize(".profile"), "profile");
        assert_eq!(sanitize(".."), FALLBACK_NAME);
        assert_eq!(sanitize("a\\b\0c\nd"), "a_b_c_d");
        assert_eq!(sanitize("   "), FALLBACK_NAME);
        assert_eq!(sanitize("report.pdf"), "report.pdf");
    }

    #[test]
    fn windows_rules_remove_streams_devices_and_trailing_dots() {
        let w = |s: &str| sanitize_for(s, true);
        assert_eq!(w("a.txt:payload.exe"), "a.txt_payload.exe");
        assert_eq!(w(r#"x<y>z"q|r?s*t"#), "x_y_z_q_r_s_t");
        assert_eq!(w("invoice.pdf.exe. . "), "invoice.pdf.exe");
        assert_eq!(w("..."), FALLBACK_NAME);
        assert_eq!(w(". . ."), FALLBACK_NAME);
        for device in WINDOWS_DEVICES {
            for name in [
                device.to_string(),
                device.to_uppercase(),
                format!("{device}.txt"),
            ] {
                assert!(w(&name).starts_with('_'), "{name} -> {}", w(&name));
            }
        }
        assert_eq!(w("CON .txt"), "_CON .txt");
        assert_eq!(w("nUl.tar.gz"), "_nUl.tar.gz");
        assert_eq!(w("console.txt"), "console.txt");
        assert_eq!(w("com10"), "com10");
        assert_eq!(w("report.pdf"), "report.pdf");
    }

    #[test]
    fn unix_rules_keep_characters_windows_forbids() {
        assert_eq!(sanitize_for("a:b?.txt", false), "a:b?.txt");
        assert_eq!(sanitize_for("con", false), "con");
        assert_eq!(sanitize_for("a.", false), "a.");
    }

    #[test]
    fn a_right_to_left_override_never_reaches_a_file_name() {
        // "a<U+202E>fdp.exe" reads "aexe.pdf" wherever the name is shown.
        for windows in [true, false] {
            let name = sanitize_for("a\u{202E}fdp.exe", windows);
            assert!(!name.contains('\u{202E}'));
            assert_eq!(name, "a_fdp.exe");
        }
    }

    #[test]
    fn invisible_and_reordering_characters_never_reach_a_file_name() {
        // The bidirectional marks, embeddings, overrides and isolates, the zero-width
        // characters and other invisible format characters, written out by hand so
        // that a shorter list fails here.
        let required = [
            '\u{00AD}',
            '\u{061C}',
            '\u{180E}',
            '\u{200B}',
            '\u{200C}',
            '\u{200D}',
            '\u{200E}',
            '\u{200F}',
            '\u{202A}',
            '\u{202B}',
            '\u{202C}',
            '\u{202D}',
            '\u{202E}',
            '\u{2060}',
            '\u{2061}',
            '\u{2062}',
            '\u{2063}',
            '\u{2064}',
            '\u{2066}',
            '\u{2067}',
            '\u{2068}',
            '\u{2069}',
            '\u{206A}',
            '\u{206F}',
            '\u{FEFF}',
            '\u{FFF9}',
            '\u{FFFB}',
            '\u{E0001}',
            '\u{E0020}',
            '\u{E007F}',
        ];
        let listed = FORMAT_CHARACTERS
            .iter()
            .flat_map(|&(first, last)| first..=last);
        for c in required.into_iter().chain(listed) {
            for windows in [true, false] {
                let name = sanitize_for(&format!("invoice{c}fdp.exe"), windows);
                assert_eq!(name, "invoice_fdp.exe", "U+{:04X}", u32::from(c));
            }
        }
    }

    #[test]
    fn format_character_ranges_run_forward_in_order() {
        // A range that runs backwards would match nothing.
        assert!(FORMAT_CHARACTERS.iter().all(|&(first, last)| first <= last));
        for pair in FORMAT_CHARACTERS.windows(2) {
            assert!(pair[0].1 < pair[1].0, "{pair:?}");
        }
        // Letters of any script, digits and the characters around them stay.
        assert_eq!(
            sanitize("caf\u{e9} (1) \u{5e9}\u{5dc}\u{5d5}\u{5dd} \u{645}.txt"),
            "caf\u{e9} (1) \u{5e9}\u{5dc}\u{5d5}\u{5dd} \u{645}.txt"
        );
    }

    #[test]
    fn limits_name_length_on_char_boundaries() {
        let long = "é".repeat(150);
        let name = sanitize(&long);
        assert!(name.len() <= MAX_NAME_BYTES);
        assert!(name.chars().all(|c| c == 'é'));
    }

    #[test]
    fn picks_a_free_name() {
        let taken: HashSet<PathBuf> =
            [PathBuf::from("/d/a.txt"), PathBuf::from("/d/a (1).txt")].into();
        let exists = |p: &Path| taken.contains(p);
        assert_eq!(
            unique_path(Path::new("/d"), "a.txt", exists),
            PathBuf::from("/d/a (2).txt")
        );
        assert_eq!(
            unique_path(Path::new("/d"), "b.txt", exists),
            PathBuf::from("/d/b.txt")
        );
        let taken_plain: HashSet<PathBuf> = [PathBuf::from("/d/README")].into();
        assert_eq!(
            unique_path(Path::new("/d"), "README", |p| taken_plain.contains(p)),
            PathBuf::from("/d/README (1)")
        );
    }

    #[cfg(not(windows))]
    #[test]
    fn download_folders_are_absolute_and_never_the_system_or_the_profile() {
        let profile = Path::new("/home/u/.local/share/browser");
        for fine in [
            "/home/u/Downloads",
            "/home/u/Downloads/",
            "/home/u/./Downloads",
            "/tmp/downloads",
            "/run/media/u/stick",
            "/home/u",
            // Beside the profile, and a name that merely starts like it.
            "/home/u/.local/share/browser-files",
            "/usrlocal/files",
        ] {
            assert_eq!(folder_problem(Path::new(fine), profile), None, "{fine}");
        }
        let refused = |dir: &str| folder_problem(Path::new(dir), profile).unwrap_or_default();
        assert_eq!(refused("relative/dir"), "not an absolute path");
        assert_eq!(refused(""), "not an absolute path");
        assert!(refused("/home/u/../../etc").contains(".."));
        assert!(refused("/home/u/Downloads/..").contains(".."));
        assert_eq!(refused("/"), "it is the root of the file system");
        assert_eq!(refused("//"), "it is the root of the file system");
        assert!(refused("/home/u/.local/share/browser").contains("profile"));
        assert!(refused("/home/u/.local/share/browser/").contains("profile"));
        assert!(refused("/home/u/.local/share/browser/plugins").contains("profile"));
        assert!(refused("/home/u/.local/share/./browser/x").contains("profile"));
        // Every system folder, itself and below it.
        for system in SYSTEM_DIRS {
            for dir in [
                system.to_string(),
                format!("{system}/"),
                format!("{system}/a/b"),
            ] {
                assert_eq!(
                    refused(&dir),
                    format!("it is inside the system folder {system}"),
                    "{dir}"
                );
            }
        }
        assert!(refused("/dev/shm/x").contains("/dev"));
        assert!(refused("/proc/self/cwd").contains("/proc"));
        // The spelling alone knows nothing of the profile.
        assert_eq!(spelling_problem(profile), None);
    }
}
