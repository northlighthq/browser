# 0053. The browser is GPL-3.0-or-later; the plugin and theme kit stays permissive

Status: Accepted
Date: 2026-12-05

## Context

The repository had no license, so nobody outside the project could use, change or
redistribute any of it. The crates plugin and theme authors build on (`ipc`, `package`,
`devkit`, `theme`, `host`) and the JavaScript SDK already said `MIT OR Apache-2.0`, without
the license texts.

The browser's goals are privacy and resistance to theft. A permissive license would let
anyone ship a closed build of it with tracking, advertising or weakened protections added,
under its name or another. A copyleft license makes every distributed version carry its
source, so such changes can be seen.

What the browser builds on allows a GPL-3.0 combination: Chromium and CEF are BSD-style;
the `adblock` crate and three crates it uses are MPL-2.0, which permits combining with
the GPL (none carries the "Incompatible With Secondary Licenses" notice); the other Rust
dependencies (`cargo metadata`, 2026-12-05) are under MIT, Apache-2.0 (compatible with
GPL-3.0, not GPL-2.0), BSD-3-Clause, ISC, Zlib, Unicode-3.0 or bzip2-1.0.6, with
`webpki-roots`' certificate data under CDLA-Permissive-2.0. The UI page uses `solid-js`
(MIT) and the Inter font (SIL Open Font License 1.1, which allows bundling a font with
software under any license). Code under GPL-3.0, such as the scriptlets of uBlock Origin,
may be combined with it.

Alternatives considered:

- MPL-2.0 (Firefox, Brave): copyleft per file only; a closed build can add files of its
  own around ours, and GPL code cannot be combined without the whole becoming GPL.
- AGPL-3.0: adds duties for programs offered over a network, which a desktop browser is
  not; it would only discourage contributors.
- MIT or Apache-2.0 for everything: allows the closed builds described above.

## Decision

The browser is under the GNU General Public License, version 3 or any later version
(`GPL-3.0-or-later`): the crates `app`, `vault`, `sealer`, `plugins`, `import` and
`winmain`, and every file in the repository that does not state another license.

The plugin and theme kit stays under `MIT OR Apache-2.0`, so plugins and themes can use
any license: `ipc`, `package`, `devkit`, `theme`, `host`, `sdk/js` and
`examples/plugins`. Plugins run in their own host processes and talk to the browser only
through the protocol in `ipc`. These crates never depend on a GPL crate in what they
ship; `host` uses `plugins` only in its tests.

The license texts are in `LICENSE` (GPL-3.0), `LICENSE-MIT` and `LICENSE-APACHE`; each
crate's `Cargo.toml` and `sdk/js/package.json` state their license.

## Consequences

- Anyone may use, study, change and redistribute the browser; whoever distributes it, or
  a changed version, must do so under the GPL with its source.
- Code under GPL-3.0 (for example uBlock Origin's scriptlets) may be shipped with the
  browser. Shipping it remains a separate decision about review and updates, not about
  the license.
- A GPL dependency may not enter the permissive crates; a new dependency of the browser
  must be GPL-3.0-compatible (Apache-2.0 is, GPL-2.0-only is not).
- Distribution channels that refuse GPL-3.0 software (Apple's App Store) are closed to
  the browser; none is planned.
- Changing the license later needs every copyright holder's agreement; contributions
  from outside the project's organisation should come with a sign-off (Developer
  Certificate of Origin) before they are merged.
- Revisit if the plugin protocol ever lets plugins link into the browser process, which
  would make the permissive kit's boundary unclear.
