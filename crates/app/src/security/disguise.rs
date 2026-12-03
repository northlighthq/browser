//! Downloads that are programs in disguise (`docs/adr/0033-scam-prevention.md`,
//! section 5): a name that makes a program look like a document, a type that runs when
//! opened and is almost never downloaded for a good reason, or a program from a site
//! the user has not used.
//!
//! Judged from the file's name alone, as saved: the browser never opens, runs or
//! deletes a download, and the user is only told why it looks wrong. Extensions are
//! compared without regard to case and after the trailing dots and blanks that Windows
//! drops from file names (`invoice.exe.` is saved as `invoice.exe` there).

/// Where a download would run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    Linux,
    Windows,
}

impl Platform {
    /// The platform this browser runs on.
    pub fn current() -> Self {
        if cfg!(windows) {
            Platform::Windows
        } else {
            Platform::Linux
        }
    }

    /// Extensions of files that run, or install or mount something that does, when
    /// opened on this platform.
    fn runs(self) -> &'static [&'static str] {
        match self {
            Platform::Windows => WINDOWS_RUNS,
            Platform::Linux => LINUX_RUNS,
        }
    }

    /// Extensions of [`Platform::runs`] that are almost never downloaded for a good
    /// reason, with what they are.
    fn rare(self) -> &'static [(&'static str, &'static str)] {
        match self {
            Platform::Windows => WINDOWS_RARE,
            Platform::Linux => LINUX_RARE,
        }
    }
}

/// Windows: programs (`exe`, `com`, `scr`, `pif`), installers (`msi`, `appx`, `msix`,
/// `appinstaller`), scripts run by the system's hosts (`bat`, `cmd`, `ps1`, `vbs`,
/// `vbe`, `js`, `jse`, `wsf`, `wsh`, `hta`), Java (`jar`), disk images that open as a
/// drive without the download's origin mark (`iso`, `img`, `vhd`, `vhdx`), and files
/// that run a command or change the system when opened (`lnk`, `cpl`, `msc`, `reg`).
const WINDOWS_RUNS: &[&str] = &[
    "exe",
    "com",
    "scr",
    "pif",
    "msi",
    "appx",
    "msix",
    "appinstaller",
    "bat",
    "cmd",
    "ps1",
    "vbs",
    "vbe",
    "js",
    "jse",
    "wsf",
    "wsh",
    "hta",
    "jar",
    "iso",
    "img",
    "vhd",
    "vhdx",
    "lnk",
    "cpl",
    "msc",
    "reg",
];

/// Windows types that are almost never a legitimate download: shortcuts, HTML
/// applications, screen savers, program information files and Control Panel items run
/// code when opened and are what malware mail and pages send instead of an `.exe`.
const WINDOWS_RARE: &[(&str, &str)] = &[
    ("lnk", "a Windows shortcut"),
    ("hta", "an HTML application"),
    ("scr", "a screen saver"),
    ("pif", "a program information file"),
    ("cpl", "a Control Panel item"),
];

/// Linux: shell scripts and self-extracting installers (`sh`, `run`, `bin`),
/// AppImages, packages (`deb`, `rpm`), Java (`jar`), and desktop launchers, which run
/// their command when opened in a file manager that trusts them.
const LINUX_RUNS: &[&str] = &[
    "sh", "run", "bin", "appimage", "deb", "rpm", "jar", "desktop",
];

/// Linux types that are almost never a legitimate download: a desktop launcher shows
/// any name and icon it likes and runs any command.
const LINUX_RARE: &[(&str, &str)] = &[("desktop", "a desktop launcher")];

/// Extensions of files that look harmless, with what a user takes them for.
const LOOKS_LIKE: &[(&str, &str)] = &[
    ("pdf", "a PDF document"),
    ("doc", "a Word document"),
    ("docx", "a Word document"),
    ("odt", "a document"),
    ("rtf", "a document"),
    ("txt", "a text file"),
    ("xls", "a spreadsheet"),
    ("xlsx", "a spreadsheet"),
    ("ods", "a spreadsheet"),
    ("csv", "a spreadsheet"),
    ("ppt", "a presentation"),
    ("pptx", "a presentation"),
    ("odp", "a presentation"),
    ("jpg", "an image"),
    ("jpeg", "an image"),
    ("png", "an image"),
    ("gif", "an image"),
    ("bmp", "an image"),
    ("webp", "an image"),
    ("heic", "an image"),
    ("mp3", "an audio file"),
    ("wav", "an audio file"),
    ("ogg", "an audio file"),
    ("flac", "an audio file"),
    ("m4a", "an audio file"),
    ("mp4", "a video"),
    ("mkv", "a video"),
    ("avi", "a video"),
    ("mov", "a video"),
    ("webm", "a video"),
];

/// Blank characters before the extension that push it out of sight: this many or more
/// in a row.
const HIDING_BLANKS: usize = 2;

/// Why a download looks like a program in disguise.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Risk {
    /// A harmless-looking extension before one that runs (`invoice.pdf.exe`).
    LooksLike(&'static str),
    /// A run of blank characters before an extension that runs, which pushes it out of
    /// sight in a narrow list.
    HiddenType,
    /// Characters that reverse the order the name reads in, in the name of a file that
    /// runs (`invoice<U+202E>fdp.exe` reads `invoiceexe.pdf`).
    Reordered,
    /// A type that runs on this platform and is almost never a legitimate download.
    Rare(&'static str),
    /// A type that runs on this platform, from a site the user has not used.
    NewSite,
}

/// Whether `c` reorders text: the bidirectional marks, embeddings, overrides and
/// isolates of Unicode.
fn reorders(c: char) -> bool {
    matches!(
        c,
        '\u{200E}' | '\u{200F}' | '\u{061C}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'
    )
}

/// Whether `c` shows as nothing or as a space: white space, and the invisible fillers
/// and zero-width characters that names use to pad.
fn blank(c: char) -> bool {
    c.is_whitespace()
        || matches!(
            c,
            '\u{200B}'
                | '\u{2060}'
                | '\u{FEFF}'
                | '\u{2800}'
                | '\u{3164}'
                | '\u{115F}'
                | '\u{1160}'
                | '\u{FFA0}'
        )
}

/// The extension of `name` (lower case) and what comes before it, after the trailing
/// dots and blanks Windows drops; `None` without an extension.
fn split(name: &str) -> Option<(&str, String)> {
    let name = name.trim_end_matches(|c: char| c == '.' || blank(c));
    let (stem, ext) = name.rsplit_once('.')?;
    (!ext.is_empty()).then(|| (stem, ext.to_lowercase()))
}

/// Judges a download named `name` (as saved) on `platform`, from a site the user has
/// used before (`known_site`) or not. `None` when nothing looks wrong.
pub fn judge(name: &str, platform: Platform, known_site: bool) -> Option<Risk> {
    let (stem, ext) = split(name)?;
    let runs_anywhere = WINDOWS_RUNS.contains(&ext.as_str()) || LINUX_RUNS.contains(&ext.as_str());
    if runs_anywhere {
        if name.chars().any(reorders) {
            return Some(Risk::Reordered);
        }
        if stem.chars().rev().take_while(|&c| blank(c)).count() >= HIDING_BLANKS {
            return Some(Risk::HiddenType);
        }
        let before = stem
            .trim_end_matches(blank)
            .rsplit_once('.')
            .map(|(_, e)| e.trim_matches(blank).to_lowercase());
        if let Some(looks) = before.and_then(|b| LOOKS_LIKE.iter().find(|(e, _)| *e == b)) {
            return Some(Risk::LooksLike(looks.1));
        }
    }
    if !platform.runs().contains(&ext.as_str()) {
        return None;
    }
    if let Some((_, what)) = platform.rare().iter().find(|(e, _)| *e == ext) {
        return Some(Risk::Rare(what));
    }
    (!known_site).then_some(Risk::NewSite)
}

/// Whether the user has used `site` before: it is the site of a saved login's origin or
/// of a bookmark, or the session history holds at least two of its pages (the page that
/// offers the download and another). `saved`, `bookmarked` and `visited` are addresses.
pub fn known_site<'a>(
    site: &str,
    saved: impl IntoIterator<Item = &'a str>,
    bookmarked: impl IntoIterator<Item = &'a str>,
    visited: impl IntoIterator<Item = &'a str>,
) -> bool {
    let of = |url: &str| super::sites::site_of(url).is_some_and(|s| s == site);
    saved.into_iter().any(of)
        || bookmarked.into_iter().any(of)
        || visited.into_iter().filter(|u| of(u)).take(2).count() >= 2
}

/// `name` as the warning shows it: characters that reorder or hide text are named
/// (`<U+202E>`), and a run of blanks says how long it is, so that the name reads as it
/// is stored.
pub fn visible(name: &str) -> String {
    fn end_run(out: &mut String, run: &mut usize) {
        match *run {
            0 => {}
            1 => out.push(' '),
            n => out.push_str(&format!(" <{n} blanks> ")),
        }
        *run = 0;
    }
    let mut out = String::new();
    let mut run = 0;
    for c in name.chars() {
        if c.is_whitespace() {
            run += 1;
            continue;
        }
        end_run(&mut out, &mut run);
        if reorders(c) || blank(c) {
            out.push_str(&format!("<U+{:04X}>", u32::from(c)));
        } else {
            out.push(c);
        }
    }
    end_run(&mut out, &mut run);
    out
}

/// What the downloads sheet says about download `name` (as saved) from `site`.
pub fn warning_text(name: &str, site: &str, risk: Risk) -> String {
    let name = visible(name);
    match risk {
        Risk::LooksLike(what) => format!("{name} is a program named like {what}."),
        Risk::HiddenType => {
            format!("{name} is a program whose type is pushed out of sight by blank characters.")
        }
        Risk::Reordered => {
            format!("{name} is a program; characters in its name reverse the order it reads in.")
        }
        Risk::Rare(what) => format!(
            "{name} is {what}, which runs when opened and is almost never a legitimate download."
        ),
        Risk::NewSite => format!(
            "{name} is a program from {site}, a site you had not visited in this session \
             and have no bookmark or saved password for."
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Platform::{Linux, Windows};

    #[test]
    fn a_document_extension_before_one_that_runs_is_a_disguise_on_every_platform() {
        for platform in [Linux, Windows] {
            for (name, what) in [
                ("invoice.pdf.exe", "a PDF document"),
                ("INVOICE.PDF.EXE", "a PDF document"),
                ("photo.jpg.desktop", "an image"),
                ("song.mp3.scr", "an audio file"),
                ("report.docx .js", "a Word document"),
                ("invoice.pdf.exe.", "a PDF document"),
                ("invoice.pdf.exe . ", "a PDF document"),
                ("budget.xlsx.sh", "a spreadsheet"),
            ] {
                assert_eq!(
                    judge(name, platform, true),
                    Some(Risk::LooksLike(what)),
                    "{name} on {platform:?}"
                );
            }
        }
    }

    #[test]
    fn a_harmless_name_or_a_harmless_last_type_is_not_a_disguise() {
        for name in [
            "invoice.pdf",
            "archive.tar.gz",
            "invoice.exe.pdf",
            "photo.jpg.png",
            "notes.txt",
            "no extension",
            "",
            ".",
            "...",
            "trailing.",
            "report.pdf      .txt",
            "invoice\u{202E}fdp.zip",
        ] {
            for platform in [Linux, Windows] {
                assert_eq!(
                    judge(name, platform, false),
                    None,
                    "{name:?} on {platform:?}"
                );
            }
        }
    }

    #[test]
    fn blanks_that_push_the_type_out_of_sight_are_a_disguise() {
        for name in [
            "invoice.pdf          .exe",
            "invoice  .sh",
            "invoice\u{3000}\u{3000}.exe",
            "invoice\u{2800}\u{2800}\u{2800}.exe",
            "invoice\u{200B}\u{200B}.exe",
            "invoice\u{00A0}\u{00A0}.scr",
        ] {
            assert_eq!(judge(name, Linux, true), Some(Risk::HiddenType), "{name:?}");
        }
        // One blank is not a run (and nothing before it looks harmless).
        assert_eq!(judge("my setup .exe", Linux, true), None);
    }

    #[test]
    fn characters_that_reverse_the_name_of_a_program_are_a_disguise() {
        for c in ['\u{202E}', '\u{202D}', '\u{2067}', '\u{200F}', '\u{061C}'] {
            let name = format!("invoice{c}fdp.exe");
            assert_eq!(judge(&name, Linux, true), Some(Risk::Reordered), "{c:?}");
            assert_eq!(judge(&name, Windows, true), Some(Risk::Reordered), "{c:?}");
        }
        assert_eq!(
            judge("photo\u{202E}gpj.sh", Windows, true),
            Some(Risk::Reordered)
        );
    }

    #[test]
    fn rarely_legitimate_types_are_named_only_where_they_run() {
        for (ext, what) in WINDOWS_RARE {
            let name = format!("Document.{}", ext.to_uppercase());
            assert_eq!(
                judge(&name, Windows, true),
                Some(Risk::Rare(what)),
                "{name}"
            );
            assert_eq!(judge(&name, Linux, false), None, "{name} on Linux");
        }
        for (ext, what) in LINUX_RARE {
            let name = format!("Document.{ext}");
            assert_eq!(judge(&name, Linux, true), Some(Risk::Rare(what)), "{name}");
            assert_eq!(judge(&name, Windows, false), None, "{name} on Windows");
        }
    }

    #[test]
    fn every_rare_type_is_one_that_runs_on_its_platform() {
        for (ext, _) in WINDOWS_RARE {
            assert!(WINDOWS_RUNS.contains(ext), "{ext}");
        }
        for (ext, _) in LINUX_RARE {
            assert!(LINUX_RUNS.contains(ext), "{ext}");
        }
    }

    #[test]
    fn a_program_that_runs_here_warns_only_from_a_site_the_user_has_not_used() {
        for platform in [Linux, Windows] {
            for ext in platform.runs() {
                let name = format!("setup.{ext}");
                let rare = platform.rare().iter().any(|(e, _)| e == ext);
                let expected = if rare { None } else { Some(Risk::NewSite) };
                if !rare {
                    assert_eq!(
                        judge(&name, platform, true),
                        None,
                        "{name} from a known site"
                    );
                }
                assert_eq!(
                    judge(&name, platform, false).filter(|r| *r == Risk::NewSite),
                    expected,
                    "{name} from a new site on {platform:?}"
                );
            }
        }
        // A program for the other platform is not one here.
        assert_eq!(judge("setup.exe", Linux, false), None);
        assert_eq!(judge("setup.sh", Windows, false), None);
        assert_eq!(judge("setup.AppImage", Linux, false), Some(Risk::NewSite));
    }

    #[test]
    fn a_site_is_known_by_a_saved_login_a_bookmark_or_two_pages_this_session() {
        let site = "example.org";
        let none: [&str; 0] = [];
        assert!(known_site(site, ["https://login.example.org"], none, none));
        assert!(known_site(site, none, ["https://www.example.org/x"], none));
        assert!(known_site(
            site,
            none,
            none,
            ["https://example.org/a", "https://www.example.org/b"]
        ));
        assert!(!known_site(
            site,
            none,
            none,
            ["https://example.org/download"]
        ));
        assert!(!known_site(
            site,
            ["https://example.org.evil.test"],
            ["https://notexample.org/"],
            ["https://example.com/a", "https://example.com/b"]
        ));
    }

    #[test]
    fn the_warning_shows_hidden_characters_and_says_why() {
        assert_eq!(
            warning_text(
                "invoice.pdf.exe",
                "bad.example",
                Risk::LooksLike("a PDF document")
            ),
            "invoice.pdf.exe is a program named like a PDF document."
        );
        assert_eq!(
            warning_text("invoice\u{202E}fdp.exe", "bad.example", Risk::Reordered),
            "invoice<U+202E>fdp.exe is a program; characters in its name reverse the order it reads in."
        );
        assert_eq!(
            warning_text("invoice.pdf      .exe", "bad.example", Risk::HiddenType),
            "invoice.pdf <6 blanks> .exe is a program whose type is pushed out of sight by blank characters."
        );
        assert_eq!(
            warning_text("a\u{2800}\u{2800}.exe", "bad.example", Risk::HiddenType),
            "a<U+2800><U+2800>.exe is a program whose type is pushed out of sight by blank characters."
        );
        assert_eq!(
            warning_text(
                "tool.desktop",
                "bad.example",
                Risk::Rare("a desktop launcher")
            ),
            "tool.desktop is a desktop launcher, which runs when opened and is almost never a legitimate download."
        );
        assert_eq!(
            warning_text("setup.sh", "bad.example", Risk::NewSite),
            "setup.sh is a program from bad.example, a site you had not visited in this session and have no bookmark or saved password for."
        );
    }
}
