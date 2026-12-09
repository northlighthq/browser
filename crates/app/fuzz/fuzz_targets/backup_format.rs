//! Feeds arbitrary bytes to the backup file's readers: the outer file
//! (`parse_outer`) and the archive inside its sealed part (`Archive::decode`). The first
//! byte picks the reader. Nothing may panic, and whatever reads must encode again to the
//! same bytes: each has exactly one encoding.

#![no_main]

#[allow(dead_code)]
#[path = "../../src/backup/format.rs"]
mod format;

use format::{Archive, encode_outer, header, parse_outer};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Some((&which, rest)) = data.split_first() else {
        return;
    };
    if which % 2 == 0 {
        if let Ok(outer) = parse_outer(rest) {
            let again = header(outer.keyring.len())
                .and_then(|header| encode_outer(&header, outer.keyring, outer.sealed))
                .unwrap();
            assert_eq!(again, rest);
        }
    } else if let Ok(archive) = Archive::decode(rest) {
        assert_eq!(archive.encode().unwrap(), rest);
    }
});
