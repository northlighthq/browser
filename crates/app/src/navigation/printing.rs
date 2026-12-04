//! Printing as saving a PDF (ADR 0043): what a print job is saved as.
//!
//! CEF on Linux renders a print job into a PDF file and hands it to the browser
//! (`CefPrintHandler::OnPrintJob`); sending it to a printer would need a printer dialog,
//! which CEF leaves to the browser and this browser does not have yet. The browser
//! therefore saves the job in the download folder. This module holds the pure parts:
//! the paper the job is laid out on and the name of the saved file.

use super::downloads;

/// The resolution print jobs are laid out at, in dots per inch. The output is a PDF, so
/// text and vector drawings stay sharp at any resolution; this is the resolution images
/// of the page are kept at.
pub const DPI: i32 = 300;

/// The paper a print job is laid out on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Paper {
    /// ISO A4, 210 × 297 mm.
    A4,
    /// US Letter, 8.5 × 11 in.
    Letter,
}

/// Territories whose default paper is US Letter: CLDR's `supplementalData.xml`
/// (`<paperSize type="US-Letter" territories="…"/>`); every other territory uses A4.
const LETTER_TERRITORIES: &[&str] = &[
    "BZ", "CA", "CL", "CO", "CR", "GT", "MX", "NI", "PA", "PH", "PR", "SV", "US", "VE",
];

impl Paper {
    /// The paper of the user's locale: the territory of the first of `LC_ALL`,
    /// `LC_PAPER` and `LANG` that is set and not empty (POSIX precedence), looked up
    /// with `env`. A4 when no territory is named (`C`, `POSIX`, `en`) or none is set.
    pub fn of_locale(env: impl Fn(&str) -> Option<String>) -> Paper {
        let locale = ["LC_ALL", "LC_PAPER", "LANG"]
            .into_iter()
            .find_map(|name| env(name).filter(|v| !v.is_empty()));
        let territory = locale.as_deref().and_then(territory);
        match territory {
            Some(t) if LETTER_TERRITORIES.contains(&t.as_str()) => Paper::Letter,
            _ => Paper::A4,
        }
    }

    /// The paper's width and height in device units at `dpi`, portrait, rounded.
    pub fn size_at(self, dpi: i32) -> (i32, i32) {
        // Thousandths of an inch: A4 is 210 mm = 8.268 in by 297 mm = 11.693 in.
        let (width, height) = match self {
            Paper::A4 => (8268, 11693),
            Paper::Letter => (8500, 11000),
        };
        let at = |milli_inches: i64| ((milli_inches * i64::from(dpi) + 500) / 1000) as i32;
        (at(width), at(height))
    }
}

/// The territory of a POSIX locale name, upper case: `en_US.UTF-8` and `es_MX@euro`
/// name `US` and `MX`. `None` when the name has none.
fn territory(locale: &str) -> Option<String> {
    let name = locale.split(['.', '@']).next()?;
    let (_, territory) = name.split_once('_')?;
    let territory = territory.to_ascii_uppercase();
    (territory.len() == 2 && territory.chars().all(|c| c.is_ascii_alphabetic()))
        .then_some(territory)
}

/// The name a print job called `document` (the page's title, as CEF gives it) is saved
/// under: the title made one safe file name (`downloads::sanitize`) ending in `.pdf`,
/// without doubling an extension the title already has (`report.pdf`).
pub fn file_name(document: &str) -> String {
    let trimmed = document.trim();
    let stem = match trimmed.len().checked_sub(4) {
        Some(at) if trimmed.is_char_boundary(at) && trimmed[at..].eq_ignore_ascii_case(".pdf") => {
            &trimmed[..at]
        }
        _ => trimmed,
    };
    let mut name = downloads::sanitize(stem);
    // Room for the extension within the length `sanitize` allows.
    while name.len() > 196 {
        name.pop();
    }
    format!("{name}.pdf")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env<'a>(vars: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
        move |name| {
            vars.iter()
                .find(|(k, _)| *k == name)
                .map(|(_, v)| v.to_string())
        }
    }

    #[test]
    fn letter_territories_get_letter_and_the_rest_a4() {
        for lang in ["en_US.UTF-8", "fr_CA.UTF-8", "es_MX", "en_PH.utf8", "es_us"] {
            assert_eq!(
                Paper::of_locale(env(&[("LANG", lang)])),
                Paper::Letter,
                "{lang}"
            );
        }
        for lang in [
            "en_GB.UTF-8",
            "es_ES.UTF-8",
            "de_DE@euro",
            "C",
            "POSIX",
            "en",
            "C.UTF-8",
            "",
        ] {
            assert_eq!(
                Paper::of_locale(env(&[("LANG", lang)])),
                Paper::A4,
                "{lang}"
            );
        }
        assert_eq!(Paper::of_locale(env(&[])), Paper::A4);
    }

    #[test]
    fn lc_all_then_lc_paper_then_lang_decide() {
        let us = "en_US.UTF-8";
        let es = "es_ES.UTF-8";
        assert_eq!(
            Paper::of_locale(env(&[("LANG", es), ("LC_PAPER", us)])),
            Paper::Letter
        );
        assert_eq!(
            Paper::of_locale(env(&[("LANG", us), ("LC_PAPER", es)])),
            Paper::A4
        );
        assert_eq!(
            Paper::of_locale(env(&[("LANG", us), ("LC_PAPER", us), ("LC_ALL", es)])),
            Paper::A4
        );
        // An empty variable does not count as set.
        assert_eq!(
            Paper::of_locale(env(&[("LANG", us), ("LC_ALL", "")])),
            Paper::Letter
        );
    }

    #[test]
    fn odd_territories_are_not_letter() {
        for lang in ["en_USA.UTF-8", "en_U1", "en_", "_US", "en_US_POSIX"] {
            let expected = if lang == "_US" {
                Paper::Letter
            } else {
                Paper::A4
            };
            assert_eq!(Paper::of_locale(env(&[("LANG", lang)])), expected, "{lang}");
        }
    }

    #[test]
    fn paper_sizes_in_device_units() {
        // A4 at 300 dpi: 8.268 in * 300 = 2480.4 -> 2480; 11.693 in * 300 = 3507.9 -> 3508.
        assert_eq!(Paper::A4.size_at(300), (2480, 3508));
        assert_eq!(Paper::Letter.size_at(300), (2550, 3300));
        assert_eq!(Paper::Letter.size_at(72), (612, 792));
    }

    #[test]
    fn saved_names_end_in_one_pdf_extension() {
        assert_eq!(file_name("Fixture One"), "Fixture One.pdf");
        assert_eq!(file_name("doc.pdf"), "doc.pdf");
        assert_eq!(file_name("REPORT.PDF"), "REPORT.pdf");
        assert_eq!(file_name("  notes.txt "), "notes.txt.pdf");
        assert_eq!(file_name("a/b\\c"), "a_b_c.pdf");
        assert_eq!(file_name("../../etc/passwd"), "_.._etc_passwd.pdf");
        assert_eq!(file_name(""), "download.pdf");
        assert_eq!(file_name(".pdf"), "download.pdf");
        assert_eq!(file_name("é.pdf"), "é.pdf");
        let long = "x".repeat(500);
        let name = file_name(&long);
        assert!(name.len() <= 200 && name.ends_with(".pdf"), "{name}");
    }
}
