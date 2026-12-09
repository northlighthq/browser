//! Feeds arbitrary bytes to the squashfs reader as an image: opens it, lists its
//! entries and reads every file it lists. Nothing may panic. The limits are far below
//! the installer's (`squashfs::LIMITS` allows a 1 GiB file), so that a run spends its
//! time on the format rather than on inflating large files.

#![no_main]

use libfuzzer_sys::fuzz_target;
use updater::squashfs::{Image, Limits, Node};

const LIMITS: Limits = Limits {
    entries: 256,
    depth: 8,
    file: 1 << 20,
    total: 4 << 20,
};

fuzz_target!(|data: &[u8]| {
    let Ok(image) = Image::open(data, 0) else {
        return;
    };
    let Ok(entries) = image.entries(&LIMITS) else {
        return;
    };
    for entry in &entries {
        if let Node::File(file) = &entry.node {
            let _ = image.read_file(file, &mut std::io::sink());
        }
    }
});
