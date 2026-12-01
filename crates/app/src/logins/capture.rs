//! What the browser process accepts from a renderer about login forms.
//!
//! A renderer may be compromised, so every message about a login form is judged in the
//! browser process against what the browser itself knows: which tab the frame belongs
//! to and its session, and the URL the browser committed for the frame and for the
//! tab's top frame. The origin a renderer names is only checked against those, never
//! used. A submitted login is refused unless the frame is on the same secure origin as
//! the tab's page: no cross-origin iframe can save (or later receive) a password, and a
//! submit that raced a navigation to another site is dropped instead of being filed
//! under the next site.

use vault::Zeroizing;

use super::origin::{MAX_URL_LEN, Origin};
use super::record::check_login;

/// Renderer to browser: a login form was submitted. Arguments: the origin the renderer
/// sees (string), the user name (string), the password (string), and where the form
/// sends its fields (string, the resolved `action`).
pub const MSG_SUBMIT: &str = "logins.submit";
/// Renderer to browser: a login field got the focus. Arguments: the origin (string), the
/// field kind (int, [`FieldKind`]), and its rectangle in the tab's viewport in CSS
/// pixels times the device pixel ratio: x, y, width, height (doubles), and the
/// device pixel ratio (double), then where the form sends its fields (string).
pub const MSG_FOCUS: &str = "logins.focus";
/// Renderer to browser: the login field lost the focus, or the page scrolled. Arguments:
/// the origin (string), and whether the document itself lost the focus (bool) rather
/// than the field to another element of the page.
pub const MSG_BLUR: &str = "logins.blur";
/// Browser to renderer: fill the focused login form. Arguments: the origin the browser
/// checked (string), the user name (string), the password (string), and whether only
/// the password fields are filled (bool; a generated password).
pub const MSG_FILL: &str = "logins.fill";

/// Which login field got the focus.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FieldKind {
    /// A user name field in a form with one password field.
    Username,
    /// The password field of a sign-in form.
    Password,
    /// A password field of a sign-up or password-change form (`autocomplete` says
    /// `new-password`, or the form has two or more password fields).
    NewPassword,
}

impl FieldKind {
    /// The value the renderer sends (written by the login script, `inject`).
    #[cfg(test)]
    pub fn code(self) -> i32 {
        match self {
            FieldKind::Username => 1,
            FieldKind::Password => 2,
            FieldKind::NewPassword => 3,
        }
    }

    pub fn from_code(code: i32) -> Option<FieldKind> {
        match code {
            1 => Some(FieldKind::Username),
            2 => Some(FieldKind::Password),
            3 => Some(FieldKind::NewPassword),
            _ => None,
        }
    }
}

/// What the browser knows about the frame a message came from.
#[derive(Debug, Clone, Copy)]
pub struct Frame<'a> {
    /// The message came from a tab's page, not from the browser's own UI pages.
    pub in_tab: bool,
    /// The tab is in a private session.
    pub private: bool,
    /// The URL the browser committed for the frame.
    pub url: &'a str,
    /// The URL the browser committed for the tab's top frame.
    pub top_url: &'a str,
}

/// The origin a login message may act on: the frame's committed origin, which must be a
/// secure origin, equal the tab's top-level origin and the origin the renderer names.
///
/// # Errors
/// Why the message is refused; the text names no URL.
pub fn frame_origin(frame: &Frame<'_>, claimed: &str) -> Result<Origin, String> {
    if !frame.in_tab {
        return Err("login messages are accepted from web pages in tabs only".into());
    }
    if frame.private {
        return Err("passwords are never saved or filled in private tabs".into());
    }
    let origin = Origin::from_url(frame.url).map_err(|e| e.to_string())?;
    let top = Origin::from_url(frame.top_url).map_err(|e| e.to_string())?;
    if origin != top {
        return Err("a frame of another origin than its page's is ignored".into());
    }
    if claimed.len() > MAX_URL_LEN || Origin::from_url(claimed).ok().as_ref() != Some(&origin) {
        return Err("the frame has navigated since it sent the message".into());
    }
    Ok(origin)
}

/// Whether a form may carry a password to `action` (its resolved `action` URL): only to
/// a secure origin, so a page loaded over https whose form posts to plain http (mixed
/// content) gets no password filled and none saved from it. The action may be another
/// secure origin (a sign-in service).
///
/// # Errors
/// Why the form is refused; the text names no URL.
pub fn secure_action(action: &str) -> Result<(), String> {
    Origin::from_url(action).map(|_| ()).map_err(|_| {
        "the form sends what is typed into it to an address without encryption".to_string()
    })
}

/// A submitted login, accepted for the save card.
pub struct Submitted {
    pub origin: Origin,
    pub username: String,
    pub password: Zeroizing<String>,
}

/// Judges a submitted login form (see the module documentation).
///
/// # Errors
/// Why it is refused; the text names neither the site nor the contents.
pub fn submitted(
    frame: &Frame<'_>,
    claimed: &str,
    action: &str,
    username: String,
    password: Zeroizing<String>,
) -> Result<Submitted, String> {
    let origin = frame_origin(frame, claimed)?;
    secure_action(action)?;
    check_login(&username, &password, "")?;
    Ok(Submitted {
        origin,
        username,
        password,
    })
}

/// Largest coordinate or size accepted for a field's rectangle, in device pixels.
const MAX_COORD: f64 = 100_000.0;

/// A focused login field's rectangle in DIP relative to the tab's view, from the
/// renderer's device pixels and its device pixel ratio divided by the screen's
/// `scale`. `None` for values out of range or not finite.
pub fn field_area(rect: [f64; 4], ratio: f64, scale: f64) -> Option<(i32, i32, i32, i32)> {
    if !rect.iter().all(|v| v.is_finite() && v.abs() <= MAX_COORD)
        || rect[2] < 0.0
        || rect[3] < 0.0
        || !(0.1..=20.0).contains(&ratio)
        || !(0.5..=8.0).contains(&scale)
    {
        return None;
    }
    // CSS pixels times the device pixel ratio are device pixels; DIP are device pixels
    // divided by the screen's scale, so page zoom is included.
    let dip = |v: f64| (v / scale).round() as i32;
    Some((dip(rect[0]), dip(rect[1]), dip(rect[2]), dip(rect[3])))
}

/// Whether a blur of the dropdown's field closes the dropdown. A real press on the
/// dropdown (drawn on the surface, a view of its own over the tab) takes the system's
/// keyboard focus from the tab's page before the click arrives, while the window's own
/// focus stays on the tab's view; the page then reports that its document lost the
/// focus, and the dropdown stays for the click. Any other blur closes it: the field
/// lost the focus to another element of the page (`document_left` false), or another
/// view of the window took the focus (`tab_view_focused` false). A page that claims to
/// have lost the focus only keeps the dropdown on screen, which it could also do by
/// sending no blur at all.
pub fn blur_closes_dropdown(document_left: bool, tab_view_focused: bool) -> bool {
    !(document_left && tab_view_focused)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_press_on_the_dropdown_keeps_it_for_the_click() {
        assert!(!blur_closes_dropdown(true, true));
    }

    #[test]
    fn focus_moving_within_the_page_closes_the_dropdown() {
        assert!(blur_closes_dropdown(false, true));
    }

    #[test]
    fn focus_going_to_another_view_closes_the_dropdown() {
        assert!(blur_closes_dropdown(true, false));
        assert!(blur_closes_dropdown(false, false));
    }

    fn tab<'a>(url: &'a str, top: &'a str) -> Frame<'a> {
        Frame {
            in_tab: true,
            private: false,
            url,
            top_url: top,
        }
    }

    fn secret(text: &str) -> Zeroizing<String> {
        Zeroizing::new(text.into())
    }

    #[test]
    fn a_login_on_the_tabs_own_secure_origin_is_accepted() {
        let frame = tab("https://example.com/login", "https://example.com/");
        let ok = submitted(
            &frame,
            "https://example.com",
            "https://example.com/session",
            "alice".into(),
            secret("pw"),
        )
        .unwrap();
        assert_eq!(ok.origin.to_string(), "https://example.com");
        assert_eq!(ok.username, "alice");
        // A same-origin iframe of the page.
        let frame = tab("https://example.com/frame", "https://example.com/account");
        assert!(
            submitted(
                &frame,
                "https://example.com",
                "https://example.com/",
                "a".into(),
                secret("pw")
            )
            .is_ok()
        );
    }

    #[test]
    fn the_origin_comes_from_the_committed_url_never_from_the_message() {
        let frame = tab("https://example.com/login", "https://example.com/");
        for claimed in [
            "https://bank.test",
            "https://example.com.bank.test",
            "https://example.com:8443",
            "http://example.com",
            "",
            "null",
        ] {
            assert!(
                submitted(
                    &frame,
                    claimed,
                    "https://example.com/",
                    "a".into(),
                    secret("pw")
                )
                .is_err(),
                "{claimed:?}"
            );
        }
        // The page navigated to another site after the submit: refused, not filed
        // under the next site.
        let moved = tab("https://next.test/home", "https://next.test/home");
        assert!(
            submitted(
                &moved,
                "https://example.com",
                "https://example.com/",
                "a".into(),
                secret("pw")
            )
            .is_err()
        );
    }

    #[test]
    fn cross_origin_frames_private_tabs_and_ui_pages_are_refused() {
        let iframe = tab("https://widget.test/login", "https://example.com/");
        assert!(
            submitted(
                &iframe,
                "https://widget.test",
                "https://widget.test/",
                "a".into(),
                secret("pw")
            )
            .is_err()
        );
        let mut private = tab("https://example.com/", "https://example.com/");
        private.private = true;
        let refused = submitted(
            &private,
            "https://example.com",
            "https://example.com/",
            "a".into(),
            secret("pw"),
        )
        .err()
        .unwrap();
        assert!(refused.contains("private"), "{refused}");
        let mut ui = tab("https://example.com/", "https://example.com/");
        ui.in_tab = false;
        assert!(
            submitted(
                &ui,
                "https://example.com",
                "https://example.com/",
                "a".into(),
                secret("pw")
            )
            .is_err()
        );
    }

    #[test]
    fn insecure_and_local_documents_are_refused() {
        for url in [
            "http://example.com/login",
            "file:///tmp/login.html",
            "data:text/html,<form>",
            "about:blank",
        ] {
            let frame = tab(url, url);
            assert!(
                submitted(&frame, url, url, "a".into(), secret("pw")).is_err(),
                "{url}"
            );
        }
        let local = tab("http://127.0.0.1:8080/login", "http://127.0.0.1:8080/");
        assert!(
            submitted(
                &local,
                "http://127.0.0.1:8080",
                "http://127.0.0.1:8080/welcome",
                "a".into(),
                secret("pw")
            )
            .is_ok()
        );
    }

    #[test]
    fn forms_that_send_to_an_insecure_address_are_refused() {
        let frame = tab("https://example.com/login", "https://example.com/");
        let claimed = "https://example.com";
        for action in [
            "http://example.com/session",
            "http://evil.test/collect",
            "javascript:void(0)",
            "data:text/html,x",
            "ftp://example.com/",
            "",
        ] {
            let refused = submitted(&frame, claimed, action, "a".into(), secret("pw"));
            assert!(refused.is_err(), "{action:?}");
            assert!(secure_action(action).is_err(), "{action:?}");
        }
        // Another secure origin (a sign-in service) and loopback http are fine.
        assert!(
            submitted(
                &frame,
                claimed,
                "https://auth.example.net/login",
                "a".into(),
                secret("pw")
            )
            .is_ok()
        );
        assert!(secure_action("http://localhost:8080/login").is_ok());
        let huge = format!("https://example.com/{}", "a".repeat(MAX_URL_LEN));
        assert!(secure_action(&huge).is_err());
    }

    #[test]
    fn sizes_and_contents_are_bounded() {
        let frame = tab("https://example.com/", "https://example.com/");
        let claimed = "https://example.com";
        assert!(
            submitted(
                &frame,
                claimed,
                "https://example.com/",
                "a".into(),
                secret("")
            )
            .is_err(),
            "empty"
        );
        let long = secret(&"p".repeat(super::super::record::MAX_PASSWORD_LEN + 1));
        assert!(submitted(&frame, claimed, "https://example.com/", "a".into(), long).is_err());
        assert!(
            submitted(
                &frame,
                claimed,
                "https://example.com/",
                "a\u{0}".into(),
                secret("pw")
            )
            .is_err()
        );
        let huge_claim = format!("https://example.com/{}", "a".repeat(MAX_URL_LEN));
        assert!(
            submitted(
                &frame,
                &huge_claim,
                "https://example.com/",
                "a".into(),
                secret("pw")
            )
            .is_err()
        );
    }

    #[test]
    fn field_rectangles_are_converted_to_dip_and_bounded() {
        // 100 CSS px at 125 % zoom on a 2x screen: 250 device px, 125 DIP.
        assert_eq!(
            field_area([250.0, 500.0, 250.0, 50.0], 2.5, 2.0),
            Some((125, 250, 125, 25))
        );
        for rect in [
            [f64::NAN, 0.0, 1.0, 1.0],
            [0.0, f64::INFINITY, 1.0, 1.0],
            [0.0, 0.0, -1.0, 1.0],
            [1e9, 0.0, 1.0, 1.0],
        ] {
            assert_eq!(field_area(rect, 1.0, 1.0), None, "{rect:?}");
        }
        assert_eq!(field_area([0.0; 4], 0.0, 1.0), None);
        assert_eq!(field_area([0.0; 4], 1.0, 100.0), None);
    }

    #[test]
    fn field_kinds_round_trip_and_unknown_codes_are_refused() {
        for kind in [
            FieldKind::Username,
            FieldKind::Password,
            FieldKind::NewPassword,
        ] {
            assert_eq!(FieldKind::from_code(kind.code()), Some(kind));
        }
        for code in [0, 4, -1, i32::MAX] {
            assert_eq!(FieldKind::from_code(code), None);
        }
    }
}
