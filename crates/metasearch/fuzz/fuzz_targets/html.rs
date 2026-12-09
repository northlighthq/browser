//! Feeds arbitrary text to the HTML reader of result pages and walks what it read:
//! every element's name, attributes and text. Nothing may panic, and a refusal is only
//! ever for size.

#![no_main]

use libfuzzer_sys::fuzz_target;
use metasearch::html::{self, HtmlError};

fuzz_target!(|input: &str| {
    match html::parse(input) {
        Ok(doc) => {
            for id in doc.elements() {
                let _ = doc.name(id);
                let _ = doc.attr(id, "href");
                let _ = doc.has_class(id, "result");
                let _ = doc.text(id);
            }
        }
        Err(HtmlError::TooLarge | HtmlError::TooManyNodes) => {}
    }
    let _ = html::decode(input);
});
