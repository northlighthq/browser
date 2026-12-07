# Profile fixtures

`profile-<commit>/` is a profile written by an older build, the commit it is named after,
for the upgrade test in `crates/app/src/profile_upgrade.rs`: testers move between builds,
and that test checks that what an older build wrote opens in this one without data loss,
refusal or a reset.

- `profile/` is the profile root: `settings.json` (a plain and a protected container,
  two workspaces, two bookmarks), the Passwords keyring with one saved login, the
  protected container's keyring and sealed state, the sealed session of open tabs
  (two workspaces, a group, a pinned tab, one window), an installed plugin (the
  end-to-end event fixture of that commit under the id `org.example.e2e.upgrade`, signed
  with a throwaway key) with its install records and plugin-set seal, and a sync group
  (`sync/`).
- `storage/` is the sync group's folder: the group's keyring copy and one change file.

No Chromium profile (`Default/`, caches) is included: the browser's own state files are
what changes format between its builds. Every secret in it is a test value that
protects nothing else; the passwords are in the test and in the generator.

The sealed files hold random nonces, so regenerating the fixture changes every sealed
byte; that is expected. The sync connection sealed in `sync/secrets` names the folder
the fixture was generated in, which the test does not use.

## Regenerating

```sh
CEF_PATH=~/.cache/cef tools/upgrade-fixture/generate.sh [commit]
```

The script checks the commit out in a temporary worktree, builds its UI page, `devkit`
(commits after the plugin tools moved to uqlock/devkit use `DEVKIT` or the one on
`PATH`) and `app` unit tests (sharing this checkout's target directory, at nice 19 with
four jobs), signs the event fixture plugin of that commit, and runs
`tools/upgrade-fixture/generator.rs` there, which writes `profile-<commit>/` with that
commit's own writers. The worktree is removed afterwards. With another commit, update
`FIXTURE` in the test; the generator only has to compile against the commit it runs in.

Before committing a new fixture, check that it holds no path of the machine it was
generated on (`grep -r "$HOME" crates/app/tests/fixtures`) and nothing larger than the
files listed above.
