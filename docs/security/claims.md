# Security claims

Every security claim the project makes, mapped to the test that proves it. A claim
without a test is marked UNVERIFIED and must not be repeated elsewhere as fact.

## Vault (`crates/vault`)

The vault is not used by the browser yet; these claims describe the crate. Design and
threat model: `docs/adr/0005-vault.md`. Tests are in `crates/vault/src/**` (unit) and
`crates/vault/tests/` (integration); run them with `cargo test -p vault`.

| Claim | Status | Tests |
|---|---|---|
| A keyring does not unlock with a wrong passphrase. | Verified | `keyring::tests::wrong_passphrase_fails_to_unlock`, `keyring::tests::round_trips_with_production_parameters` |
| Changing any single byte of a keyring file (two different bit flips per byte) makes unlocking fail. | Verified | `keyring::tests::every_byte_change_of_the_keyring_file_is_refused` |
| Editing, adding, removing or reordering key slots, including slots not used to unlock, or changing the generation counter, is detected when the keyring is unlocked. | Verified | `keyring::tests::tampering_with_an_unused_slot_is_detected_after_unlocking`, `keyring::tests::deleting_a_slot_from_the_file_is_detected`, `keyring::tests::reordering_slots_is_detected`, `keyring::tests::changing_the_generation_is_detected` |
| Truncated keyring files, trailing bytes, unknown versions, out-of-range counts and lengths, repeated slot ids and oversized files are refused before any key derivation. | Verified | `format::tests::*`, `keyring::tests::every_truncation_and_trailing_byte_of_the_keyring_file_is_refused` |
| Argon2id parameters below m = 64 MiB, t = 3 are refused as a downgrade, and parameters above m = 1 GiB, t = 16, p = 8 are refused, both before Argon2 runs. | Verified | `password::tests::production_policy_refuses_every_parameter_below_the_floor`, `password::tests::production_policy_refuses_every_parameter_above_the_ceiling`, `keyring::tests::weak_kdf_parameters_are_refused_by_the_production_policy` |
| Changing a slot's KDF parameters within the allowed bounds makes its unwrap fail. | Verified | `keyring::tests::changing_kdf_parameters_within_bounds_breaks_the_unwrap` |
| Sealed data opens only with the keyring and the context it was sealed with; any byte change or truncation is refused. | Verified | `keyring::tests::sealed_data_opens_only_with_the_same_context`, `keyring::tests::every_byte_change_of_sealed_data_is_refused`, `keyring::tests::keyrings_are_independent` |
| Keyrings are independent: one keyring's passphrase, key slot or sealed data does not open another, even with the same passphrase. | Verified | `keyring::tests::keyrings_are_independent`, `keyring::tests::a_slot_moved_from_another_keyring_does_not_unlock`, `vault::tests::each_keyring_opens_only_with_its_own_passphrase`, `vault::tests::a_file_stored_under_another_keyrings_name_is_refused` |
| Unlock methods can be added, replaced and removed without re-encrypting sealed data. | Verified | `keyring::tests::adding_and_removing_slots_keeps_sealed_data_readable`, `keyring::tests::replacing_a_slot_changes_the_passphrase_in_one_rewrite` |
| The format is implemented as documented: files written by an independent implementation (reference Argon2, libsodium) are read and re-serialized byte for byte. | Verified | `tests/golden.rs` |
| The ciphers match their published test vectors. | Verified | `crypto::tests::matches_the_xchacha20_poly1305_draft_vector`, `password::tests::matches_the_reference_argon2id_implementation` |
| On Unix, keyring files are created with mode 0600 in a directory with mode 0700, and files or directories accessible to other users are refused. | Verified | `tests/dir_store.rs` (`unix::*`) |
| Key material and passphrases do not appear in `Debug` output. | Verified | `secret::tests::debug_output_never_contains_key_bytes`, `keyring::tests::debug_output_of_an_unlocked_keyring_shows_no_secret` |
| Keys, passphrases, Argon2 working memory and opened plaintext are zeroed when dropped. | UNVERIFIED | Relies on `zeroize`; no test inspects freed memory. |
| A same-user infostealer cannot unlock a password keyring. | Not claimed | Only offline guessing at Argon2 cost is resisted; a keylogger or a read of the browser's memory defeats a password. See the ADR. |

### Known limits (tested so they stay visible)

- Removing a slot or changing a passphrase does not revoke a copy of the keyring file
  taken earlier: `keyring::tests::adding_and_removing_slots_keeps_sealed_data_readable`
  asserts that the old copy still opens.
- Rolling a keyring file back to an older authentic version is not detected.
