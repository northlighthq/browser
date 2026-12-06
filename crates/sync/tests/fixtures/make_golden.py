#!/usr/bin/env python3
"""Writes the sync format's golden fixtures with an implementation independent of the crate.

Two files of one device are assembled field by field from the layout documented in
crates/sync/src/file.rs: a change file (counter 1) and a snapshot (counter 2) that names
the change file's hash. Each plaintext is signed with Ed25519 (PyNaCl, libsodium), padded,
and sealed as vault sealed data (docs/adr/0008-vault.md) with XChaCha20-Poly1305
(libsodium) under the data key of the vault's golden keyring
(crates/vault/tests/fixtures/password-v1.keyring, whose master secret is the byte
pattern 0x60.. in crates/vault/tests/fixtures/make_golden.py). `tests/golden.rs` checks
that the crate opens and verifies both, reads the changes listed below, and that its own
encoder writes the same plaintexts byte for byte.

Generated with PyNaCl 1.6.2:

    python3 -I crates/sync/tests/fixtures/make_golden.py crates/sync/tests/fixtures

All "random" values are fixed byte patterns. These files protect nothing.
"""

import hashlib
import struct
import sys
from pathlib import Path

from nacl.bindings import crypto_aead_xchacha20poly1305_ietf_encrypt as xchacha_encrypt
from nacl.signing import SigningKey


def pattern(start: int, length: int) -> bytes:
    return bytes((start + i) % 256 for i in range(length))


# The vault golden keyring: id 00..0f, data key = first half of the master secret.
KEYRING_ID = pattern(0x00, 16)
DATA_KEY = pattern(0x60, 32)
SEAL_MAGIC = b"VAULTSL\0"
SEAL_VERSION = struct.pack("<H", 1)
SEAL_CONTEXT = b"northlight sync file v1"

MAGIC = b"NLSYNCF1"
SIGN_DOMAIN = b"northlight sync file v1\0"
EPOCH = 1
DEVICE = pattern(0x30, 16)
SEED = pattern(0x50, 32)
SEAL_OVERHEAD = 26 + 24 + 16

CHANGE_PAYLOAD = (
    b'{"ops":['
    b'{"k":"bookmark","i":"https://example.org/","t":[1800000000000,0],'
    b'"set":["title","Example \\u00e9"]},'
    b'{"k":"setting","i":"compact","t":[1800000000000,1],"set":["v",true]},'
    b'{"k":"bookmark","i":"https://old.example/","t":[1800000000001,0],"del":true},'
    b'{"k":"history","i":"x","t":[1800000000002,0],"del":true}'
    b"]}"
)
SNAPSHOT_PAYLOAD = (
    b'{"records":['
    b'{"k":"bookmark","i":"https://example.org/",'
    b'"f":{"title":[[1800000000000,0],"Example \\u00e9"]}},'
    b'{"k":"bookmark","i":"https://old.example/","del":[1800000000001,0]}'
    b"]}"
)


def plaintext(kind: int, counter: int, prev: bytes, payload: bytes) -> bytes:
    key = SigningKey(SEED)
    signed = (
        MAGIC
        + bytes([kind])
        + struct.pack(">I", EPOCH)
        + KEYRING_ID
        + DEVICE
        + bytes(key.verify_key)
        + struct.pack(">Q", counter)
        + prev
        + struct.pack(">I", len(payload))
        + payload
    )
    signature = key.sign(SIGN_DOMAIN + signed).signature
    body = signed + signature
    bucket = 1024
    while bucket < len(body) + SEAL_OVERHEAD:
        bucket *= 2
    return body + bytes(bucket - SEAL_OVERHEAD - len(body))


def chain_hash(plain: bytes, payload: bytes) -> bytes:
    end = 121 + len(payload) + 64
    return hashlib.sha256(plain[:end]).digest()


def seal(plain: bytes, nonce: bytes) -> bytes:
    header = SEAL_MAGIC + SEAL_VERSION + KEYRING_ID
    return header + nonce + xchacha_encrypt(plain, header + SEAL_CONTEXT, nonce, DATA_KEY)


def main(out_dir: Path) -> None:
    change = plaintext(1, 1, bytes(32), CHANGE_PAYLOAD)
    snapshot = plaintext(2, 2, chain_hash(change, CHANGE_PAYLOAD), SNAPSHOT_PAYLOAD)
    (out_dir / "change-v1.plain").write_bytes(change)
    (out_dir / "snapshot-v1.plain").write_bytes(snapshot)
    (out_dir / "change-v1.nls").write_bytes(seal(change, pattern(0xD0, 24)))
    (out_dir / "snapshot-v1.nls").write_bytes(seal(snapshot, pattern(0xE0, 24)))


if __name__ == "__main__":
    main(Path(sys.argv[1]))
