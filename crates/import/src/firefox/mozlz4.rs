//! Firefox's `mozlz4` files (`sessionstore.jsonlz4`, `search.json.mozlz4`): the magic
//! `mozLz40\0`, the decompressed size as a 32-bit little-endian number, and one LZ4
//! block (the LZ4 block format, without frame).
//!
//! The decoder checks every length against its input and the declared size, so a
//! damaged or hostile file ends in an error, never in a read or write out of bounds
//! or an allocation larger than `MAX_SIZE`.

use crate::Error;
use zeroize::Zeroizing;

const MAGIC: &[u8; 8] = b"mozLz40\0";
/// Largest decompressed size accepted.
pub const MAX_SIZE: usize = 256 * 1024 * 1024;

/// The decompressed contents of a mozlz4 file. The buffer is zeroed when dropped: a
/// session holds addresses and form data.
pub fn decompress(file: &[u8]) -> Result<Zeroizing<Vec<u8>>, Error> {
    let bad = |why: &str| Error(format!("the compressed file is damaged: {why}"));
    let rest = file
        .strip_prefix(MAGIC.as_slice())
        .ok_or_else(|| Error("the file is not in Firefox's compressed format".into()))?;
    let (size, input) = rest
        .split_first_chunk::<4>()
        .ok_or_else(|| bad("no size"))?;
    let size = u32::from_le_bytes(*size) as usize;
    if size > MAX_SIZE {
        return Err(bad("it claims to hold more than the importer reads"));
    }
    let mut out = Zeroizing::new(Vec::with_capacity(size));
    let mut i = 0;
    let length = |i: &mut usize, base: usize| -> Result<usize, Error> {
        let mut len = base;
        if base == 15 {
            loop {
                let byte = *input
                    .get(*i)
                    .ok_or_else(|| bad("a length runs past the end"))?;
                *i += 1;
                len = len
                    .checked_add(byte as usize)
                    .ok_or_else(|| bad("a length overflows"))?;
                if byte != 255 {
                    break;
                }
            }
        }
        Ok(len)
    };
    while let Some(&token) = input.get(i) {
        i += 1;
        let literals = length(&mut i, (token >> 4) as usize)?;
        let end = i
            .checked_add(literals)
            .ok_or_else(|| bad("a length overflows"))?;
        let chunk = input
            .get(i..end)
            .ok_or_else(|| bad("literals run past the end"))?;
        if out.len() + chunk.len() > size {
            return Err(bad("it holds more than its declared size"));
        }
        out.extend_from_slice(chunk);
        i = end;
        if i == input.len() {
            break;
        }
        let offset = u16::from_le_bytes([
            *input
                .get(i)
                .ok_or_else(|| bad("an offset runs past the end"))?,
            *input
                .get(i + 1)
                .ok_or_else(|| bad("an offset runs past the end"))?,
        ]) as usize;
        i += 2;
        if offset == 0 || offset > out.len() {
            return Err(bad("a match points before the start"));
        }
        let matched = length(&mut i, (token & 15) as usize)?
            .checked_add(4)
            .ok_or_else(|| bad("a length overflows"))?;
        if out.len() + matched > size {
            return Err(bad("it holds more than its declared size"));
        }
        let start = out.len() - offset;
        // Byte by byte: a match may overlap the bytes it produces.
        for k in 0..matched {
            let byte = *out
                .get(start + k)
                .ok_or_else(|| bad("a match points before the start"))?;
            out.push(byte);
        }
    }
    if out.len() != size {
        return Err(bad("it holds less than its declared size"));
    }
    Ok(out)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A mozlz4 file of `data` stored as one run of literals (valid LZ4, uncompressed).
    pub(crate) fn literal(data: &[u8]) -> Vec<u8> {
        let mut out = MAGIC.to_vec();
        out.extend((data.len() as u32).to_le_bytes());
        if data.len() < 15 {
            out.push((data.len() as u8) << 4);
        } else {
            out.push(0xF0);
            let mut rest = data.len() - 15;
            while rest >= 255 {
                out.push(255);
                rest -= 255;
            }
            out.push(rest as u8);
        }
        out.extend(data);
        out
    }

    #[test]
    fn literals_and_overlapping_matches_decode() {
        assert_eq!(&**decompress(&literal(b"hello")).unwrap(), b"hello");
        let long = vec![b'x'; 1000];
        assert_eq!(&**decompress(&literal(&long)).unwrap(), &long[..]);
        // "ab" then a match of 6 at offset 2: "abababab", then the final literal "!".
        let mut file = MAGIC.to_vec();
        file.extend(9u32.to_le_bytes());
        file.extend([0x22, b'a', b'b', 2, 0, 0x10, b'!']);
        assert_eq!(&**decompress(&file).unwrap(), b"abababab!");
    }

    #[test]
    fn damaged_files_are_errors() {
        assert!(decompress(b"").is_err());
        assert!(decompress(b"mozLz40\0").is_err());
        assert!(decompress(b"notmagic\x05\0\0\0\x50hello").is_err());
        // Declared size too large, too small, larger than the content.
        let mut huge = MAGIC.to_vec();
        huge.extend(u32::MAX.to_le_bytes());
        assert!(decompress(&huge).is_err());
        let mut small = literal(b"hello");
        small[8] = 3;
        assert!(decompress(&small).is_err());
        let mut short = literal(b"hello");
        short[8] = 9;
        assert!(decompress(&short).is_err());
        // An offset of zero and one before the start.
        for offset in [[0u8, 0u8], [9, 0]] {
            let mut file = MAGIC.to_vec();
            file.extend(9u32.to_le_bytes());
            file.extend([0x22, b'a', b'b', offset[0], offset[1], 0x10, b'!']);
            assert!(decompress(&file).is_err());
        }
        // Every truncation of a valid file fails cleanly.
        let valid = literal(&[7u8; 300]);
        for cut in 0..valid.len() {
            assert!(decompress(&valid[..cut]).is_err(), "{cut}");
        }
        // A run of 255 length bytes that never ends.
        let mut endless = MAGIC.to_vec();
        endless.extend(100u32.to_le_bytes());
        endless.push(0xF0);
        endless.extend([255u8; 64]);
        assert!(decompress(&endless).is_err());
    }
}
