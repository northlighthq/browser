//! What the lock card says about a page's connection and certificate.
//!
//! CEF reports the connection of a page's navigation entry (`SslStatus`) and its
//! certificate (`X509Certificate`): names, validity, the DER encoding and the chain.
//! It has no accessor for the subject alternative names, so they are read here from
//! the DER encoding. The certificate is chosen by whoever runs the server, so every
//! byte is untrusted: the reader is bounded, never indexes out of range, and shows
//! names only as plain, cut-down text. Everything here is pure, so it is tested
//! without CEF.

// This module reads hostile input, and a panic ends the whole process (the release
// profile aborts on panic): indexing and slicing that can panic are refused here.
#![deny(clippy::indexing_slicing, clippy::string_slice)]

use std::fmt::Write as _;
use std::net::{Ipv4Addr, Ipv6Addr};

/// Most subject alternative names listed; the rest are counted.
pub const MAX_NAMES: usize = 50;
/// Longest name or certificate field shown, in characters; DNS names are at most 253.
pub const MAX_TEXT: usize = 256;
/// Most DER elements read from one certificate; a real one has a few hundred.
const MAX_ELEMENTS: usize = 4096;

/// Seconds between 1601-01-01 (CEF's `cef_basetime_t` epoch, as Windows' FILETIME) and
/// 1970-01-01.
const BASETIME_UNIX_OFFSET: i64 = 11_644_473_600;

/// `cef_cert_status_t` bits that are errors (Chromium's `CERT_STATUS_ALL_ERRORS`, in
/// `net/cert/cert_status_flags.h`); the others (EV, revocation checking enabled,
/// SHA-1 present, CT compliance) describe the certificate without failing it.
const ALL_ERRORS: u32 = 0xFF00_FFFF;
/// Errors Chromium treats as minor (`IsCertStatusMinorError`): the page still loads as
/// secure.
const MINOR_ERRORS: u32 = 16 | 32;

/// Words for the certificate status bits of `cef_cert_status_t`.
const STATUS_WORDS: &[(u32, &str)] = &[
    (1, "The certificate is not for this site's name"),
    (2, "The certificate has expired or is not valid yet"),
    (4, "The certificate is not issued by a trusted authority"),
    (16, "The certificate has no revocation information"),
    (32, "Revocation of the certificate could not be checked"),
    (64, "The certificate has been revoked"),
    (128, "The certificate is invalid"),
    (256, "The certificate is signed with a weak algorithm"),
    (1024, "The certificate is for a name that is not unique"),
    (2048, "The certificate's key is too weak"),
    (
        8192,
        "The certificate does not match the keys pinned for this site",
    ),
    (
        16384,
        "The certificate breaks its issuer's name constraints",
    ),
    (32768, "The certificate is valid for too long"),
];

/// One problem with a certificate, as the card lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    pub text: String,
    /// Chromium still treats the connection as secure.
    pub minor: bool,
}

/// The problems `cert_status` reports, in bit order. Unknown error bits are reported
/// with their value, never dropped.
pub fn status_problems(cert_status: u32) -> Vec<Problem> {
    let errors = cert_status & ALL_ERRORS;
    let mut problems: Vec<Problem> = STATUS_WORDS
        .iter()
        .filter(|(bit, _)| errors & bit != 0)
        .map(|&(bit, text)| Problem {
            text: text.to_string(),
            minor: bit & MINOR_ERRORS != 0,
        })
        .collect();
    let known = STATUS_WORDS.iter().fold(0, |acc, (bit, _)| acc | bit);
    let unknown = errors & !known;
    if unknown != 0 {
        problems.push(Problem {
            text: format!("Unknown certificate problem ({unknown:#x})"),
            minor: false,
        });
    }
    problems
}

/// Whether `cert_status` holds an error that is not minor: the certificate failed.
pub fn has_major_error(cert_status: u32) -> bool {
    cert_status & ALL_ERRORS & !MINOR_ERRORS != 0
}

/// The protocol of `cef_ssl_version_t`, or `None` when CEF does not know it.
pub fn protocol_name(version: u32) -> Option<&'static str> {
    Some(match version {
        1 => "SSL 2",
        2 => "SSL 3",
        3 => "TLS 1.0",
        4 => "TLS 1.1",
        5 => "TLS 1.2",
        6 => "TLS 1.3",
        7 => "QUIC",
        _ => return None,
    })
}

/// Whether the protocol is one Chromium no longer considers secure.
pub fn protocol_is_obsolete(version: u32) -> bool {
    (1..=4).contains(&version)
}

/// What the page loaded over plain http (`cef_ssl_content_status_t`), in words.
pub fn mixed_content(content_status: u32) -> Option<&'static str> {
    if content_status & 2 != 0 {
        Some("This page ran scripts or other active content loaded without encryption")
    } else if content_status & 1 != 0 {
        Some("This page shows images or other content loaded without encryption")
    } else {
        None
    }
}

/// A `cef_basetime_t` (microseconds since 1601-01-01 UTC) as Unix seconds; `None` for
/// 0 (CEF's "not set") and values outside years 1601 to 9999.
pub fn basetime_to_unix(micros: i64) -> Option<i64> {
    if micros <= 0 {
        return None;
    }
    let unix = micros.div_euclid(1_000_000) - BASETIME_UNIX_OFFSET;
    // 9999-12-31T23:59:59Z
    (unix <= 253_402_300_799).then_some(unix)
}

/// A date and time in UTC from Unix seconds: `2026-11-30 14:05 UTC`. `None` outside
/// years 1 to 9999.
pub fn format_utc(unix: i64) -> Option<String> {
    let days = unix.div_euclid(86_400);
    let seconds = unix.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days)?;
    Some(format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02} UTC",
        seconds / 3600,
        seconds % 3600 / 60
    ))
}

/// The calendar date of a day count since 1970-01-01 (proleptic Gregorian), after
/// Howard Hinnant's `civil_from_days`. `None` outside years 1 to 9999.
fn civil_from_days(days: i64) -> Option<(i64, u32, u32)> {
    // Year 1 to 9999 is -719162 to 2932896 days.
    if !(-719_162..=2_932_896).contains(&days) {
        return None;
    }
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let year = yoe + era * 400 + i64::from(month <= 2);
    Some((year, month, day))
}

/// Where `now` lies in a validity period (Unix seconds).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Validity {
    NotYet,
    Valid {
        days_left: i64,
    },
    Expired,
    /// The certificate's dates could not be read.
    Unknown,
}

pub fn validity(now: i64, start: Option<i64>, expiry: Option<i64>) -> Validity {
    match (start, expiry) {
        (Some(start), _) if now < start => Validity::NotYet,
        (_, Some(expiry)) if now > expiry => Validity::Expired,
        (Some(_), Some(expiry)) => Validity::Valid {
            days_left: (expiry - now) / 86_400,
        },
        _ => Validity::Unknown,
    }
}

/// A SHA-256 fingerprint as colon-separated uppercase hex pairs, as certificate
/// viewers print it.
pub fn sha256_fingerprint(der: &[u8]) -> String {
    let digest = ring::digest::digest(&ring::digest::SHA256, der);
    colon_hex(digest.as_ref())
}

fn colon_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 3);
    for (i, b) in bytes.iter().enumerate() {
        if i > 0 {
            out.push(':');
        }
        // Writing to a String cannot fail.
        let _ = write!(out, "{b:02X}");
    }
    out
}

/// Text from a certificate or a server as it is shown: control, format and bidi
/// characters (which could reorder what the user reads) are dropped and the text is
/// cut to `max` characters, marked with an ellipsis.
pub fn plain(text: &str, max: usize) -> String {
    let mut out = String::new();
    for (count, c) in text
        .chars()
        .filter(|c| !c.is_control() && !is_format_char(*c))
        .enumerate()
    {
        if count == max {
            out.push('…');
            break;
        }
        out.push(c);
    }
    out
}

/// Unicode format characters that change how text is laid out or read: bidi controls,
/// zero-width characters and the byte order mark.
fn is_format_char(c: char) -> bool {
    matches!(c,
        '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{2069}'
        | '\u{FEFF}' | '\u{061C}' | '\u{00AD}')
}

/// The subject alternative names of a certificate: the names shown (at most
/// [`MAX_NAMES`]) and how many there are.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AltNames {
    pub names: Vec<String>,
    pub total: usize,
}

/// Reads the DNS names and IP addresses of the subject alternative name extension
/// from a DER-encoded X.509 certificate. A certificate without the extension has
/// none; one that cannot be read is an error, never a partial list.
pub fn alt_names(der: &[u8]) -> Result<AltNames, &'static str> {
    let mut budget = MAX_ELEMENTS;
    let (cert, _) = expect(der, SEQUENCE, &mut budget)?;
    let (tbs, _) = expect(cert, SEQUENCE, &mut budget)?;
    let mut rest = tbs;
    while !rest.is_empty() {
        let (tag, content, next) = element(rest, &mut budget)?;
        rest = next;
        // [3] EXPLICIT Extensions
        if tag != 0xA3 {
            continue;
        }
        let (mut extensions, _) = expect(content, SEQUENCE, &mut budget)?;
        while !extensions.is_empty() {
            let (extension, next) = expect(extensions, SEQUENCE, &mut budget)?;
            extensions = next;
            let (oid, mut fields) = expect(extension, OID, &mut budget)?;
            if oid != SAN_OID {
                continue;
            }
            // critical BOOLEAN DEFAULT FALSE, then extnValue OCTET STRING.
            let (mut tag, mut value, after) = element(fields, &mut budget)?;
            if tag == BOOLEAN {
                fields = after;
                (tag, value, _) = element(fields, &mut budget)?;
            }
            if tag != OCTET_STRING {
                return Err("the alternative names are not an octet string");
            }
            return general_names(value, &mut budget);
        }
        return Ok(AltNames::default());
    }
    Ok(AltNames::default())
}

/// The subject and issuer of a DER-encoded certificate, each as its common name, or its
/// organisation when it has none (as certificate viewers name them). `None` when the
/// certificate cannot be read.
pub fn subject_and_issuer(der: &[u8]) -> Option<(String, String)> {
    let mut budget = MAX_ELEMENTS;
    let (cert, _) = expect(der, SEQUENCE, &mut budget).ok()?;
    let (tbs, _) = expect(cert, SEQUENCE, &mut budget).ok()?;
    let mut fields = Vec::new();
    let mut rest = tbs;
    while !rest.is_empty() && fields.len() < 6 {
        let (tag, content, next) = element(rest, &mut budget).ok()?;
        // Skip the optional [0] version; keep serial, algorithm, issuer, validity, subject.
        if tag != 0xA0 {
            fields.push((tag, content));
        }
        rest = next;
    }
    let name = |index: usize| -> Option<String> {
        let &(tag, content) = fields.get(index)?;
        (tag == SEQUENCE).then(|| name_of(content, &mut budget.clone()))?
    };
    Some((name(4)?, name(2)?))
}

/// 2.5.4.3, commonName; 2.5.4.10, organizationName.
const CN_OID: &[u8] = &[0x55, 0x04, 0x03];
const O_OID: &[u8] = &[0x55, 0x04, 0x0A];

/// The common name of an X.501 Name (the content of its SEQUENCE), else its
/// organisation, as plain text.
fn name_of(mut rdns: &[u8], budget: &mut usize) -> Option<String> {
    let mut common = None;
    let mut organisation = None;
    while !rdns.is_empty() {
        let (set, next) = expect(rdns, 0x31, budget).ok()?;
        rdns = next;
        let mut attributes = set;
        while !attributes.is_empty() {
            let (attribute, next) = expect(attributes, SEQUENCE, budget).ok()?;
            attributes = next;
            let (oid, value) = expect(attribute, OID, budget).ok()?;
            let (tag, text, _) = element(value, budget).ok()?;
            let text = match tag {
                // UTF8String, PrintableString, IA5String, T61String.
                0x0C | 0x13 | 0x16 | 0x14 => String::from_utf8_lossy(text).into_owned(),
                _ => continue,
            };
            if oid == CN_OID && common.is_none() {
                common = Some(text);
            } else if oid == O_OID && organisation.is_none() {
                organisation = Some(text);
            }
        }
    }
    common.or(organisation).map(|t| plain(&t, MAX_TEXT))
}

const BOOLEAN: u8 = 0x01;
const OCTET_STRING: u8 = 0x04;
const OID: u8 = 0x06;
const SEQUENCE: u8 = 0x30;
/// 2.5.29.17, id-ce-subjectAltName.
const SAN_OID: &[u8] = &[0x55, 0x1D, 0x11];

fn general_names(der: &[u8], budget: &mut usize) -> Result<AltNames, &'static str> {
    let (mut names, _) = expect(der, SEQUENCE, budget)?;
    let mut out = AltNames::default();
    while !names.is_empty() {
        let (tag, value, next) = element(names, budget)?;
        names = next;
        let name = match tag {
            // dNSName [2] IMPLICIT IA5String
            0x82 => Some(match std::str::from_utf8(value) {
                Ok(text) if text.is_ascii() => plain(text, MAX_TEXT),
                _ => "(a name that is not plain ASCII)".to_string(),
            }),
            // iPAddress [7] IMPLICIT OCTET STRING
            0x87 => Some(match value.len() {
                4 => {
                    let octets: [u8; 4] = value.try_into().map_err(|_| "bad address")?;
                    Ipv4Addr::from(octets).to_string()
                }
                16 => {
                    let octets: [u8; 16] = value.try_into().map_err(|_| "bad address")?;
                    Ipv6Addr::from(octets).to_string()
                }
                _ => "(an address of unknown length)".to_string(),
            }),
            _ => None,
        };
        if let Some(name) = name {
            out.total += 1;
            if out.names.len() < MAX_NAMES {
                out.names.push(name);
            }
        }
    }
    Ok(out)
}

/// The element at the start of `der`, which must have tag `tag`: its content and what
/// follows it.
fn expect<'a>(
    der: &'a [u8],
    tag: u8,
    budget: &mut usize,
) -> Result<(&'a [u8], &'a [u8]), &'static str> {
    let (found, content, rest) = element(der, budget)?;
    if found != tag {
        return Err("unexpected element in the certificate");
    }
    Ok((content, rest))
}

/// Splits one DER element off `der`: its tag, its content and what follows. Only
/// definite lengths of at most four bytes and single-byte tags are DER a certificate
/// uses; anything else is refused.
fn element<'a>(
    der: &'a [u8],
    budget: &mut usize,
) -> Result<(u8, &'a [u8], &'a [u8]), &'static str> {
    *budget = budget
        .checked_sub(1)
        .ok_or("the certificate has too many elements")?;
    let (&tag, rest) = der.split_first().ok_or("the certificate is truncated")?;
    if tag & 0x1F == 0x1F {
        return Err("the certificate uses a multi-byte tag");
    }
    let (&first, mut rest) = rest.split_first().ok_or("the certificate is truncated")?;
    let length = if first < 0x80 {
        usize::from(first)
    } else {
        let count = usize::from(first & 0x7F);
        if count == 0 || count > 4 {
            return Err("the certificate has an unsupported length");
        }
        let (bytes, after) = rest
            .split_at_checked(count)
            .ok_or("the certificate is truncated")?;
        rest = after;
        bytes.iter().fold(0usize, |n, &b| (n << 8) | usize::from(b))
    };
    if length > rest.len() {
        return Err("the certificate is truncated");
    }
    let (content, after) = rest.split_at(length);
    Ok((tag, content, after))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A DER element from its tag and content (short or long length form).
    fn der(tag: u8, content: &[u8]) -> Vec<u8> {
        let mut out = vec![tag];
        let n = content.len();
        if n < 0x80 {
            out.push(n as u8);
        } else if n < 0x100 {
            out.extend([0x81, n as u8]);
        } else {
            out.extend([0x82, (n >> 8) as u8, n as u8]);
        }
        out.extend(content);
        out
    }

    /// A minimal certificate whose tbsCertificate holds a serial number and the given
    /// extensions (already encoded), with a dummy signature.
    fn cert_with(extensions: &[Vec<u8>]) -> Vec<u8> {
        let mut tbs = der(0xA0, &der(0x02, &[2]));
        tbs.extend(der(0x02, &[1]));
        if !extensions.is_empty() {
            tbs.extend(der(0xA3, &der(SEQUENCE, &extensions.concat())));
        }
        let mut cert = der(SEQUENCE, &tbs);
        cert.extend(der(SEQUENCE, &der(OID, &[0x2A])));
        cert.extend(der(0x03, &[0]));
        der(SEQUENCE, &cert)
    }

    fn san(names: &[Vec<u8>], critical: bool) -> Vec<u8> {
        let mut ext = der(OID, SAN_OID);
        if critical {
            ext.extend(der(BOOLEAN, &[0xFF]));
        }
        ext.extend(der(OCTET_STRING, &der(SEQUENCE, &names.concat())));
        der(SEQUENCE, &ext)
    }

    /// A Name with the given (OID, PrintableString) attributes.
    fn name(attributes: &[(&[u8], &str)]) -> Vec<u8> {
        let rdns: Vec<u8> = attributes
            .iter()
            .flat_map(|(oid, text)| {
                let mut attribute = der(OID, oid);
                attribute.extend(der(0x13, text.as_bytes()));
                der(0x31, &der(SEQUENCE, &attribute))
            })
            .collect();
        der(SEQUENCE, &rdns)
    }

    /// A certificate with an issuer and a subject.
    fn cert_named(issuer: &[u8], subject: &[u8]) -> Vec<u8> {
        let mut tbs = der(0xA0, &der(0x02, &[2]));
        tbs.extend(der(0x02, &[1]));
        tbs.extend(der(SEQUENCE, &der(OID, &[0x2A])));
        tbs.extend(issuer);
        tbs.extend(der(SEQUENCE, &[]));
        tbs.extend(subject);
        let mut cert = der(SEQUENCE, &tbs);
        cert.extend(der(SEQUENCE, &der(OID, &[0x2A])));
        der(SEQUENCE, &cert)
    }

    #[test]
    fn reads_subject_and_issuer_names() {
        let issuer = name(&[(O_OID, "Test Trust"), (CN_OID, "Test CA R3")]);
        let subject = name(&[(CN_OID, "shop.example")]);
        assert_eq!(
            subject_and_issuer(&cert_named(&issuer, &subject)),
            Some(("shop.example".to_string(), "Test CA R3".to_string()))
        );
        // Without a common name, the organisation names it.
        let org_only = name(&[(O_OID, "Org Only")]);
        assert_eq!(
            subject_and_issuer(&cert_named(&org_only, &org_only)).map(|n| n.0),
            Some("Org Only".to_string())
        );
    }

    #[test]
    fn hostile_names_are_cut_or_refused() {
        let long = "x".repeat(10_000);
        let cert = cert_named(&name(&[(CN_OID, "a\u{202e}b")]), &name(&[(CN_OID, &long)]));
        let (subject, _) = subject_and_issuer(&cert).unwrap();
        assert_eq!(subject.chars().count(), MAX_TEXT + 1);
        let good = cert_named(&name(&[(CN_OID, "i")]), &name(&[(CN_OID, "s")]));
        for len in 0..good.len() {
            // Never a panic on a cut certificate.
            let _ = subject_and_issuer(&good[..len]);
        }
        assert_eq!(subject_and_issuer(b"junk"), None);
    }

    #[test]
    fn reads_dns_names_and_ip_addresses() {
        let cert = cert_with(&[san(
            &[
                der(0x82, b"example.org"),
                der(0x82, b"*.example.org"),
                der(0x87, &[127, 0, 0, 1]),
                der(
                    0x87,
                    &[0x20, 0x01, 0x0d, 0xb8, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1],
                ),
                // An e-mail name is not listed.
                der(0x81, b"admin@example.org"),
            ],
            false,
        )]);
        let names = alt_names(&cert).unwrap();
        assert_eq!(
            names.names,
            ["example.org", "*.example.org", "127.0.0.1", "2001:db8::1"]
        );
        assert_eq!(names.total, 4);
    }

    #[test]
    fn reads_a_critical_extension_after_other_extensions() {
        let other = {
            // basicConstraints 2.5.29.19
            let mut ext = der(OID, &[0x55, 0x1D, 0x13]);
            ext.extend(der(OCTET_STRING, &der(SEQUENCE, &[])));
            der(SEQUENCE, &ext)
        };
        let cert = cert_with(&[other, san(&[der(0x82, b"a.test")], true)]);
        assert_eq!(alt_names(&cert).unwrap().names, ["a.test"]);
    }

    #[test]
    fn a_certificate_without_the_extension_has_no_names() {
        assert_eq!(alt_names(&cert_with(&[])).unwrap(), AltNames::default());
    }

    #[test]
    fn huge_name_lists_are_cut_and_counted() {
        let names: Vec<Vec<u8>> = (0..300)
            .map(|i| der(0x82, format!("host{i}.test").as_bytes()))
            .collect();
        let cert = cert_with(&[san(&names, false)]);
        let read = alt_names(&cert).unwrap();
        assert_eq!(read.names.len(), MAX_NAMES);
        assert_eq!(read.total, 300);
        assert_eq!(read.names[0], "host0.test");
    }

    #[test]
    fn odd_names_are_shown_as_plain_text() {
        let long = "a".repeat(1000);
        let cert = cert_with(&[san(
            &[
                der(0x82, "b\u{202e}ad.test".as_bytes()),
                der(0x82, b"tab\there.test"),
                der(0x82, &[0xC3, 0xA9, b'.', b't']),
                der(0x82, long.as_bytes()),
                der(0x87, &[1, 2, 3]),
            ],
            false,
        )]);
        let names = alt_names(&cert).unwrap().names;
        // The bidi override is not ASCII; the tab is dropped.
        assert_eq!(names[0], "(a name that is not plain ASCII)");
        assert_eq!(names[1], "tabhere.test");
        assert_eq!(names[2], "(a name that is not plain ASCII)");
        assert_eq!(names[3].chars().count(), MAX_TEXT + 1);
        assert!(names[3].ends_with('…'));
        assert_eq!(names[4], "(an address of unknown length)");
    }

    #[test]
    fn every_truncation_of_a_certificate_is_refused_or_read_without_names() {
        let cert = cert_with(&[san(&[der(0x82, b"example.org")], false)]);
        for len in 0..cert.len() {
            // Never a panic; a cut certificate never yields a partial list of names.
            if let Ok(names) = alt_names(&cert[..len]) {
                assert!(names.names.is_empty(), "{len}");
            }
        }
    }

    #[test]
    fn hostile_lengths_and_tags_are_refused() {
        // Length longer than the input.
        assert!(alt_names(&[0x30, 0x82, 0xFF, 0xFF, 0x30, 0x00]).is_err());
        // Indefinite length.
        assert!(alt_names(&[0x30, 0x80, 0x00, 0x00]).is_err());
        // Five length bytes.
        assert!(alt_names(&[0x30, 0x85, 0, 0, 0, 0, 1, 0]).is_err());
        // Multi-byte tag.
        assert!(alt_names(&[0x3F, 0x01, 0x00]).is_err());
        // Not a sequence at all.
        assert!(alt_names(b"not a certificate").is_err());
        assert!(alt_names(&[]).is_err());
        // The extension value is not an octet string.
        let mut ext = der(OID, SAN_OID);
        ext.extend(der(SEQUENCE, &[]));
        assert!(alt_names(&cert_with(&[der(SEQUENCE, &ext)])).is_err());
    }

    #[test]
    fn a_certificate_with_too_many_elements_is_refused() {
        // Thousands of empty extensions before the names.
        let filler: Vec<Vec<u8>> = (0..MAX_ELEMENTS)
            .map(|_| der(SEQUENCE, &der(OID, &[1])))
            .collect();
        let mut extensions = filler;
        extensions.push(san(&[der(0x82, b"late.test")], false));
        assert!(alt_names(&cert_with(&extensions)).is_err());
    }

    #[test]
    fn basetimes_convert_to_unix_seconds() {
        // 1970-01-01 in microseconds since 1601.
        assert_eq!(basetime_to_unix(11_644_473_600_000_000), Some(0));
        assert_eq!(basetime_to_unix(11_644_473_601_999_999), Some(1));
        // CEF's "not set", and nonsense.
        assert_eq!(basetime_to_unix(0), None);
        assert_eq!(basetime_to_unix(-5), None);
        assert_eq!(basetime_to_unix(i64::MIN), None);
        assert_eq!(basetime_to_unix(i64::MAX), None);
    }

    #[test]
    fn dates_are_formatted_in_utc() {
        assert_eq!(format_utc(0).unwrap(), "1970-01-01 00:00 UTC");
        // 2026-11-30 14:05:59 UTC: 20787 days and 50759 s after 1970-01-01.
        assert_eq!(format_utc(1_796_047_559).unwrap(), "2026-11-30 14:05 UTC");
        // A leap day.
        assert_eq!(format_utc(951_782_400).unwrap(), "2000-02-29 00:00 UTC");
        // Before 1970.
        assert_eq!(format_utc(-86_400).unwrap(), "1969-12-31 00:00 UTC");
        assert_eq!(format_utc(253_402_300_799).unwrap(), "9999-12-31 23:59 UTC");
        assert_eq!(format_utc(253_402_300_800), None);
        assert_eq!(format_utc(i64::MIN), None);
        assert_eq!(format_utc(i64::MAX), None);
    }

    #[test]
    fn validity_compares_now_with_both_dates() {
        let day = 86_400;
        assert_eq!(
            validity(10 * day, Some(day), Some(40 * day)),
            Validity::Valid { days_left: 30 }
        );
        assert_eq!(validity(0, Some(day), Some(40 * day)), Validity::NotYet);
        assert_eq!(
            validity(41 * day, Some(day), Some(40 * day)),
            Validity::Expired
        );
        assert_eq!(validity(10 * day, None, None), Validity::Unknown);
        assert_eq!(validity(10 * day, None, Some(5 * day)), Validity::Expired);
    }

    #[test]
    fn status_bits_become_problems_and_unknown_errors_are_kept() {
        assert!(status_problems(0).is_empty());
        // EV and revocation checking enabled are not problems.
        assert!(status_problems(65536 | 131072).is_empty());
        let problems = status_problems(4 | 32);
        assert_eq!(problems.len(), 2);
        assert_eq!(
            problems[0].text,
            "The certificate is not issued by a trusted authority"
        );
        assert!(!problems[0].minor);
        assert!(problems[1].minor);
        let unknown = status_problems(1 << 30);
        assert_eq!(unknown[0].text, "Unknown certificate problem (0x40000000)");
        assert!(has_major_error(4));
        assert!(!has_major_error(16 | 32 | 65536));
        assert!(has_major_error(1 << 30));
    }

    #[test]
    fn every_status_word_is_an_error_bit() {
        for &(bit, _) in STATUS_WORDS {
            assert_eq!(bit & ALL_ERRORS, bit);
            assert_eq!(status_problems(bit).len(), 1);
        }
    }

    #[test]
    fn protocols_and_mixed_content_have_words() {
        assert_eq!(protocol_name(6), Some("TLS 1.3"));
        assert_eq!(protocol_name(0), None);
        assert_eq!(protocol_name(99), None);
        assert!(protocol_is_obsolete(4));
        assert!(!protocol_is_obsolete(5));
        assert!(mixed_content(0).is_none());
        assert!(mixed_content(1).unwrap().contains("shows"));
        assert!(mixed_content(3).unwrap().contains("ran"));
    }

    #[test]
    fn fingerprints_are_colon_separated_uppercase_hex() {
        // SHA-256 of the empty input (FIPS 180-4 example).
        assert_eq!(
            sha256_fingerprint(b""),
            "E3:B0:C4:42:98:FC:1C:14:9A:FB:F4:C8:99:6F:B9:24:27:AE:41:E4:64:9B:93:4C:A4:95:99:1B:78:52:B8:55"
        );
        assert_eq!(colon_hex(&[0, 0xAB]), "00:AB");
    }

    #[test]
    fn plain_text_drops_controls_and_bidi_characters() {
        assert_eq!(plain("a\u{202e}b\u{200b}c\nd\u{0}", 10), "abcd");
        assert_eq!(plain("abcdef", 3), "abc…");
        assert_eq!(plain("", 3), "");
    }
}
