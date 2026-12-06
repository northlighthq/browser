//! Downloads, like the browser's update check: plain GET requests over HTTPS with no
//! cookie, user agent, referrer or proxy, no redirect, and a bound on every body.

use std::io::Write;
use std::time::Duration;

/// Fetching, injected so that tests need no network.
pub trait Net {
    /// The body at `url`, at most `max` bytes.
    fn get(&self, url: &str, max: u64) -> Result<Vec<u8>, String>;
    /// Writes the body at `url` to `out`, at most `max` bytes; the number written.
    fn get_to(&self, url: &str, max: u64, out: &mut dyn Write) -> Result<u64, String>;
}

/// The network, through `ureq` with Rust's TLS and the Mozilla roots compiled in (the
/// system's certificate store is not read).
pub struct Http {
    agent: ureq::Agent,
    https_only: bool,
}

/// Longest a manifest fetch may take; a release file gets [`FILE_TIMEOUT`].
const TIMEOUT: Duration = Duration::from_secs(60);
const FILE_TIMEOUT: Duration = Duration::from_secs(60 * 60);

impl Http {
    pub fn new(https_only: bool) -> Http {
        use ureq::config::AutoHeaderValue;
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_global(Some(FILE_TIMEOUT))
            .timeout_connect(Some(TIMEOUT))
            .https_only(https_only)
            .max_redirects(0)
            .proxy(None)
            .user_agent(AutoHeaderValue::None)
            .accept(AutoHeaderValue::None)
            .accept_encoding(AutoHeaderValue::None)
            .build()
            .into();
        Http { agent, https_only }
    }

    fn call(&self, url: &str) -> Result<ureq::http::Response<ureq::Body>, String> {
        if self.https_only && !url.starts_with("https://") {
            return Err(format!("refusing {url}: not HTTPS"));
        }
        self.agent
            .get(url)
            .call()
            .map_err(|e| format!("cannot download {url}: {e}"))
    }
}

impl Net for Http {
    fn get(&self, url: &str, max: u64) -> Result<Vec<u8>, String> {
        self.call(url)?
            .body_mut()
            .with_config()
            .limit(max)
            .read_to_vec()
            .map_err(|e| format!("cannot read {url}: {e}"))
    }

    fn get_to(&self, url: &str, max: u64, out: &mut dyn Write) -> Result<u64, String> {
        let mut response = self.call(url)?;
        let mut reader = response.body_mut().with_config().limit(max).reader();
        std::io::copy(&mut reader, out).map_err(|e| format!("cannot download {url}: {e}"))
    }
}
