//! Copying an image from a page's context menu.
//!
//! CEF has no call for Chromium's own "Copy image", and the UI page, a `data:` document,
//! has no asynchronous clipboard (it exists only in secure contexts), so the copy is made
//! in the image's own tab: the browser fetches the image the way "Download image" does,
//! then a script in an isolated world of the tab decodes it to PNG and writes the
//! clipboard. The image, hostile input, is decoded in the sandboxed renderer, never in
//! the browser process; the isolated world keeps the page's scripts from replacing the
//! clipboard calls. This module holds the decisions and the DevTools messages; the I/O
//! is in `shell::image_copy`.

use base64::Engine;
use serde_json::{Value, json};

/// Largest image copied, in bytes; a larger one is refused rather than handed through
/// DevTools as a string a third larger again.
pub const MAX_BYTES: usize = 20 * 1024 * 1024;

/// Name of the isolated world the copy runs in.
pub const WORLD_NAME: &str = "copy-image";

/// Where the image's bytes come from.
#[derive(Debug, PartialEq, Eq)]
pub enum Source {
    /// Fetched from this http or https address.
    Web(String),
    /// Carried in a `data:` address, already decoded.
    Inline(Vec<u8>),
}

/// Where image address `url` takes its bytes from; an error, in words for the user, for
/// an address the browser cannot copy from (`blob:`, `file:`, a `data:` address that is
/// not a base64 image, or one over [`MAX_BYTES`]).
pub fn source(url: &str) -> Result<Source, String> {
    let scheme = url.split_once(':').map(|(s, _)| s.to_ascii_lowercase());
    match scheme.as_deref() {
        Some("http" | "https") => Ok(Source::Web(url.to_string())),
        Some("data") => inline(url).map(Source::Inline),
        Some(other) => Err(format!("images at {other}: addresses cannot be copied")),
        None => Err("the image has no address".to_string()),
    }
}

/// The bytes of a `data:image/...;base64,` address.
fn inline(url: &str) -> Result<Vec<u8>, String> {
    let (header, data) = url["data:".len()..]
        .split_once(',')
        .ok_or("the image's data address is malformed")?;
    let mut parts = header.split(';');
    let mime = parts.next().unwrap_or_default().to_ascii_lowercase();
    if !mime.starts_with("image/") {
        return Err("the data address holds no image".to_string());
    }
    if !parts.any(|p| p.eq_ignore_ascii_case("base64")) {
        return Err("only images in base64 data addresses can be copied".to_string());
    }
    // Three bytes for every four characters: refused before decoding anything larger.
    if data.len() / 4 * 3 > MAX_BYTES {
        return Err(too_large());
    }
    let compact: String = data.chars().filter(|c| !c.is_ascii_whitespace()).collect();
    base64::engine::general_purpose::STANDARD
        .decode(compact)
        .map_err(|_| "the image's data address is not valid base64".to_string())
}

/// Why an image over [`MAX_BYTES`] is not copied.
pub fn too_large() -> String {
    format!("the image is larger than {} MB", MAX_BYTES / (1024 * 1024))
}

/// Parameters of `Page.createIsolatedWorld` for frame `frame_id`, without universal
/// access: the world has the page's origin and nothing more.
pub fn isolated_world_params(frame_id: &str) -> String {
    json!({ "frameId": frame_id, "worldName": WORLD_NAME, "grantUniveralAccess": false })
        .to_string()
}

/// Decodes the image, draws it on a canvas, and writes it to the clipboard as PNG.
/// `insecure` stands for a page without the asynchronous clipboard (not a secure
/// context). `__IMAGE__` is replaced with the image as a JSON string of base64.
const EXPRESSION: &str = "(async () => {
  if (!navigator.clipboard || !window.ClipboardItem) return 'insecure';
  const text = atob(__IMAGE__);
  const bytes = new Uint8Array(text.length);
  for (let i = 0; i < text.length; i++) bytes[i] = text.charCodeAt(i);
  const bitmap = await createImageBitmap(new Blob([bytes]));
  const canvas = new OffscreenCanvas(bitmap.width, bitmap.height);
  canvas.getContext('2d').drawImage(bitmap, 0, 0);
  bitmap.close();
  const png = await canvas.convertToBlob({ type: 'image/png' });
  await navigator.clipboard.write([new ClipboardItem({ 'image/png': png })]);
  return 'copied';
})()";

/// Parameters of the `Runtime.evaluate` that copies `image` in context `context`, as
/// a user gesture (the clipboard needs one). `silent` keeps an exception out of the
/// page's console.
pub fn copy_params(context: i64, image: &[u8]) -> String {
    let data = base64::engine::general_purpose::STANDARD.encode(image);
    let expression = EXPRESSION.replace("__IMAGE__", &Value::String(data).to_string());
    json!({
        "expression": expression,
        "contextId": context,
        "awaitPromise": true,
        "returnByValue": true,
        "userGesture": true,
        "silent": true,
    })
    .to_string()
}

/// Whether the copy worked, from its `Runtime.evaluate` result; the error is in words
/// for the user.
pub fn outcome(result: &Value) -> Result<(), String> {
    if let Some(details) = result.get("exceptionDetails") {
        let description = details["exception"]["description"]
            .as_str()
            .or_else(|| details["text"].as_str())
            .unwrap_or_default();
        return Err(if description.contains("decode") {
            "the image is in a format the browser cannot copy".to_string()
        } else if description.contains("not focused") {
            "the page lost the focus before the image was copied".to_string()
        } else {
            "the clipboard refused the image".to_string()
        });
    }
    match result["result"]["value"].as_str() {
        Some("copied") => Ok(()),
        Some("insecure") => {
            Err("images can be copied only from pages served over HTTPS".to_string())
        }
        _ => Err("the page gave no answer about the copy".to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn web_images_are_fetched_and_other_schemes_refused() {
        assert_eq!(
            source("https://a.test/x.png"),
            Ok(Source::Web("https://a.test/x.png".into()))
        );
        assert_eq!(
            source("HTTP://a.test/x.png"),
            Ok(Source::Web("HTTP://a.test/x.png".into()))
        );
        for url in [
            "blob:https://a.test/1",
            "file:///tmp/a.png",
            "chrome://x",
            "javascript:1",
        ] {
            assert!(source(url).is_err(), "{url}");
        }
        assert!(source("no address").is_err());
    }

    #[test]
    fn base64_data_images_are_decoded_whatever_their_case_and_spacing() {
        assert_eq!(
            source("data:image/png;base64,AAEC"),
            Ok(Source::Inline(vec![0, 1, 2]))
        );
        assert_eq!(
            source("DATA:IMAGE/GIF;charset=x;BASE64,AA EC\n"),
            Ok(Source::Inline(vec![0, 1, 2]))
        );
    }

    #[test]
    fn data_addresses_that_are_not_base64_images_are_refused() {
        for url in [
            "data:text/html;base64,AAEC",
            "data:image/svg+xml,%3Csvg%3E",
            "data:image/png;base64,***",
            "data:image/png;base64",
            "data:;base64,AAEC",
        ] {
            assert!(source(url).is_err(), "{url}");
        }
    }

    #[test]
    fn data_images_over_the_limit_are_refused_before_decoding() {
        let url = format!(
            "data:image/png;base64,{}",
            "A".repeat(MAX_BYTES / 3 * 4 + 8)
        );
        assert_eq!(source(&url), Err(too_large()));
    }

    #[test]
    fn the_copy_runs_in_its_context_as_a_gesture_with_the_image_as_a_string() {
        let params: Value = serde_json::from_str(&copy_params(7, &[0, 1, 2])).unwrap();
        assert_eq!(params["contextId"], 7);
        assert_eq!(params["userGesture"], true);
        assert_eq!(params["awaitPromise"], true);
        let expression = params["expression"].as_str().unwrap();
        assert!(expression.contains("atob(\"AAEC\")"));
        assert!(!expression.contains("__IMAGE__"));
    }

    #[test]
    fn the_world_has_no_universal_access() {
        let params: Value = serde_json::from_str(&isolated_world_params("F1")).unwrap();
        assert_eq!(params["frameId"], "F1");
        assert_eq!(params["worldName"], WORLD_NAME);
        assert_eq!(params["grantUniveralAccess"], false);
    }

    #[test]
    fn answers_are_told_apart() {
        assert_eq!(outcome(&json!({ "result": { "value": "copied" } })), Ok(()));
        assert!(
            outcome(&json!({ "result": { "value": "insecure" } }))
                .unwrap_err()
                .contains("HTTPS")
        );
        let failed = |d: &str| {
            outcome(&json!({ "exceptionDetails": { "exception": { "description": d } } }))
        };
        assert!(
            failed("InvalidStateError: The source image could not be decoded.")
                .unwrap_err()
                .contains("format")
        );
        assert!(
            failed("NotAllowedError: Document is not focused.")
                .unwrap_err()
                .contains("focus")
        );
        assert!(
            failed("NotAllowedError: Write permission denied.")
                .unwrap_err()
                .contains("refused")
        );
        assert!(outcome(&json!({})).is_err());
    }
}
