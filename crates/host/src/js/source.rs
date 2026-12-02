//! What the JavaScript host accepts as a plugin's module: source text, never bytecode
//! (ADR 0018, Consequences; `docs/plugins/host-api.md`, section 1.1).
//!
//! QuickJS loads bytecode without checking it, so a package that could hand the engine
//! bytecode could hand it memory corruption. The host therefore treats every module as
//! text and compiles it itself. This check refuses, before the parser sees them, bytes
//! that cannot be a module's source: they are not UTF-8, or hold a control character
//! that source text has no use for. QuickJS bytecode starts with a version byte below
//! 0x20 and holds NUL bytes, so it never passes; a parser fed it anyway would find a
//! syntax error, but the refusal does not rely on that.

use std::fmt;

/// Why bytes are not a module's source. Never repeats the bytes, which come from a
/// package.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceError {
    Empty,
    /// Not UTF-8; the offset of the first byte that is not.
    NotUtf8(usize),
    /// A control character other than tab, line feed, vertical tab, form feed and
    /// carriage return, at this byte offset. NUL is one.
    Control(usize),
}

impl fmt::Display for SourceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => f.write_str("the module is empty"),
            Self::NotUtf8(at) => write!(f, "the module is not UTF-8 text (byte {at})"),
            Self::Control(at) => write!(
                f,
                "the module holds a control character at byte {at}: it is not source text"
            ),
        }
    }
}

impl std::error::Error for SourceError {}

/// The module's source, or why the bytes are not one.
pub fn check(bytes: &[u8]) -> Result<&str, SourceError> {
    if bytes.is_empty() {
        return Err(SourceError::Empty);
    }
    let text = std::str::from_utf8(bytes).map_err(|e| SourceError::NotUtf8(e.valid_up_to()))?;
    // Whitespace the language defines among the C0 controls (ECMA-262, sections 12.2
    // and 12.3): tab, vertical tab, form feed, line feed and carriage return.
    let allowed = |b: u8| matches!(b, b'\t' | b'\n' | 0x0b | 0x0c | b'\r');
    if let Some(at) = text.bytes().position(|b| b < 0x20 && !allowed(b)) {
        return Err(SourceError::Control(at));
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_module_source_with_every_kind_of_whitespace_and_any_script() {
        for source in [
            "export function start() {}\n",
            "\u{feff}export const a = 1;\r\n",
            "\tlet s = 'é漢字🙂';\x0b\x0c",
            "// \u{2028} and \u{2029} are line terminators\n",
            "x",
        ] {
            assert_eq!(check(source.as_bytes()), Ok(source), "{source:?}");
        }
    }

    #[test]
    fn refuses_empty_input() {
        assert_eq!(check(b""), Err(SourceError::Empty));
    }

    #[test]
    fn refuses_bytes_that_are_not_utf8_where_they_start() {
        for (bytes, at) in [
            (&b"\xff"[..], 0),
            (b"let a = '\xc3';", 9),
            (b"ok\xed\xa0\x80", 2),               // a surrogate
            (b"\xc0\xaf", 0),                     // an overlong '/'
            (b"export {}; \xf4\x90\x80\x80", 11), // past U+10FFFF
        ] {
            assert_eq!(check(bytes), Err(SourceError::NotUtf8(at)), "{bytes:?}");
        }
    }

    #[test]
    fn refuses_nul_and_every_other_control_character_where_it_is() {
        for b in (0u8..0x20).filter(|b| !matches!(b, b'\t' | b'\n' | 0x0b | 0x0c | b'\r')) {
            let mut source = b"export const s = 'x';".to_vec();
            source.insert(18, b);
            assert_eq!(check(&source), Err(SourceError::Control(18)), "{b:#x}");
        }
    }

    #[test]
    fn refuses_input_that_starts_like_quickjs_bytecode() {
        // QuickJS-ng 0.18 writes its bytecode version, 29 (`BC_VERSION` in quickjs.c),
        // as the first byte. Real bytecode is sent to the host in `tests/js.rs`.
        let bytecode = [29u8, b'e', b'x', b'p', b'o', b'r', b't'];
        assert_eq!(check(&bytecode), Err(SourceError::Control(0)));
    }
}
