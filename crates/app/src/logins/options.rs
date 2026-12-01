//! The saved passwords' own options: whether logins are saved while the keyring is
//! locked (`queue`) and whether user-name hints are shown while it is locked (`hints`).
//!
//! Design constraint: the options are sealed under the keyring (`<keyring>.options`,
//! context [`CONTEXT`]), not kept in the settings file, so a program that can write the
//! profile cannot turn hints on behind the user's back. While the keyring is locked the
//! browser goes by what is on disk instead: the inbox key file for saving and the hints'
//! salt file for hints, and neither is written while the option is off.
//!
//! ```text
//! magic    8   "NLKROPT\0"
//! version  2   1
//! flags    1   bit 0: save while locked; bit 1: user-name hints; others zero
//! ```

use super::record::Reader;

const MAGIC: &[u8; 8] = b"NLKROPT\0";
const VERSION: u16 = 1;
const SAVE_WHILE_LOCKED: u8 = 1;
const HINTS: u8 = 2;

/// The sealing context of the options.
pub const CONTEXT: &[u8] = b"saved passwords options v1";

/// The saved passwords' options.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Options {
    /// A login saved while the keyring is locked is sealed to its inbox key.
    pub save_while_locked: bool,
    /// The login dropdown shows user-name hints while the keyring is locked.
    pub hints: bool,
}

impl Default for Options {
    /// Saving while locked is on (it reveals nothing and loses no login); hints are
    /// off (they make a dictionary attack on the sites possible).
    fn default() -> Options {
        Options {
            save_while_locked: true,
            hints: false,
        }
    }
}

impl Options {
    pub fn encode(&self) -> Vec<u8> {
        let mut out = MAGIC.to_vec();
        out.extend_from_slice(&VERSION.to_le_bytes());
        out.push(
            u8::from(self.save_while_locked) * SAVE_WHILE_LOCKED + u8::from(self.hints) * HINTS,
        );
        out
    }

    /// Parses the options strictly.
    ///
    /// # Errors
    /// Wrong size, magic, version or unknown flags.
    pub fn decode(bytes: &[u8]) -> Result<Options, String> {
        if bytes.len() != 11 {
            return Err(format!("the options have {} bytes, not 11", bytes.len()));
        }
        let mut r = Reader {
            rest: bytes,
            what: "the options",
        };
        if r.take(8, "magic")? != MAGIC {
            return Err("the options do not start with their magic".into());
        }
        let version = r.u16("version")?;
        if version != VERSION {
            return Err(format!(
                "the options have format version {version}, which this build does not read"
            ));
        }
        let flags = r.take(1, "flags")?[0];
        if flags & !(SAVE_WHILE_LOCKED | HINTS) != 0 {
            return Err("the options have flags this build does not know".into());
        }
        Ok(Options {
            save_while_locked: flags & SAVE_WHILE_LOCKED != 0,
            hints: flags & HINTS != 0,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saving_while_locked_is_on_and_hints_are_off_by_default() {
        assert_eq!(
            Options::default(),
            Options {
                save_while_locked: true,
                hints: false
            }
        );
    }

    #[test]
    fn options_match_the_format_and_refuse_hostile_input() {
        let both = Options {
            save_while_locked: true,
            hints: true,
        };
        assert_eq!(both.encode(), b"NLKROPT\0\x01\x00\x03");
        for options in [
            both,
            Options::default(),
            Options {
                save_while_locked: false,
                hints: false,
            },
        ] {
            assert_eq!(Options::decode(&options.encode()).unwrap(), options);
        }
        assert!(Options::decode(b"NLKROPT\0\x01\x00\x07").is_err());
        assert!(Options::decode(b"NLKROPT\0\x02\x00\x01").is_err());
        assert!(Options::decode(b"NLKROPX\0\x01\x00\x01").is_err());
        assert!(Options::decode(b"NLKROPT\0\x01\x00").is_err());
        assert!(Options::decode(b"NLKROPT\0\x01\x00\x01\x00").is_err());
    }
}
