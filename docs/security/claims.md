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
| Keys, passphrases, Argon2 working memory and opened plaintext are zeroed when dropped. | UNVERIFIED | Relies on `zeroize`; no test inspects freed memory. |
| A same-user infostealer cannot unlock a password keyring. | Not claimed | Only offline guessing at Argon2 cost is resisted; a keylogger or a read of the browser's memory defeats a password. See the ADR. |

### Known limits (tested so they stay visible)

- Removing a slot or changing a passphrase does not revoke a copy of the keyring file
  taken earlier: `keyring::tests::adding_and_removing_slots_keeps_sealed_data_readable`
  asserts that the old copy still opens.
- Rolling a keyring file back to an older authentic version is not detected.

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

## Developer tools (`docs/adr/0012-devtools-dock-in-the-browser-window.md`)

| Claim | Test |
| --- | --- |
| Developer tools are offered on throwaway profiles only: the page menu has no "Inspect" elsewhere, and the shortcut and the commands are refused there. | `menus::tests::page_menu_contexts_put_the_most_specific_first` (the entry); the refusal (`shell::devtools_allowed`) is UNVERIFIED: end-to-end tests never run on the real profile |
| DevTools open no remote debugging port: their connection to the page is the browser's own server, listening on 127.0.0.1 only while they are open. | `tools/e2e/smoke.mjs`: "Inspect docks DevTools in the window; they follow their tab and close with it" (the server's address, and that nothing listens on its port once they closed) |
| That server accepts only the path holding its 128-bit token, from the `devtools://devtools` origin; other paths, origins, or no origin are refused. | `devtools::tests::only_the_token_path_from_the_devtools_origin_connects`; same end-to-end check (a connection without the origin and one to another path are refused) |
| Messages from DevTools reach only the inspected page, in a session of their own, as protocol commands with an id; anything else is dropped, and the browser's own requests and their answers never reach DevTools. | `devtools::tests::frontend_commands_go_to_devtools_own_session`, `devtools::tests::malformed_frontend_messages_are_refused`, `devtools::tests::devtools_session_reaches_the_frontend_without_its_id`, `devtools::tests::the_browsers_own_messages_never_reach_the_frontend` |
| DevTools cannot attach to or create other targets (other tabs, the browser's interface page) or use the `Browser` domain. | `devtools::tests::commands_beyond_the_inspected_page_are_refused_with_an_answer` |
| What DevTools turned on in the page ends when they close (their session is detached): a debugger statement no longer pauses it. | `tools/e2e/smoke.mjs`: "Inspect docks DevTools in the window; they follow their tab and close with it" |
