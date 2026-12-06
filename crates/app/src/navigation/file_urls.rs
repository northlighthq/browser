//! Local paths of `file://` URIs that come from other programs, such as the desktop
//! portal's answer to a file chooser (`system::portal`) or a link another program
//! hands the browser (`security::relaunch`). A wrong decoding would name another file
//! than the one meant, so the rules are strict.

/// The local path a `file://` URI names, or why it is refused.
///
/// Only `file://` with an empty host or `localhost`, an absolute path, no query or
/// fragment, and well-formed percent escapes are accepted. The decoded path must not
/// contain NUL, an encoded `/`, or `.` and `..` segments, and must be UTF-8: CEF takes
/// paths as text, and a lossy conversion would name another file. Messages never
/// quote the URI, which names the user's files.
pub fn path_of(uri: &str) -> Result<String, String> {
    let rest = uri
        .strip_prefix("file://")
        .ok_or("a URI that is not a file:// URI")?;
    let slash = rest.find('/').ok_or("a file:// URI without a path")?;
    let (host, path) = rest.split_at(slash);
    if !(host.is_empty() || host == "localhost") {
        return Err("a file:// URI of another host".to_string());
    }
    if path.contains(['?', '#']) || path.chars().any(char::is_control) {
        return Err("a file:// URI with a query, fragment or control character".to_string());
    }
    let bytes = percent_decoded(path)?;
    if bytes.contains(&0) {
        return Err("a file:// URI with a NUL character".to_string());
    }
    let text = String::from_utf8(bytes).map_err(|_| {
        "a file:// URI whose path is not valid UTF-8, which the browser cannot pass to a page"
            .to_string()
    })?;
    if text
        .split('/')
        .any(|segment| segment == "." || segment == "..")
    {
        return Err("a file:// URI with . or .. segments".to_string());
    }
    Ok(text)
}

/// The bytes `text` percent-encodes. A `%` must be followed by two hex digits, and an
/// encoded `/` (which no file name holds) is refused.
fn percent_decoded(text: &str) -> Result<Vec<u8>, String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while let Some(&b) = bytes.get(i) {
        if b != b'%' {
            out.push(b);
            i += 1;
            continue;
        }
        let hex = |at: usize| {
            bytes
                .get(at)
                .and_then(|h| char::from(*h).to_digit(16))
                .ok_or("a file:// URI with a malformed percent escape")
        };
        // Two hex digits make at most 0xff.
        let value = u8::try_from(hex(i + 1)? * 16 + hex(i + 2)?)
            .map_err(|_| "a file:// URI with a malformed percent escape")?;
        if value == b'/' {
            return Err("a file:// URI with an encoded /".to_string());
        }
        out.push(value);
        i += 3;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_uris_become_decoded_paths() {
        assert_eq!(
            path_of("file:///home/u/a.txt").as_deref(),
            Ok("/home/u/a.txt")
        );
        assert_eq!(
            path_of("file:///home/u/picked%20file%20%C3%BC.txt").as_deref(),
            Ok("/home/u/picked file ü.txt")
        );
        assert_eq!(path_of("file://localhost/tmp/x").as_deref(), Ok("/tmp/x"));
        // Lower- and upper-case hex digits; an escaped % stays a %.
        assert_eq!(path_of("file:///tmp/%2a%2A%25").as_deref(), Ok("/tmp/**%"));
        assert_eq!(path_of("file:///").as_deref(), Ok("/"));
    }

    #[test]
    fn other_schemes_and_hosts_are_refused() {
        for uri in [
            "http://example.org/a.txt",
            "https:///a.txt",
            "FILE:///etc/passwd",
            "file:/etc/passwd",
            "file:etc/passwd",
            "file://",
            "file://example.org/etc/passwd",
            "file://localhost.example.org/etc/passwd",
            "file://user@localhost/etc/passwd",
            "document:///etc/passwd",
            "/etc/passwd",
            "etc/passwd",
            "",
        ] {
            assert!(path_of(uri).is_err(), "{uri:?}");
        }
    }

    #[test]
    fn traversal_and_hidden_structure_are_refused() {
        for uri in [
            "file:///home/u/../../etc/passwd",
            "file:///home/u/..",
            "file:///home/./u",
            "file:///home/u/%2E%2E/x",
            "file:///home/u/%2e%2e%2fetc",
            "file:///home/u/a%2Fb",
            "file:///home/u/a%2fb",
            "file:///tmp/a?b",
            "file:///tmp/a#b",
            "file:///tmp/a\nb",
            "file:///tmp/a\u{7f}b",
        ] {
            assert!(path_of(uri).is_err(), "{uri:?}");
        }
        // Dots inside a name are a name.
        assert_eq!(
            path_of("file:///tmp/..a/b..").as_deref(),
            Ok("/tmp/..a/b..")
        );
    }

    #[test]
    fn nul_and_malformed_escapes_are_refused() {
        for uri in [
            "file:///tmp/a%00b",
            "file:///tmp/a%",
            "file:///tmp/a%4",
            "file:///tmp/a%zz",
            "file:///tmp/a%+1",
            "file:///tmp/a%-1",
            "file:///tmp/a% 1",
            "file:///tmp/%%41",
        ] {
            assert!(path_of(uri).is_err(), "{uri:?}");
        }
    }

    #[test]
    fn paths_that_are_not_utf8_are_refused() {
        for uri in [
            "file:///tmp/%FF",
            "file:///tmp/%C3",
            "file:///tmp/%C3%28",
            "file:///tmp/%ED%A0%80",
        ] {
            let refused = path_of(uri);
            assert!(
                refused.as_ref().is_err_and(|e| e.contains("UTF-8")),
                "{uri:?}: {refused:?}"
            );
        }
    }
}
