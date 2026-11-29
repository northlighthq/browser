# Security claims

Every public security claim of the browser, with the test that proves it. A claim that
has no test here is not made. This register was started with session isolation; claims
made earlier in `README.md` and `CHANGELOG.md` (sandbox, startup guard, UI bridge) are
not listed yet and must be added with their tests.

The threat model these claims are judged against (`docs/security/threat-model.md`) does
not exist yet.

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
| Data of a deleted container is removed at the next start; links are not followed. | "data of deleted containers is removed at start, other files are left"; `session::tests::leftover_container_directories_are_removed_without_following_links` |
