//! Feeds arbitrary bytes, as an answer with status 200, to the reader of every search
//! source and every source of the sources card. The first byte picks the source.
//! Nothing may panic.

#![no_main]

use libfuzzer_sys::fuzz_target;
use metasearch::card::{self, CardSource};
use metasearch::source::{self, Source};

fuzz_target!(|data: &[u8]| {
    let Some((&which, body)) = data.split_first() else {
        return;
    };
    let which = usize::from(which);
    let keep = |url: &str| Some(url.to_string());
    if let Some(&source) = Source::ALL.get(which % 16) {
        let _ = source::answer(source, "rust", false, 200, None, body, &keep);
    } else if let Some(&source) = CardSource::ALL.get(which % 16 - Source::ALL.len()) {
        let _ = card::answer(source, "rust", body);
    }
});
