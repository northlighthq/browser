//! The host's command line: `--ipc-fd=<n> --protocol=<n>`, and nothing else
//! (`docs/plugins/process-model.md`, section 2).
//!
//! The browser is the only caller, so anything unexpected (a missing, repeated or
//! unknown argument, a value that is not a plain decimal number) is refused rather than
//! guessed at: it means the host was started by something else.

use std::ffi::OsString;
use std::fmt;

/// What the browser passes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Args {
    /// The inherited socket to the browser. Above stderr: 0, 1 and 2 stay the null
    /// device and the browser's log pipe.
    pub ipc_fd: i32,
    /// The protocol version the browser speaks; the host refuses another.
    pub protocol: u32,
}

/// Why the command line was refused. Never repeats the argument itself, which came from
/// whoever started the process.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArgsError {
    /// An argument that is not one of the two, or not UTF-8.
    Unknown,
    Repeated(&'static str),
    Missing(&'static str),
    /// A value that is not a decimal number in range.
    Invalid(&'static str),
}

impl fmt::Display for ArgsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unknown => f.write_str("unexpected argument; the browser starts the plugin host"),
            Self::Repeated(name) => write!(f, "{name} given twice"),
            Self::Missing(name) => write!(f, "{name} is missing"),
            Self::Invalid(name) => write!(f, "{name} is not a valid number"),
        }
    }
}

impl std::error::Error for ArgsError {}

const IPC_FD: &str = "--ipc-fd";
const PROTOCOL: &str = "--protocol";

/// Parses the arguments after the program name.
pub fn parse(args: impl IntoIterator<Item = OsString>) -> Result<Args, ArgsError> {
    let mut ipc_fd = None;
    let mut protocol = None;
    for arg in args {
        let arg = arg.into_string().map_err(|_| ArgsError::Unknown)?;
        let (name, value) = arg.split_once('=').ok_or(ArgsError::Unknown)?;
        let (slot, name): (&mut Option<u32>, &'static str) = match name {
            IPC_FD => (&mut ipc_fd, IPC_FD),
            PROTOCOL => (&mut protocol, PROTOCOL),
            _ => return Err(ArgsError::Unknown),
        };
        if slot.is_some() {
            return Err(ArgsError::Repeated(name));
        }
        *slot = Some(number(value).ok_or(ArgsError::Invalid(name))?);
    }
    let ipc_fd = ipc_fd.ok_or(ArgsError::Missing(IPC_FD))?;
    let ipc_fd = i32::try_from(ipc_fd)
        .ok()
        .filter(|fd| *fd > 2)
        .ok_or(ArgsError::Invalid(IPC_FD))?;
    Ok(Args {
        ipc_fd,
        protocol: protocol.ok_or(ArgsError::Missing(PROTOCOL))?,
    })
}

/// A plain decimal number: digits only, no sign, no leading zero, fits in `u32`.
fn number(value: &str) -> Option<u32> {
    let plain = !value.is_empty()
        && value.bytes().all(|b| b.is_ascii_digit())
        && (value == "0" || !value.starts_with('0'));
    if !plain {
        return None;
    }
    value.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_strs(args: &[&str]) -> Result<Args, ArgsError> {
        parse(args.iter().map(OsString::from))
    }

    #[test]
    fn accepts_the_arguments_the_browser_passes_in_either_order() {
        let expected = Args {
            ipc_fd: 3,
            protocol: 1,
        };
        assert_eq!(parse_strs(&["--ipc-fd=3", "--protocol=1"]), Ok(expected));
        assert_eq!(parse_strs(&["--protocol=1", "--ipc-fd=3"]), Ok(expected));
    }

    #[test]
    fn refuses_missing_repeated_and_unknown_arguments() {
        assert_eq!(
            parse_strs(&["--protocol=1"]),
            Err(ArgsError::Missing(IPC_FD))
        );
        assert_eq!(
            parse_strs(&["--ipc-fd=3"]),
            Err(ArgsError::Missing(PROTOCOL))
        );
        assert_eq!(
            parse_strs(&["--ipc-fd=3", "--protocol=1", "--ipc-fd=3"]),
            Err(ArgsError::Repeated(IPC_FD))
        );
        for unknown in [
            &["--ipc-fd=3", "--protocol=1", "--"][..],
            &["--ipc-fd=3", "--protocol=1", "--workers=2"],
            &["--ipc-fd", "3", "--protocol=1"],
            &["--IPC-FD=3", "--protocol=1"],
            &["-ipc-fd=3", "--protocol=1"],
            &["--ipc-fd=3", "--protocol=1", "https://example.org"],
        ] {
            assert_eq!(parse_strs(unknown), Err(ArgsError::Unknown), "{unknown:?}");
        }
    }

    #[test]
    fn refuses_values_that_are_not_plain_numbers_or_name_a_standard_stream() {
        for value in [
            "",
            "-3",
            "+3",
            "03",
            " 3",
            "3 ",
            "0x3",
            "3.0",
            "4294967296",
            "٣",
        ] {
            let arg = format!("--ipc-fd={value}");
            assert_eq!(
                parse_strs(&[arg.as_str(), "--protocol=1"]),
                Err(ArgsError::Invalid(IPC_FD)),
                "{value:?}"
            );
        }
        for fd in ["0", "1", "2", "2147483648"] {
            let arg = format!("--ipc-fd={fd}");
            assert_eq!(
                parse_strs(&[arg.as_str(), "--protocol=1"]),
                Err(ArgsError::Invalid(IPC_FD)),
                "{fd}"
            );
        }
        assert_eq!(
            parse_strs(&["--ipc-fd=3", "--protocol=1=1"]),
            Err(ArgsError::Invalid(PROTOCOL))
        );
    }

    #[cfg(unix)]
    #[test]
    fn refuses_arguments_that_are_not_utf8() {
        use std::os::unix::ffi::OsStringExt;
        let bad = OsString::from_vec(b"--ipc-fd=\xff".to_vec());
        assert_eq!(
            parse([bad, OsString::from("--protocol=1")]),
            Err(ArgsError::Unknown)
        );
    }
}
