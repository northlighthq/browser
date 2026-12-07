//! Checks a background image the user chose before the browser keeps a copy
//! (ADR 0071).
//!
//! The file is hostile input: it can be anything with any name. The browser process
//! never decodes it. It reads only the container's header, enough to know the format
//! and the dimensions, and refuses everything else; the sandboxed renderer of the new
//! tab page decodes it, from the copy, served with the type found here. The limits keep
//! that decode bounded: at most [`MAX_BYTES`] on disk and [`MAX_PIXELS`] once decoded.

/// Largest image file kept, in bytes.
pub const MAX_BYTES: u64 = 16 * 1024 * 1024;
/// Largest side, in pixels.
pub const MAX_SIDE: u32 = 10_000;
/// Most pixels: about 144 MB once decoded to four bytes each.
pub const MAX_PIXELS: u64 = 36_000_000;
/// How far into a JPEG the size is looked for: metadata (EXIF, ICC profiles) comes
/// before it and can be long, but not longer than this in any camera's file.
const JPEG_SCAN: usize = 1024 * 1024;

/// The image formats kept, which every Chromium decodes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Png,
    Jpeg,
    Webp,
}

impl Format {
    /// The type the copy is served with.
    pub fn mime(self) -> &'static str {
        match self {
            Format::Png => "image/png",
            Format::Jpeg => "image/jpeg",
            Format::Webp => "image/webp",
        }
    }

    /// The extension of the copy's name.
    pub fn extension(self) -> &'static str {
        match self {
            Format::Png => "png",
            Format::Jpeg => "jpg",
            Format::Webp => "webp",
        }
    }

    /// The format a copy's extension names.
    pub fn from_extension(extension: &str) -> Option<Format> {
        [Format::Png, Format::Jpeg, Format::Webp]
            .into_iter()
            .find(|f| f.extension() == extension)
    }
}

/// What the header says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Header {
    pub format: Format,
    pub width: u32,
    pub height: u32,
}

/// Why an image is not kept, in words for the user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    TooLarge,
    NotAnImage,
    Truncated,
    BadSize { width: u32, height: u32 },
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Refusal::TooLarge => write!(f, "the file is larger than {} MiB", MAX_BYTES >> 20),
            Refusal::NotAnImage => f.write_str("the file is not a PNG, JPEG or WebP image"),
            Refusal::Truncated => f.write_str("the image file is cut short"),
            Refusal::BadSize { width, height } => write!(
                f,
                "the image is {width} by {height} pixels; images up to {MAX_SIDE} pixels a \
                 side and {} megapixels are used",
                MAX_PIXELS / 1_000_000
            ),
        }
    }
}

/// The format and dimensions of the image in `bytes` (the whole file), checked against
/// the limits.
pub fn check(bytes: &[u8]) -> Result<Header, Refusal> {
    if bytes.len() as u64 > MAX_BYTES {
        return Err(Refusal::TooLarge);
    }
    let header = if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        png(bytes)?
    } else if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        jpeg(bytes)?
    } else if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        webp(bytes)?
    } else {
        return Err(Refusal::NotAnImage);
    };
    let (width, height) = (header.width, header.height);
    if width == 0
        || height == 0
        || width > MAX_SIDE
        || height > MAX_SIDE
        || u64::from(width) * u64::from(height) > MAX_PIXELS
    {
        return Err(Refusal::BadSize { width, height });
    }
    Ok(header)
}

fn be32(bytes: &[u8], at: usize) -> Result<u32, Refusal> {
    let b = bytes.get(at..at + 4).ok_or(Refusal::Truncated)?;
    Ok(u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
}

fn be16(bytes: &[u8], at: usize) -> Result<u16, Refusal> {
    let b = bytes.get(at..at + 2).ok_or(Refusal::Truncated)?;
    Ok(u16::from_be_bytes([b[0], b[1]]))
}

fn le16(bytes: &[u8], at: usize) -> Result<u16, Refusal> {
    let b = bytes.get(at..at + 2).ok_or(Refusal::Truncated)?;
    Ok(u16::from_le_bytes([b[0], b[1]]))
}

fn le24(bytes: &[u8], at: usize) -> Result<u32, Refusal> {
    let b = bytes.get(at..at + 3).ok_or(Refusal::Truncated)?;
    Ok(u32::from_le_bytes([b[0], b[1], b[2], 0]))
}

/// PNG: the signature, then the `IHDR` chunk first, 13 bytes long (PNG specification,
/// section 11.2.2).
fn png(bytes: &[u8]) -> Result<Header, Refusal> {
    if bytes.get(12..16).ok_or(Refusal::Truncated)? != b"IHDR" || be32(bytes, 8)? != 13 {
        return Err(Refusal::NotAnImage);
    }
    Ok(Header {
        format: Format::Png,
        width: be32(bytes, 16)?,
        height: be32(bytes, 20)?,
    })
}

/// JPEG: markers after the start of image, each segment skipped by its length, until a
/// start of frame (`SOF0`-`SOF15` but `DHT`, `JPG` and `DAC`), which holds the height
/// and then the width (ITU T.81, B.2.2). A start of scan or the end of the image before
/// it means there is no frame header.
fn jpeg(bytes: &[u8]) -> Result<Header, Refusal> {
    let end = bytes.len().min(JPEG_SCAN);
    let mut at = 2;
    loop {
        if at >= end {
            return Err(Refusal::Truncated);
        }
        if bytes[at] != 0xff {
            return Err(Refusal::NotAnImage);
        }
        // Any number of 0xff fill bytes may come before a marker.
        while at < end && bytes[at] == 0xff {
            at += 1;
        }
        let marker = *bytes.get(at).ok_or(Refusal::Truncated)?;
        at += 1;
        match marker {
            // Markers without a segment: TEM and the restart markers.
            0x01 | 0xd0..=0xd7 => continue,
            // End of image or start of scan before any frame header.
            0xd9 | 0xda => return Err(Refusal::NotAnImage),
            0xc0..=0xcf if !matches!(marker, 0xc4 | 0xc8 | 0xcc) => {
                return Ok(Header {
                    format: Format::Jpeg,
                    height: u32::from(be16(bytes, at + 3)?),
                    width: u32::from(be16(bytes, at + 5)?),
                });
            }
            _ => {
                let length = usize::from(be16(bytes, at)?);
                // The length counts its own two bytes.
                if length < 2 {
                    return Err(Refusal::NotAnImage);
                }
                at += length;
            }
        }
    }
}

/// WebP: the first chunk after the RIFF header is `VP8 ` (lossy: the frame's 14-bit
/// sizes after the start code), `VP8L` (lossless: 14-bit sizes less one after the
/// signature byte) or `VP8X` (extended: 24-bit canvas sizes less one), per RFC 9649.
fn webp(bytes: &[u8]) -> Result<Header, Refusal> {
    let chunk = bytes.get(12..16).ok_or(Refusal::Truncated)?;
    let (width, height) = match chunk {
        b"VP8 " => {
            if bytes.get(23..26).ok_or(Refusal::Truncated)? != [0x9d, 0x01, 0x2a] {
                return Err(Refusal::NotAnImage);
            }
            (
                u32::from(le16(bytes, 26)? & 0x3fff),
                u32::from(le16(bytes, 28)? & 0x3fff),
            )
        }
        b"VP8L" => {
            if *bytes.get(20).ok_or(Refusal::Truncated)? != 0x2f {
                return Err(Refusal::NotAnImage);
            }
            let b = bytes.get(21..25).ok_or(Refusal::Truncated)?;
            let bits = u32::from_le_bytes([b[0], b[1], b[2], b[3]]);
            ((bits & 0x3fff) + 1, ((bits >> 14) & 0x3fff) + 1)
        }
        b"VP8X" => (le24(bytes, 24)? + 1, le24(bytes, 27)? + 1),
        _ => return Err(Refusal::NotAnImage),
    };
    Ok(Header {
        format: Format::Webp,
        width,
        height,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png_of(width: u32, height: u32) -> Vec<u8> {
        let mut b = b"\x89PNG\r\n\x1a\n".to_vec();
        b.extend_from_slice(&13u32.to_be_bytes());
        b.extend_from_slice(b"IHDR");
        b.extend_from_slice(&width.to_be_bytes());
        b.extend_from_slice(&height.to_be_bytes());
        b.extend_from_slice(&[8, 6, 0, 0, 0, 0, 0, 0, 0]);
        b
    }

    /// A JPEG start with an APP0 segment of `app_len` bytes before a SOF2 frame header.
    fn jpeg_of(width: u16, height: u16, app_len: u16) -> Vec<u8> {
        let mut b = vec![0xff, 0xd8, 0xff, 0xe0];
        b.extend_from_slice(&app_len.to_be_bytes());
        b.extend(std::iter::repeat_n(0u8, usize::from(app_len) - 2));
        // Fill bytes before the next marker are allowed.
        b.extend_from_slice(&[0xff, 0xff, 0xc2, 0x00, 0x11, 0x08]);
        b.extend_from_slice(&height.to_be_bytes());
        b.extend_from_slice(&width.to_be_bytes());
        b.extend_from_slice(&[3, 1, 0x22, 0]);
        b
    }

    fn webp_of(chunk: &[u8; 4], payload: &[u8]) -> Vec<u8> {
        let mut b = b"RIFF\0\0\0\0WEBP".to_vec();
        b.extend_from_slice(chunk);
        b.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        b.extend_from_slice(payload);
        b
    }

    #[test]
    fn reads_the_size_of_each_format() {
        assert_eq!(
            check(&png_of(1920, 1080)),
            Ok(Header {
                format: Format::Png,
                width: 1920,
                height: 1080
            })
        );
        assert_eq!(
            check(&jpeg_of(4000, 3000, 16)),
            Ok(Header {
                format: Format::Jpeg,
                width: 4000,
                height: 3000
            })
        );
        // Lossy: frame tag, start code, 14-bit sizes with 2 scale bits above them.
        let lossy = webp_of(
            b"VP8 ",
            &[0, 0, 0, 0x9d, 0x01, 0x2a, 0x80, 0x47, 0x38, 0xc4],
        );
        assert_eq!(
            check(&lossy).map(|h| (h.width, h.height)),
            Ok((0x780, 0x438))
        );
        // Lossless: 1920 x 1080 as sizes less one in 14 bits each.
        let bits: u32 = 1919 | (1079 << 14);
        let mut payload = vec![0x2f];
        payload.extend_from_slice(&bits.to_le_bytes());
        assert_eq!(
            check(&webp_of(b"VP8L", &payload)).map(|h| (h.width, h.height)),
            Ok((1920, 1080))
        );
        // Extended: flags, reserved, then 24-bit sizes less one.
        let mut payload = vec![0, 0, 0, 0];
        payload.extend_from_slice(&[0x7f, 0x07, 0x00, 0x37, 0x04, 0x00]);
        assert_eq!(
            check(&webp_of(b"VP8X", &payload)).map(|h| (h.width, h.height)),
            Ok((1920, 1080))
        );
    }

    #[test]
    fn a_jpeg_with_long_metadata_before_its_frame_is_read() {
        assert_eq!(
            check(&jpeg_of(800, 600, 60_000)).map(|h| (h.width, h.height)),
            Ok((800, 600))
        );
    }

    #[test]
    fn other_files_are_not_images() {
        for bytes in [
            &b""[..],
            b"GIF89a\x01\x00\x01\x00",
            b"<svg xmlns='http://www.w3.org/2000/svg'/>",
            b"%PDF-1.7",
            b"RIFF\0\0\0\0WAVEfmt ",
            b"\x7fELF\x02\x01\x01",
        ] {
            assert_eq!(check(bytes), Err(Refusal::NotAnImage), "{bytes:?}");
        }
    }

    #[test]
    fn cut_files_are_refused_without_reading_past_their_end() {
        let png = png_of(10, 10);
        for len in 8..24 {
            assert!(check(&png[..len]).is_err(), "png cut at {len}");
        }
        let jpeg = jpeg_of(10, 10, 16);
        for len in 3..jpeg.len() - 4 {
            assert!(check(&jpeg[..len]).is_err(), "jpeg cut at {len}");
        }
        let webp = webp_of(b"VP8X", &[0; 10]);
        for len in 12..webp.len() - 1 {
            assert!(check(&webp[..len]).is_err(), "webp cut at {len}");
        }
    }

    #[test]
    fn a_png_without_its_header_chunk_first_is_refused() {
        let mut png = png_of(10, 10);
        png[12..16].copy_from_slice(b"tEXt");
        assert_eq!(check(&png), Err(Refusal::NotAnImage));
        let mut png = png_of(10, 10);
        png[8..12].copy_from_slice(&14u32.to_be_bytes());
        assert_eq!(check(&png), Err(Refusal::NotAnImage));
    }

    #[test]
    fn hostile_jpeg_segments_end_the_scan() {
        // A segment length below its own two bytes would loop in place.
        assert_eq!(
            check(&[0xff, 0xd8, 0xff, 0xe0, 0x00, 0x01, 0xff, 0xc0]),
            Err(Refusal::NotAnImage)
        );
        // A length pointing past the end.
        assert_eq!(
            check(&[0xff, 0xd8, 0xff, 0xe1, 0xff, 0xff, 0x00]),
            Err(Refusal::Truncated)
        );
        // A scan before any frame header.
        assert_eq!(
            check(&[0xff, 0xd8, 0xff, 0xda, 0x00, 0x02]),
            Err(Refusal::NotAnImage)
        );
        // Garbage where a marker belongs.
        assert_eq!(
            check(&[0xff, 0xd8, 0xff, 0xe0, 0x00, 0x02, 0x41]),
            Err(Refusal::NotAnImage)
        );
        // Only fill bytes.
        let mut fill = vec![0xff, 0xd8];
        fill.extend(std::iter::repeat_n(0xff, 4096));
        assert_eq!(check(&fill), Err(Refusal::Truncated));
        // DHT is not a frame header, even though its code is among them.
        assert!(check(&[0xff, 0xd8, 0xff, 0xc4, 0x00, 0x02]).is_err());
    }

    #[test]
    fn a_frame_header_beyond_the_scanned_start_is_not_looked_for() {
        // Segments of the largest length until past the scanned megabyte.
        let mut b = vec![0xff, 0xd8];
        while b.len() < JPEG_SCAN + 70_000 {
            b.extend_from_slice(&[0xff, 0xe1, 0xff, 0xff]);
            b.extend(std::iter::repeat_n(0u8, 0xffff - 2));
        }
        b.extend_from_slice(&[0xff, 0xc0, 0x00, 0x11, 0x08, 0x00, 0x10, 0x00, 0x10]);
        assert_eq!(check(&b), Err(Refusal::Truncated));
    }

    #[test]
    fn sizes_outside_the_limits_are_refused_naming_them() {
        for (w, h) in [
            (0, 10),
            (10, 0),
            (MAX_SIDE + 1, 10),
            (10, MAX_SIDE + 1),
            (u32::MAX, u32::MAX),
            // Each side allowed, the area not.
            (MAX_SIDE, MAX_SIDE),
        ] {
            assert_eq!(
                check(&png_of(w, h)),
                Err(Refusal::BadSize {
                    width: w,
                    height: h
                })
            );
        }
        assert!(check(&png_of(MAX_SIDE, 3600)).is_ok());
        let message = Refusal::BadSize {
            width: 0,
            height: 5,
        }
        .to_string();
        assert!(message.contains("0 by 5"), "{message}");
    }

    #[test]
    fn a_file_over_the_size_limit_is_refused_before_it_is_read() {
        let mut big = png_of(10, 10);
        big.resize(usize::try_from(MAX_BYTES).unwrap() + 1, 0);
        assert_eq!(check(&big), Err(Refusal::TooLarge));
    }

    #[test]
    fn copies_are_named_and_served_by_their_format() {
        for format in [Format::Png, Format::Jpeg, Format::Webp] {
            assert_eq!(Format::from_extension(format.extension()), Some(format));
            assert!(format.mime().starts_with("image/"));
        }
        assert_eq!(Format::from_extension("svg"), None);
        assert_eq!(Format::from_extension("JPG"), None);
    }
}
