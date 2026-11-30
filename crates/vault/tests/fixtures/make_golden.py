#!/usr/bin/env python3
"""Writes the vault's golden fixtures with an implementation independent of the crate.

The keyring file and sealed blob are assembled field by field from the format described
in docs/adr/0008-vault.md, using the reference Argon2 code (argon2-cffi) and libsodium's
XChaCha20-Poly1305 (PyNaCl). `tests/golden.rs` checks that the crate unlocks them, opens
the blob and re-serializes the file byte for byte, so the description and the code cannot
drift apart unnoticed.

Generated with argon2-cffi 25.1.0 and PyNaCl 1.6.2:

    python3 -I crates/vault/tests/fixtures/make_golden.py crates/vault/tests/fixtures

All "random" values are fixed byte patterns; the passphrase is in golden.rs. These files
protect nothing and must never be used as real keyrings.
"""

import struct
import sys
import unicodedata
from pathlib import Path

import argon2.low_level as argon2
from nacl.bindings import crypto_aead_xchacha20poly1305_ietf_encrypt as xchacha_encrypt


def pattern(start: int, length: int) -> bytes:
    return bytes((start + i) % 256 for i in range(length))


PASSPHRASE = "correct horse battery staple été".encode("utf-8")
# Algorithm 2 hashes the passphrase in Unicode Normalization Form C. The passphrase is
# given here in decomposed form (NFD, "e" + U+0301) so the fixture proves that the crate
# normalizes; normalizing in Python is the independent reference.
NFC_PASSPHRASE = unicodedata.normalize(
    "NFC", "correct horse battery staple e\u0301te\u0301"
).encode("utf-8")
KEYRING_ID = pattern(0x00, 16)
NFC_KEYRING_ID = pattern(0x01, 16)
SLOT_ID = pattern(0x10, 16)
GENERATION = 5
SALT = pattern(0x20, 32)
SLOT_NONCE = pattern(0x40, 24)
MASTER = pattern(0x60, 64)  # data key 0x60..0x7f, auth key 0x80..0x9f
HEADER_NONCE = pattern(0xA0, 24)
SEAL_NONCE = pattern(0xC0, 24)
SEAL_CONTEXT = b"golden context"
SEAL_PLAINTEXT = b"sealed by an independent implementation"
M_COST_KIB, T_COST, P_COST = 65536, 3, 4

MAGIC = b"VAULTKR\0"
SEAL_MAGIC = b"VAULTSL\0"
VERSION = struct.pack("<H", 1)
PASSWORD_METHOD = struct.pack("<H", 1)


def keyring(algorithm: int, passphrase: bytes, keyring_id: bytes) -> bytes:
    """A keyring file with one password slot of the given algorithm byte."""
    params = bytes([algorithm]) + struct.pack("<III", M_COST_KIB, T_COST, P_COST) + SALT
    kek = argon2.hash_secret_raw(
        passphrase,
        SALT,
        time_cost=T_COST,
        memory_cost=M_COST_KIB,
        parallelism=P_COST,
        hash_len=32,
        type=argon2.Type.ID,
        version=0x13,
    )
    slot_header = SLOT_ID + PASSWORD_METHOD + struct.pack("<H", len(params)) + params
    slot_aad = MAGIC + VERSION + keyring_id + slot_header
    wrapped = xchacha_encrypt(MASTER, slot_aad, SLOT_NONCE, kek)
    assert len(wrapped) == 80

    authenticated = (
        MAGIC
        + VERSION
        + keyring_id
        + struct.pack("<Q", GENERATION)
        + struct.pack("<H", 1)
        + slot_header
        + SLOT_NONCE
        + wrapped
    )
    header_tag = xchacha_encrypt(b"", authenticated, HEADER_NONCE, MASTER[32:])
    assert len(header_tag) == 16
    return authenticated + HEADER_NONCE + header_tag


def main(out_dir: Path) -> None:
    (out_dir / "password-v1.keyring").write_bytes(keyring(1, PASSPHRASE, KEYRING_ID))
    (out_dir / "password-nfc-v1.keyring").write_bytes(
        keyring(2, NFC_PASSPHRASE, NFC_KEYRING_ID)
    )

    seal_header = SEAL_MAGIC + VERSION + KEYRING_ID
    ciphertext = xchacha_encrypt(
        SEAL_PLAINTEXT, seal_header + SEAL_CONTEXT, SEAL_NONCE, MASTER[:32]
    )
    (out_dir / "sealed-v1.bin").write_bytes(seal_header + SEAL_NONCE + ciphertext)


if __name__ == "__main__":
    main(Path(sys.argv[1]))
