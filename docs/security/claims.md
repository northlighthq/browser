# Security claims

Every public security claim of the project, mapped to the test that proves it. A claim
without a test is marked UNVERIFIED and must not be repeated elsewhere as fact. Claims
made earlier in `README.md` and `CHANGELOG.md` (sandbox, startup guard, UI bridge) are
not listed yet and must be added with their tests.

The threat model these claims are judged against (`docs/security/threat-model.md`) does
not exist yet.

## Vault (`crates/vault`)

The vault is not used by the browser yet; these claims describe the crate. Design and
threat model: `docs/adr/0008-vault.md`. Tests are in `crates/vault/src/**` (unit) and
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
| Passphrases are normalized to Unicode NFC before Argon2id: composed and decomposed input open the same new slot, matching Python's `unicodedata` and `argon2-cffi`; slots written before normalization still hash the raw bytes. | Verified | `password::tests::nfc_matches_the_reference_normalization_and_kdf`, `password::tests::composed_and_decomposed_passphrases_open_the_same_new_slot`, `password::tests::raw_utf8_slots_still_hash_the_bytes_as_given`, `tests/golden.rs` (`the_nfc_golden_file_opens_with_composed_and_decomposed_passphrases`, `the_golden_file_refuses_a_normalized_or_wrong_passphrase`) |
| Recovery codes carry 140 random bits (28 Crockford base32 characters), open their slot however they are typed (case, separators, I/L/O), and anything else is refused before Argon2 runs without echoing the input. | Verified | `recovery::tests::*`, `keyring::tests::a_recovery_code_unlocks_however_it_is_typed`, `tpm::tests::a_recovery_code_outlives_the_tpm` |
| The last slot of a keyring cannot be removed, and a rekey with no unlock method is refused. | Verified | `keyring::tests::the_last_slot_cannot_be_removed`, `vault::tests::a_failed_change_leaves_the_keyring_unchanged`, `keyring::tests::rekey_is_refused_without_methods_or_with_too_many`, `tpm::tests::a_recovery_code_outlives_the_tpm` |
| After a rekey, the old master secret opens none of the re-sealed data, the new file does not unlock with credentials that were not re-enrolled, every slot is new, and the data is preserved under its contexts. | Verified | `keyring::tests::rekey_rotates_the_master_secret_slots_and_data`, `keyring::tests::rekey_keeps_the_contexts_of_resealed_data`, `vault::tests::a_committed_rekey_is_stored_and_a_stale_one_is_refused` |
| A rekey changes nothing if any blob fails to open or any method fails, and a rekey prepared from an older keyring file is refused at commit. | Verified | `keyring::tests::rekey_is_all_or_nothing`, `keyring::tests::a_rekey_prepared_from_an_older_file_is_refused`, `vault::tests::a_committed_rekey_is_stored_and_a_stale_one_is_refused` |
| A FIDO2 slot's KEK is the security key's `hmac-secret` output over the slot's salt for the slot's credential; a key that derives a different output does not unlock. | Verified against a simulated key; real keys UNVERIFIED | `fido2::tests::enrolling_with_a_pin_round_trips_salt_credential_and_key`, `fido2::tests::every_enrolment_draws_a_new_salt`, `fido2::tests::a_different_hmac_output_does_not_unlock`; manual: `examples/fido2_check.rs` |
| Whether a FIDO2 slot uses the key's PIN is fixed at enrolment and honored at unlock whatever the key's state is; flipping the stored flag yields another key. | Verified against a simulated key; real keys UNVERIFIED | `fido2::tests::unlocking_keeps_the_pin_choice_made_at_enrolment`, `fido2::tests::a_key_that_now_requires_a_pin_for_every_use_is_reported` |
| Several security keys can each be a slot of one keyring; any one of them unlocks it, the key holding a slot's credential is found without a touch, and a key enrolled in no slot is reported as such. | Verified against simulated keys; real keys UNVERIFIED | `fido2::tests::each_security_key_is_its_own_slot_and_any_one_unlocks`, `fido2::tests::finds_the_key_that_holds_the_credential_among_several`, `fido2::tests::another_key_is_not_enrolled_here`, `fido2::tests::a_key_that_cannot_answer_is_reported_as_such_not_as_another_key`, `keyring::tests::slots_of_devices_that_are_not_connected_are_skipped`, `keyring::tests::a_skipped_slot_does_not_hide_a_wrong_credential` |
| Wrong security-key PINs are asked again with the key's retries left; three in a row ask to reconnect the key; a blocked PIN, a missing key and a touch timeout are reported as such. | Verified against a simulated key; real keys UNVERIFIED | `fido2::tests::a_wrong_pin_is_asked_again_with_the_retries_left`, `fido2::tests::three_wrong_pins_in_a_row_ask_to_reconnect_the_key`, `fido2::tests::a_blocked_pin_is_reported_without_asking`, `fido2::tests::waits_for_a_key_to_be_connected`, `fido2::tests::a_touch_that_never_comes_times_out` |
| FIDO2 slot parameters are parsed strictly (version, flags, lengths, trailing bytes) and only relying-party ids under `.invalid` are accepted, so a modified slot cannot point the method at a website's credential; all of this is refused before any device is used. | Verified | `fido2::tests::hostile_parameters_are_refused_before_any_device_is_used`, `fido2::tests::parameters_follow_the_documented_layout` |
| A FIDO2 security key unlocks only after a physical touch. | UNVERIFIED | The method always requests user presence; whether a given key enforces it (and refuses `hmac-secret` without it) is the key's behaviour. Check with `examples/fido2_check.rs`. |
| A TPM slot's KEK is a secret sealed by the TPM; it unseals only with the PIN (normalized like a passphrase), and the TPM's own counter limits wrong PINs, ending in lockout, which is reported without asking. | Verified against a simulated TPM; tpm2-tss and real TPMs UNVERIFIED | `tpm::tests::the_sealed_secret_is_the_key_and_round_trips_with_the_pin`, `tpm::tests::the_pin_is_normalized_like_a_passphrase`, `tpm::tests::a_wrong_pin_is_asked_again_with_the_tpm_counter`, `tpm::tests::wrong_pins_end_in_lockout`, `tpm::tests::a_locked_out_tpm_is_reported_without_asking`, `tpm::esapi::tests::unseal_failures_are_a_wrong_pin_a_lockout_or_a_failure`; manual: `examples/tpm_check.rs` (real TPM, or `--swtpm`) |
| A TPM slot does not open on another TPM (or after a TPM clear); this is detected before a PIN is asked, and the keyring's other slots still open it. | Verified against a simulated TPM; real TPMs UNVERIFIED | `tpm::tests::a_slot_of_another_tpm_is_skipped_before_asking_for_the_pin`, `tpm::tests::a_recovery_code_outlives_the_tpm`; only `TPM_RC_INTEGRITY` and `TPM_RC_BINDING` from loading count as another TPM, never connection or memory errors: `tpm::esapi::tests::only_integrity_and_binding_failures_mean_another_tpm`, `tpm::esapi::tests::the_hand_encoded_codes_have_the_kinds_they_stand_for` |
| Without a TPM, or without access to `/dev/tpmrm0`, the TPM method fails before asking for a PIN and says what to do. | Verified (logic); the access message was observed with `examples/tpm_check.rs` on a machine without `tss` membership | `tpm::tests::an_unusable_tpm_fails_before_asking_for_a_pin` |
| TPM slot parameters are parsed strictly and KDF costs outside the bounds are refused before the TPM or the user is asked. | Verified | `tpm::tests::hostile_parameters_are_refused_before_the_tpm_is_used`, `tpm::tests::parameters_follow_the_documented_layout` |
| Keys, passphrases, Argon2 working memory and opened plaintext are zeroed when dropped. | UNVERIFIED | Relies on `zeroize`; no test inspects freed memory. PINs and `hmac-secret` output also pass through libfido2 and tpm2-tss buffers outside the vault's control. |
| A same-user infostealer cannot unlock a keyring whose only slots are FIDO2 keys without the user touching the key. | UNVERIFIED | The design's intent (ADR 0008); depends on the key enforcing presence. A TPM slot with a PIN falls to a keylogger on the same machine, like a password. |
| A same-user infostealer cannot unlock a password keyring. | Not claimed | Only offline guessing at Argon2 cost is resisted; a keylogger or a read of the browser's memory defeats a password. See the ADR. |

### Known limits (tested so they stay visible)

- Removing a slot or changing a passphrase does not revoke a copy of the keyring file
  taken earlier: `keyring::tests::adding_and_removing_slots_keeps_sealed_data_readable`
  asserts that the old copy still opens.
- Rolling a keyring file back to an older authentic version is not detected.
- After a rekey, copies of the old keyring file and old blobs still open together with the
  old credentials: `keyring::tests::rekey_rotates_the_master_secret_slots_and_data`.

## Session isolation (`docs/adr/0007-session-isolation.md`)

| Claim | Test |
| --- | --- |
| A private tab's cookies are not sent by normal tabs, and normal cookies are not sent by private tabs. | `tools/e2e/smoke.mjs`: "a private tab keeps its cookies from other tabs, and they end with its session" |
| A new private session does not see the cookies of an earlier, closed one. | same check |
| Private pages are not suggested in the address bar and cannot be reopened once closed. | same check |
| Tabs of a private group share one session; a standalone private tab and normal tabs do not see it. | "a private group shares one session that other tabs do not see" |
| Pages opened from a private tab stay in its session and group. | same check |
| A tab of another session cannot join a private group. | same check; `spaces::tests::private_groups_take_only_tabs_of_their_session`, `session::tests::private_groups_hold_only_their_own_session` |
| Nothing a private tab saw (URL, cookie, title, web storage, IndexedDB, Cache API, HTTP cache) is found in the profile after the browser exits. Not covered: swap, core dumps, files outside the profile, a crash mid-session. | "nothing a private tab saw was written to the profile" |
| Containers do not share cookies with each other or with the default session. | "containers keep separate cookies, reopen in place and are kept in the profile" |
| A container protected by a passphrase is not opened, gets no data directory, and cannot be a workspace's default. | "a protected container is not opened, and the UI says why", "a workspace can open its new tabs in a container, never a locked one"; `session::tests::protected_containers_stay_closed_and_cannot_be_a_workspace_default` |
| Container data directories are named only from numeric ids; hostile definitions in `settings.json` are dropped. | `session::tests::restored_containers_drop_hostile_entries_with_a_warning`, `session::tests::container_definitions_reject_unknown_fields_and_bad_ids`, `settings::tests::workspaces_lose_bindings_to_missing_or_protected_containers` |
| Data of a deleted container is removed at the next start; links are not followed. | "data of deleted containers is removed at start, other data is left", "deleting a container closes its tabs and forgets it"; `session::tests::leftover_container_directories_are_removed_without_following_links` |
| A container's data is removed only after the user deleted it: never because `settings.json` could not be read or no longer defines the container, and never for an id that is defined. | "data of deleted containers is removed at start, other data is left"; `session::tests::only_explicitly_deleted_containers_lose_their_data`, `session::tests::leftover_container_directories_are_removed_without_following_links`, `settings::tests::deleted_containers_never_include_a_defined_one` |
| Pages opened from a private or container tab's context menu (links, images, media, selected text, "Duplicate tab") stay in its session; "Open link in private tab" starts a new private session. | "menus open links in the page's session, a private tab or a container"; `menus::tests::link_menu_opens_links_in_private_and_container_tabs` |
| Nothing typed in a private tab is sent for remote search suggestions. | "search suggestions are opt-in, cookieless, filtered and shown as searches"; `suggest::tests::never_sends_in_private_sessions` |

## Address bar (`crates/app/src/omnibox.rs`)

| Claim | Test |
| --- | --- |
| Input with a user name and password (`user:pass@host`, in any word, after a keyword or in an `http`/`https`/`view-source:` address) or a name before `@` in a web address is neither opened nor searched, so it never reaches the search engine; the password is not logged. | `omnibox::tests::credentials_are_neither_opened_nor_searched`; `tools/e2e/smoke.mjs`: "credentials typed in the address bar are neither opened nor searched" |

## Site cards (`docs/adr/0012-site-cards.md`)

| Claim | Status | Tests |
| --- | --- | --- |
| Cookie values are never shown or sent to the UI page: the lock card lists cookie names and attributes only. | Verified | `cookies::tests::what_reaches_the_ui_page_is_attributes_and_never_a_value`; `tools/e2e/smoke.mjs`: "the lock card says an http page is not secure and lists cookie names, never values" (searches the card's document, its data and the UI state for a fixture cookie's value) |
| The shield card shows the hosts of blocked requests, never their paths or query strings. | Verified | "clicking the shield opens its card with the blocked hosts, not the address field"; `shield::tests::blocked_requests_are_grouped_by_host_most_first` |
| What a card records (blocked hosts per page, permission answers) is bounded however much a page does. | Verified | `shield::tests::huge_host_lists_are_bounded_and_the_rest_counted`, `shield::tests::counts_saturate_instead_of_wrapping`, `prompts::tests::the_log_is_bounded_and_forgets_the_oldest`, `cookies::tests::huge_jars_are_cut_and_counted_in_name_order` |
| Blocked hosts and permission answers are kept in memory only, never written to the profile. | UNVERIFIED | No test inspects the profile for them. |
| A certificate's names are read from its DER encoding without trusting its lengths: truncated, oversized or deeply repeated input is refused, never read past its end. | Verified | `certificate::tests::every_truncation_of_a_certificate_is_refused_or_read_without_names`, `certificate::tests::hostile_lengths_and_tags_are_refused`, `certificate::tests::a_certificate_with_too_many_elements_is_refused` |
| The fingerprint shown is the SHA-256 of the certificate the server presented. | Verified | "the lock card shows an https page's certificate with its real fingerprint" |
| "Clear site data" removes the site's cookies from the tab's jar. | Verified | "Clear site data in the lock card removes the site's cookie" |
| The lock card of a private tab lists and clears that tab's own cookies, never the default jar's. | Verified | "a private tab's lock card shows and clears its own cookies, never the default jar's" |
| A cookie deleted from the lock card is the one the card listed at that position, from the tab's own jar; the UI page cannot name another cookie. | Verified | "a cookie can be deleted from the lock card, and a certificate copied as PEM"; `cookies::tests::huge_jars_are_cut_and_counted_in_name_order` (list and kept cookies stay aligned) |
| A shield card section, the browser's or a plugin's, is a validated component tree: no HTML, script or style, bounded size and depth, no control or bidi characters, unique keys; a switch sends only a key the section last drew. | Verified | `components::tests::*`, `sitecard::tests::only_drawn_switches_can_be_used`, `sitecard::tests::hostile_page_records_still_give_valid_sections` |
| A plugin section receives only the site fields it lists, each behind its capability, and cannot take a browser id or another plugin's. | Verified (model only; no plugin runtime yet) | `components::tests::plugin_fields_need_their_capabilities`, `components::tests::a_section_receives_only_the_fields_it_lists`, `components::tests::plugins_stay_in_their_namespace_and_after_the_browser` |
| The same holds for container tabs. | UNVERIFIED | Follows from using the tab's request context, as for private tabs; no test opens a card in a container tab. |

## Developer tools (`docs/adr/0013-devtools-dock-in-the-browser-window.md`)

| Claim | Test |
| --- | --- |
| Developer tools are offered on throwaway profiles only: the page menu has no "Inspect" elsewhere, and the shortcut and the commands are refused there. | `menus::tests::page_menu_contexts_put_the_most_specific_first` (the entry); the refusal (`shell::devtools_allowed`) is UNVERIFIED: end-to-end tests never run on the real profile |
| DevTools open no remote debugging port: their connection to the page is the browser's own server, listening on 127.0.0.1 only while they are open. | `tools/e2e/smoke.mjs`: "Inspect docks DevTools in the window; they follow their tab and close with it" (the server's address, and that nothing listens on its port once they closed) |
| That server accepts only the path holding its 128-bit token, from the `devtools://devtools` origin; other paths, origins, or no origin are refused. | `devtools::tests::only_the_token_path_from_the_devtools_origin_connects`; same end-to-end check (a connection without the origin and one to another path are refused) |
| Messages from DevTools reach only the inspected page, in a session of their own, as protocol commands with an id; anything else is dropped, and the browser's own requests and their answers never reach DevTools. | `devtools::tests::frontend_commands_go_to_devtools_own_session`, `devtools::tests::malformed_frontend_messages_are_refused`, `devtools::tests::devtools_session_reaches_the_frontend_without_its_id`, `devtools::tests::the_browsers_own_messages_never_reach_the_frontend` |
| DevTools cannot attach to or create other targets (other tabs, the browser's interface page) or use the `Browser` domain. | `devtools::tests::commands_beyond_the_inspected_page_are_refused_with_an_answer` |
| What DevTools turned on in the page ends when they close (their session is detached): a debugger statement no longer pauses it. | `tools/e2e/smoke.mjs`: "Inspect docks DevTools in the window; they follow their tab and close with it" |
