//! WebDAV as storage (RFC 4918): Nextcloud, ownCloud and many hosts.
//!
//! Requests are made with `ureq` from the sync thread, with these rules:
//! - https only; plain http only to a loopback address and only when the end-to-end
//!   test's switch allows it on a throwaway profile ([`Address::parse`]);
//! - no redirects (the password would follow them to another address), no proxy, no
//!   cookies (the client has no cookie store), a generic user agent, time limits;
//! - the user name and app password go in a Basic authorization header, over TLS;
//! - responses are bounded: a listing at most [`MAX_LISTING_BYTES`], a file at most
//!   `storage::MAX_READ_BYTES`.
//!
//! The listing (`PROPFIND`, depth 1) is read by a small scanner ([`listing`]) instead
//! of an XML library: it needs only each response's `href` and whether it is a
//! collection, and it is tested with hostile input.

use std::io::{Read, Write};
use std::time::Duration;

use base64::Engine;
use vault::Zeroizing;

use super::storage::{
    Browse, Entry, MAX_READ_BYTES, Storage, StorageError, check_name, check_user_path,
    copy_limited, shown,
};

/// Longest a `PROPFIND` answer may be.
pub const MAX_LISTING_BYTES: usize = 4 * 1024 * 1024;
/// Time to connect.
const CONNECT_WITHIN: Duration = Duration::from_secs(15);
/// Time for a whole request, upload or download included.
const REQUEST_WITHIN: Duration = Duration::from_secs(120);
/// The user agent of every request: it says nothing about the browser or its version.
const USER_AGENT: &str = "sync";
/// Asks only for what the listing needs.
const PROPFIND_BODY: &str = "<?xml version=\"1.0\" encoding=\"utf-8\"?>\
<d:propfind xmlns:d=\"DAV:\"><d:prop><d:resourcetype/><d:getcontentlength/></d:prop></d:propfind>";

/// A WebDAV address the browser accepts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Address {
    /// The collection the user named, ending with `/`.
    pub base: String,
    /// Plain http to a loopback address (tests only).
    pub plain: bool,
}

impl Address {
    /// Checks the address the user typed: `https://host[:port]/path`, without a user
    /// name, password, query or fragment. Plain `http://` is accepted only to
    /// `localhost`, `127.0.0.1` or `[::1]` and only with `allow_http_loopback`.
    ///
    /// # Errors
    /// Says what is wrong with the address.
    pub fn parse(url: &str, allow_http_loopback: bool) -> Result<Address, String> {
        let url = url.trim();
        if url.len() > 2048 || url.chars().any(|c| c.is_control() || c.is_whitespace()) {
            return Err("the address contains spaces or control characters, or is too long".into());
        }
        let (plain, rest) = if let Some(rest) = url.strip_prefix("https://") {
            (false, rest)
        } else if let Some(rest) = url.strip_prefix("http://") {
            (true, rest)
        } else {
            return Err("the address must start with https://".into());
        };
        if rest.contains(['?', '#']) {
            return Err("the address must not have a query or a fragment".into());
        }
        let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
        if authority.contains('@') {
            return Err("put the user name in its own field, not in the address".into());
        }
        let host = match authority.strip_prefix('[') {
            Some(v6) => v6
                .split_once(']')
                .map(|(h, _)| h)
                .ok_or("the address is not readable")?,
            None => authority.split(':').next().unwrap_or(""),
        };
        if host.is_empty() {
            return Err("the address has no host".into());
        }
        if let Some((_, port)) = authority.rsplit_once(':')
            && !authority.ends_with(']')
            && !port.contains(']')
            && (port.is_empty() || port.len() > 5 || !port.bytes().all(|b| b.is_ascii_digit()))
        {
            return Err("the port in the address is not a number".into());
        }
        if path.split('/').any(|s| s == "." || s == "..") {
            return Err("the address must not contain . or .. segments".into());
        }
        if plain {
            let loopback = matches!(
                host.to_ascii_lowercase().as_str(),
                "localhost" | "127.0.0.1" | "::1"
            );
            if !(loopback && allow_http_loopback) {
                return Err(
                    "the address must start with https://: plain http would send the app password unencrypted"
                        .into(),
                );
            }
        }
        let mut base = url.to_string();
        if !base.ends_with('/') {
            base.push('/');
        }
        Ok(Address { base, plain })
    }
}

/// One `response` of a `PROPFIND` answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listed {
    /// The `href`, entities and percent-escapes decoded.
    pub href: String,
    pub collection: bool,
    pub size: Option<u64>,
}

/// Reads the responses of a `PROPFIND` multistatus answer: each `href`, whether its
/// `resourcetype` holds a `collection`, and its `getcontentlength`. Namespace prefixes
/// are ignored (servers use `d:`, `D:` or none). Anything unreadable is an error rather
/// than a partial listing.
///
/// # Errors
/// The answer is too long, not a multistatus, or a response has no `href`.
pub fn listing(xml: &str) -> Result<Vec<Listed>, String> {
    if xml.len() > MAX_LISTING_BYTES {
        return Err("the server's listing is too long".into());
    }
    let mut out = Vec::new();
    let mut multistatus = false;
    let mut current: Option<(Option<String>, bool, Option<u64>)> = None;
    // Inside an `href` or `getcontentlength`: their text is collected.
    let mut in_text = false;
    let mut text = String::new();
    let mut rest = xml;
    while let Some(start) = rest.find('<') {
        if in_text {
            text.push_str(&rest[..start]);
        }
        rest = &rest[start + 1..];
        let end = rest
            .find('>')
            .ok_or("the server's listing is not well formed")?;
        let tag = &rest[..end];
        rest = &rest[end + 1..];
        if tag.starts_with('?') || tag.starts_with('!') {
            continue;
        }
        let closing = tag.starts_with('/');
        let self_closing = tag.ends_with('/');
        let name = tag
            .trim_start_matches('/')
            .trim_end_matches('/')
            .split(|c: char| c.is_whitespace())
            .next()
            .unwrap_or("");
        let local = name.rsplit(':').next().unwrap_or(name);
        match (local, closing) {
            ("multistatus", false) => multistatus = true,
            ("response", false) => current = Some((None, false, None)),
            ("response", true) => {
                let (href, collection, size) = current
                    .take()
                    .ok_or("the server's listing is not well formed")?;
                let href = href.ok_or("a response in the server's listing has no address")?;
                out.push(Listed {
                    href,
                    collection,
                    size,
                });
            }
            ("href", false) | ("getcontentlength", false) if !self_closing => {
                in_text = true;
                text.clear();
            }
            ("href", true) | ("getcontentlength", true) => {
                let value = decode_text(&text)?;
                if let Some((href, _, size)) = current.as_mut() {
                    if local == "href" {
                        *href = Some(percent_decode(value.trim())?);
                    } else {
                        *size = value.trim().parse().ok();
                    }
                }
                in_text = false;
            }
            ("collection", false) => {
                if let Some((_, collection, _)) = current.as_mut() {
                    *collection = true;
                }
            }
            _ => {}
        }
    }
    if !multistatus {
        return Err("the server's answer is not a WebDAV listing".into());
    }
    // A listing cut short ends inside a response.
    if current.is_some() || in_text {
        return Err("the server's listing is not well formed".into());
    }
    Ok(out)
}

/// Decodes XML's predefined entities and character references.
fn decode_text(text: &str) -> Result<String, String> {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        rest = &rest[amp + 1..];
        let semi = rest
            .find(';')
            .ok_or("an entity in the listing is not closed")?;
        let entity = &rest[..semi];
        rest = &rest[semi + 1..];
        let c = match entity {
            "amp" => '&',
            "lt" => '<',
            "gt" => '>',
            "quot" => '"',
            "apos" => '\'',
            _ => {
                let code = if let Some(hex) = entity.strip_prefix("#x") {
                    u32::from_str_radix(hex, 16).ok()
                } else if let Some(dec) = entity.strip_prefix('#') {
                    dec.parse().ok()
                } else {
                    None
                };
                code.and_then(char::from_u32)
                    .ok_or("an entity in the listing is unknown")?
            }
        };
        out.push(c);
    }
    out.push_str(rest);
    Ok(out)
}

/// Decodes `%XX` escapes; the result must be UTF-8.
fn percent_decode(text: &str) -> Result<String, String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = text
                .get(i + 1..i + 3)
                .ok_or("an address in the listing is not readable")?;
            out.push(
                u8::from_str_radix(hex, 16)
                    .map_err(|_| "an address in the listing is not readable")?,
            );
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).map_err(|_| "an address in the listing is not UTF-8".to_string())
}

/// The path of an address or `href`: without the scheme and host when it has them.
fn path_of(address: &str) -> &str {
    match address.split_once("://") {
        Some((_, rest)) => rest.find('/').map_or("/", |i| &rest[i..]),
        None => address,
    }
}

/// The entries of a listing of the collection whose decoded path is `collection`
/// (ending with `/`), listed as the directory `path` of the user's files: only the
/// collection's direct children are taken, whatever else the server put in its answer,
/// and only those [`shown`] lets through.
pub fn children(collection: &str, path: &str, listed: Vec<Listed>) -> Vec<Entry> {
    listed
        .into_iter()
        .filter_map(|l| {
            let href = path_of(&l.href);
            let name = href.strip_prefix(collection)?.trim_end_matches('/');
            (!name.contains('/') && shown(path, name)).then(|| Entry {
                name: name.to_string(),
                directory: l.collection,
                size: if l.collection { None } else { l.size },
            })
        })
        .collect()
}

/// The last segment of an `href` (without a trailing `/`).
fn last_segment(href: &str) -> &str {
    href.trim_end_matches('/').rsplit('/').next().unwrap_or("")
}

/// Percent-encodes a path segment (everything but RFC 3986's unreserved characters).
fn encode_segment(segment: &str) -> String {
    let mut out = String::with_capacity(segment.len());
    for byte in segment.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

pub struct WebDav {
    address: Address,
    authorization: Zeroizing<String>,
    agent: ureq::Agent,
}

impl WebDav {
    /// A connection to the collection at `url` as `user`.
    ///
    /// # Errors
    /// The address is not usable ([`Address::parse`]) or the user name is empty.
    pub fn open(
        url: &str,
        user: &str,
        password: &str,
        allow_http_loopback: bool,
    ) -> Result<WebDav, StorageError> {
        let address = Address::parse(url, allow_http_loopback).map_err(StorageError::Failed)?;
        if user.is_empty() || user.contains(':') || user.chars().any(char::is_control) {
            return Err(StorageError::Failed(
                "the user name is empty or contains a colon".into(),
            ));
        }
        let credentials = Zeroizing::new(format!("{user}:{password}"));
        let authorization = Zeroizing::new(format!(
            "Basic {}",
            base64::engine::general_purpose::STANDARD.encode(credentials.as_bytes())
        ));
        let config = ureq::config::Config::builder()
            .proxy(None)
            .max_redirects(0)
            .max_redirects_will_error(false)
            .http_status_as_error(false)
            .https_only(!address.plain)
            .allow_non_standard_methods(true)
            .user_agent(USER_AGENT)
            .timeout_connect(Some(CONNECT_WITHIN))
            .timeout_global(Some(REQUEST_WITHIN))
            .build();
        Ok(WebDav {
            address,
            authorization,
            agent: config.into(),
        })
    }

    fn dir_url(&self) -> String {
        format!("{}{}/", self.address.base, ::sync::group::DIR)
    }

    fn send(
        &self,
        method: &str,
        url: &str,
        depth: Option<&str>,
        body: &[u8],
    ) -> Result<ureq::http::Response<ureq::Body>, StorageError> {
        let mut request = ureq::http::Request::builder()
            .method(method)
            .uri(url)
            .header("authorization", self.authorization.as_str());
        if let Some(depth) = depth {
            request = request
                .header("depth", depth)
                .header("content-type", "application/xml; charset=utf-8");
        }
        let request = request.body(body.to_vec()).map_err(|_| {
            StorageError::Failed("the request to the server cannot be built".into())
        })?;
        self.agent.run(request).map_err(|e| {
            StorageError::Failed(match e {
                ureq::Error::Timeout(_) => "the server did not answer in time".to_string(),
                ureq::Error::Tls(_) | ureq::Error::Rustls(_) => {
                    "the secure connection to the server failed".to_string()
                }
                ureq::Error::Io(e) => format!("cannot reach the server: {}", e.kind()),
                ureq::Error::HostNotFound => "the server's name was not found".to_string(),
                ureq::Error::ConnectionFailed => "cannot connect to the server".to_string(),
                _ => "the request to the server failed".to_string(),
            })
        })
    }

    fn status_error(status: u16, what: &str) -> StorageError {
        match status {
            401 => {
                StorageError::Denied("the server refused the user name or app password".to_string())
            }
            403 => StorageError::Denied(format!("the server does not allow {what}")),
            404 => {
                StorageError::NotFound(format!("the server has no such folder or file ({what})"))
            }
            300..=399 => StorageError::Failed(
                "the server redirects to another address; enter the address it redirects to"
                    .to_string(),
            ),
            507 => StorageError::Failed("the storage is full".to_string()),
            _ => StorageError::Failed(format!("the server answered {status} to {what}")),
        }
    }

    fn read_body(
        response: ureq::http::Response<ureq::Body>,
        limit: usize,
    ) -> Result<Vec<u8>, StorageError> {
        let mut bytes = Vec::new();
        response
            .into_body()
            .into_with_config()
            .limit(limit as u64 + 1)
            .reader()
            .read_to_end(&mut bytes)
            .map_err(|_| StorageError::Failed("the server's answer could not be read".into()))?;
        if bytes.len() > limit {
            return Err(StorageError::Failed(format!(
                "the server's answer is larger than {limit} bytes"
            )));
        }
        Ok(bytes)
    }

    fn propfind(&self, url: &str) -> Result<Vec<Listed>, StorageError> {
        let response = self.send("PROPFIND", url, Some("1"), PROPFIND_BODY.as_bytes())?;
        let status = response.status().as_u16();
        if status != 207 {
            return Err(Self::status_error(status, "listing a folder"));
        }
        let bytes = Self::read_body(response, MAX_LISTING_BYTES)?;
        let text = String::from_utf8(bytes)
            .map_err(|_| StorageError::Failed("the server's listing is not UTF-8".into()))?;
        listing(&text).map_err(StorageError::Failed)
    }
}

impl Storage for WebDav {
    fn prepare(&self) -> Result<(), StorageError> {
        let response = self.send("MKCOL", &self.dir_url(), None, &[])?;
        match response.status().as_u16() {
            // Created, or it exists already.
            201 | 405 => Ok(()),
            409 => Err(StorageError::NotFound(
                "the server has no folder at that address".to_string(),
            )),
            status => Err(Self::status_error(status, "creating the sync folder")),
        }
    }

    fn list(&self) -> Result<Vec<String>, StorageError> {
        let listed = self.propfind(&self.dir_url())?;
        Ok(listed
            .iter()
            .filter(|l| !l.collection)
            .map(|l| last_segment(&l.href).to_string())
            .collect())
    }

    fn read(&self, name: &str) -> Result<Vec<u8>, StorageError> {
        check_name(name)?;
        let response = self.send("GET", &format!("{}{name}", self.dir_url()), None, &[])?;
        match response.status().as_u16() {
            200 => Self::read_body(response, MAX_READ_BYTES),
            status => Err(Self::status_error(status, "reading a file")),
        }
    }

    fn write(&self, name: &str, bytes: &[u8]) -> Result<(), StorageError> {
        check_name(name)?;
        let response = self.send("PUT", &format!("{}{name}", self.dir_url()), None, bytes)?;
        match response.status().as_u16() {
            200 | 201 | 204 => Ok(()),
            status => Err(Self::status_error(status, "writing a file")),
        }
    }

    fn delete(&self, name: &str) -> Result<(), StorageError> {
        check_name(name)?;
        let response = self.send("DELETE", &format!("{}{name}", self.dir_url()), None, &[])?;
        match response.status().as_u16() {
            200 | 204 | 404 => Ok(()),
            status => Err(Self::status_error(status, "deleting a file")),
        }
    }

    fn remove_if_empty(&self) -> Result<(), StorageError> {
        // DELETE on a collection removes everything in it (RFC 4918, 9.6.1), including
        // files another device may be writing at this moment, so the empty folder is
        // left in place.
        Ok(())
    }
}

impl Browse for WebDav {
    fn browse(&self, path: &str) -> Result<Vec<Entry>, StorageError> {
        let segments = check_user_path(path)?;
        let mut url = self.address.base.clone();
        // What the server's `href`s start with, decoded as the listing decodes them.
        let mut collection =
            percent_decode(path_of(&self.address.base)).map_err(StorageError::Failed)?;
        for segment in &segments {
            url.push_str(&encode_segment(segment));
            url.push('/');
            collection.push_str(segment);
            collection.push('/');
        }
        Ok(children(&collection, path, self.propfind(&url)?))
    }

    fn fetch(&self, path: &str, limit: u64, out: &mut dyn Write) -> Result<u64, StorageError> {
        let segments = check_user_path(path)?;
        let Some(name) = segments.last().copied() else {
            return Err(StorageError::Failed("no file was named".into()));
        };
        let encoded: Vec<String> = segments.iter().map(|s| encode_segment(s)).collect();
        let url = format!("{}{}", self.address.base, encoded.join("/"));
        let response = self.send("GET", &url, None, &[])?;
        match response.status().as_u16() {
            200 => {
                let mut reader = response
                    .into_body()
                    .into_with_config()
                    .limit(limit.saturating_add(1))
                    .reader();
                copy_limited(&mut reader, limit, out, name)
            }
            status => Err(Self::status_error(status, "reading a file")),
        }
    }
}

#[cfg(test)]
mod tests;
