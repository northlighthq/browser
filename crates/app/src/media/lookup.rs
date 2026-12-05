//! The SponsorBlock lookup over the network, from the browser process: outside
//! Chromium's network stack, so it carries no cookie, no referrer and nothing of the
//! page, and the page never sees the answer. Blocking; run it on a worker thread.

use super::sponsorblock::{self, Answer, Endpoint};
use std::time::Duration;

/// Longest a lookup may take, connection included; a slower answer only means the
/// video is not skipped this time.
const LOOKUP_TIMEOUT: Duration = Duration::from_secs(5);

/// Looks up the segments of video `id` at `endpoint`, sending only the hash prefix.
/// HTTP 404 is the API's answer for a prefix without segments. Errors are returned as
/// text that names neither the video nor the prefix.
pub fn segments(endpoint: &Endpoint, id: &str) -> Result<Answer, String> {
    let url = sponsorblock::lookup_url(&endpoint.api, id);
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(LOOKUP_TIMEOUT))
        .https_only(endpoint.https_only())
        .max_redirects(0)
        // Status codes are handled below, so a 404 is not an error.
        .http_status_as_error(false)
        .build()
        .into();
    let mut response = agent
        .get(&url)
        .call()
        .map_err(|e| format!("cannot reach {}: {}", endpoint.api, short(&e)))?;
    match response.status().as_u16() {
        404 => return Ok(Answer::Found(Vec::new())),
        200 => {}
        other => return Err(format!("{} answered HTTP {other}", endpoint.api)),
    }
    let body = response
        .body_mut()
        .with_config()
        .limit(sponsorblock::MAX_BODY_BYTES)
        .read_to_string()
        .map_err(|e| format!("cannot read the answer of {}: {}", endpoint.api, short(&e)))?;
    sponsorblock::parse_answer(&body, id)
        .map(Answer::Found)
        .map_err(|e| format!("{}: {e}", endpoint.api))
}

/// The error without the request's URL, which holds the hash prefix.
fn short(error: &ureq::Error) -> String {
    match error {
        ureq::Error::StatusCode(code) => format!("HTTP {code}"),
        ureq::Error::Timeout(_) => "timed out".to_string(),
        ureq::Error::Io(e) => e.to_string(),
        other => {
            let text = other.to_string();
            match text.find("/api/") {
                Some(at) => text[..at].to_string(),
                None => text,
            }
        }
    }
}
