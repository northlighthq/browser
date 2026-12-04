//! The small part of DER (ITU-T X.690) that Firefox's key database and logins use:
//! sequences, octet strings, object identifiers, integers and NULL, with definite
//! lengths. Every length is checked against the input; anything else is an error.

/// Tags read here.
pub const SEQUENCE: u8 = 0x30;
pub const OCTET_STRING: u8 = 0x04;
pub const OID: u8 = 0x06;
pub const INTEGER: u8 = 0x02;
pub const NULL: u8 = 0x05;

/// A cursor over DER elements.
#[derive(Debug, Clone, Copy)]
pub struct Reader<'a> {
    data: &'a [u8],
}

impl<'a> Reader<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Reader { data }
    }

    pub fn is_empty(&self) -> bool {
        self.data.is_empty()
    }

    /// The next element: its tag and contents.
    pub fn any(&mut self) -> Option<(u8, &'a [u8])> {
        let (&tag, rest) = self.data.split_first()?;
        let (&first, mut rest) = rest.split_first()?;
        let len = if first < 0x80 {
            first as usize
        } else {
            let count = (first & 0x7f) as usize;
            // Indefinite lengths (0x80) are not DER; four length bytes are plenty.
            if count == 0 || count > 4 {
                return None;
            }
            let (bytes, after) = rest.split_at_checked(count)?;
            rest = after;
            bytes.iter().fold(0usize, |n, b| (n << 8) | *b as usize)
        };
        let (contents, after) = rest.split_at_checked(len)?;
        self.data = after;
        Some((tag, contents))
    }

    /// The next element, which must have `tag`.
    pub fn expect(&mut self, tag: u8) -> Option<&'a [u8]> {
        match self.any()? {
            (t, contents) if t == tag => Some(contents),
            _ => None,
        }
    }

    /// The next element as a sequence to read from.
    pub fn sequence(&mut self) -> Option<Reader<'a>> {
        self.expect(SEQUENCE).map(Reader::new)
    }

    /// The next element as a non-negative integer that fits in `u32`.
    pub fn small_uint(&mut self) -> Option<u32> {
        uint(self.expect(INTEGER)?)
    }
}

/// The contents of an INTEGER as a non-negative number that fits in `u32`.
pub fn uint(contents: &[u8]) -> Option<u32> {
    let bytes = match contents {
        [0, rest @ ..] if !rest.is_empty() => rest,
        [b, ..] if b & 0x80 != 0 => return None,
        b => b,
    };
    if bytes.is_empty() || bytes.len() > 4 {
        return None;
    }
    Some(bytes.iter().fold(0u32, |n, b| (n << 8) | *b as u32))
}

/// Encodes an object identifier's contents from its arcs, for comparing.
pub fn oid(arcs: &[u32]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut push = |mut v: u32| {
        let mut bytes = vec![(v & 0x7f) as u8];
        v >>= 7;
        while v > 0 {
            bytes.push(0x80 | (v & 0x7f) as u8);
            v >>= 7;
        }
        bytes.reverse();
        out.extend(bytes);
    };
    if let [a, b, rest @ ..] = arcs {
        push(a * 40 + b);
        for &arc in rest {
            push(arc);
        }
    }
    out
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Encodes one element.
    pub(crate) fn tlv(tag: u8, contents: &[u8]) -> Vec<u8> {
        let mut out = vec![tag];
        let len = contents.len();
        if len < 0x80 {
            out.push(len as u8);
        } else if len < 0x100 {
            out.extend([0x81, len as u8]);
        } else {
            out.extend([0x82, (len >> 8) as u8, len as u8]);
        }
        out.extend(contents);
        out
    }

    pub(crate) fn seq(parts: &[Vec<u8>]) -> Vec<u8> {
        tlv(SEQUENCE, &parts.concat())
    }

    pub(crate) fn int(v: u32) -> Vec<u8> {
        let mut bytes: Vec<u8> = v
            .to_be_bytes()
            .into_iter()
            .skip_while(|b| *b == 0)
            .collect();
        if bytes.first().is_none_or(|b| b & 0x80 != 0) {
            bytes.insert(0, 0);
        }
        tlv(INTEGER, &bytes)
    }

    #[test]
    fn elements_and_lengths_are_read() {
        let data = seq(&[
            tlv(OCTET_STRING, &[1, 2, 3]),
            int(10_000),
            tlv(OCTET_STRING, &[7; 300]),
        ]);
        let mut outer = Reader::new(&data);
        let mut inner = outer.sequence().unwrap();
        assert!(outer.is_empty());
        assert_eq!(inner.expect(OCTET_STRING), Some(&[1u8, 2, 3][..]));
        assert_eq!(inner.small_uint(), Some(10_000));
        assert_eq!(inner.expect(OCTET_STRING).map(<[u8]>::len), Some(300));
        assert!(inner.any().is_none());
    }

    #[test]
    fn malformed_elements_are_refused() {
        for bad in [
            &[][..],
            &[0x30][..],
            &[0x30, 0x05, 1, 2][..],
            &[0x30, 0x80, 0, 0][..],
            &[0x30, 0x85, 1, 1, 1, 1, 1][..],
            &[0x30, 0x82, 0xff][..],
        ] {
            assert!(Reader::new(bad).any().is_none(), "{bad:?}");
        }
        assert_eq!(Reader::new(&tlv(INTEGER, &[0x80])).small_uint(), None);
        assert_eq!(Reader::new(&tlv(INTEGER, &[])).small_uint(), None);
        assert_eq!(
            Reader::new(&tlv(INTEGER, &[1, 2, 3, 4, 5])).small_uint(),
            None
        );
        assert_eq!(Reader::new(&tlv(OCTET_STRING, &[1])).small_uint(), None);
    }

    #[test]
    fn object_identifiers_encode_as_in_x690() {
        // 1.2.840.113549.1.5.13 (PBES2).
        assert_eq!(
            oid(&[1, 2, 840, 113_549, 1, 5, 13]),
            [0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x05, 0x0d]
        );
    }
}
