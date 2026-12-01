//! What a site asks for, in words the user can judge.
//!
//! Alloy-style browsers show no permission prompts, so the browser asks through its
//! own UI. Only requests it can describe plainly are ever shown; any request that
//! includes something else is denied without asking (fail closed), so an unfamiliar
//! permission can never be granted by a click on a vague prompt.

use crate::workspace::session::Session;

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

/// Most permission answers remembered; the oldest are forgotten first.
pub const MAX_ANSWERS: usize = 256;

/// An answer to a permission request, remembered for the lock card while the browser
/// runs (never written to the profile: which sites asked for what is browsing data).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Answer {
    pub session: Session,
    /// The requesting origin, as CEF reported it.
    pub origin: String,
    /// What was asked, in the words the prompt used.
    pub what: String,
    pub allowed: bool,
    /// Denied without asking (see `permission_words`).
    pub automatic: bool,
}

/// Adds `answer` to `log`, replacing an earlier answer to the same question from the
/// same origin in the same session, and keeps at most [`MAX_ANSWERS`].
pub fn remember(log: &mut Vec<Answer>, answer: Answer) {
    log.retain(|a| {
        !(a.session == answer.session && a.origin == answer.origin && a.what == answer.what)
    });
    log.push(answer);
    if log.len() > MAX_ANSWERS {
        let excess = log.len() - MAX_ANSWERS;
        log.drain(..excess);
    }
}

/// The answers given to `origin` in `session`, oldest first.
pub fn answers_for<'a>(
    log: &'a [Answer],
    session: Session,
    origin: &'a str,
) -> impl Iterator<Item = &'a Answer> {
    log.iter().filter(move |a| {
        a.session == session && crate::security::sitecard::same_origin(&a.origin, origin)
    })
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

    fn answer(session: Session, origin: &str, what: &str, allowed: bool) -> Answer {
        Answer {
            session,
            origin: origin.to_string(),
            what: what.to_string(),
            allowed,
            automatic: false,
        }
    }

    #[test]
    fn the_latest_answer_to_a_question_replaces_the_earlier_one() {
        let mut log = Vec::new();
        remember(
            &mut log,
            answer(Session::Default, "https://a.test/", "use your camera", true),
        );
        remember(
            &mut log,
            answer(
                Session::Default,
                "https://a.test/",
                "use your camera",
                false,
            ),
        );
        remember(
            &mut log,
            answer(
                Session::Default,
                "https://a.test/",
                "know your location",
                true,
            ),
        );
        let found: Vec<(&str, bool)> =
            answers_for(&log, Session::Default, "https://a.test/page?x=1")
                .map(|a| (a.what.as_str(), a.allowed))
                .collect();
        assert_eq!(
            found,
            [("use your camera", false), ("know your location", true)]
        );
    }

    #[test]
    fn answers_belong_to_their_session_and_origin() {
        let mut log = Vec::new();
        let private = Session::Private { id: 1 };
        remember(
            &mut log,
            answer(private, "https://a.test/", "use your camera", true),
        );
        remember(
            &mut log,
            answer(Session::Default, "https://b.test/", "use your camera", true),
        );
        assert_eq!(
            answers_for(&log, Session::Default, "https://a.test").count(),
            0
        );
        assert_eq!(answers_for(&log, private, "https://a.test").count(), 1);
        assert_eq!(answers_for(&log, private, "http://a.test").count(), 0);
    }

    #[test]
    fn the_log_is_bounded_and_forgets_the_oldest() {
        let mut log = Vec::new();
        for i in 0..(MAX_ANSWERS + 50) {
            remember(
                &mut log,
                answer(Session::Default, &format!("https://h{i}.test/"), "x", true),
            );
        }
        assert_eq!(log.len(), MAX_ANSWERS);
        assert_eq!(log[0].origin, "https://h50.test/");
    }
}
