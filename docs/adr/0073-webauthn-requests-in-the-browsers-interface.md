# 0073. WebAuthn requests in the browser's own interface

Status: Proposed
Date: 2026-12-07

## Context

A page that calls `navigator.credentials.create` or `get` with a public key (security
keys, passkeys, a phone over the hybrid transport) gets Chrome's WebAuthn dialog, even in
an Alloy-style view: checked on 2026-12-07 on Xvfb with the patched libcef of
0.1.0-alpha.1, where a `create` request showed Chrome's light "Turn on Bluetooth?"
sheet centred over the page. It is the only Chrome window the browser shows, in Chrome's
style and colours, and it ignores the browser's theme.

In Chromium 158 the request's state lives in `AuthenticatorRequestDialogModel`
(`chrome/browser/webauthn/`), which moves through steps (choose a mechanism, insert and
touch a USB key, PIN, choose an account, QR code for a phone, errors). Each step is
described by a sheet model (`chrome/browser/ui/webauthn/sheet_models.h`): title,
description, error, buttons and their state, and the actions behind them. The views
dialog only draws the sheet models. It is created in one place,
`AuthenticatorRequestDialogViewController::Create`, which the model calls when it enters
a step that shows a dialog. CEF 158 has no WebAuthn callbacks, and that function is
Chromium's, not CEF's, so a CEF patch alone cannot replace the dialog.

## Decision

A patch to Chromium lets CEF create the dialog, a patch to CEF hands every step to the
browser, and the browser draws its own card.

- `patches/chromium/webauthn-dialog-factory.patch` adds
  `AuthenticatorRequestDialogViewController::SetEmbedderFactory`: when a factory is set,
  `Create` asks it first and creates Chrome's views dialog only if it returns null.
- `patches/cef/webauthn-dialog.patch` adds `libcef/browser/embedder/webauthn_dialog.cc`
  with two exports. `cef_set_webauthn_dialog_reporter(reporter)` sets the factory: a
  request in one of the embedder's browsers gets an `EmbedderDialog`, which builds the
  same sheet models as Chrome's dialog and, after every change, calls the reporter on
  the UI thread with the browser identifier, a request identifier, a step generation and
  the step as JSON. The JSON holds Chrome's own text (title, description, error, button
  labels), the relying party identifier from the model, the account the page wants to
  create, the mechanisms, the accounts, the PIN's minimum length and remaining attempts,
  and the QR code as modules (generated in libcef with Chromium's own generator).
  `cef_webauthn_dialog_act(request, generation, action, index, text, confirmation)`
  carries out accept, cancel, the other-mechanism button, a mechanism, an account or a
  PIN. It is refused when the request is gone, when the generation is not the current
  step's, or when the action does not fit the step. The reporter is called through a
  `DISABLE_CFI_ICALL` function (see `docs/libcef-builds.md`).
- `ci/libcef/build.sh` applies `patches/chromium/` to the Chromium checkout after CEF's
  patches. Those patches may only change files CEF's patches leave alone, so each file
  can be put back with git; the build records which files it changed and puts them back
  first next time. Files a CEF patch adds live under `libcef/browser/embedder/`, which
  the build removes before applying the patches. The manifest lists Chromium's patches
  as `chromium/<name>`.
- The browser looks both exports up (`system/contents.rs`). With them, it draws the
  request as a card under the address bar while the request's tab is active, where the
  page's other questions are, in the browser's theme: nothing is drawn over the page, so
  the page cannot imitate the card. The card shows the relying party identifier the
  model gives, never an origin of its own making. Text from
  the model is shown as text, shortened. The PIN goes from the card straight to
  `cef_webauthn_dialog_act` in one command; it is never part of the state pushed to the
  interface page and never logged. Without the exports, Chrome's dialog stays.

## Consequences

- WebAuthn looks like the rest of the browser, and each step can be drawn with its own
  layout. Steps the card does not know get a generic layout from Chrome's text and
  buttons, so a step Chromium adds still works, with Cancel always available.
- The PIN of a security key passes through the interface page's renderer, as the vault's
  password does (ADR 0008, "the text is in its memory while it is typed"): a compromised interface renderer could read it. Chrome's own
  dialog keeps it in the browser process. Accepted because the interface page is the
  browser's own, holds no web content, and already handles the vault's secrets.
- A page cannot answer its own request: only the browser process calls the export, and
  actions name the step they answer, so a click that lands after the step changed does
  nothing.
- Patching Chromium adds a second kind of patch to rebase on every CEF bump. The hook is
  a few lines in one file; the work is in CEF's tree. A Chromium bump that adds or
  renames a step stops the CEF patch from compiling, which is when the step list and the
  card must be checked.
- Google Password Manager steps need a Google account the browser never signs in to;
  they are not expected, and if one shows it gets the generic layout.
- Conditional mediation (passkeys offered in a login field's suggestions) does not go
  through this dialog and stays unsupported.
- This is a security-sensitive change: it needs both maintainers' review.
- Revisit if CEF gains WebAuthn callbacks, or if Chrome's sheet models stop being
  independent of views.
