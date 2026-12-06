use super::*;
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

#[test]
fn only_https_addresses_are_accepted_except_test_loopback() {
    let ok = Address::parse("https://cloud.example/remote.php/dav/files/me", false).unwrap();
    assert_eq!(ok.base, "https://cloud.example/remote.php/dav/files/me/");
    assert!(!ok.plain);
    assert!(Address::parse("https://cloud.example:8443/dav/", false).is_ok());
    assert!(Address::parse("https://[2001:db8::1]:8443/dav/", false).is_ok());
    assert!(Address::parse("  https://cloud.example/dav  ", false).is_ok());
    for bad in [
        "http://cloud.example/dav",
        "ftp://cloud.example/dav",
        "cloud.example/dav",
        "https://me:pw@cloud.example/dav",
        "https://cloud.example/dav?x=1",
        "https://cloud.example/dav#x",
        "https://cloud.example/../etc",
        "https://cloud.example:port/dav",
        "https://cloud.example:/dav",
        "https:///dav",
        "https://cloud.example/da v",
        "https://cloud.example/\u{7}",
        // Loopback over http without the test switch.
        "http://127.0.0.1:8080/dav",
        "http://localhost/dav",
    ] {
        assert!(Address::parse(bad, false).is_err(), "{bad:?}");
    }
    // The test switch allows plain http to loopback addresses only.
    assert!(
        Address::parse("http://127.0.0.1:8080/dav", true)
            .unwrap()
            .plain
    );
    assert!(Address::parse("http://localhost/dav", true).is_ok());
    assert!(Address::parse("http://[::1]:9/dav", true).is_ok());
    assert!(Address::parse("http://cloud.example/dav", true).is_err());
    assert!(Address::parse("http://127.0.0.2/dav", true).is_err());
}

const NEXTCLOUD: &str = r#"<?xml version="1.0"?>
<d:multistatus xmlns:d="DAV:" xmlns:s="http://sabredav.org/ns" xmlns:oc="http://owncloud.org/ns">
 <d:response>
  <d:href>/remote.php/dav/files/me/northlight-sync/</d:href>
  <d:propstat><d:prop><d:resourcetype><d:collection/></d:resourcetype></d:prop>
   <d:status>HTTP/1.1 200 OK</d:status></d:propstat>
 </d:response>
 <d:response>
  <d:href>/remote.php/dav/files/me/northlight-sync/keyring</d:href>
  <d:propstat><d:prop><d:resourcetype/><d:getcontentlength>412</d:getcontentlength></d:prop>
   <d:status>HTTP/1.1 200 OK</d:status></d:propstat>
 </d:response>
 <d:response>
  <d:href>/remote.php/dav/files/me/northlight-sync/My%20file%26.txt</d:href>
  <d:propstat><d:prop><d:resourcetype/></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat>
 </d:response>
</d:multistatus>"#;

#[test]
fn a_nextcloud_listing_is_read() {
    let listed = listing(NEXTCLOUD).unwrap();
    assert_eq!(listed.len(), 3);
    assert!(listed[0].collection);
    assert_eq!(
        listed[1].href,
        "/remote.php/dav/files/me/northlight-sync/keyring"
    );
    assert_eq!(listed[1].size, Some(412));
    assert!(!listed[1].collection);
    assert_eq!(last_segment(&listed[2].href), "My file&.txt");
}

#[test]
fn listings_with_other_prefixes_entities_and_absolute_addresses_are_read() {
    let xml = r#"<multistatus xmlns="DAV:"><response><href>https://h.example/a/b&amp;c</href>
<propstat><prop><resourcetype/></prop></propstat></response>
<D:response xmlns:D="DAV:"><D:href>/a/&#x64;ir/</D:href><D:propstat><D:prop>
<D:resourcetype><D:collection></D:collection></D:resourcetype></D:prop></D:propstat></D:response>
</multistatus>"#;
    let listed = listing(xml).unwrap();
    assert_eq!(last_segment(&listed[0].href), "b&c");
    assert!(listed[1].collection);
    assert_eq!(last_segment(&listed[1].href), "dir");
}

#[test]
fn hostile_listings_are_refused() {
    for bad in [
        "",
        "not xml",
        "<html><body>login</body></html>",
        "<d:multistatus xmlns:d=\"DAV:\"><d:response></d:response></d:multistatus>",
        "<d:multistatus xmlns:d=\"DAV:\"><d:response><d:href>/a",
        "<d:multistatus xmlns:d=\"DAV:\"></d:response></d:multistatus>",
        "<d:multistatus><d:response><d:href>/a&bogus;</d:href></d:response></d:multistatus>",
        "<d:multistatus><d:response><d:href>/a%zz</d:href></d:response></d:multistatus>",
        "<d:multistatus><d:response><d:href>/a%ff</d:href></d:response></d:multistatus>",
        "<d:multistatus><d:response><d:href>/a&#xd800;</d:href></d:response></d:multistatus>",
    ] {
        assert!(listing(bad).is_err(), "{bad:?}");
    }
    let huge = format!(
        "<d:multistatus>{}</d:multistatus>",
        " ".repeat(MAX_LISTING_BYTES)
    );
    assert!(listing(&huge).is_err());
}

#[test]
fn path_segments_are_percent_encoded() {
    assert_eq!(encode_segment("a b/c%"), "a%20b%2Fc%25");
    assert_eq!(encode_segment("Ünï"), "%C3%9Cn%C3%AF");
}

/// A request the fake server saw.
#[derive(Debug, Clone)]
struct Seen {
    method: String,
    path: String,
    authorization: Option<String>,
    cookie: bool,
}

/// A minimal WebDAV server on a loopback port: files in memory under one collection,
/// as Nextcloud answers. Returns its address and what it saw.
fn serve() -> (String, Arc<Mutex<Vec<Seen>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    std::thread::spawn(move || {
        let files: Arc<Mutex<BTreeMap<String, Vec<u8>>>> = Arc::default();
        let made = Arc::new(Mutex::new(false));
        for stream in listener.incoming() {
            let Ok(stream) = stream else { return };
            let (files, made, log) = (files.clone(), made.clone(), log.clone());
            std::thread::spawn(move || {
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut out = stream;
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 {
                        return;
                    }
                    let mut parts = line.split_whitespace();
                    let method = parts.next().unwrap_or("").to_string();
                    let path = parts.next().unwrap_or("").to_string();
                    let mut length = 0usize;
                    let mut authorization = None;
                    let mut cookie = false;
                    loop {
                        let mut header = String::new();
                        reader.read_line(&mut header).unwrap();
                        let header = header.trim_end();
                        if header.is_empty() {
                            break;
                        }
                        let (name, value) = header.split_once(':').unwrap();
                        match name.to_ascii_lowercase().as_str() {
                            "content-length" => length = value.trim().parse().unwrap(),
                            "authorization" => authorization = Some(value.trim().to_string()),
                            "cookie" => cookie = true,
                            _ => {}
                        }
                    }
                    let mut body = vec![0u8; length];
                    std::io::Read::read_exact(&mut reader, &mut body).unwrap();
                    log.lock().unwrap().push(Seen {
                        method: method.clone(),
                        path: path.clone(),
                        authorization: authorization.clone(),
                        cookie,
                    });
                    let ok_auth = authorization.as_deref() == Some("Basic bWU6YXBwIHBhc3N3b3Jk"); // me:app password
                    let dir = "/dav/northlight-sync/";
                    let (status, reply): (u16, Vec<u8>) = if !ok_auth {
                        (401, Vec::new())
                    } else if path == "/dav/redirect/northlight-sync/" {
                        (301, Vec::new())
                    } else if method == "MKCOL" && path == dir {
                        let mut made = made.lock().unwrap();
                        let status = if *made { 405 } else { 201 };
                        *made = true;
                        (status, Vec::new())
                    } else if method == "PROPFIND" && path == dir {
                        let mut xml = format!(
                            "<d:multistatus xmlns:d=\"DAV:\"><d:response><d:href>{dir}</d:href>\
                             <d:propstat><d:prop><d:resourcetype><d:collection/></d:resourcetype>\
                             </d:prop></d:propstat></d:response>"
                        );
                        for name in files.lock().unwrap().keys() {
                            xml.push_str(&format!(
                                "<d:response><d:href>{dir}{name}</d:href><d:propstat><d:prop>\
                                 <d:resourcetype/></d:prop></d:propstat></d:response>"
                            ));
                        }
                        xml.push_str("</d:multistatus>");
                        (207, xml.into_bytes())
                    } else if let Some(name) = path.strip_prefix(dir) {
                        let mut files = files.lock().unwrap();
                        match method.as_str() {
                            "PUT" => {
                                files.insert(name.to_string(), body);
                                (201, Vec::new())
                            }
                            "GET" => match files.get(name) {
                                Some(bytes) => (200, bytes.clone()),
                                None => (404, Vec::new()),
                            },
                            "DELETE" => match files.remove(name) {
                                Some(_) => (204, Vec::new()),
                                None => (404, Vec::new()),
                            },
                            _ => (405, Vec::new()),
                        }
                    } else {
                        (404, Vec::new())
                    };
                    let head = format!(
                        "HTTP/1.1 {status} X\r\ncontent-length: {}\r\nset-cookie: session=1\r\n\
                         location: http://127.0.0.1:1/elsewhere/\r\n\r\n",
                        reply.len()
                    );
                    if out.write_all(head.as_bytes()).is_err() || out.write_all(&reply).is_err() {
                        return;
                    }
                }
            });
        }
    });
    (format!("http://127.0.0.1:{port}/dav"), seen)
}

fn file(n: u8) -> String {
    format!("{}.nls", ::sync::id::hex(&[n; 16]))
}

#[test]
fn files_go_through_a_webdav_server_with_basic_auth_and_no_cookies() {
    let (url, seen) = serve();
    let dav = WebDav::open(&url, "me", "app password", true).unwrap();
    dav.prepare().unwrap();
    dav.prepare().unwrap();
    assert!(dav.list().unwrap().is_empty());
    dav.write(&file(1), b"one").unwrap();
    dav.write("keyring", b"k").unwrap();
    let mut names = dav.list().unwrap();
    names.sort();
    let mut expected = vec![file(1), "keyring".to_string()];
    expected.sort();
    assert_eq!(names, expected);
    assert_eq!(dav.read(&file(1)).unwrap(), b"one");
    dav.delete(&file(1)).unwrap();
    dav.delete(&file(1)).unwrap();
    assert!(matches!(dav.read(&file(1)), Err(StorageError::NotFound(_))));
    assert!(dav.write("../escape", b"x").is_err());
    let seen = seen.lock().unwrap();
    assert!(seen.iter().all(|s| s.authorization.is_some()));
    // The server set a cookie on every answer; none was ever sent back.
    assert!(seen.iter().all(|s| !s.cookie));
    assert!(
        seen.iter()
            .all(|s| s.path.starts_with("/dav/northlight-sync/"))
    );
    // Only files are ever deleted, never a collection.
    assert!(
        seen.iter()
            .filter(|s| s.method == "DELETE")
            .all(|s| s.path.ends_with(".nls"))
    );
}

#[test]
fn a_wrong_password_and_a_redirect_are_errors_that_say_so() {
    let (url, seen) = serve();
    let wrong = WebDav::open(&url, "me", "wrong", true).unwrap();
    assert!(matches!(wrong.list(), Err(StorageError::Denied(_))));
    let redirected = WebDav::open(&format!("{url}/redirect"), "me", "app password", true).unwrap();
    let err = redirected.list().unwrap_err();
    assert!(err.to_string().contains("redirects"), "{err}");
    // The redirect was not followed.
    assert!(
        seen.lock()
            .unwrap()
            .iter()
            .all(|s| !s.path.contains("elsewhere"))
    );
}

#[test]
fn plain_http_is_refused_without_the_test_switch() {
    let (url, _) = serve();
    assert!(WebDav::open(&url, "me", "app password", false).is_err());
    assert!(WebDav::open("https://cloud.example/dav", "", "pw", false).is_err());
    assert!(WebDav::open("https://cloud.example/dav", "a:b", "pw", false).is_err());
}

fn listed(href: &str, collection: bool, size: Option<u64>) -> Listed {
    Listed {
        href: href.into(),
        collection,
        size,
    }
}

#[test]
fn a_browsed_listing_keeps_only_the_collections_own_children() {
    let entries = children(
        "/remote.php/dav/files/me/",
        "",
        vec![
            // The collection itself.
            listed("/remote.php/dav/files/me/", true, None),
            listed("/remote.php/dav/files/me/Documents/", true, None),
            listed(
                "https://cloud.example/remote.php/dav/files/me/a b é.txt",
                false,
                Some(3),
            ),
            // The browser's own folder, in any case.
            listed("/remote.php/dav/files/me/northlight-sync/", true, None),
            listed("/remote.php/dav/files/me/Northlight-Sync/", true, None),
            // Not children of the collection: deeper, elsewhere, or climbing out.
            listed(
                "/remote.php/dav/files/me/Documents/deep.txt",
                false,
                Some(1),
            ),
            listed("/remote.php/dav/files/other/secret.txt", false, Some(1)),
            listed("/remote.php/dav/files/me/../other/x", false, Some(1)),
            listed("/remote.php/dav/files/me/..", false, Some(1)),
            listed("/remote.php/dav/files/me/a\\b", false, Some(1)),
            listed("/remote.php/dav/files/me/a\u{1}b", false, Some(1)),
            listed("/remote.php/dav/files/meX/y", false, Some(1)),
        ],
    );
    assert_eq!(
        entries,
        vec![
            Entry {
                name: "Documents".into(),
                directory: true,
                size: None
            },
            Entry {
                name: "a b é.txt".into(),
                directory: false,
                size: Some(3)
            },
        ]
    );
    // Below the root, a folder named like the sync folder is the user's own.
    let below = children(
        "/dav/x/",
        "x",
        vec![listed("/dav/x/northlight-sync/", true, None)],
    );
    assert_eq!(below.len(), 1);
}

#[test]
fn hrefs_with_escapes_are_decoded_once_and_encoded_once() {
    let xml = r#"<d:multistatus xmlns:d="DAV:"><d:response><d:href>/dav/</d:href></d:response>
<d:response><d:href>/dav/a%20b%20%C3%A9.txt</d:href><d:propstat><d:prop><d:getcontentlength>3</d:getcontentlength></d:prop></d:propstat></d:response></d:multistatus>"#;
    let entries = children("/dav/", "", listing(xml).unwrap());
    assert_eq!(entries[0].name, "a b é.txt");
    assert_eq!(encode_segment(&entries[0].name), "a%20b%20%C3%A9.txt");
}
