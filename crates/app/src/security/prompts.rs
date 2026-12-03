//! What a site asks for, in words the user can judge.
//!
//! Alloy-style browsers show no permission prompts, so the browser asks through its
//! own UI. Only requests it can describe plainly are ever shown; any request that
//! includes something else is denied without asking (fail closed), so an unfamiliar
//! permission can never be granted by a click on a vague prompt.

use crate::security::permissions::Permission;
use crate::workspace::session::Session;

/// Permissions from `cef_permission_request_types_t` that can be asked for. Bit values
/// are CEF's.
const PERMISSIONS: &[(u32, Permission)] = &[
    (4, Permission::Camera),                // CAMERA_STREAM
    (16, Permission::Clipboard),            // CLIPBOARD
    (256, Permission::Location),            // GEOLOCATION
    (4096, Permission::Microphone),         // MIC_STREAM
    (32768, Permission::Notifications),     // NOTIFICATIONS
    (16384, Permission::MultipleDownloads), // MULTIPLE_DOWNLOADS
    (131072, Permission::PointerLock),      // POINTER_LOCK
];

/// Media capture types from `cef_media_access_permission_types_t`.
const MEDIA: &[(u32, Permission)] = &[
    (1, Permission::Microphone),  // DEVICE_AUDIO_CAPTURE
    (2, Permission::Camera),      // DEVICE_VIDEO_CAPTURE
    (4, Permission::SystemAudio), // DESKTOP_AUDIO_CAPTURE
    (8, Permission::Screen),      // DESKTOP_VIDEO_CAPTURE
];

/// What a permission request asks for, or the bits it cannot describe.
pub fn permission_kinds(requested: u32) -> Result<Vec<Permission>, u32> {
    kinds(requested, PERMISSIONS)
}

/// What a media access request asks for, or the bits it cannot describe.
pub fn media_kinds(requested: u32) -> Result<Vec<Permission>, u32> {
    kinds(requested, MEDIA)
}

fn kinds(requested: u32, table: &[(u32, Permission)]) -> Result<Vec<Permission>, u32> {
    let known = table.iter().fold(0, |acc, (bit, _)| acc | bit);
    let unknown = requested & !known;
    if requested == 0 || unknown != 0 {
        return Err(unknown);
    }
    let mut out: Vec<Permission> = table
        .iter()
        .filter(|(bit, _)| requested & bit != 0)
        .map(|&(_, p)| p)
        .collect();
    out.dedup();
    Ok(out)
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
    /// Denied without asking (see `permission_kinds`).
    pub automatic: bool,
    /// Why it was denied without asking, when the browser cannot provide what was
    /// asked (see `Permission::unavailable`).
    pub reason: Option<&'static str>,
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
        assert_eq!(permission_kinds(256), Ok(vec![Permission::Location]));
        assert_eq!(
            permission_kinds(4 | 4096),
            Ok(vec![Permission::Camera, Permission::Microphone])
        );
    }

    #[test]
    fn refuses_to_describe_unknown_or_mixed_requests() {
        // VR session (1 << 21) is not something the browser asks about.
        assert_eq!(permission_kinds(1 << 21), Err(1 << 21));
        // A known permission bundled with an unknown one is still refused as a whole.
        assert_eq!(permission_kinds(256 | (1 << 21)), Err(1 << 21));
        assert_eq!(permission_kinds(0), Err(0));
        assert_eq!(media_kinds(16), Err(16));
    }

    #[test]
    fn every_listed_permission_is_described() {
        for &(bit, permission) in PERMISSIONS {
            assert_eq!(permission_kinds(bit), Ok(vec![permission]));
        }
        for &(bit, permission) in MEDIA {
            assert_eq!(media_kinds(bit), Ok(vec![permission]));
        }
    }

    #[test]
    fn describes_media_capture() {
        assert_eq!(
            media_kinds(1 | 2),
            Ok(vec![Permission::Microphone, Permission::Camera])
        );
        assert_eq!(media_kinds(8), Ok(vec![Permission::Screen]));
    }

    fn answer(session: Session, origin: &str, what: &str, allowed: bool) -> Answer {
        Answer {
            session,
            origin: origin.to_string(),
            what: what.to_string(),
            allowed,
            automatic: false,
            reason: None,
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
