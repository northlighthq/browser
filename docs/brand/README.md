# Brand

Nyzuri's logo, as the browser, its packages and this repository's README show it.

| File | What it is |
| --- | --- |
| `nyzuri-icon-dark.svg` | The application icon: three blue arcs on a dark tile |
| `nyzuri-icon-light.svg` | The same on a blue tile, for light backgrounds |
| `nyzuri-icon-dark-16.svg`, `nyzuri-icon-dark-24.svg` | The icon fitted to the pixel grid at 16 and 24 px, where the full drawing blurs |
| `nyzuri-mark-16.svg` | The arcs alone, fitted to 16 px: the new tab page's favicon, on either theme |
| `nyzuri-banner-dark.svg`, `nyzuri-banner-light.svg` | The icon with the wordmark |

Copies are kept where each build reads them: `packaging/icons/icon.svg` (the dark
tile; the PNGs there are rendered from these files, see `packaging/README.md`),
`crates/app/ui/src/assets/brand/` (the UI page) and
`crates/app/assets/new-tab-icon.png` (the new tab page's favicon, rendered at 32 px).
A test in `crates/app/src/ui/icon.rs` checks that the SVG copies match these files.

Use the files as they are; do not set the wordmark in a font or change the colours.

## Ownership

Nyzuri and its logo are marks of uqLock. These files and their copies elsewhere in
this repository are not covered by the repository's licences (GPL-3.0-or-later, MIT,
Apache-2.0): those licences cover the code and documentation, not the right to use the
marks. Builds of the browser distributed under another name should replace them.
