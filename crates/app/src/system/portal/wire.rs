//! The messages between the browser and the file chooser's helper process (`helper`):
//! one [`Ask`] from the browser on the helper's stdin, then at most two [`Said`] from
//! the helper on its stdout. Each is one frame: a 4-byte big-endian length and that
//! many bytes of JSON.
//!
//! Both sides are the same executable (the browser starts the helper from
//! `/proc/self/exe`, which stays the running build even after an update replaced the
//! file), so the format needs no compatibility between versions and is strict instead:
//! unknown or missing fields, trailing bytes, a frame cut short and a frame over
//! [`MAX_FRAME`] are refused. The browser reads what the helper says as hostile input:
//! the helper is dumpable, so another program of the user could have attached to it and
//! written anything (ADR 0064).

use std::io::{Read, Write};

use serde::{Deserialize, Serialize, de::DeserializeOwned};

use super::{Filter, Kind, is_parent_window};

/// The version of [`Ask`] the helper takes; the helper refuses any other.
pub const VERSION: u32 = 2;

/// Largest frame either side sends or reads: room for the URIs of some ten thousand
/// chosen files, and a bound on what the browser reads from the helper.
pub const MAX_FRAME: usize = 4 << 20;

/// The browser's request: what the chooser shows. Everything the browser decides
/// (the filters, the start folder, which it checks on disk) is decided before; the
/// helper reads no file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Ask {
    pub version: u32,
    pub kind: Kind,
    /// The dialog's title; empty for the portal's default.
    pub title: String,
    pub filters: Vec<Filter>,
    /// The folder the chooser starts in, absolute.
    pub current_folder: Option<String>,
    /// For saving, the suggested file name.
    pub current_name: Option<String>,
    /// The window the chooser belongs to, as the portal names it
    /// (`super::parent_window`); empty for none.
    pub parent_window: String,
}

/// What the helper says.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Said {
    /// The portal accepted the request and shows the chooser; the user's answer follows.
    Accepted,
    /// The portal's `Response`: its code and the URIs it returned, unchecked.
    Answer { response: u32, uris: Vec<String> },
    /// No portal file chooser can be reached; says why.
    Unavailable(String),
    /// The request failed; says why.
    Failed(String),
}

/// `value` as one frame on `out`.
///
/// # Errors
/// The value is larger than [`MAX_FRAME`] as JSON, or writing failed.
pub fn write_frame(out: &mut impl Write, value: &impl Serialize) -> Result<(), String> {
    let body = serde_json::to_vec(value).map_err(|e| format!("cannot encode a message: {e}"))?;
    let length = u32::try_from(body.len())
        .ok()
        .filter(|&n| n as usize <= MAX_FRAME)
        .ok_or_else(|| {
            format!(
                "a message of {} bytes is larger than the {MAX_FRAME} bytes allowed",
                body.len()
            )
        })?;
    out.write_all(&length.to_be_bytes())
        .and_then(|()| out.write_all(&body))
        .and_then(|()| out.flush())
        .map_err(|e| format!("cannot send a message: {e}"))
}

/// The next frame's bytes from `input`, or `None` when it ends before a frame starts.
///
/// # Errors
/// The input ends inside a frame, a frame is larger than [`MAX_FRAME`], or reading
/// failed.
pub fn read_frame(input: &mut impl Read) -> Result<Option<Vec<u8>>, String> {
    let mut length = [0u8; 4];
    let mut filled = 0;
    while filled < length.len() {
        match input.read(&mut length[filled..]) {
            Ok(0) if filled == 0 => return Ok(None),
            Ok(0) => return Err("a message ends inside its length".to_string()),
            Ok(n) => filled += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(format!("cannot read a message: {e}")),
        }
    }
    let length = u32::from_be_bytes(length) as usize;
    if length > MAX_FRAME {
        return Err(format!(
            "a message of {length} bytes is larger than the {MAX_FRAME} bytes allowed"
        ));
    }
    let mut body = Vec::with_capacity(length);
    input
        .take(length as u64)
        .read_to_end(&mut body)
        .map_err(|e| format!("cannot read a message: {e}"))?;
    if body.len() != length {
        return Err(format!(
            "a message ends after {} of its {length} bytes",
            body.len()
        ));
    }
    Ok(Some(body))
}

/// A frame's JSON as `T`, refusing anything [`Ask`] and [`Said`] do not describe.
///
/// # Errors
/// The bytes are not exactly one such value.
pub fn decode<T: DeserializeOwned>(frame: &[u8]) -> Result<T, String> {
    serde_json::from_slice(frame).map_err(|e| format!("a message is malformed: {e}"))
}

/// A frame as the browser's request, of this version.
///
/// # Errors
/// It is malformed, of another version, or names a parent window the browser would
/// not name.
pub fn decode_ask(frame: &[u8]) -> Result<Ask, String> {
    let ask: Ask = decode(frame)?;
    if ask.version != VERSION {
        return Err(format!(
            "the request is of version {}, not {VERSION}",
            ask.version
        ));
    }
    if !is_parent_window(&ask.parent_window) {
        return Err("the request names a malformed parent window".to_string());
    }
    Ok(ask)
}

#[cfg(test)]
mod tests {
    use super::super::Pattern;
    use super::*;

    fn ask() -> Ask {
        Ask {
            version: VERSION,
            kind: Kind::OpenMultiple,
            title: "Pick \"files\"\n".to_string(),
            filters: vec![Filter {
                name: "Images".to_string(),
                patterns: vec![
                    Pattern::Mime("image/png".to_string()),
                    Pattern::Glob("*.[pP][nN][gG]".to_string()),
                ],
            }],
            current_folder: Some("/home/u/Pictures".to_string()),
            current_name: None,
            parent_window: "x11:2a0003c".to_string(),
        }
    }

    fn framed(body: &[u8]) -> Vec<u8> {
        let mut out = (body.len() as u32).to_be_bytes().to_vec();
        out.extend_from_slice(body);
        out
    }

    fn read_all(mut bytes: &[u8]) -> Result<Vec<Vec<u8>>, String> {
        let mut frames = Vec::new();
        while let Some(frame) = read_frame(&mut bytes)? {
            frames.push(frame);
        }
        Ok(frames)
    }

    #[test]
    fn frames_carry_requests_and_answers_unchanged() {
        let answer = Said::Answer {
            response: 0,
            uris: vec!["file:///tmp/a%20b".to_string()],
        };
        let mut out = Vec::new();
        write_frame(&mut out, &ask()).unwrap();
        write_frame(&mut out, &Said::Accepted).unwrap();
        write_frame(&mut out, &answer).unwrap();
        let frames = read_all(&out).unwrap();
        assert_eq!(frames.len(), 3);
        assert_eq!(decode_ask(&frames[0]), Ok(ask()));
        assert_eq!(decode::<Said>(&frames[1]), Ok(Said::Accepted));
        assert_eq!(decode::<Said>(&frames[2]), Ok(answer));
    }

    #[test]
    fn the_wire_names_are_fixed() {
        // Written by hand: both sides parse these exact names.
        assert_eq!(decode::<Said>(br#""accepted""#), Ok(Said::Accepted));
        assert_eq!(
            decode::<Said>(br#"{"answer":{"response":1,"uris":[]}}"#),
            Ok(Said::Answer {
                response: 1,
                uris: vec![]
            })
        );
        assert_eq!(
            decode::<Said>(br#"{"unavailable":"no bus"}"#),
            Ok(Said::Unavailable("no bus".to_string()))
        );
        assert_eq!(
            decode_ask(
                br#"{"version":2,"kind":"save","title":"","filters":[{"name":"All files","patterns":[{"glob":"*"}]}],"current_folder":null,"current_name":"a.txt","parent_window":""}"#
            ),
            Ok(Ask {
                version: 2,
                kind: Kind::Save,
                title: String::new(),
                filters: vec![Filter {
                    name: "All files".to_string(),
                    patterns: vec![Pattern::Glob("*".to_string())],
                }],
                current_folder: None,
                current_name: Some("a.txt".to_string()),
                parent_window: String::new(),
            })
        );
    }

    #[test]
    fn an_empty_input_has_no_frame() {
        assert_eq!(read_frame(&mut &b""[..]), Ok(None));
    }

    #[test]
    fn frames_cut_short_are_refused() {
        let whole = framed(br#""accepted""#);
        for cut in 1..whole.len() {
            assert!(read_all(&whole[..cut]).is_err(), "cut at {cut}");
        }
    }

    #[test]
    fn oversized_frames_are_refused_before_they_are_read() {
        let mut huge = ((MAX_FRAME + 1) as u32).to_be_bytes().to_vec();
        huge.extend_from_slice(b"\"accepted\"");
        let refused = read_frame(&mut &huge[..]);
        assert!(refused.is_err_and(|e| e.contains("larger")));
        let mut largest = u32::MAX.to_be_bytes().to_vec();
        largest.push(b'x');
        assert!(read_frame(&mut &largest[..]).is_err());
    }

    #[test]
    fn oversized_messages_are_not_sent() {
        let many = Said::Answer {
            response: 0,
            uris: vec!["x".repeat(1024); MAX_FRAME / 1024],
        };
        let mut out = Vec::new();
        assert!(write_frame(&mut out, &many).is_err());
        assert!(out.is_empty());
    }

    #[test]
    fn hostile_answers_are_refused() {
        for hostile in [
            &br#""Accepted""#[..],
            br#""answer""#,
            br#"{"answer":{"response":0,"uris":["file:///a"],"extra":1}}"#,
            br#"{"answer":{"response":0}}"#,
            br#"{"answer":{"response":-1,"uris":[]}}"#,
            br#"{"answer":{"response":4294967296,"uris":[]}}"#,
            br#"{"answer":{"response":0,"uris":"file:///a"}}"#,
            br#"{"answer":{"response":0,"uris":[1]}}"#,
            br#"{"accepted":1}"#,
            br#"{"failed":"x","unavailable":"y"}"#,
            br#"{"chosen":["/etc/passwd"]}"#,
            br#""accepted" "accepted""#,
            br#""accepted"x"#,
            br#"{"failed":"\ud800"}"#,
            b"\"accepted",
            b"\xff",
            b"",
        ] {
            assert!(
                decode::<Said>(hostile).is_err(),
                "{}",
                String::from_utf8_lossy(hostile)
            );
        }
    }

    #[test]
    fn requests_of_another_version_or_shape_are_refused() {
        let good = serde_json::to_value(ask()).unwrap();
        let with = |key: &str, value: serde_json::Value| {
            let mut v = good.clone();
            v[key] = value;
            serde_json::to_vec(&v).unwrap()
        };
        assert!(decode_ask(&with("version", 1.into())).is_err());
        assert!(decode_ask(&with("version", 3.into())).is_err());
        assert!(decode_ask(&with("version", 0.into())).is_err());
        assert!(decode_ask(&with("parent_window", "x11:0x2a".into())).is_err());
        assert!(decode_ask(&with("parent_window", "wayland:abc".into())).is_err());
        assert!(decode_ask(&with("parent_window", serde_json::Value::Null)).is_err());
        assert!(decode_ask(&with("kind", "delete".into())).is_err());
        assert!(decode_ask(&with("extra", true.into())).is_err());
        assert!(
            decode_ask(&with(
                "filters",
                serde_json::json!([{"name": "x", "patterns": [{"regex": ".*"}]}])
            ))
            .is_err()
        );
        for field in ["title", "parent_window"] {
            let mut missing = good.clone();
            missing.as_object_mut().unwrap().remove(field);
            assert!(
                decode_ask(&serde_json::to_vec(&missing).unwrap()).is_err(),
                "{field}"
            );
        }
    }
}
