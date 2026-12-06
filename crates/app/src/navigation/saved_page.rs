//! "Save page" in a page's context menu: the page as one MHTML file in the download
//! folder, which Chromium opens again offline with its images and styles.
//!
//! CEF has no call for Chromium's own "Save page as", so the browser asks the page for
//! a snapshot through DevTools (`Page.captureSnapshot`, an experimental method that
//! the end-to-end check `downloads.savePageMhtml` covers); `shell::page_save` does the
//! I/O. The snapshot is the page as Chromium serializes it, without its scripts
//! running again when it is opened.

use crate::navigation::downloads;
use serde_json::Value;

/// Largest snapshot saved, in bytes of text; a larger page is refused rather than held
/// in the browser process whole.
pub const MAX_BYTES: usize = 200 * 1024 * 1024;

/// Parameters of `Page.captureSnapshot`.
pub const SNAPSHOT_PARAMS: &str = r#"{"format":"mhtml"}"#;

/// The file a page titled `title` is saved as: the title made one safe file name
/// (`downloads::sanitize`) ending in `.mhtml`.
pub fn file_name(title: &str) -> String {
    let mut name = downloads::sanitize(title.trim());
    // Room for the extension within the length `sanitize` allows.
    while name.len() > 194 {
        name.pop();
    }
    format!("{name}.mhtml")
}

/// The snapshot in a `Page.captureSnapshot` result; an error, in words for the user,
/// for any other shape or a snapshot over [`MAX_BYTES`].
pub fn snapshot(result: &Value) -> Result<&str, String> {
    let data = result["data"]
        .as_str()
        .filter(|d| !d.is_empty())
        .ok_or("the page gave no snapshot")?;
    if data.len() > MAX_BYTES {
        return Err(format!(
            "the page is larger than {} MB",
            MAX_BYTES / (1024 * 1024)
        ));
    }
    Ok(data)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn saved_names_are_safe_and_end_in_mhtml() {
        assert_eq!(file_name("Example Domain"), "Example Domain.mhtml");
        assert_eq!(file_name("  a/b\\c "), "a_b_c.mhtml");
        assert_eq!(file_name("../../etc/passwd"), "_.._etc_passwd.mhtml");
        assert_eq!(file_name(""), "download.mhtml");
        let name = file_name(&"x".repeat(500));
        assert!(name.len() <= 200 && name.ends_with(".mhtml"), "{name}");
    }

    #[test]
    fn the_snapshot_is_taken_from_its_data_and_nothing_else() {
        assert_eq!(
            snapshot(&json!({ "data": "MIME-Version: 1.0" })),
            Ok("MIME-Version: 1.0")
        );
        for result in [
            json!({}),
            json!({ "data": "" }),
            json!({ "data": 1 }),
            json!(null),
        ] {
            assert!(snapshot(&result).is_err(), "{result}");
        }
    }

    #[test]
    fn the_snapshot_asks_for_mhtml() {
        let params: Value = serde_json::from_str(SNAPSHOT_PARAMS).unwrap();
        assert_eq!(params["format"], "mhtml");
    }
}
