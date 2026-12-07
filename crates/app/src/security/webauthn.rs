//! What a WebAuthn request (a security key, a passkey, a phone) shows the user, from the
//! step the patched libcef reports (ADR 0073).
//!
//! Chrome keeps the request's state and sends each step as JSON: Chrome's own text,
//! the relying party identifier, the account a site wants to create, the mechanisms and
//! accounts to choose from, the PIN's rules and a QR code. Names come from the page or
//! the authenticator, so all of it is hostile input: a step that does not have the
//! expected shape is refused (and the request cancelled by the caller), and text is
//! stripped of control and bidi characters and shortened before the card shows it.

use serde::{Deserialize, Serialize};

use crate::security::certificate::plain;

/// Longest line of Chrome's text the card shows, in characters.
pub const MAX_TEXT: usize = 400;
/// Longest account or mechanism name shown, in characters.
pub const MAX_NAME: usize = 80;
/// Most mechanisms or accounts listed; Chrome lists a handful.
pub const MAX_ITEMS: usize = 24;
/// The longest a relying party identifier can be: a DNS name.
const MAX_RP: usize = 253;
/// The sides of a QR code: version 1 to 40.
const QR_SIDES: std::ops::RangeInclusive<usize> = 21..=177;

/// How the card draws a step: one layout per kind of step, and a generic one from
/// Chrome's text and buttons for any other, so a step Chromium adds still works.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = crate::UI_BINDINGS, rename = "WebAuthnLayout")
)]
#[serde(rename_all = "snake_case")]
pub enum Layout {
    /// Choose a security key, a phone or a passkey.
    Mechanisms,
    /// Insert the security key and touch it.
    Touch,
    /// Touch the security key once more (after the PIN).
    TouchAgain,
    /// Type the security key's PIN, or a new one twice.
    Pin,
    /// Choose one of the accounts the key holds for the site.
    Accounts,
    /// Scan a QR code with a phone.
    Phone,
    /// Waiting for the phone.
    Connecting,
    /// Bluetooth must be turned on.
    Bluetooth,
    /// Enrol a fingerprint on the key.
    Fingerprint,
    /// The request failed; the text says why.
    Error,
    /// Any other step: Chrome's text and buttons.
    Other,
}

/// The layout for a step Chrome names (`StepName` in the patch).
fn layout(step: &str) -> Layout {
    match step {
        "mechanism-selection" => Layout::Mechanisms,
        "usb-insert-and-activate" => Layout::Touch,
        "pin-tap-again" => Layout::TouchAgain,
        "pin-entry" | "pin-setup" | "pin-change" => Layout::Pin,
        "select-account" | "pre-select-account" => Layout::Accounts,
        "hybrid-qr-code" => Layout::Phone,
        "hybrid-connecting" | "hybrid-connected" => Layout::Connecting,
        "ble-power-on-automatic" | "ble-power-on-manual" => Layout::Bluetooth,
        "bio-enrollment" => Layout::Fingerprint,
        "error-no-available-transports"
        | "error-no-passkeys"
        | "error-internal-unrecognized"
        | "timed-out"
        | "key-not-registered"
        | "key-already-registered"
        | "missing-capability"
        | "storage-full"
        | "hybrid-error"
        | "pin-error-soft-block"
        | "pin-error-hard-block"
        | "pin-error-authenticator-removed" => Layout::Error,
        _ => Layout::Other,
    }
}

/// The state of a button as the card draws it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = crate::UI_BINDINGS, rename = "WebAuthnButtonState")
)]
#[serde(rename_all = "snake_case")]
pub enum ButtonState {
    Hidden,
    Enabled,
    Disabled,
    /// Disabled, with a progress indicator.
    Busy,
}

/// What a listed mechanism is, for its symbol.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = crate::UI_BINDINGS, rename = "WebAuthnMechanismKind")
)]
#[serde(rename_all = "snake_case")]
pub enum MechanismKind {
    /// A passkey for an account.
    Passkey,
    /// A security key (USB, NFC).
    SecurityKey,
    /// A phone or tablet.
    Phone,
    Other,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = crate::UI_BINDINGS, rename = "WebAuthnMechanism")
)]
pub struct Mechanism {
    pub name: String,
    /// What or where it is ("From your phone"); empty: nothing.
    pub detail: String,
    pub kind: MechanismKind,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = crate::UI_BINDINGS, rename = "WebAuthnAccount")
)]
pub struct Account {
    pub name: String,
    /// The name the site gave it for people; empty: none.
    pub display_name: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = crate::UI_BINDINGS, rename = "WebAuthnPin")
)]
pub struct Pin {
    /// A new PIN, typed twice (else the key's PIN).
    pub new: bool,
    pub min_length: u32,
    /// Attempts left before the key locks, when the key says.
    pub attempts: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = crate::UI_BINDINGS, rename = "WebAuthnQr")
)]
pub struct Qr {
    pub size: u32,
    /// `size` rows of `size` characters, `1` for a dark module.
    pub modules: String,
}

/// One step of a request, checked and ready to draw.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = crate::UI_BINDINGS, rename = "WebAuthnStep")
)]
pub struct Step {
    pub layout: Layout,
    /// A new passkey (else signing in).
    pub create: bool,
    /// The site the request is for, as Chrome checked it against the page's origin.
    pub rp: String,
    /// For a new passkey: the account it is for.
    pub user: Option<Account>,
    /// Chrome is busy and takes only Cancel.
    pub disabled: bool,
    pub title: String,
    pub description: String,
    pub additional: Vec<String>,
    pub error: String,
    pub activity: bool,
    pub accept: ButtonState,
    pub accept_label: String,
    /// Cancel's label; `None`: not shown (Cancel is still possible, by Escape).
    pub cancel: Option<String>,
    /// The way back to the choice of mechanisms; `None`: not offered.
    pub other: Option<String>,
    pub mechanisms: Vec<Mechanism>,
    pub accounts: Vec<Account>,
    pub pin: Option<Pin>,
    pub qr: Option<Qr>,
    /// On the phone step: a security key works too.
    pub security_key_too: bool,
    /// Fingerprint enrolment: samples still needed of how many.
    pub bio: Option<(u32, u32)>,
}

// The JSON the patch sends (`EmbedderDialog::Report`).
#[derive(Deserialize)]
struct RawStep {
    step: String,
    request: String,
    rp: String,
    #[serde(default)]
    user: Option<RawAccount>,
    #[serde(default)]
    disabled: bool,
    #[serde(default)]
    title: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    additional: Vec<String>,
    #[serde(default)]
    error: String,
    #[serde(default)]
    activity: bool,
    accept: RawAccept,
    cancel: RawButton,
    other: RawButton,
    #[serde(default)]
    mechanisms: Vec<RawMechanism>,
    #[serde(default)]
    accounts: Vec<RawAccount>,
    #[serde(default)]
    pin: Option<RawPin>,
    #[serde(default)]
    qr: Option<RawQr>,
    #[serde(default)]
    security_key_too: bool,
    #[serde(default)]
    bio: Option<RawBio>,
}

#[derive(Deserialize)]
struct RawAccount {
    #[serde(default)]
    name: String,
    #[serde(default)]
    display_name: String,
}

#[derive(Deserialize)]
struct RawAccept {
    state: ButtonState,
    #[serde(default)]
    label: String,
}

#[derive(Deserialize)]
struct RawButton {
    visible: bool,
    #[serde(default)]
    label: String,
}

#[derive(Deserialize)]
struct RawMechanism {
    #[serde(default)]
    name: String,
    #[serde(default)]
    display_name: String,
    #[serde(default)]
    description: String,
    kind: String,
    #[serde(default)]
    transport: String,
}

#[derive(Deserialize)]
struct RawPin {
    min_length: u32,
    #[serde(default)]
    attempts: Option<u32>,
}

#[derive(Deserialize)]
struct RawQr {
    size: usize,
    modules: String,
}

#[derive(Deserialize)]
struct RawBio {
    #[serde(default)]
    max: Option<u32>,
    #[serde(default)]
    remaining: Option<u32>,
}

/// Whether `rp` can be a relying party identifier as Chrome checks it: a lowercase
/// ASCII DNS name (internationalized names arrive in punycode).
fn valid_rp(rp: &str) -> bool {
    !rp.is_empty()
        && rp.len() <= MAX_RP
        && !rp.starts_with('.')
        && !rp.ends_with('.')
        && !rp.contains("..")
        && rp
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'.' || b == b'-')
}

fn mechanism_kind(kind: &str, transport: &str) -> MechanismKind {
    match (kind, transport) {
        ("credential", _) => MechanismKind::Passkey,
        ("hybrid", _) | ("transport", "hybrid") => MechanismKind::Phone,
        ("transport", "usb" | "nfc") => MechanismKind::SecurityKey,
        _ => MechanismKind::Other,
    }
}

fn account(raw: &RawAccount) -> Account {
    Account {
        name: plain(&raw.name, MAX_NAME),
        display_name: plain(&raw.display_name, MAX_NAME),
    }
}

/// Checks a step the patched libcef reported and turns it into what the card draws.
/// Refuses (with why) a step whose JSON is malformed, whose relying party identifier
/// is not a DNS name, that lists more than [`MAX_ITEMS`] entries, or whose QR code is
/// not a square of modules.
pub fn parse_step(json: &str) -> Result<Step, String> {
    let raw: RawStep =
        serde_json::from_str(json).map_err(|e| format!("malformed WebAuthn step: {e}"))?;
    if !valid_rp(&raw.rp) {
        return Err("the WebAuthn step names no valid relying party".into());
    }
    let create = match raw.request.as_str() {
        "create" => true,
        "get" => false,
        other => {
            return Err(format!(
                "unknown WebAuthn request kind {:?}",
                plain(other, 20)
            ));
        }
    };
    if raw.mechanisms.len() > MAX_ITEMS || raw.accounts.len() > MAX_ITEMS {
        return Err("the WebAuthn step lists too many entries".into());
    }
    let layout = layout(&raw.step);
    let qr = match raw.qr {
        Some(qr) => {
            if !QR_SIDES.contains(&qr.size)
                || qr.modules.len() != qr.size * qr.size
                || !qr.modules.bytes().all(|b| b == b'0' || b == b'1')
            {
                return Err("the WebAuthn step's QR code is malformed".into());
            }
            Some(Qr {
                size: qr.size as u32,
                modules: qr.modules,
            })
        }
        None => None,
    };
    // A phone step without its code cannot be drawn as one.
    let layout = if layout == Layout::Phone && qr.is_none() {
        Layout::Other
    } else {
        layout
    };
    let text = |s: &str| plain(s, MAX_TEXT);
    let button = |b: &RawButton| b.visible.then(|| plain(&b.label, MAX_NAME));
    let pin = match (layout, raw.pin) {
        (Layout::Pin, Some(pin)) => Some(Pin {
            new: raw.step != "pin-entry",
            // CTAP2 PINs are 4 to 63 bytes.
            min_length: pin.min_length.clamp(4, 63),
            attempts: pin.attempts,
        }),
        // A PIN step without its rules cannot be drawn as one.
        (Layout::Pin, None) => return Err("the WebAuthn PIN step lacks its rules".into()),
        _ => None,
    };
    Ok(Step {
        layout,
        create,
        rp: raw.rp,
        user: if create {
            raw.user.as_ref().map(account)
        } else {
            None
        },
        disabled: raw.disabled,
        title: text(&raw.title),
        description: text(&raw.description),
        additional: raw
            .additional
            .iter()
            .take(4)
            .map(|s| text(s))
            .filter(|s| !s.is_empty())
            .collect(),
        error: text(&raw.error),
        activity: raw.activity,
        accept: raw.accept.state,
        accept_label: plain(&raw.accept.label, MAX_NAME),
        cancel: button(&raw.cancel),
        other: button(&raw.other),
        mechanisms: raw
            .mechanisms
            .iter()
            .map(|m| Mechanism {
                name: plain(
                    if m.display_name.is_empty() {
                        &m.name
                    } else {
                        &m.display_name
                    },
                    MAX_NAME,
                ),
                detail: plain(&m.description, MAX_NAME),
                kind: mechanism_kind(&m.kind, &m.transport),
            })
            .collect(),
        accounts: raw.accounts.iter().map(account).collect(),
        pin,
        qr,
        security_key_too: raw.security_key_too,
        bio: match raw.bio {
            Some(RawBio {
                max: Some(max),
                remaining: Some(remaining),
            }) if remaining <= max => Some((remaining, max)),
            _ => None,
        },
    })
}

/// What the user can do on a step, as the patch's `cef_webauthn_dialog_act` numbers it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Accept,
    Cancel,
    OtherMechanism,
    Mechanism(u32),
    Account(u32),
    /// The PIN (and its confirmation) go beside the action.
    Pin,
}

impl Action {
    /// The action and index the export takes.
    pub fn code(self) -> (i32, i32) {
        match self {
            Action::Accept => (0, 0),
            Action::Cancel => (1, 0),
            Action::OtherMechanism => (2, 0),
            Action::Mechanism(i) => (3, i as i32),
            Action::Account(i) => (4, i as i32),
            Action::Pin => (5, 0),
        }
    }
}

/// Whether `action` fits `step` as the card shows it: a listed mechanism or account,
/// a PIN on a PIN step, a button that is shown. Cancel always fits. The patch checks
/// again against Chrome's state; this keeps a stale or forged command from reaching it.
pub fn fits(step: &Step, action: Action) -> bool {
    match action {
        Action::Cancel => true,
        _ if step.disabled => false,
        Action::Accept => step.accept == ButtonState::Enabled,
        Action::OtherMechanism => step.other.is_some(),
        Action::Mechanism(i) => {
            step.layout == Layout::Mechanisms && (i as usize) < step.mechanisms.len()
        }
        Action::Account(i) => step.layout == Layout::Accounts && (i as usize) < step.accounts.len(),
        Action::Pin => step.pin.is_some(),
    }
}

/// Whether `pin` can be sent for `rules`: at least the minimum length in characters and
/// at most 63 bytes (CTAP2), with its confirmation equal for a new PIN.
pub fn pin_ok(rules: &Pin, pin: &str, confirmation: Option<&str>) -> bool {
    pin.chars().count() >= rules.min_length as usize
        && pin.len() <= 63
        && (!rules.new || confirmation == Some(pin))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn step_json(extra: &str) -> String {
        format!(
            r#"{{"step":"mechanism-selection","request":"get","rp":"example.org",
            "title":"Use a passkey","description":"","additional":[],"error":"","hint":"",
            "activity":false,"disabled":false,
            "accept":{{"state":"hidden","label":""}},
            "cancel":{{"visible":true,"label":"Cancel"}},
            "other":{{"visible":false,"label":""}}{extra}}}"#
        )
    }

    #[test]
    fn a_choice_of_mechanisms_lists_them_with_their_kind() {
        let step = parse_step(&step_json(
            r#","mechanisms":[
              {"name":"ada","display_name":"Ada L.","description":"From your phone","kind":"credential","group":"primary"},
              {"name":"USB security key","display_name":"","description":"","kind":"transport","transport":"usb","group":""},
              {"name":"Phone","display_name":"","description":"","kind":"hybrid","group":""},
              {"name":"Google Password Manager","display_name":"","description":"","kind":"google-password-manager","group":""}]"#,
        ))
        .unwrap();
        assert_eq!(step.layout, Layout::Mechanisms);
        assert!(!step.create);
        assert_eq!(step.rp, "example.org");
        let kinds: Vec<_> = step.mechanisms.iter().map(|m| m.kind).collect();
        assert_eq!(
            kinds,
            [
                MechanismKind::Passkey,
                MechanismKind::SecurityKey,
                MechanismKind::Phone,
                MechanismKind::Other
            ]
        );
        // A passkey is named by its display name when it has one.
        assert_eq!(step.mechanisms[0].name, "Ada L.");
        assert_eq!(step.mechanisms[0].detail, "From your phone");
        assert_eq!(step.cancel.as_deref(), Some("Cancel"));
        assert_eq!(step.other, None);
    }

    #[test]
    fn every_known_step_gets_its_layout_and_others_the_generic_one() {
        for (name, want) in [
            ("usb-insert-and-activate", Layout::Touch),
            ("pin-tap-again", Layout::TouchAgain),
            ("select-account", Layout::Accounts),
            ("pre-select-account", Layout::Accounts),
            ("hybrid-connecting", Layout::Connecting),
            ("ble-power-on-manual", Layout::Bluetooth),
            ("timed-out", Layout::Error),
            ("pin-error-hard-block", Layout::Error),
            ("google-password-manager", Layout::Other),
            ("a-step-added-later", Layout::Other),
        ] {
            let json = step_json("").replace("mechanism-selection", name);
            assert_eq!(parse_step(&json).unwrap().layout, want, "{name}");
        }
    }

    #[test]
    fn a_relying_party_that_is_not_a_dns_name_is_refused() {
        for rp in [
            "",
            "Example.org",
            "exa mple.org",
            "example.org\u{202E}gro",
            "xn--bcher-kva.example\u{0000}",
            ".example.org",
            "example..org",
            "example.org.",
            "пример.рф",
        ] {
            let json =
                step_json("").replace("\"example.org\"", &serde_json::to_string(rp).unwrap());
            assert!(parse_step(&json).is_err(), "{rp:?}");
        }
        // Punycode and subdomains are fine.
        let json = step_json("").replace("example.org", "login.xn--bcher-kva.example");
        assert!(parse_step(&json).is_ok());
    }

    #[test]
    fn names_lose_bidi_and_control_characters_and_are_shortened() {
        let long = "a".repeat(500);
        let json = step_json(&format!(
            r#","mechanisms":[{{"name":"evil\u202egro.elpmaxe\u0007","display_name":"","description":"{long}","kind":"credential"}}]"#
        ));
        let step = parse_step(&json).unwrap();
        assert_eq!(step.mechanisms[0].name, "evilgro.elpmaxe");
        assert_eq!(step.mechanisms[0].detail.chars().count(), MAX_NAME + 1);
        assert!(step.mechanisms[0].detail.ends_with('…'));
    }

    #[test]
    fn too_many_entries_or_malformed_json_are_refused() {
        let many = vec![r#"{"name":"x","kind":"credential"}"#; MAX_ITEMS + 1].join(",");
        assert!(parse_step(&step_json(&format!(r#","mechanisms":[{many}]"#))).is_err());
        assert!(parse_step("{").is_err());
        assert!(parse_step(r#"{"step":"timed-out"}"#).is_err());
        let json = step_json("").replace("\"get\"", "\"delete\"");
        assert!(parse_step(&json).is_err());
    }

    #[test]
    fn a_qr_code_must_be_a_square_of_modules() {
        let qr = |size: usize, modules: String| {
            step_json(&format!(
                r#","qr":{{"size":{size},"modules":"{modules}"}},"security_key_too":true"#
            ))
            .replace("mechanism-selection", "hybrid-qr-code")
        };
        let step = parse_step(&qr(21, "01".repeat(220) + "1")).unwrap();
        assert_eq!(step.layout, Layout::Phone);
        assert!(step.security_key_too);
        assert_eq!(step.qr.as_ref().unwrap().size, 21);
        assert!(parse_step(&qr(21, "0".repeat(440))).is_err());
        assert!(parse_step(&qr(20, "0".repeat(400))).is_err());
        assert!(parse_step(&qr(21, "2".repeat(441))).is_err());
        // Without its code, the phone step is drawn from Chrome's text.
        let json = step_json("").replace("mechanism-selection", "hybrid-qr-code");
        assert_eq!(parse_step(&json).unwrap().layout, Layout::Other);
    }

    #[test]
    fn a_pin_step_carries_its_rules_and_needs_them() {
        let pin = |step: &str, extra: &str| step_json(extra).replace("mechanism-selection", step);
        let entry = parse_step(&pin(
            "pin-entry",
            r#","pin":{"min_length":4,"attempts":3,"error":2}"#,
        ))
        .unwrap();
        assert_eq!(
            entry.pin,
            Some(Pin {
                new: false,
                min_length: 4,
                attempts: Some(3)
            })
        );
        let setup = parse_step(&pin("pin-setup", r#","pin":{"min_length":1}"#)).unwrap();
        let rules = setup.pin.unwrap();
        assert!(rules.new);
        // CTAP2's floor holds whatever the step says.
        assert_eq!(rules.min_length, 4);
        assert!(parse_step(&pin("pin-change", "")).is_err());
    }

    #[test]
    fn the_account_to_create_is_kept_only_for_a_new_passkey() {
        let user = r#","user":{"name":"ada@example.org","display_name":"Ada"}"#;
        let create = step_json(user).replace("\"get\"", "\"create\"");
        let step = parse_step(&create).unwrap();
        assert!(step.create);
        assert_eq!(step.user.unwrap().name, "ada@example.org");
        assert_eq!(parse_step(&step_json(user)).unwrap().user, None);
    }

    #[test]
    fn actions_fit_only_what_the_step_shows() {
        let step = parse_step(&step_json(
            r#","mechanisms":[{"name":"USB","kind":"transport","transport":"usb"}]"#,
        ))
        .unwrap();
        assert!(fits(&step, Action::Mechanism(0)));
        assert!(!fits(&step, Action::Mechanism(1)));
        assert!(!fits(&step, Action::Account(0)));
        assert!(!fits(&step, Action::Accept));
        assert!(!fits(&step, Action::OtherMechanism));
        assert!(!fits(&step, Action::Pin));
        assert!(fits(&step, Action::Cancel));
        // While Chrome is busy only Cancel is taken.
        let busy = Step {
            disabled: true,
            ..step.clone()
        };
        assert!(!fits(&busy, Action::Mechanism(0)));
        assert!(fits(&busy, Action::Cancel));
    }

    #[test]
    fn a_pin_is_sent_only_when_long_enough_and_confirmed() {
        let entry = Pin {
            new: false,
            min_length: 4,
            attempts: None,
        };
        assert!(!pin_ok(&entry, "123", None));
        assert!(pin_ok(&entry, "1234", None));
        // Characters, not bytes, count towards the minimum; bytes towards CTAP2's 63.
        assert!(pin_ok(&entry, "ñañá", None));
        assert!(!pin_ok(&entry, &"é".repeat(32), None));
        let new = Pin { new: true, ..entry };
        assert!(!pin_ok(&new, "1234", None));
        assert!(!pin_ok(&new, "1234", Some("1235")));
        assert!(pin_ok(&new, "1234", Some("1234")));
    }

    #[test]
    fn action_codes_match_the_patch() {
        assert_eq!(Action::Accept.code(), (0, 0));
        assert_eq!(Action::Cancel.code(), (1, 0));
        assert_eq!(Action::OtherMechanism.code(), (2, 0));
        assert_eq!(Action::Mechanism(3).code(), (3, 3));
        assert_eq!(Action::Account(2).code(), (4, 2));
        assert_eq!(Action::Pin.code(), (5, 0));
    }
}
