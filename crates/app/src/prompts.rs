//! What a site asks for, in words the user can judge.
//!
//! Alloy-style browsers show no permission prompts, so the browser asks through its
//! own UI. Only requests it can describe plainly are ever shown; any request that
//! includes something else is denied without asking (fail closed), so an unfamiliar
//! permission can never be granted by a click on a vague prompt.

/// Permissions from `cef_permission_request_types_t` that can be asked for, with the
/// words shown to the user. Bit values are CEF's.
const PERMISSIONS: &[(u32, &str)] = &[
    (4, "use your camera"),                // CAMERA_STREAM
    (16, "read your clipboard"),           // CLIPBOARD
    (256, "know your location"),           // GEOLOCATION
    (4096, "use your microphone"),         // MIC_STREAM
    (32768, "show notifications"),         // NOTIFICATIONS
    (16384, "download multiple files"),    // MULTIPLE_DOWNLOADS
    (131072, "hide and lock the pointer"), // POINTER_LOCK
];

/// Media capture types from `cef_media_access_permission_types_t`, with their words.
const MEDIA: &[(u32, &str)] = &[
    (1, "use your microphone"),       // DEVICE_AUDIO_CAPTURE
    (2, "use your camera"),           // DEVICE_VIDEO_CAPTURE
    (4, "capture your system audio"), // DESKTOP_AUDIO_CAPTURE
    (8, "see your screen"),           // DESKTOP_VIDEO_CAPTURE
];

/// Describes a permission request, or returns the bits it cannot describe.
pub fn permission_words(requested: u32) -> Result<Vec<&'static str>, u32> {
    words(requested, PERMISSIONS)
}

/// Describes a media access request, or returns the bits it cannot describe.
pub fn media_words(requested: u32) -> Result<Vec<&'static str>, u32> {
    words(requested, MEDIA)
}

fn words(requested: u32, table: &[(u32, &'static str)]) -> Result<Vec<&'static str>, u32> {
    let known = table.iter().fold(0, |acc, (bit, _)| acc | bit);
    let unknown = requested & !known;
    if requested == 0 || unknown != 0 {
        return Err(unknown);
    }
    let mut out: Vec<&'static str> = table
        .iter()
        .filter(|(bit, _)| requested & bit != 0)
        .map(|&(_, w)| w)
        .collect();
    out.dedup();
    Ok(out)
}

/// Joins request words into one phrase: `a`, `a and b`, `a, b and c`.
pub fn sentence(words: &[&str]) -> String {
    match words {
        [] => String::new(),
        [one] => (*one).to_string(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn describes_known_permissions() {
        assert_eq!(permission_words(256), Ok(vec!["know your location"]));
        assert_eq!(
            permission_words(4 | 4096),
            Ok(vec!["use your camera", "use your microphone"])
        );
    }

    #[test]
    fn refuses_to_describe_unknown_or_mixed_requests() {
        // VR session (1 << 21) is not something the browser asks about.
        assert_eq!(permission_words(1 << 21), Err(1 << 21));
        // A known permission bundled with an unknown one is still refused as a whole.
        assert_eq!(permission_words(256 | (1 << 21)), Err(1 << 21));
        assert_eq!(permission_words(0), Err(0));
        assert_eq!(media_words(16), Err(16));
    }

    #[test]
    fn every_listed_permission_is_described() {
        for &(bit, word) in PERMISSIONS {
            assert_eq!(permission_words(bit), Ok(vec![word]));
        }
        for &(bit, word) in MEDIA {
            assert_eq!(media_words(bit), Ok(vec![word]));
        }
    }

    #[test]
    fn describes_media_capture() {
        assert_eq!(
            media_words(1 | 2),
            Ok(vec!["use your microphone", "use your camera"])
        );
        assert_eq!(media_words(8), Ok(vec!["see your screen"]));
    }

    #[test]
    fn joins_words_into_a_phrase() {
        assert_eq!(sentence(&[]), "");
        assert_eq!(sentence(&["a"]), "a");
        assert_eq!(sentence(&["a", "b"]), "a and b");
        assert_eq!(sentence(&["a", "b", "c"]), "a, b and c");
    }
}
