//! End-to-end encrypted sync on storage the user connects (ADR 0057): the format of
//! the files, how devices' changes merge, and what a device remembers between rounds.
//!
//! The crate exists so that everything that decides what is trusted and how data
//! merges can be tested without a browser, a network or a disk. Design constraints:
//! - Pure: no I/O, no clock, no CEF. The caller lists, reads, writes and deletes files,
//!   passes the time in milliseconds, and supplies randomness through [`vault::Random`].
//! - The storage is untrusted ([`file`]): every file is signed by its device and
//!   sealed under the sync key, which is the master secret of a vault keyring
//!   ([`group`]); this crate never sees the key itself, only the unlocked keyring the
//!   caller lends it.
//! - Merging is per field, last writer wins by hybrid logical clock ([`hlc`],
//!   [`replica`]), so every device converges to the same records whatever the order in
//!   which files arrive.
//! - Each device writes its own chain of files ([`round`]): change files with a counter
//!   that only grows, and now and then a snapshot that replaces its older files. A
//!   device remembers how far it read each other device ([`state`]) and says so when
//!   the storage goes back.

pub mod file;
pub mod group;
pub mod hlc;
pub mod id;
pub mod payload;
pub mod replica;
pub mod round;
pub mod secrets;
pub mod state;

#[cfg(test)]
mod testing;

pub use file::{FileError, FileKind, Header, Opened};
pub use hlc::{Clock, Stamp};
pub use id::DeviceId;
pub use replica::{Change, Key, Kind, Op, Record, Register, Replica};
pub use round::{Report, file_name, is_file_name};
pub use secrets::{Connection, Secrets};
pub use state::{Local, State};
