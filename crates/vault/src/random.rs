//! Source of randomness for keys, salts, nonces and ids.
//!
//! Injected rather than called directly so the core stays free of operating-system
//! access and tests can control it. Production code uses [`OsRandom`]; there is no
//! fallback generator, so a failing system generator is an error, never weaker keys.

use std::fmt;

/// A cryptographically secure random number generator.
pub trait Random {
    /// Fills `buf` with random bytes.
    ///
    /// # Errors
    /// Returns [`RandomError`] if the generator cannot produce bytes; callers abort the
    /// operation.
    fn fill(&mut self, buf: &mut [u8]) -> Result<(), RandomError>;
}

/// The operating system's CSPRNG (`getrandom(2)` on Linux).
#[derive(Debug, Default, Clone, Copy)]
pub struct OsRandom;

impl Random for OsRandom {
    fn fill(&mut self, buf: &mut [u8]) -> Result<(), RandomError> {
        getrandom::fill(buf).map_err(|err| RandomError(err.to_string()))
    }
}

/// The random number generator failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RandomError(pub String);

impl fmt::Display for RandomError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "cannot read random bytes from the system: {}", self.0)
    }
}

impl std::error::Error for RandomError {}

/// Returns `N` random bytes.
pub(crate) fn array<const N: usize>(random: &mut dyn Random) -> Result<[u8; N], RandomError> {
    let mut out = [0u8; N];
    random.fill(&mut out)?;
    Ok(out)
}
