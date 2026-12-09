# Code quality: static analysis and CI

This document describes the automated checks, how to run CodeQL locally, how findings are
triaged, and the findings that are recorded but not fixed yet.

## Checks

| Where | What |
| --- | --- |
| `.github/workflows/ci.yml` | `cargo fmt --check`; the UI build (`npm ci --ignore-scripts`, `npm run build`); `cargo clippy --all-targets -- -D warnings`; `cargo test`; generated bindings committed; `cargo audit --deny yanked` of `Cargo.lock` (cargo-audit 0.23.0); on Windows, the UI build and `cargo check -p app -p winmain --all-targets` (warnings allowed for now) |
| `.github/workflows/codeql.yml` | CodeQL `security-and-quality` queries for Rust, JavaScript/TypeScript and the workflows (`actions`), on pull requests, pushes to `main` and weekly |
| `[workspace.lints.clippy]` in `Cargo.toml` | `unwrap_used`, `expect_used`, `panic`, `undocumented_unsafe_blocks`, `dbg_macro` |

Both workflows run on `ubuntu-24.04`, except the Windows check (`windows-latest`), with a
read-only token (the CodeQL job may also upload results), actions pinned by commit, and
older runs of a pull request cancelled.

**CEF in CI.** Building needs the CEF distribution (about 340 MB to download, 1.6 GB
extracted). Both workflows set `CEF_PATH` and cache the extracted distribution under its
version (the Windows check caches CEF's Windows distribution the same way), which they read from `Cargo.lock`, so it is downloaded once per CEF bump. CodeQL
analyses Rust in build mode `none`, which compiles nothing, but the Rust extractor still
loads the workspace like rust-analyzer: it runs `cargo metadata` and the build scripts.
Without `CEF_PATH` the cef-dll-sys build script would download CEF on every analysis, and
the tss-esapi build script needs tpm2-tss through `pkg-config`. `target/` is not cached;
with the CEF runtime files copied into it, it would take a large share of the
repository's 10 GB cache space.

**Unprivileged user namespaces are allowed on the test runner.** Ubuntu 24.04 runners
restrict them through AppArmor (`kernel.apparmor_restrict_unprivileged_userns`), and the
plugin host's tests (`crates/host/tests`) require the host's sandbox, which starts in
them: with the restriction, the host reported reduced isolation and
`answers_init_with_ready_and_every_sandbox_layer` failed. The test job sets the sysctl
to 0 before `cargo test`; the runner is discarded after the job.

**End-to-end tests are not run in CI.** They need a display, and Chromium's sandbox
needs the same user namespaces. `node tools/e2e/smoke.mjs` and
`node tools/e2e/governor.mjs` stay a local step before committing (see `CLAUDE.md`).

## Clippy lints

The workspace lints turn the project's error and `unsafe` rules into clippy checks. They
are warnings, which `-D warnings` makes errors. `clippy.toml` lets `#[test]` functions and
`#[cfg(test)]` modules unwrap, expect and panic; helpers in `tests/*.rs` that are not
themselves tests allow it with a file-level `#![allow(..., reason = "...")]`.

Modules that read hostile input also deny `clippy::indexing_slicing` and
`clippy::string_slice` with an inner attribute: the whole of `metasearch` and `import`,
`sync::file`, `backup::format`, `security::certificate`, `updater::squashfs`,
`vault::methods::tpm::wire`, `plugins::net` and `plugins::netrules`. An index or slice
there that is out of range or inside a UTF-8 character would panic, and with
`panic = "abort"` a panic ends the browser (or the root-owned updater); they read with
`get` and return an error instead. `clippy.toml` exempts tests
(`allow-indexing-slicing-in-tests`). The crates among them other than `app` also check
integer overflow in release builds (`[profile.release.package.<crate>]` in
`Cargo.toml`), as every crate does in debug builds. `cargo fuzz` targets cover the
result-page and answer readers (`crates/metasearch/fuzz`), the sync decoders
(`crates/sync/fuzz`), the backup file (`crates/app/fuzz`, which compiles
`backup/format.rs` on its own) and the squashfs reader (`crates/updater/fuzz`); each is a
workspace of its own, run with `cargo +nightly fuzz run <target>` from its directory.

A documented invariant that cannot fail (the one exception the error rules allow) states
it in the attribute:

```rust
#[expect(clippy::expect_used, reason = "the slice has exactly 32 bytes")]
let key: [u8; 32] = bytes.try_into().expect("32 bytes");
```

Crates opt in with `[lints] workspace = true`. `app`, `vault`, `sealer` and `winmain` do.
`winmain` only builds for Windows, so its compliance was checked by reading the code,
not by clippy. `app` is checked by clippy for Linux and for Windows
(`cargo xwin clippy -p app --all-targets --target x86_64-pc-windows-msvc -- -D warnings`);
it had no violations when it opted in.

## Running CodeQL locally

The GitHub workflow uses the CodeQL bundle of the pinned `github/codeql-action`. Locally,
use the CodeQL CLI and the query packs **released with that CLI version**: `codeql pack
download` without a version fetches the newest packs, which older CLIs cannot read. The
pack versions for a CLI release are in `<language>/ql/src/qlpack.yml` at the
`codeql-cli/v<version>` tag of `github/codeql`, for example:

```sh
gh api 'repos/github/codeql/contents/rust/ql/src/qlpack.yml?ref=codeql-cli/v2.22.4' \
  --jq .content | base64 -d | grep ^version
```

For CLI 2.22.4 these are `codeql/rust-queries@0.1.14`, `codeql/javascript-queries@2.0.2`
and `codeql/actions-queries@0.6.7`.

The shared configuration (`.github/codeql/codeql-config.yml`) holds the paths to leave
out. Passing it to `codeql database create` makes the CLI resolve the default query packs
at their newest version, so a local overlay pins them. Keep databases under `target/`,
which is git-ignored, and delete them afterwards: a Rust database is about 1 GB, and its
extractor's `cargo` output (with a copy of CEF) about 2 GB more.

```sh
export CEF_PATH=~/.cache/cef        # the Rust extractor runs the build scripts
mkdir -p target/codeql
codeql pack download codeql/rust-queries@0.1.14 codeql/javascript-queries@2.0.2 \
  codeql/actions-queries@0.6.7
{ cat .github/codeql/codeql-config.yml; cat <<'EOF'
disable-default-queries: true
packs:
  rust: [codeql/rust-queries@0.1.14:codeql-suites/rust-security-and-quality.qls]
  javascript: [codeql/javascript-queries@2.0.2:codeql-suites/javascript-security-and-quality.qls]
  actions: [codeql/actions-queries@0.6.7:codeql-suites/actions-security-and-quality.qls]
EOF
} > target/codeql/local-config.yml

codeql database create target/codeql/rust-db --language=rust --build-mode=none \
  --source-root=. --codescanning-config=target/codeql/local-config.yml \
  -O rust.cargo_target_dir="$PWD/target/codeql/cargo-target"
for lang in javascript actions; do
  codeql database create "target/codeql/$lang-db" --language=$lang --build-mode=none \
    --source-root=. --codescanning-config=target/codeql/local-config.yml
done
codeql database analyze target/codeql/rust-db \
  codeql/rust-queries@0.1.14:codeql-suites/rust-security-and-quality.qls \
  --format=sarif-latest --output=target/codeql/rust.sarif
codeql database analyze target/codeql/javascript-db \
  codeql/javascript-queries@2.0.2:codeql-suites/javascript-security-and-quality.qls \
  --format=sarif-latest --output=target/codeql/javascript.sarif
codeql database analyze target/codeql/actions-db \
  codeql/actions-queries@0.6.7:codeql-suites/actions-security-and-quality.qls \
  --format=sarif-latest --output=target/codeql/actions.sarif

rm -rf target/codeql                # frees several GB
```

The JavaScript database covers `crates/app/ui` (sources, `vite.config.ts`, the HTML
pages and the generated bindings), `tools/` and the plugin SDK's generated types in
`crates/plugins/bindings/`.

**Local and CI results differ.** CI uses a newer CodeQL release with more and changed
queries (Rust support in particular is young and grows with each release), so the
numbers below are tied to CLI 2.22.4 and will not match the first CI run. Triage the CI
results with the same policy.

**Rust analysis quality.** On this workspace the Rust extractor reported 24 of 93 files
extracted with errors: it could not build or run the proc macros (`serde`, `ts-rs`
derives) with the pinned toolchain, and left `thread_local!` and some other macro calls
unresolved. Code generated by macros is therefore not analysed, and data flow through it
is lost. The small number of Rust findings is not evidence that the Rust code is clean.

## Triage policy

Every result gets one of three outcomes, recorded here with file, function and rule:

- **True positive**: fixed in its own commit, with a test where the fix changes
  behaviour. A true positive that cannot be fixed yet is listed here with a proposed fix.
- **False positive**: the reason the query is wrong for this code. In GitHub code
  scanning it is dismissed as "False positive" with a comment pointing to this document.
- **Won't fix**: the finding is accurate but the risk does not apply (test fixtures,
  local developer tools); the reason is stated.

Results are never silenced without a written reason: a `query-filters` exclusion in the
CodeQL configuration, an `#[allow]` or a `// codeql` suppression carries its reason next
to it and has an entry here. The configuration excludes two queries, for the SolidJS refs
(see below). Line numbers move; each entry also names the function or component,
which is how to find it again.

## Baseline: 2026-12-01

Commit `efdc2da`, CodeQL CLI 2.22.4, packs listed above, `security-and-quality`. 75
results: 3 Rust, 72 JavaScript/TypeScript, 0 in the workflows. Severity is GitHub's:
`security-severity` 7.0 and above is high, 4.0 to 6.9 medium; quality queries report
error or warning.

| Severity | Rule | Count |
| --- | --- | --- |
| high | `rust/cleartext-logging` | 3 |
| high | `js/reflected-xss` | 3 |
| high | `js/insecure-randomness` | 3 |
| high | `js/clear-text-storage-of-sensitive-data` | 1 |
| high | `js/bad-tag-filter` | 1 |
| high | `js/file-system-race` | 1 |
| medium | `js/bad-code-sanitization` | 10 |
| medium | `js/http-to-file-access` | 2 |
| medium | `js/file-access-to-http` | 1 |
| error | `js/property-access-on-non-object` | 37 |
| warning | `js/trivial-conditional` | 12 |
| warning | `js/useless-assignment-to-local` | 1 |

By area: UI page 51, `app` Rust 2, `vault` 1, `tools/bench` 5, `tools/e2e` 16. One is a
true positive (a dead assignment in the UI); none is a vulnerability.

A local rerun of the JavaScript analysis on 2026-12-01, with the same CLI, packs and the
`query-filters` exclusion, gave 13 results: the SolidJS refs are no longer reported, and
the true positive and the nine `js/bad-code-sanitization` results in `tools/e2e` are
fixed. What remains is listed below as false positive or won't fix. Rust and the
workflows were not rerun.

### UI page (`crates/app/ui`)

**True positive, fixed.** `js/useless-assignment-to-local`, `ui/src/menu.tsx:156` (now
`ui/src/overlays/menu/state.ts`), function `targetOf`: the `.downloads` branch assigned `found` and
returned `null` instead of it, so the assignment was dead. `.downloads` is the downloads
sheet, a container like `.settings`, which is not outlined as the menu's target either,
so the branch keeps returning `null` and no longer assigns.

**False positive, excluded: SolidJS refs (49 results).** `js/property-access-on-non-object` (37)
and `js/trivial-conditional` (12). CodeQL does not model Solid's `ref={x}` attribute,
which the Solid compiler turns into an assignment to `x` when the element is created. It
sees `let x!: HTMLElement;` (or `let x: HTMLElement | undefined;`) with no assignment
and concludes that `x` is always undefined. Every result reads a ref after the element
exists (in an event handler, `onMount` or an effect). TypeScript checks these files in
`strict` mode, so a ref that could really be undefined is a type error unless declared
with `!`. Results at `efdc2da`, before the UI page was split into modules, by component
and ref:

| File | Component or function | Refs |
| --- | --- | --- |
| `ui/src/main.tsx:240-429` | `Omnibox` (`blurred` and the suggestion list's handlers) | `address` |
| `ui/src/main.tsx:554-560` | `FindBar` (`find`) | `input` |
| `ui/src/main.tsx:614` | `PromptSheet` (`onMount`) | `input`, `primary` |
| `ui/src/main.tsx:761-765, 843` | `Sidebar` (`placeHighlight`, the pointer-down handler) | `list`, `highlight`, `downloadsButton` |
| `ui/src/menu.tsx:365` | `Measure` | `box` |
| `ui/src/menu.tsx:510-515` | `Panel` (key handler) | `highlight` |
| `ui/src/passwords.tsx:198` | `SecretInput` | `el` |
| `ui/src/passwords.tsx:560-611` | `PasswordLayer` (`layout`, `Body`) | `el` |
| `ui/src/passwords.tsx:845-857` | `LoginEditor` (`save`) | `user`, `password`, `note` |
| `ui/src/settings.tsx:380-388` | `SettingsView` (`place`) | `list`, `highlight`, `search` |
| `ui/src/sitecard.tsx:700-761` | `CardLayer` (`layout`, `Card`) | `el` |
| `ui/src/surface.tsx:85, 185` | `paint`, `endSurface` | `canvas` (module-level) |

These two queries would flag every new ref, and `js/property-access-on-non-object` has
error severity, so each UI pull request would bring new alerts to dismiss.
`.github/codeql/codeql-config.yml` therefore excludes both with `query-filters`, by query
id, with the reason as a comment. Query filters cannot be limited to a path, so the two
queries are also off for `tools/` and `crates/plugins/bindings/`, which have no type
checking; at the baseline neither query had a result there. If CodeQL learns Solid's
refs, or the UI page stops using them, remove the exclusion.

**False positive.** `js/bad-tag-filter`, `ui/vite.config.ts:89`, plugin `singleFile`
(the `divider.html` step): the regular expressions find the one `<script>` and `<style>`
block of our own `divider.html` to hash them for its Content-Security-Policy. They do
not filter untrusted HTML, and a page they do not match makes the build throw instead of
passing it through.

### `app` Rust code, recorded for later

**False positive.** `rust/cleartext-logging`, `src/logins/generate.rs:100` (test
`passwords_have_the_length_and_every_class`) and `:128` (test
`a_draw_without_every_class_is_drawn_again_as_a_whole`): an `assert!` message prints a
password generated in the test so a failure shows it. The values are random and exist
only in the test process; this is not production logging.

### `vault`

**False positive.** `rust/cleartext-logging`, `tests/golden.rs:81`, test
`the_nfc_golden_file_opens_with_composed_and_decomposed_passphrases`: the `assert_eq!`
message prints which spelling of the fixture passphrase failed. The passphrase is public:
it is written in the same test.

### `tools/bench`

- **Won't fix.** `js/bad-code-sanitization`, `memory.mjs:180`, `command`: a command is
  embedded in a `Runtime.evaluate` expression as `JSON.stringify(JSON.stringify(cmd))`.
  The query warns because `JSON.stringify` does not escape for HTML `<script>` contexts;
  here the result is evaluated as JavaScript through DevTools, never placed in HTML,
  and since ES2019 every `JSON.stringify` output is a valid JavaScript string literal.
  The inputs are URLs from the repository's own tab-set files.
- **False positive.** `js/file-access-to-http`, `memory.mjs:136`, `Session.send`: tab-set
  URLs read from a file are sent to the browser's own DevTools endpoint on 127.0.0.1;
  opening them is the purpose of the tool.
- **False positive.** `js/http-to-file-access`, `memory.mjs:287` (writing `run.json`)
  and `run.mjs:296`, `source` (the downloaded benchmark archive): writing measured
  results and the pinned benchmark sources is the purpose of the tools. The archive is
  fetched over HTTPS by full commit hash into `target/bench/`, extracted with
  `--no-same-owner` into a staging directory, and its SHA-256 is recorded in each run.
  It is not checked against an expected hash because GitHub does not guarantee
  byte-stable archives; that is a maintainers' choice (see below).
- **Won't fix.** `js/file-system-race`, `run.mjs:362`, the local file server: the file
  is checked with `statSync` (directory or file) and then read. The served tree is the
  extracted, pinned benchmark source under `target/bench/`, which nothing changes while
  a benchmark runs, and the server listens on 127.0.0.1 only. Changing the server
  without rerunning the benchmarks would be an unverified change to the measurement
  harness.

### `tools/e2e`

- **Fixed.** `js/bad-code-sanitization` (9): `smoke.mjs:456` (`command`), `:514`
  (`centerOf`), `:1186` (`clickCardButton`), `:1777` (`centerIn` in the split-view
  checks), `:2101` (`ask` in the divider checks), `:3182-3183` (`clickInPasswordCard`),
  `:3336` (the frame click in the password-keyring checks), and `governor.mjs:82`
  (`command`). Values were embedded with `JSON.stringify` into `Runtime.evaluate`
  expressions. The checks (now split into `tools/e2e/lib/` and `tools/e2e/checks/`) call
  functions in the page with `Session.call` in `lib/harness.mjs` (and its copy in
  `governor.mjs`), which passes the values as arguments of `Runtime.callFunctionOn`
  instead of building source text. Expressions that still splice in a value carry only
  numbers from the browser's state, the fixture server's own origin or fragments of the
  checks' own code; no query flags them.
- **False positive.** `js/reflected-xss`, `smoke.mjs:108, 120, 127` (now
  `lib/fixtures.mjs`), and `js/clear-text-storage-of-sensitive-data`, `smoke.mjs:114`,
  all in the fixture `server`: the test's own local fixture server reflects the query
  string and sets a test cookie on purpose, to check what the browser shows and stores.
  It serves only the browser under test and the values are generated by the test.
- **False positive.** `js/insecure-randomness`, `smoke.mjs:32, 35, 36` (now
  `lib/fixtures.mjs`; `secretCookieValue`, `loginPassword`, `vaultPassword`):
  `Math.random()` makes the test values unique so a search of the throwaway profile
  finds nothing else. They need uniqueness, not secrecy.

## Open decisions for the maintainers

- **Code scanning setup.** `codeql.yml` is an advanced setup. If GitHub's default setup
  is enabled for the repository, uploads from this workflow are rejected; turn default
  setup off (Settings, Code security, Code scanning).
- **Required checks.** Which jobs a branch rule on `main` requires: `Formatting`, `UI
  build, clippy and tests`, and the three `Analyze` jobs are candidates. Code scanning
  alerts fail a pull request's check according to the repository's alert severity
  threshold.
- **Cache budget.** The CEF cache holds 1.6 GB per CEF version before compression (its
  compressed size is not measured), plus
  the crate and npm caches; GitHub evicts beyond 10 GB per repository. Caching `target/`
  would speed up builds but compete for that space.
- **Benchmark archive hashes.** Whether `tools/bench/run.mjs` should refuse an archive
  whose SHA-256 differs from a pinned value, at the risk of failing when GitHub
  regenerates archives.
