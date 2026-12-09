//! The plugin network client: `net_fetch` carried out by the browser
//! (`docs/plugins/storage-and-network.md`, section 2).
//!
//! Plugin hosts have no network; every request a plugin makes is made here, on a
//! worker thread of its own (never the UI, IO or `plugin-io` thread), after these
//! checks, each at every redirect too:
//!
//! - the address is `https` on port 443 and names a host, exactly one the plugin holds
//!   `net:<host>` for (`validate` and the broker checked the first; redirects are
//!   checked here);
//! - the host resolves only to public addresses ([`is_public`]): no loopback, private,
//!   link-local, unique-local, CGNAT, multicast or reserved range, in IPv4 or any IPv6
//!   form that carries one. The connection goes to the addresses that were checked (a
//!   resolver that answers only with them), so a second lookup cannot redirect it (DNS
//!   rebinding);
//! - no cookies (the client has no cookie store, and `set-cookie` is removed from what
//!   the plugin gets), no cache, no stored credentials, no proxy (a proxy would make the
//!   address check meaningless), one generic user agent, the client's own certificate
//!   verification with Mozilla's roots;
//! - at most 5 redirects, 1 MiB of request body, 4 MiB of response body, 30 s to the
//!   response headers and 120 s in all.
//!
//! What the plugin may send was checked by `PluginRequest::validate` (methods, header
//! names and sizes). The rules are pure functions tested with hostile input; the
//! transport is tested against a local TLS server with a test certificate authority
//! (`tests/net.rs`).

// This module reads hostile input, and a panic ends the whole process (the release
// profile aborts on panic): indexing and slicing that can panic are refused here.
#![deny(clippy::indexing_slicing, clippy::string_slice)]

use crate::broker::{self, Grants};
use ipc::limits::{MAX_RESPONSE_BODY_BYTES, MAX_RESPONSE_HEADERS};
use ipc::request::{
    CallResult, Error, ErrorCode, Header, HeaderName, HeaderValue, Method, Response,
};
use ipc::text::List;
use ipc::url::parse_web_url;
use std::io::Read;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// Redirects followed per fetch.
pub const MAX_REDIRECTS: usize = 5;
/// Time to the response headers.
pub const HEADERS_WITHIN: Duration = Duration::from_secs(30);
/// Time for a whole fetch without `stream`.
pub const FETCH_WITHIN: Duration = Duration::from_secs(120);
/// The user agent of every plugin request; plugins cannot set it, and it says nothing
/// about the browser's version or the plugin.
pub const USER_AGENT: &str = "plugin-fetch";
/// Response headers never passed to a plugin.
const DROPPED_RESPONSE_HEADERS: &[&str] = &["set-cookie", "set-cookie2"];

/// Whether `ip` is an address on the public internet. Everything else is refused:
/// unspecified, loopback, private (RFC 1918), shared (RFC 6598, CGNAT), link-local,
/// multicast, broadcast, documentation, benchmarking, reserved, unique-local and
/// site-local IPv6, and IPv6 forms that carry an IPv4 address (mapped, compatible,
/// 6to4, NAT64) unless the address they carry is public. Teredo is refused outright,
/// since its embedded address is obfuscated and the relay is a third party.
pub fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_public_v4(v4),
        IpAddr::V6(v6) => is_public_v6(v6),
    }
}

fn is_public_v4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    !(a == 0
        || a == 10
        || a == 127
        || (a == 100 && (64..=127).contains(&b))
        || (a == 169 && b == 254)
        || (a == 172 && (16..=31).contains(&b))
        || (a == 192 && b == 0 && c == 0)
        || (a == 192 && b == 0 && c == 2)
        || (a == 192 && b == 88 && c == 99)
        || (a == 192 && b == 168)
        || (a == 198 && (18..=19).contains(&b))
        || (a == 198 && b == 51 && c == 100)
        || (a == 203 && b == 0 && c == 113)
        || a >= 224)
}

fn is_public_v6(ip: Ipv6Addr) -> bool {
    let s = ip.segments();
    if let Some(v4) = ip.to_ipv4_mapped() {
        return is_public_v4(v4);
    }
    // IPv4-compatible (deprecated, ::a.b.c.d) and the unspecified and loopback
    // addresses (::, ::1), which share its first 96 zero bits.
    if s[..6] == [0; 6] {
        let v4 = Ipv4Addr::new((s[6] >> 8) as u8, s[6] as u8, (s[7] >> 8) as u8, s[7] as u8);
        return s[6] != 0 && is_public_v4(v4);
    }
    // NAT64 (64:ff9b::/96): the IPv4 address in the last 32 bits.
    if s[..6] == [0x64, 0xff9b, 0, 0, 0, 0] {
        let v4 = Ipv4Addr::new((s[6] >> 8) as u8, s[6] as u8, (s[7] >> 8) as u8, s[7] as u8);
        return is_public_v4(v4);
    }
    // 6to4 (2002::/16): the IPv4 address in bits 16 to 47.
    if s[0] == 0x2002 {
        let v4 = Ipv4Addr::new((s[1] >> 8) as u8, s[1] as u8, (s[2] >> 8) as u8, s[2] as u8);
        return is_public_v4(v4);
    }
    !(
        // Local-use NAT64 (64:ff9b:1::/48) and discard-only (100::/64).
        (s[0] == 0x64 && s[1] == 0xff9b && s[2] == 1)
            || (s[0] == 0x100 && s[1..4] == [0, 0, 0])
            // Teredo (2001::/32), benchmarking (2001:2::/48), ORCHID (2001:10::/28 and
            // 2001:20::/28), documentation (2001:db8::/32, 3fff::/20).
            || (s[0] == 0x2001 && s[1] == 0)
            || (s[0] == 0x2001 && s[1] == 2 && s[2] == 0)
            || (s[0] == 0x2001 && (0x10..=0x2f).contains(&s[1]))
            || (s[0] == 0x2001 && s[1] == 0xdb8)
            || (s[0] & 0xfff0) == 0x3ff0
            // Unique-local (fc00::/7), link-local (fe80::/10), site-local (fec0::/10),
            // multicast (ff00::/8).
            || (s[0] & 0xfe00) == 0xfc00
            || (s[0] & 0xffc0) == 0xfe80
            || (s[0] & 0xffc0) == 0xfec0
            || (s[0] & 0xff00) == 0xff00
    )
}

/// The host of a fetch or redirect target the plugin may reach, or why not (403 for a
/// host it holds no grant for, 400 for an address that is not an `https` host name on
/// port 443). The detail never repeats the address.
pub fn target_host(url: &str, grants: &Grants) -> Result<String, Error> {
    let parsed = parse_web_url(url)
        .map_err(|_| broker::error(ErrorCode::Invalid, "the address is not a valid web address"))?;
    if parsed.scheme != "https" {
        return Err(broker::error(ErrorCode::Denied, "the address is not https"));
    }
    if parsed.host_is_ip() {
        return Err(broker::error(
            ErrorCode::Denied,
            "the address names an IP address, not a host",
        ));
    }
    if parsed.port.is_some_and(|p| p != 443) {
        return Err(broker::error(
            ErrorCode::Denied,
            "the address uses a port other than 443",
        ));
    }
    let host = parsed.host.to_string();
    if !grants.net_hosts.contains(&host) {
        return Err(broker::error(
            ErrorCode::Denied,
            "needs net access to the address's host",
        ));
    }
    Ok(host)
}

/// The absolute address a `location` header names, relative to `base` (an address
/// [`target_host`] accepted). Only the forms servers send: absolute `https:` addresses,
/// scheme-relative (`//host/path`), absolute paths and relative paths; `None` for
/// anything else, which ends the fetch.
pub fn redirect_target(base: &str, location: &str) -> Option<String> {
    let location = location.trim();
    if location.is_empty() || location.chars().any(|c| c.is_control() || c == '\\') {
        return None;
    }
    let (scheme, rest) = base.split_once("://")?;
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (authority, path) = rest.split_at_checked(authority_end)?;
    let origin = format!("{scheme}://{authority}");
    let path = path.split(['?', '#']).next().unwrap_or("");
    if location.contains("://") {
        return Some(location.to_string());
    }
    if let Some(after) = location.strip_prefix("//") {
        return Some(format!("{scheme}://{after}"));
    }
    if location.starts_with('/') {
        return Some(format!("{origin}{location}"));
    }
    if location.starts_with('?') {
        return Some(format!("{origin}{path}{location}"));
    }
    if location.starts_with('#') {
        return Some(format!("{origin}{path}"));
    }
    let directory = match path.rfind('/') {
        Some(i) => path.get(..=i)?,
        None => "/",
    };
    Some(format!("{origin}{directory}{location}"))
}

/// The response headers a plugin gets: lower-case names, `set-cookie` removed, headers
/// whose name or value the protocol cannot carry dropped, at most 128.
pub fn response_headers<'a>(
    headers: impl Iterator<Item = (&'a str, &'a [u8])>,
) -> List<Header, MAX_RESPONSE_HEADERS> {
    let kept: Vec<Header> = headers
        .filter_map(|(name, value)| {
            let name = name.to_ascii_lowercase();
            if DROPPED_RESPONSE_HEADERS.contains(&name.as_str()) {
                return None;
            }
            let value = std::str::from_utf8(value).ok()?.trim();
            Some((HeaderName::new(name).ok()?, HeaderValue::new(value).ok()?))
        })
        .take(MAX_RESPONSE_HEADERS)
        .collect();
    List::new(kept).unwrap_or_default()
}

/// How the client turns host names into addresses: all addresses of the host, in the
/// order the system gives them.
pub type Resolve = Arc<dyn Fn(&str) -> std::io::Result<Vec<IpAddr>> + Send + Sync>;

/// The system's resolver (`getaddrinfo`).
pub fn system_resolver() -> Resolve {
    Arc::new(|host: &str| {
        use std::net::ToSocketAddrs;
        Ok((host, 443)
            .to_socket_addrs()?
            .map(|addr| addr.ip())
            .collect())
    })
}

/// A fetch to carry out.
#[derive(Debug, Clone)]
pub struct Fetch {
    pub url: String,
    pub method: Method,
    pub headers: Vec<Header>,
    pub body: Option<Arc<[u8]>>,
}

/// What a fetch produced: the result for the plugin and, with a `net_response`, the
/// body.
#[derive(Debug, Clone)]
pub struct Fetched {
    pub result: CallResult,
    pub body: Option<Arc<[u8]>>,
    /// The hosts it reached, for the counts on the plugin's page.
    pub hosts: Vec<String>,
}

/// The client. Cheap to clone; every fetch builds its own connection to the addresses
/// it checked, so nothing (connections, cookies, credentials) is shared between fetches
/// or plugins.
#[derive(Clone)]
pub struct Client {
    resolve: Resolve,
    roots: Option<Arc<Vec<ureq::tls::Certificate<'static>>>>,
    #[cfg(feature = "test-support")]
    test_port: Option<u16>,
}

impl Client {
    /// The browser's client: the system resolver and Mozilla's roots.
    pub fn new() -> Self {
        Self::with_resolver(system_resolver())
    }

    /// A client with another resolver; the address rules are the same.
    pub fn with_resolver(resolve: Resolve) -> Self {
        Self {
            resolve,
            roots: None,
            #[cfg(feature = "test-support")]
            test_port: None,
        }
    }

    /// For tests: trust `root` (DER) instead of Mozilla's roots, connect to `port`
    /// instead of 443, and accept loopback addresses from the resolver. Not in the
    /// browser's build.
    #[cfg(feature = "test-support")]
    pub fn for_tests(resolve: Resolve, root: &[u8], port: u16) -> Self {
        let root = ureq::tls::Certificate::from_der(root).to_owned();
        Self {
            resolve,
            roots: Some(Arc::new(vec![root])),
            test_port: Some(port),
        }
    }

    fn port(&self) -> u16 {
        #[cfg(feature = "test-support")]
        if let Some(port) = self.test_port {
            return port;
        }
        443
    }

    fn allowed(&self, ip: IpAddr) -> bool {
        #[cfg(feature = "test-support")]
        if self.test_port.is_some() && ip.is_loopback() {
            return true;
        }
        is_public(ip)
    }

    /// The checked addresses of `host`, or 403 when it has none that is public.
    fn addresses(&self, host: &str) -> Result<Vec<SocketAddr>, Error> {
        let found = (self.resolve)(host).map_err(|_| {
            broker::error(
                ErrorCode::Unavailable,
                "the host's name could not be resolved",
            )
        })?;
        if found.is_empty() {
            return Err(broker::error(
                ErrorCode::Unavailable,
                "the host's name could not be resolved",
            ));
        }
        // Every address must be public: a name that mixes public and private
        // addresses is refused rather than filtered, since it is not a public host.
        if found.iter().any(|ip| !self.allowed(*ip)) {
            return Err(broker::error(
                ErrorCode::Denied,
                "the host resolves to an address that is not public",
            ));
        }
        let port = self.port();
        Ok(found
            .into_iter()
            .take(16)
            .map(|ip| SocketAddr::new(ip, port))
            .collect())
    }

    fn agent(&self, host: &str, addresses: Vec<SocketAddr>) -> ureq::Agent {
        let tls = match &self.roots {
            Some(roots) => ureq::tls::TlsConfig::builder()
                .root_certs(ureq::tls::RootCerts::Specific(roots.clone()))
                .build(),
            None => ureq::tls::TlsConfig::builder()
                .root_certs(ureq::tls::RootCerts::WebPki)
                .build(),
        };
        let config = ureq::config::Config::builder()
            .proxy(None)
            .max_redirects(0)
            .max_redirects_will_error(false)
            .save_redirect_history(false)
            .http_status_as_error(false)
            .https_only(true)
            .user_agent(USER_AGENT)
            .timeout_recv_response(Some(HEADERS_WITHIN))
            .timeout_global(Some(FETCH_WITHIN))
            .tls_config(tls)
            .build();
        ureq::Agent::with_parts(
            config,
            ureq::unversioned::transport::DefaultConnector::new(),
            Pinned {
                host: host.to_string(),
                addresses,
            },
        )
    }

    /// Carries out `fetch` for a plugin holding `grants`, following redirects. Blocks;
    /// run it on a worker thread. `canceled` is checked between steps and while the body
    /// is read.
    pub fn fetch(&self, fetch: &Fetch, grants: &Grants, canceled: &AtomicBool) -> Fetched {
        let mut hosts = Vec::new();
        let result = self.run(fetch, grants, canceled, &mut hosts);
        match result {
            Ok((response, body)) => Fetched {
                result: CallResult::Ok(response),
                body,
                hosts,
            },
            Err(e) => Fetched {
                result: CallResult::Err(e),
                body: None,
                hosts,
            },
        }
    }
}

/// A fetch's answer and the body that comes with it.
type Answer = (Response, Option<Arc<[u8]>>);

impl Client {
    fn run(
        &self,
        fetch: &Fetch,
        grants: &Grants,
        canceled: &AtomicBool,
        hosts: &mut Vec<String>,
    ) -> Result<Answer, Error> {
        let canceled_error = || broker::error(ErrorCode::Canceled, "canceled by the plugin");
        let mut url = fetch.url.clone();
        let mut method = fetch.method;
        let mut body = fetch.body.clone();
        for hop in 0..=MAX_REDIRECTS {
            if canceled.load(Ordering::Relaxed) {
                return Err(canceled_error());
            }
            let host = target_host(&url, grants)?;
            let addresses = self.addresses(&host)?;
            hosts.push(host.clone());
            let agent = self.agent(&host, addresses);
            let response = send(&agent, &url, method, &fetch.headers, body.as_deref())?;
            let status = response.status().as_u16();
            if (300..400).contains(&status)
                && let Some(location) = response.headers().get("location")
            {
                if hop == MAX_REDIRECTS {
                    return Err(broker::error(ErrorCode::Denied, "more than 5 redirects"));
                }
                let location = location.to_str().map_err(|_| {
                    broker::error(ErrorCode::Denied, "a redirect to an unreadable address")
                })?;
                url = redirect_target(&url, location).ok_or_else(|| {
                    broker::error(ErrorCode::Denied, "a redirect to an unusable address")
                })?;
                // Browsers turn these into GET without a body; 307 and 308 keep both.
                if matches!(status, 301..=303) && method != Method::Head {
                    method = Method::Get;
                    body = None;
                }
                continue;
            }
            let headers = response_headers(
                response
                    .headers()
                    .iter()
                    .map(|(name, value)| (name.as_str(), value.as_bytes())),
            );
            let bytes = read_body(response, canceled)?;
            return Ok((
                Response::NetResponse { status, headers },
                (!bytes.is_empty()).then(|| Arc::from(bytes)),
            ));
        }
        Err(broker::error(ErrorCode::Denied, "more than 5 redirects"))
    }
}

impl Default for Client {
    fn default() -> Self {
        Self::new()
    }
}

fn send(
    agent: &ureq::Agent,
    url: &str,
    method: Method,
    headers: &[Header],
    body: Option<&[u8]>,
) -> Result<ureq::http::Response<ureq::Body>, Error> {
    let name = match method {
        Method::Get => "GET",
        Method::Head => "HEAD",
        Method::Post => "POST",
        Method::Put => "PUT",
        Method::Patch => "PATCH",
        Method::Delete => "DELETE",
    };
    let mut request = ureq::http::Request::builder().method(name).uri(url);
    for (header, value) in headers {
        request = request.header(header.as_str(), value.as_str());
    }
    let failed = |e: ureq::Error| match e {
        ureq::Error::Timeout(_) => {
            broker::error(ErrorCode::Timeout, "the server did not answer in time")
        }
        ureq::Error::Tls(_) | ureq::Error::Rustls(_) => {
            broker::error(ErrorCode::Unavailable, "the secure connection failed")
        }
        _ => broker::error(ErrorCode::Unavailable, "the request failed"),
    };
    let request = |b: &[u8]| {
        request
            .body(b.to_vec())
            .map_err(|_| broker::error(ErrorCode::Invalid, "the request cannot be built"))
    };
    let built = request(body.unwrap_or_default())?;
    agent.run(built).map_err(failed)
}

/// Reads at most 4 MiB of body, checking `canceled` between chunks.
fn read_body(
    response: ureq::http::Response<ureq::Body>,
    canceled: &AtomicBool,
) -> Result<Vec<u8>, Error> {
    let limit = u64::from(MAX_RESPONSE_BODY_BYTES);
    let mut reader = response
        .into_body()
        .into_with_config()
        .limit(limit + 1)
        .reader();
    let mut bytes = Vec::new();
    let mut chunk = [0u8; 64 * 1024];
    loop {
        if canceled.load(Ordering::Relaxed) {
            return Err(broker::error(ErrorCode::Canceled, "canceled by the plugin"));
        }
        let n = match reader.read(&mut chunk) {
            Ok(0) => return Ok(bytes),
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) if e.kind() == std::io::ErrorKind::TimedOut => {
                return Err(broker::error(
                    ErrorCode::Timeout,
                    "the response took too long",
                ));
            }
            Err(_) => {
                if bytes.len() as u64 >= limit {
                    return Err(broker::error(
                        ErrorCode::TooLarge,
                        "the response is over 4 MiB",
                    ));
                }
                return Err(broker::error(
                    ErrorCode::Unavailable,
                    "the response broke off",
                ));
            }
        };
        let read = chunk
            .get(..n)
            .ok_or_else(|| broker::error(ErrorCode::Unavailable, "the response broke off"))?;
        bytes.extend_from_slice(read);
        if bytes.len() as u64 > limit {
            return Err(broker::error(
                ErrorCode::TooLarge,
                "the response is over 4 MiB",
            ));
        }
    }
}

/// A resolver that answers only for the host it was made for, with the addresses that
/// were checked.
#[derive(Debug)]
struct Pinned {
    host: String,
    addresses: Vec<SocketAddr>,
}

impl ureq::unversioned::resolver::Resolver for Pinned {
    fn resolve(
        &self,
        uri: &ureq::http::Uri,
        _config: &ureq::config::Config,
        _timeout: ureq::unversioned::transport::NextTimeout,
    ) -> Result<ureq::unversioned::resolver::ResolvedSocketAddrs, ureq::Error> {
        if uri.host() != Some(self.host.as_str()) {
            return Err(ureq::Error::HostNotFound);
        }
        let mut out = self.empty();
        for address in self.addresses.iter().take(16) {
            out.push(*address);
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    #[test]
    fn only_public_addresses_are_public() {
        for public in [
            "1.1.1.1",
            "8.8.8.8",
            "93.184.216.34",
            "100.63.255.255",
            "100.128.0.0",
            "172.15.255.255",
            "172.32.0.0",
            "192.169.0.1",
            "223.255.255.255",
            "2606:4700:4700::1111",
            "2a00:1450:4001:80b::200e",
            "::ffff:8.8.8.8",
            "64:ff9b::808:808",
            "2002:808:808::1",
        ] {
            assert!(is_public(ip(public)), "{public} is public");
        }
        for private in [
            "0.0.0.0",
            "0.1.2.3",
            "10.0.0.1",
            "10.255.255.255",
            "127.0.0.1",
            "127.1.2.3",
            "100.64.0.1",
            "100.127.255.255",
            "169.254.169.254",
            "172.16.0.1",
            "172.31.255.255",
            "192.0.0.8",
            "192.0.2.1",
            "192.88.99.1",
            "192.168.1.1",
            "198.18.0.1",
            "198.19.255.255",
            "198.51.100.7",
            "203.0.113.9",
            "224.0.0.1",
            "239.255.255.250",
            "240.0.0.1",
            "255.255.255.255",
            "::",
            "::1",
            "::127.0.0.1",
            "::10.0.0.1",
            "::ffff:127.0.0.1",
            "::ffff:10.0.0.1",
            "::ffff:169.254.169.254",
            "::ffff:0.0.0.0",
            "64:ff9b::7f00:1",
            "64:ff9b:1::1",
            "100::1",
            "2001::1",
            "2001:0:4136:e378:8000:63bf:3fff:fdd2",
            "2001:2::1",
            "2001:10::1",
            "2001:20::1",
            "2001:db8::1",
            "3fff::1",
            "2002:7f00:1::1",
            "2002:a00:1::1",
            "fc00::1",
            "fd12:3456::1",
            "fe80::1",
            "febf::1",
            "fec0::1",
            "ff02::1",
            "ff05::2",
        ] {
            assert!(!is_public(ip(private)), "{private} is not public");
        }
    }

    fn granted(hosts: &[&str]) -> Grants {
        Grants {
            capabilities: Default::default(),
            net_hosts: hosts.iter().map(|h| h.to_string()).collect(),
        }
    }

    #[test]
    fn targets_must_be_granted_https_host_names_on_443() {
        let grants = granted(&["api.example.org"]);
        assert_eq!(
            target_host("https://api.example.org/v1?x=1", &grants).unwrap(),
            "api.example.org"
        );
        assert_eq!(
            target_host("https://api.example.org:443/", &grants).unwrap(),
            "api.example.org"
        );
        let denied = [
            "http://api.example.org/",
            "https://api.example.org:8443/",
            "https://example.org/",
            "https://evil.api.example.org/",
            "https://api.example.org.evil.test/",
            "https://127.0.0.1/",
            "https://[::1]/",
            "https://2130706433/",
            "https://0x7f.1/",
            "https://0177.0.0.1/",
        ];
        for url in denied {
            let refused = target_host(url, &grants).unwrap_err();
            assert!(
                matches!(refused.code, ErrorCode::Denied | ErrorCode::Invalid),
                "{url}: {refused:?}"
            );
            assert!(!refused.detail.contains("example"), "{url}");
        }
        for invalid in [
            "HTTPS://api.example.org/",
            "https://API.example.org/",
            "https://user:pass@api.example.org/",
            "https://api.example.org\\@evil.test/",
            "ftp://api.example.org/",
            "https://api.example.org./",
            "https://xn--80ak6aa92e.com/",
            "javascript:alert(1)",
            "",
        ] {
            assert!(target_host(invalid, &grants).is_err(), "{invalid}");
        }
    }

    #[test]
    fn redirect_targets_resolve_against_the_last_address() {
        let base = "https://api.example.org/v1/items?page=2";
        let cases = [
            ("https://other.example.org/x", "https://other.example.org/x"),
            ("//cdn.example.org/a.json", "https://cdn.example.org/a.json"),
            ("/v2/items", "https://api.example.org/v2/items"),
            ("next", "https://api.example.org/v1/next"),
            ("?page=3", "https://api.example.org/v1/items?page=3"),
            ("http://api.example.org/", "http://api.example.org/"),
        ];
        for (location, expected) in cases {
            assert_eq!(
                redirect_target(base, location).as_deref(),
                Some(expected),
                "{location}"
            );
        }
        for refused in ["", "  ", "/a\nb", "\\\\evil.test/x", "/a\0"] {
            assert_eq!(redirect_target(base, refused), None, "{refused:?}");
        }
        // Whatever a redirect names is then checked like the first address: an
        // `http` target is not reachable.
        let grants = granted(&["api.example.org"]);
        let target = redirect_target(base, "http://api.example.org/").unwrap();
        assert_eq!(
            target_host(&target, &grants).unwrap_err().code,
            ErrorCode::Denied
        );
    }

    #[test]
    fn set_cookie_never_reaches_the_plugin_in_any_casing() {
        let headers = [
            ("Content-Type", &b"application/json"[..]),
            ("Set-Cookie", b"session=1"),
            ("set-cookie", b"a=2"),
            ("SET-COOKIE2", b"b=3"),
            ("X-Ok", b" padded "),
            ("X-Binary", b"\xff\xfe"),
            ("X-Control", b"a\x01b"),
        ];
        let kept = response_headers(headers.iter().map(|(n, v)| (*n, *v)));
        let names: Vec<&str> = kept.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, ["content-type", "x-ok"]);
        assert_eq!(kept[1].1.as_str(), "padded");
    }

    #[test]
    fn at_most_128_response_headers() {
        let names: Vec<String> = (0..200).map(|i| format!("x-h{i}")).collect();
        let kept = response_headers(names.iter().map(|n| (n.as_str(), &b"1"[..])));
        assert_eq!(kept.len(), MAX_RESPONSE_HEADERS);
    }

    fn resolver(answer: &'static [&'static str]) -> Resolve {
        Arc::new(move |_host: &str| Ok(answer.iter().map(|a| a.parse().unwrap()).collect()))
    }

    #[test]
    fn hosts_resolving_to_private_addresses_are_refused_before_connecting() {
        let fetch = Fetch {
            url: "https://api.example.org/".to_string(),
            method: Method::Get,
            headers: Vec::new(),
            body: None,
        };
        let grants = granted(&["api.example.org"]);
        let never = AtomicBool::new(false);
        for answer in [
            &["127.0.0.1"][..],
            &["10.0.0.5"],
            &["::1"],
            &["::ffff:192.168.0.1"],
            &["93.184.216.34", "192.168.0.1"],
            &["169.254.169.254"],
        ] {
            let client = Client::with_resolver(resolver(answer));
            let fetched = client.fetch(&fetch, &grants, &never);
            match fetched.result {
                CallResult::Err(e) => assert_eq!(e.code, ErrorCode::Denied, "{answer:?}"),
                other => panic!("{answer:?}: {other:?}"),
            }
        }
        let client = Client::with_resolver(resolver(&[]));
        match client.fetch(&fetch, &grants, &never).result {
            CallResult::Err(e) => assert_eq!(e.code, ErrorCode::Unavailable),
            other => panic!("{other:?}"),
        }
        // Not granted: refused before the resolver is asked.
        let asked = Arc::new(AtomicBool::new(false));
        let flag = asked.clone();
        let client = Client::with_resolver(Arc::new(move |_| {
            flag.store(true, Ordering::Relaxed);
            Ok(vec![])
        }));
        match client
            .fetch(&fetch, &granted(&["other.example.org"]), &never)
            .result
        {
            CallResult::Err(e) => assert_eq!(e.code, ErrorCode::Denied),
            other => panic!("{other:?}"),
        }
        assert!(!asked.load(Ordering::Relaxed));
    }

    #[test]
    fn a_canceled_fetch_never_connects() {
        let fetch = Fetch {
            url: "https://api.example.org/".to_string(),
            method: Method::Get,
            headers: Vec::new(),
            body: None,
        };
        let client = Client::with_resolver(resolver(&["93.184.216.34"]));
        let canceled = AtomicBool::new(true);
        match client
            .fetch(&fetch, &granted(&["api.example.org"]), &canceled)
            .result
        {
            CallResult::Err(e) => assert_eq!(e.code, ErrorCode::Canceled),
            other => panic!("{other:?}"),
        }
    }
}
