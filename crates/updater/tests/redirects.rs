//! The updater's real HTTP client against a local server: the manifest is never taken
//! from a redirect, release files follow a bounded number of them.
//!
//! The server speaks plain HTTP on a loopback address, so the client runs as for a
//! test source (`https_only` off); the HTTPS rules themselves are the pure
//! `net::redirect_target`'s, tested in `src/net.rs`.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "a failing test should stop at the failing line"
)]

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use updater::net::{Http, MAX_FILE_REDIRECTS, Net};

/// A server answering each path in `routes` with a redirect to another path on it or
/// with a body, and 404 otherwise; it records every path asked for.
struct Server {
    base: String,
    asked: Arc<Mutex<Vec<String>>>,
}

enum Answer {
    RedirectTo(String),
    Body(&'static [u8]),
}

fn serve(routes: BTreeMap<String, Answer>) -> Server {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let asked = Arc::new(Mutex::new(Vec::new()));
    let seen = asked.clone();
    let origin = base.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let path = line.split(' ').nth(1).unwrap_or_default().to_string();
            loop {
                let mut header = String::new();
                if reader.read_line(&mut header).unwrap() == 0 || header == "\r\n" {
                    break;
                }
            }
            seen.lock().unwrap().push(path.clone());
            let reply = match routes.get(&path) {
                Some(Answer::RedirectTo(to)) => format!(
                    "HTTP/1.1 302 Found\r\nLocation: {origin}{to}\r\nContent-Length: 0\r\n\
                     Connection: close\r\n\r\n"
                )
                .into_bytes(),
                Some(Answer::Body(body)) => {
                    let mut reply = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    )
                    .into_bytes();
                    reply.extend_from_slice(body);
                    reply
                }
                None => b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    .to_vec(),
            };
            let _ = stream.write_all(&reply);
        }
    });
    Server { base, asked }
}

impl Server {
    fn url(&self, path: &str) -> String {
        format!("{}{path}", self.base)
    }

    fn asked(&self) -> Vec<String> {
        self.asked.lock().unwrap().clone()
    }
}

/// `/r0` redirecting to `/r1` and so on up to `/r<count>`, which has the body.
fn chain(count: usize) -> BTreeMap<String, Answer> {
    let mut routes = BTreeMap::new();
    for i in 0..count {
        routes.insert(format!("/r{i}"), Answer::RedirectTo(format!("/r{}", i + 1)));
    }
    routes.insert(format!("/r{count}"), Answer::Body(b"release file"));
    routes
}

#[test]
fn the_manifest_and_its_signature_are_never_taken_from_a_redirect() {
    let server = serve(BTreeMap::from([
        (
            "/manifest.json".to_string(),
            Answer::RedirectTo("/elsewhere.json".into()),
        ),
        ("/elsewhere.json".to_string(), Answer::Body(b"{}")),
    ]));
    let err = Http::new(false)
        .get(&server.url("/manifest.json"), 1024)
        .unwrap_err();
    assert!(err.contains("redirects"), "{err}");
    assert_eq!(server.asked(), ["/manifest.json"]);
}

#[test]
fn a_release_file_follows_redirects_up_to_the_cap() {
    let server = serve(chain(MAX_FILE_REDIRECTS));
    let mut out = Vec::new();
    let len = Http::new(false)
        .get_to(&server.url("/r0"), 1024, &mut out)
        .unwrap();
    assert_eq!(len, 12);
    assert_eq!(out, b"release file");
    assert_eq!(server.asked().len(), MAX_FILE_REDIRECTS + 1);
}

#[test]
fn a_release_file_with_more_redirects_is_refused_before_the_last_is_followed() {
    let server = serve(chain(MAX_FILE_REDIRECTS + 1));
    let mut out = Vec::new();
    let err = Http::new(false)
        .get_to(&server.url("/r0"), 1024, &mut out)
        .unwrap_err();
    assert!(err.contains("redirects more than"), "{err}");
    assert!(out.is_empty());
    assert_eq!(server.asked().len(), MAX_FILE_REDIRECTS + 1);
}

#[test]
fn a_release_file_is_bounded_after_a_redirect_too() {
    let server = serve(chain(1));
    let mut out = Vec::new();
    let err = Http::new(false)
        .get_to(&server.url("/r0"), 4, &mut out)
        .unwrap_err();
    assert!(err.contains("cannot download"), "{err}");
    assert!(out.len() <= 4);
}
