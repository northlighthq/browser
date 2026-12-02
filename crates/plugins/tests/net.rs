//! The plugin network client against a local HTTPS server: grants checked on every
//! hop, private addresses refused before connecting, no cookies either way.
//!
//! The server's certificate (`fixtures/tls`) names `api.example.test`,
//! `other.example.test` and `redirect.example.test` and is signed by a test authority
//! whose key was discarded; the client trusts only that authority (`test-support`).
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "a failing test should stop at the failing line"
)]

use ipc::request::{CallResult, ErrorCode, HeaderName, HeaderValue, Method, Response};
use plugins::broker::Grants;
use plugins::net::{Client, Fetch, Fetched, Resolve};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, TcpListener};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

const CA: &[u8] = include_bytes!("fixtures/tls/ca.der");
const CERT: &[u8] = include_bytes!("fixtures/tls/server.der");
const KEY: &[u8] = include_bytes!("fixtures/tls/server.key.der");

/// A server answering every connection by the request's path; it records the requests
/// it read (head only).
struct Server {
    port: u16,
    seen: Arc<Mutex<Vec<String>>>,
}

fn answer(path: &str) -> String {
    let (status, extra, body) = match path {
        "/ok" => (
            "200 OK",
            "set-cookie: session=1\r\nx-kind: ok\r\n",
            "{\"ok\":true}",
        ),
        "/to-other" => (
            "302 Found",
            "location: https://other.example.test/ok\r\n",
            "",
        ),
        "/to-api" => ("302 Found", "location: https://api.example.test/ok\r\n", ""),
        "/to-private" => (
            "302 Found",
            "location: https://private.example.test/ok\r\n",
            "",
        ),
        "/to-http" => ("302 Found", "location: http://api.example.test/ok\r\n", ""),
        "/big" => return big(),
        _ => ("404 Not Found", "", ""),
    };
    format!(
        "HTTP/1.1 {status}\r\n{extra}content-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    )
}

/// A body over the 4 MiB limit.
fn big() -> String {
    let body = "x".repeat(4 * 1024 * 1024 + 1);
    format!(
        "HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    )
}

impl Server {
    fn start() -> Server {
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let config = rustls::ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(
                vec![CertificateDer::from(CERT.to_vec())],
                PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(KEY.to_vec())),
            )
            .unwrap();
        let config = Arc::new(config);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = seen.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let Ok(connection) = rustls::ServerConnection::new(config.clone()) else {
                    continue;
                };
                let mut tls = rustls::StreamOwned::new(connection, &mut stream);
                let mut head = Vec::new();
                let mut byte = [0u8; 1];
                while !head.ends_with(b"\r\n\r\n") {
                    match tls.read(&mut byte) {
                        Ok(1) => head.push(byte[0]),
                        _ => break,
                    }
                }
                let head = String::from_utf8_lossy(&head).to_string();
                let path = head.split(' ').nth(1).unwrap_or("").to_string();
                log.lock().unwrap().push(head);
                let _ = tls.write_all(answer(&path).as_bytes());
                let _ = tls.flush();
                tls.conn.send_close_notify();
                let _ = tls.flush();
            }
        });
        Server { port, seen }
    }

    fn client(&self) -> Client {
        let resolve: Resolve = Arc::new(|host: &str| match host {
            "api.example.test" | "other.example.test" | "redirect.example.test" => {
                Ok(vec![IpAddr::V4(Ipv4Addr::LOCALHOST)])
            }
            // A name that resolves into the local network: refused before connecting.
            "private.example.test" => Ok(vec![IpAddr::V4(Ipv4Addr::new(10, 0, 0, 1))]),
            _ => Err(std::io::Error::other("unknown test host")),
        });
        Client::for_tests(resolve, CA, self.port)
    }
}

fn grants(hosts: &[&str]) -> Grants {
    Grants {
        capabilities: Default::default(),
        net_hosts: hosts.iter().map(|h| h.to_string()).collect(),
    }
}

fn get(url: &str) -> Fetch {
    Fetch {
        url: url.to_string(),
        method: Method::Get,
        headers: vec![(
            HeaderName::new("accept").unwrap(),
            HeaderValue::new("application/json").unwrap(),
        )],
        body: None,
    }
}

fn fetch(server: &Server, url: &str, hosts: &[&str]) -> Fetched {
    server
        .client()
        .fetch(&get(url), &grants(hosts), &AtomicBool::new(false))
}

fn refused(fetched: &Fetched) -> Option<ErrorCode> {
    match &fetched.result {
        CallResult::Err(e) => Some(e.code),
        CallResult::Ok(_) => None,
    }
}

#[test]
fn a_granted_host_answers_without_cookies_either_way() {
    let server = Server::start();
    let fetched = fetch(
        &server,
        "https://api.example.test/ok",
        &["api.example.test"],
    );
    let CallResult::Ok(Response::NetResponse { status, headers }) = &fetched.result else {
        panic!("{:?}", fetched.result);
    };
    assert_eq!(*status, 200);
    let names: Vec<&str> = headers.iter().map(|(n, _)| n.as_str()).collect();
    assert!(names.contains(&"x-kind"), "{names:?}");
    assert!(!names.contains(&"set-cookie"), "{names:?}");
    assert_eq!(fetched.body.as_deref(), Some(&b"{\"ok\":true}"[..]));
    assert_eq!(fetched.hosts, ["api.example.test"]);
    // A second fetch sends no cookie back, and nothing names the browser.
    fetch(
        &server,
        "https://api.example.test/ok",
        &["api.example.test"],
    );
    let seen = server.seen.lock().unwrap();
    assert_eq!(seen.len(), 2);
    for head in seen.iter() {
        let lower = head.to_ascii_lowercase();
        assert!(!lower.contains("\r\ncookie:"), "{head}");
        assert!(lower.contains("\r\nuser-agent: plugin-fetch\r\n"), "{head}");
        assert!(lower.contains("\r\naccept: application/json\r\n"), "{head}");
    }
}

#[test]
fn a_host_not_granted_is_refused_before_any_connection() {
    let server = Server::start();
    let fetched = fetch(
        &server,
        "https://other.example.test/ok",
        &["api.example.test"],
    );
    assert_eq!(refused(&fetched), Some(ErrorCode::Denied));
    assert!(server.seen.lock().unwrap().is_empty());
}

#[test]
fn every_redirect_is_checked_against_the_grants() {
    let server = Server::start();
    // To a host the plugin was granted: followed.
    let fetched = fetch(
        &server,
        "https://redirect.example.test/to-api",
        &["redirect.example.test", "api.example.test"],
    );
    assert!(
        matches!(
            fetched.result,
            CallResult::Ok(Response::NetResponse { status: 200, .. })
        ),
        "{:?}",
        fetched.result
    );
    // To a host it was not: refused, and never reached.
    let before = server.seen.lock().unwrap().len();
    let fetched = fetch(
        &server,
        "https://redirect.example.test/to-other",
        &["redirect.example.test", "api.example.test"],
    );
    assert_eq!(refused(&fetched), Some(ErrorCode::Denied));
    assert_eq!(
        server.seen.lock().unwrap().len(),
        before + 1,
        "only the redirect"
    );
    // To plain HTTP: refused.
    let fetched = fetch(
        &server,
        "https://redirect.example.test/to-http",
        &["redirect.example.test", "api.example.test"],
    );
    assert_eq!(refused(&fetched), Some(ErrorCode::Denied));
}

#[test]
fn a_granted_host_that_resolves_to_a_private_address_is_refused() {
    let server = Server::start();
    let fetched = fetch(
        &server,
        "https://private.example.test/ok",
        &["private.example.test"],
    );
    assert_eq!(refused(&fetched), Some(ErrorCode::Denied));
    // Also when a redirect leads there.
    let fetched = fetch(
        &server,
        "https://redirect.example.test/to-private",
        &["redirect.example.test", "private.example.test"],
    );
    assert_eq!(refused(&fetched), Some(ErrorCode::Denied));
}

#[test]
fn a_body_over_the_limit_is_refused_with_413() {
    let server = Server::start();
    let fetched = fetch(
        &server,
        "https://api.example.test/big",
        &["api.example.test"],
    );
    assert_eq!(refused(&fetched), Some(ErrorCode::TooLarge));
    assert!(fetched.body.is_none());
}

#[test]
fn a_certificate_not_signed_by_a_trusted_authority_fails_the_fetch() {
    let server = Server::start();
    // Trusting only the server's own certificate: its signer is unknown.
    let resolve: Resolve = Arc::new(|_: &str| Ok(vec![IpAddr::V4(Ipv4Addr::LOCALHOST)]));
    let untrusting = Client::for_tests(resolve, CERT, server.port);
    let fetched = untrusting.fetch(
        &get("https://api.example.test/ok"),
        &grants(&["api.example.test"]),
        &AtomicBool::new(false),
    );
    assert!(refused(&fetched).is_some(), "{:?}", fetched.result);
}
