//! Feeds arbitrary bytes to every decoder of data another device, the storage or the
//! profile supplies: a file's plaintext, the changes and snapshots inside it, the
//! storage copy of the sync keyring, the device's state and its sealed secrets. The
//! first byte picks the decoder. Nothing may panic, and whatever decodes must encode
//! again to something that decodes to the same value.

#![no_main]

use libfuzzer_sys::fuzz_target;
use sync::{DeviceId, State, file, group, payload, secrets::Secrets};

fuzz_target!(|data: &[u8]| {
    let Some((&which, rest)) = data.split_first() else {
        return;
    };
    let device = DeviceId::from_bytes([7; 16]);
    match which % 6 {
        0 => {
            let _ = file::decode(rest);
        }
        1 => {
            if let Ok(decoded) = payload::decode_changes(device, rest) {
                let again = payload::encode_changes(device, &decoded.items).unwrap();
                let back = payload::decode_changes(device, &again).unwrap();
                assert_eq!(back.items, decoded.items);
            }
        }
        2 => {
            if let Ok(decoded) = payload::decode_snapshot(device, rest) {
                let again = payload::encode_snapshot(device, &decoded.items).unwrap();
                let back = payload::decode_snapshot(device, &again).unwrap();
                assert_eq!(back.items, decoded.items);
            }
        }
        3 => {
            let _ = group::read_storage_copy(rest);
        }
        4 => {
            if let Ok(state) = State::decode(rest) {
                let back = State::decode(&state.encode().unwrap()).unwrap();
                assert_eq!(back, state);
            }
        }
        _ => {
            if let Ok(secrets) = Secrets::decode(rest) {
                let again = secrets.encode().unwrap();
                assert_eq!(again.as_slice(), rest);
            }
        }
    }
});
