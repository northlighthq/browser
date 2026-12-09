//! Messages between the browser and the TPM helper process.
//!
//! The browser does not link tpm2-tss: that would map libtss2 and OpenSSL's libcrypto
//! into every process of the one executable, renderers included, and the browser would
//! not start where tpm2-tss is missing. A small helper (`crates/sealer`) does the TPM
//! commands instead; the browser runs [`crate::Tpm`] itself and hands each [`Tpm2`]
//! call to a fresh helper process: one request on its standard input, one response on
//! its standard output.
//!
//! Design constraints:
//! - The helper is the only party that parses requests, and the browser the only one
//!   that parses responses; both treat the other side as hostile. Every field has a fixed
//!   or bounded length, unknown versions and operations are refused, and trailing bytes
//!   are an error.
//! - The PIN never crosses: [`crate::Tpm`] turns it into the authorization value with
//!   Argon2id first. What crosses is that value, the secret being sealed, and the
//!   unsealed secret; the buffers holding them are zeroed on drop.
//!
//! ```text
//! frame         length u32 LE (1..=MAX_FRAME), then the payload
//! request       version u8 = 1, operation u8, then
//!   1 seal          auth 32, secret 32
//!   2 check loads   sealed
//!   3 unseal        sealed, auth 32
//!   4 counters      (nothing)
//! sealed        public_len u16 LE (1..=256), public, private_len u16 LE (1..=512), private
//! response      version u8 = 1, status u8, then
//!   0 ok            seal: sealed | check loads: nothing
//!                   | unseal: len u8 (1..=64), secret | counters: 3 × u32 LE
//!                     (failures, maximum, recovery seconds)
//!   1 no device, 2 unavailable, 5 not this TPM, 6 malformed, 7 failed:
//!                   message_len u16 LE (0..=1024), UTF-8 message without control characters
//!   3 wrong authorization, 4 lockout: nothing
//! ```

// This module reads hostile input, and a panic ends the whole process (the release
// profile aborts on panic): indexing and slicing that can panic are refused here.
#![deny(clippy::indexing_slicing, clippy::string_slice)]

use std::fmt;
use std::io::{self, Read, Write};

use zeroize::Zeroizing;

use super::{
    AUTH_LEN, DictionaryAttack, MAX_PRIVATE_LEN, MAX_PUBLIC_LEN, SECRET_LEN, Sealed, TpmError,
};

/// Version byte of requests and responses.
const VERSION: u8 = 1;

/// Largest payload either side accepts: an unseal request (two lengths, the largest
/// sealed object and an authorization value) with room to spare.
pub const MAX_FRAME: usize = 2048;

/// Longest error message a response may carry, in bytes.
pub const MAX_MESSAGE_LEN: usize = 1024;

/// Longest unsealed secret a response may carry. The vault seals exactly
/// [`SECRET_LEN`] bytes; [`crate::Tpm`] refuses any other length itself.
const MAX_UNSEALED_LEN: usize = 64;

/// Which [`super::Tpm2`] call a request makes; the response is read for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Operation {
    /// [`super::Tpm2::seal`].
    Seal,
    /// [`super::Tpm2::check_loads`].
    CheckLoads,
    /// [`super::Tpm2::unseal`].
    Unseal,
    /// [`super::Tpm2::dictionary_attack`].
    Counters,
}

impl Operation {
    fn code(self) -> u8 {
        match self {
            Operation::Seal => 1,
            Operation::CheckLoads => 2,
            Operation::Unseal => 3,
            Operation::Counters => 4,
        }
    }
}

/// A request to the helper.
pub enum Request {
    /// Seal `secret` with authorization value `auth`.
    Seal {
        auth: Zeroizing<[u8; AUTH_LEN]>,
        secret: Zeroizing<[u8; SECRET_LEN]>,
    },
    /// Check that `sealed` loads on this TPM.
    CheckLoads(Sealed),
    /// Unseal `sealed` with authorization value `auth`.
    Unseal {
        sealed: Sealed,
        auth: Zeroizing<[u8; AUTH_LEN]>,
    },
    /// Read the dictionary-attack counters.
    Counters,
}

impl Request {
    /// The operation this request makes.
    pub fn operation(&self) -> Operation {
        match self {
            Request::Seal { .. } => Operation::Seal,
            Request::CheckLoads(_) => Operation::CheckLoads,
            Request::Unseal { .. } => Operation::Unseal,
            Request::Counters => Operation::Counters,
        }
    }
}

impl fmt::Debug for Request {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Request({:?}, [redacted])", self.operation())
    }
}

/// A successful answer.
pub enum Reply {
    /// The sealed object of a [`Request::Seal`].
    Sealed(Sealed),
    /// The object of a [`Request::CheckLoads`] loads.
    Loads,
    /// The secret of a [`Request::Unseal`].
    Unsealed(Zeroizing<Vec<u8>>),
    /// The counters of a [`Request::Counters`].
    Counters(DictionaryAttack),
}

impl fmt::Debug for Reply {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Reply::Sealed(sealed) => f.debug_tuple("Sealed").field(sealed).finish(),
            Reply::Loads => f.write_str("Loads"),
            Reply::Unsealed(_) => f.write_str("Unsealed([redacted])"),
            Reply::Counters(counters) => f.debug_tuple("Counters").field(counters).finish(),
        }
    }
}

/// A message could not be read: it is malformed, too long, or the pipe failed.
#[derive(Debug)]
pub struct WireError(pub String);

impl fmt::Display for WireError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "invalid TPM helper message: {}", self.0)
    }
}

impl std::error::Error for WireError {}

fn invalid(detail: impl Into<String>) -> WireError {
    WireError(detail.into())
}

/// Reads fields from a payload, refusing to read past its end.
struct Reader<'a> {
    rest: &'a [u8],
}

impl<'a> Reader<'a> {
    fn take(&mut self, len: usize, field: &str) -> Result<&'a [u8], WireError> {
        if self.rest.len() < len {
            return Err(invalid(format!("truncated at {field}")));
        }
        let (head, tail) = self.rest.split_at(len);
        self.rest = tail;
        Ok(head)
    }

    fn fixed<const N: usize>(&mut self, field: &str) -> Result<[u8; N], WireError> {
        self.take(N, field)?
            .try_into()
            .map_err(|_| invalid(format!("truncated at {field}")))
    }

    fn byte(&mut self, field: &str) -> Result<u8, WireError> {
        let [byte] = self.fixed(field)?;
        Ok(byte)
    }

    fn u16(&mut self, field: &str) -> Result<usize, WireError> {
        Ok(usize::from(u16::from_le_bytes(self.fixed(field)?)))
    }

    fn u32(&mut self, field: &str) -> Result<u32, WireError> {
        Ok(u32::from_le_bytes(self.fixed(field)?))
    }

    fn array<const N: usize>(&mut self, field: &str) -> Result<Zeroizing<[u8; N]>, WireError> {
        let mut out = Zeroizing::new([0u8; N]);
        out.copy_from_slice(self.take(N, field)?);
        Ok(out)
    }

    fn sealed(&mut self) -> Result<Sealed, WireError> {
        let len = self.u16("public area length")?;
        if !(1..=MAX_PUBLIC_LEN).contains(&len) {
            return Err(invalid(format!(
                "public area of {len} bytes is outside 1..={MAX_PUBLIC_LEN}"
            )));
        }
        let public = self.take(len, "public area")?.to_vec();
        let len = self.u16("private area length")?;
        if !(1..=MAX_PRIVATE_LEN).contains(&len) {
            return Err(invalid(format!(
                "private area of {len} bytes is outside 1..={MAX_PRIVATE_LEN}"
            )));
        }
        let private = self.take(len, "private area")?.to_vec();
        Ok(Sealed { public, private })
    }

    fn end(&self) -> Result<(), WireError> {
        if self.rest.is_empty() {
            Ok(())
        } else {
            Err(invalid(format!("{} trailing bytes", self.rest.len())))
        }
    }
}

fn version(reader: &mut Reader<'_>) -> Result<(), WireError> {
    match reader.byte("version")? {
        VERSION => Ok(()),
        other => Err(invalid(format!("unknown version {other}"))),
    }
}

fn put_sealed(out: &mut Vec<u8>, sealed: &Sealed) -> Result<(), WireError> {
    let (public, private) = (sealed.public.len(), sealed.private.len());
    if !(1..=MAX_PUBLIC_LEN).contains(&public) || !(1..=MAX_PRIVATE_LEN).contains(&private) {
        return Err(invalid(format!(
            "sealed object of {public} + {private} bytes is outside \
             1..={MAX_PUBLIC_LEN} + 1..={MAX_PRIVATE_LEN}"
        )));
    }
    // Both lengths fit in u16: checked above.
    out.extend_from_slice(&(public as u16).to_le_bytes());
    out.extend_from_slice(&sealed.public);
    out.extend_from_slice(&(private as u16).to_le_bytes());
    out.extend_from_slice(&sealed.private);
    Ok(())
}

/// The payload of `request`.
///
/// # Errors
/// A sealed object with a length outside the bounds.
pub fn encode_request(request: &Request) -> Result<Zeroizing<Vec<u8>>, WireError> {
    let mut out = Zeroizing::new(Vec::with_capacity(MAX_FRAME));
    out.push(VERSION);
    out.push(request.operation().code());
    match request {
        Request::Seal { auth, secret } => {
            out.extend_from_slice(&auth[..]);
            out.extend_from_slice(&secret[..]);
        }
        Request::CheckLoads(sealed) => put_sealed(&mut out, sealed)?,
        Request::Unseal { sealed, auth } => {
            put_sealed(&mut out, sealed)?;
            out.extend_from_slice(&auth[..]);
        }
        Request::Counters => {}
    }
    Ok(out)
}

/// Parses a request payload strictly.
///
/// # Errors
/// An unknown version or operation, a length out of bounds, truncation or trailing bytes.
pub fn decode_request(payload: &[u8]) -> Result<Request, WireError> {
    let mut reader = Reader { rest: payload };
    version(&mut reader)?;
    let request = match reader.byte("operation")? {
        1 => Request::Seal {
            auth: reader.array("authorization value")?,
            secret: reader.array("secret")?,
        },
        2 => Request::CheckLoads(reader.sealed()?),
        3 => Request::Unseal {
            sealed: reader.sealed()?,
            auth: reader.array("authorization value")?,
        },
        4 => Request::Counters,
        other => return Err(invalid(format!("unknown operation {other}"))),
    };
    reader.end()?;
    Ok(request)
}

fn put_message(out: &mut Vec<u8>, status: u8, message: &str) {
    // Cut at a character boundary so the message stays valid UTF-8 within the bound,
    // and replace control characters, which the reader refuses.
    let mut text = String::with_capacity(message.len().min(MAX_MESSAGE_LEN));
    for c in message.chars() {
        let c = if c.is_control() { ' ' } else { c };
        if text.len() + c.len_utf8() > MAX_MESSAGE_LEN {
            break;
        }
        text.push(c);
    }
    out.push(status);
    // At most MAX_MESSAGE_LEN, which fits in u16.
    out.extend_from_slice(&(text.len() as u16).to_le_bytes());
    out.extend_from_slice(text.as_bytes());
}

/// The payload of a response.
///
/// # Errors
/// A sealed object or unsealed secret with a length outside the bounds (a helper bug).
pub fn encode_response(
    response: &Result<Reply, TpmError>,
) -> Result<Zeroizing<Vec<u8>>, WireError> {
    let mut out = Zeroizing::new(Vec::with_capacity(MAX_FRAME));
    out.push(VERSION);
    match response {
        Ok(reply) => {
            out.push(0);
            match reply {
                Reply::Sealed(sealed) => put_sealed(&mut out, sealed)?,
                Reply::Loads => {}
                Reply::Unsealed(secret) => {
                    if !(1..=MAX_UNSEALED_LEN).contains(&secret.len()) {
                        return Err(invalid(format!(
                            "unsealed {} bytes, outside 1..={MAX_UNSEALED_LEN}",
                            secret.len()
                        )));
                    }
                    out.push(secret.len() as u8);
                    out.extend_from_slice(secret);
                }
                Reply::Counters(counters) => {
                    out.extend_from_slice(&counters.failures.to_le_bytes());
                    out.extend_from_slice(&counters.max_failures.to_le_bytes());
                    out.extend_from_slice(&counters.recovery_seconds.to_le_bytes());
                }
            }
        }
        Err(TpmError::NoDevice(m)) => put_message(&mut out, 1, m),
        Err(TpmError::Unavailable(m)) => put_message(&mut out, 2, m),
        Err(TpmError::AuthFail) => out.push(3),
        Err(TpmError::Lockout) => out.push(4),
        Err(TpmError::NotThisTpm(m)) => put_message(&mut out, 5, m),
        Err(TpmError::Malformed(m)) => put_message(&mut out, 6, m),
        Err(TpmError::Failed(m)) => put_message(&mut out, 7, m),
    }
    Ok(out)
}

fn message(reader: &mut Reader<'_>) -> Result<String, WireError> {
    let len = reader.u16("message length")?;
    if len > MAX_MESSAGE_LEN {
        return Err(invalid(format!(
            "message of {len} bytes is longer than {MAX_MESSAGE_LEN}"
        )));
    }
    let text = std::str::from_utf8(reader.take(len, "message")?)
        .map_err(|_| invalid("the message is not UTF-8"))?;
    if text.chars().any(char::is_control) {
        return Err(invalid("the message contains control characters"));
    }
    Ok(text.to_string())
}

/// Parses the response to a request of `operation` strictly: the body must be the one
/// that operation answers with.
///
/// # Errors
/// An unknown version or status, a body of another operation, a length out of bounds,
/// truncation or trailing bytes.
pub fn decode_response(
    operation: Operation,
    payload: &[u8],
) -> Result<Result<Reply, TpmError>, WireError> {
    let mut reader = Reader { rest: payload };
    version(&mut reader)?;
    let response = match reader.byte("status")? {
        0 => Ok(match operation {
            Operation::Seal => Reply::Sealed(reader.sealed()?),
            Operation::CheckLoads => Reply::Loads,
            Operation::Unseal => {
                let len = usize::from(reader.byte("secret length")?);
                if !(1..=MAX_UNSEALED_LEN).contains(&len) {
                    return Err(invalid(format!(
                        "unsealed secret of {len} bytes is outside 1..={MAX_UNSEALED_LEN}"
                    )));
                }
                Reply::Unsealed(Zeroizing::new(reader.take(len, "secret")?.to_vec()))
            }
            Operation::Counters => Reply::Counters(DictionaryAttack {
                failures: reader.u32("failures")?,
                max_failures: reader.u32("maximum failures")?,
                recovery_seconds: reader.u32("recovery interval")?,
            }),
        }),
        1 => Err(TpmError::NoDevice(message(&mut reader)?)),
        2 => Err(TpmError::Unavailable(message(&mut reader)?)),
        3 => Err(TpmError::AuthFail),
        4 => Err(TpmError::Lockout),
        5 => Err(TpmError::NotThisTpm(message(&mut reader)?)),
        6 => Err(TpmError::Malformed(message(&mut reader)?)),
        7 => Err(TpmError::Failed(message(&mut reader)?)),
        other => return Err(invalid(format!("unknown status {other}"))),
    };
    reader.end()?;
    Ok(response)
}

/// Writes one frame: the payload's length, then the payload.
///
/// # Errors
/// An empty or oversized payload, or a write failure.
pub fn write_frame(out: &mut dyn Write, payload: &[u8]) -> io::Result<()> {
    if payload.is_empty() || payload.len() > MAX_FRAME {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "a frame of {} bytes is outside 1..={MAX_FRAME}",
                payload.len()
            ),
        ));
    }
    // At most MAX_FRAME, which fits in u32.
    out.write_all(&(payload.len() as u32).to_le_bytes())?;
    out.write_all(payload)?;
    out.flush()
}

/// Reads one frame, refusing a length outside 1..=[`MAX_FRAME`] before reading the
/// payload.
///
/// # Errors
/// A length out of bounds, an early end of the stream, or a read failure.
pub fn read_frame(input: &mut dyn Read) -> io::Result<Zeroizing<Vec<u8>>> {
    let mut len = [0u8; 4];
    input.read_exact(&mut len)?;
    let len = u32::from_le_bytes(len) as usize;
    if !(1..=MAX_FRAME).contains(&len) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("a frame of {len} bytes is outside 1..={MAX_FRAME}"),
        ));
    }
    let mut payload = Zeroizing::new(vec![0u8; len]);
    input.read_exact(&mut payload)?;
    Ok(payload)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sealed() -> Sealed {
        Sealed {
            public: vec![0x50; 48],
            private: vec![0x70; 120],
        }
    }

    fn requests() -> Vec<Request> {
        vec![
            Request::Seal {
                auth: Zeroizing::new([1; AUTH_LEN]),
                secret: Zeroizing::new([2; SECRET_LEN]),
            },
            Request::CheckLoads(sealed()),
            Request::Unseal {
                sealed: sealed(),
                auth: Zeroizing::new([3; AUTH_LEN]),
            },
            Request::Counters,
        ]
    }

    fn same(a: &Request, b: &Request) -> bool {
        match (a, b) {
            (
                Request::Seal { auth, secret },
                Request::Seal {
                    auth: a2,
                    secret: s2,
                },
            ) => auth[..] == a2[..] && secret[..] == s2[..],
            (Request::CheckLoads(x), Request::CheckLoads(y)) => x == y,
            (
                Request::Unseal { sealed, auth },
                Request::Unseal {
                    sealed: s2,
                    auth: a2,
                },
            ) => sealed == s2 && auth[..] == a2[..],
            (Request::Counters, Request::Counters) => true,
            _ => false,
        }
    }

    #[test]
    fn requests_follow_the_documented_layout() {
        let seal = encode_request(&requests()[0]).unwrap();
        let mut expected = vec![1, 1];
        expected.extend([1; 32]);
        expected.extend([2; 32]);
        assert_eq!(seal.as_slice(), expected.as_slice());
        let unseal = encode_request(&requests()[2]).unwrap();
        let mut expected = vec![1, 3, 48, 0];
        expected.extend([0x50; 48]);
        expected.extend([120, 0]);
        expected.extend([0x70; 120]);
        expected.extend([3; 32]);
        assert_eq!(unseal.as_slice(), expected.as_slice());
        assert_eq!(
            encode_request(&Request::Counters).unwrap().as_slice(),
            &[1, 4]
        );
    }

    #[test]
    fn every_request_round_trips() {
        for request in requests() {
            let payload = encode_request(&request).unwrap();
            let decoded = decode_request(&payload).unwrap();
            assert!(same(&request, &decoded), "{request:?}");
        }
    }

    #[test]
    fn every_truncation_and_trailing_byte_of_a_request_is_refused() {
        for request in requests() {
            let payload = encode_request(&request).unwrap();
            for len in 0..payload.len() {
                assert!(
                    decode_request(&payload[..len]).is_err(),
                    "{request:?} cut at {len}"
                );
            }
            let mut longer = payload.to_vec();
            longer.push(0);
            assert!(
                decode_request(&longer).is_err(),
                "{request:?} with a trailing byte"
            );
        }
    }

    #[test]
    fn hostile_requests_are_refused() {
        // Unknown version and operations.
        assert!(decode_request(&[2, 4]).is_err());
        assert!(decode_request(&[0, 4]).is_err());
        for op in [0u8, 5, 255] {
            assert!(decode_request(&[1, op]).is_err(), "operation {op}");
        }
        // Sealed lengths of zero and beyond the bounds, also when the bytes are there.
        for (public, private) in [(0usize, 10usize), (10, 0), (257, 10), (10, 513), (65535, 1)] {
            let mut payload = vec![1, 2];
            payload.extend((public as u16).to_le_bytes());
            payload.extend(vec![0; public]);
            payload.extend((private as u16).to_le_bytes());
            payload.extend(vec![0; private]);
            assert!(decode_request(&payload).is_err(), "{public} + {private}");
        }
        // A sealed object the encoder refuses to write.
        let oversized = Request::CheckLoads(Sealed {
            public: vec![0; MAX_PUBLIC_LEN + 1],
            private: vec![0; 1],
        });
        assert!(encode_request(&oversized).is_err());
    }

    fn responses() -> Vec<(Operation, Result<Reply, TpmError>)> {
        vec![
            (Operation::Seal, Ok(Reply::Sealed(sealed()))),
            (Operation::CheckLoads, Ok(Reply::Loads)),
            (
                Operation::Unseal,
                Ok(Reply::Unsealed(Zeroizing::new(vec![9; SECRET_LEN]))),
            ),
            (
                Operation::Counters,
                Ok(Reply::Counters(DictionaryAttack {
                    failures: 2,
                    max_failures: 32,
                    recovery_seconds: 600,
                })),
            ),
            (Operation::Unseal, Err(TpmError::AuthFail)),
            (Operation::Unseal, Err(TpmError::Lockout)),
            (Operation::Seal, Err(TpmError::NoDevice("no TPM".into()))),
            (
                Operation::Seal,
                Err(TpmError::Unavailable("join tss".into())),
            ),
            (
                Operation::CheckLoads,
                Err(TpmError::NotThisTpm("integrity".into())),
            ),
            (
                Operation::CheckLoads,
                Err(TpmError::Malformed("public".into())),
            ),
            (Operation::Counters, Err(TpmError::Failed("bus".into()))),
        ]
    }

    fn same_response(a: &Result<Reply, TpmError>, b: &Result<Reply, TpmError>) -> bool {
        match (a, b) {
            (Ok(Reply::Sealed(x)), Ok(Reply::Sealed(y))) => x == y,
            (Ok(Reply::Loads), Ok(Reply::Loads)) => true,
            (Ok(Reply::Unsealed(x)), Ok(Reply::Unsealed(y))) => x[..] == y[..],
            (Ok(Reply::Counters(x)), Ok(Reply::Counters(y))) => x == y,
            (Err(x), Err(y)) => x == y,
            _ => false,
        }
    }

    #[test]
    fn every_response_round_trips_and_truncations_are_refused() {
        for (operation, response) in responses() {
            let payload = encode_response(&response).unwrap();
            let decoded = decode_response(operation, &payload).unwrap();
            assert!(same_response(&response, &decoded), "{response:?}");
            for len in 0..payload.len() {
                assert!(
                    decode_response(operation, &payload[..len]).is_err(),
                    "{response:?} cut at {len}"
                );
            }
            let mut longer = payload.to_vec();
            longer.push(0);
            assert!(decode_response(operation, &longer).is_err());
        }
    }

    #[test]
    fn a_response_is_read_for_the_operation_that_was_asked() {
        // A helper answering an unseal with counters (12 bytes) is not believed.
        let counters = encode_response(&Ok(Reply::Counters(DictionaryAttack {
            failures: 0,
            max_failures: 32,
            recovery_seconds: 1,
        })))
        .unwrap();
        assert!(decode_response(Operation::Unseal, &counters).is_err());
        assert!(decode_response(Operation::Seal, &counters).is_err());
        assert!(decode_response(Operation::CheckLoads, &counters).is_err());
    }

    #[test]
    fn hostile_responses_are_refused() {
        assert!(
            decode_response(
                Operation::Counters,
                &[2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]
            )
            .is_err()
        );
        assert!(
            decode_response(Operation::CheckLoads, &[1, 8]).is_err(),
            "unknown status"
        );
        // Unsealed secrets of zero or too many bytes.
        assert!(decode_response(Operation::Unseal, &[1, 0, 0]).is_err());
        let mut long = vec![1, 0, 65];
        long.extend([0; 65]);
        assert!(decode_response(Operation::Unseal, &long).is_err());
        // Messages that are too long, not UTF-8 or carry control characters.
        let mut too_long = vec![1, 7];
        too_long.extend(((MAX_MESSAGE_LEN + 1) as u16).to_le_bytes());
        too_long.extend(vec![b'a'; MAX_MESSAGE_LEN + 1]);
        assert!(decode_response(Operation::Seal, &too_long).is_err());
        assert!(decode_response(Operation::Seal, &[1, 7, 2, 0, 0xff, 0xfe]).is_err());
        assert!(decode_response(Operation::Seal, &[1, 7, 2, 0, b'a', 0x1b]).is_err());
    }

    #[test]
    fn long_or_odd_error_messages_are_cut_and_cleaned_when_written() {
        let message = format!("{}\u{1b}[31m", "é".repeat(MAX_MESSAGE_LEN));
        let payload = encode_response(&Err(TpmError::Failed(message))).unwrap();
        match decode_response(Operation::Seal, &payload).unwrap() {
            Err(TpmError::Failed(text)) => {
                assert!(text.len() <= MAX_MESSAGE_LEN);
                assert!(!text.chars().any(char::is_control));
            }
            other => panic!("expected a failure, got {other:?}"),
        }
    }

    #[test]
    fn frames_are_bounded_before_the_payload_is_read() {
        let mut buffer = Vec::new();
        write_frame(&mut buffer, &[1, 4]).unwrap();
        assert_eq!(buffer, [2, 0, 0, 0, 1, 4]);
        assert_eq!(
            read_frame(&mut buffer.as_slice()).unwrap().as_slice(),
            &[1, 4]
        );
        // A length beyond the maximum is refused without reading (or allocating) more.
        let mut huge = ((MAX_FRAME + 1) as u32).to_le_bytes().to_vec();
        huge.extend([0; 16]);
        assert!(read_frame(&mut huge.as_slice()).is_err());
        assert!(
            read_frame(&mut [0u8, 0, 0, 0].as_slice()).is_err(),
            "empty frame"
        );
        assert!(
            read_frame(&mut [4u8, 0, 0, 0, 1].as_slice()).is_err(),
            "short payload"
        );
        assert!(
            read_frame(&mut [4u8, 0].as_slice()).is_err(),
            "short length"
        );
        assert!(write_frame(&mut Vec::new(), &[]).is_err());
        assert!(write_frame(&mut Vec::new(), &vec![0; MAX_FRAME + 1]).is_err());
    }

    #[test]
    fn debug_output_of_messages_shows_no_secret() {
        let printed = format!(
            "{:?} {:?}",
            requests(),
            Reply::Unsealed(Zeroizing::new(vec![0xAB; 32]))
        );
        assert!(
            !printed.contains("171") && !printed.to_lowercase().contains("ab,"),
            "{printed}"
        );
        assert!(printed.contains("[redacted]"));
    }
}
