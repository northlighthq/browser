# 0042. PDF viewer in the theme's appearance

Status: Proposed
Date: 2026-12-04

## Context

PDFs open in Chromium's built-in viewer: the page of a component extension
(`chrome-extension://mhjfbmdgcfjbbpaeojofohoefgiehjai/index.html`) that draws the
toolbar, the side panel and the annotation tools, with PDFium behind it in a frame of
its own. It kept Chromium's grey look in every theme. Replacing it with pdf.js was
rejected: it would lose PDFium (rendering, forms, ink annotations) and bring a second
PDF engine with its own security record.

What CEF 158 does, found by inspecting the live viewer through DevTools on a throwaway
profile (Xvfb, debug build), since its resources are compressed in `resources.pak`:

- The viewer is an out-of-process frame of the tab (`PdfOopif`): a DevTools target of
  type `iframe` whose `parentFrameId` is the tab's main frame. `on_load_end` reports it
  with the extension's URL and the main frame as its parent.
- It is built from Chromium's WebUI components (cr-elements, Lit), styled through CSS
  custom properties. Some are declared on the document's `html` element
  (`--viewer-pdf-toolbar-background-color`, `--viewer-side-background-color`, the
  `--google-*` palette, cr-elements' `--cr-fallback-color-*`), some are read from the
  root without being declared (`--color-sys-state-hover`, `--color-menu-background` and
  others that Chrome's colour pipeline would provide), and many are declared inside the
  components' shadow roots (`--pdf-toolbar-text-color: rgb(241,241,241)` on
  `viewer-toolbar`, menu colours as `var(--google-grey-900)`).
- A style sheet in the document reaches the first two kinds, and through the palette
  the shadow-root declarations written as `var(--google-…)`. It cannot reach the
  literal values inside shadow roots: the toolbar's text and icons stay light grey.
- The space around the pages is painted by the plugin in the colour of the `embed`'s
  `background-color` attribute, which the viewer sets once from a constant
  (`0xff282828`). No style sheet changes it.
- The CSS domain lists the components' constructed style sheets too, and
  `CSS.setStyleSheetText` on one of them changed a shadow-root token (tested).
- A style sheet made with `CSS.createStyleSheet` in a session attached to the frame
  stays in the document after the session detaches, and keeps its id: a later session
  sees it (`CSS.styleSheetAdded`, origin `inspector`) and can refill it. Each
  `CSS.createStyleSheet` in a new session makes another sheet.
- CEF hands answers from a flattened child session (they carry `sessionId`) to
  DevTools message observers only as raw messages: `on_dev_tools_method_result` is not
  called for them.

## Decision

The browser gives the viewer its theme the way it gives DevTools theirs (ADR 0013):
CSS only, through the DevTools protocol, no script in the viewer.

- When a tab's main frame shows the viewer, the browser finds the viewer's target from
  the tab's own DevTools session (`Target.getTargetInfo`, `Target.getTargets`),
  attaches a session to it (`Target.attachToTarget` with `flatten`), enables the DOM
  and CSS domains, creates one style sheet in the viewer's document (or refills the one
  it made before), disables the domains and detaches. A theme change refills the
  sheet. No auto-attach: no other frame or worker of the page is attached, and none
  loses its idle timeout.
- The sheet (`ui::theme::pdf_viewer_sheet`) sets the root tokens, the palette and
  cr-elements' roles listed above, from the chosen theme's **dark** look, with a
  selector that outweighs the viewer's own `html` rules. The viewer stays dark in the
  light variant too, as Chromium's does: its toolbar text and the space around the
  pages are dark-only and out of reach, so a light toolbar would be unreadable.
- The components' constructed style sheets are not edited: that works, but it rewrites
  Chromium's component sheets by searching their text, which a CEF bump can break
  silently and which affects every viewer in the renderer at once.
- The viewer's "Save to Google Drive" button is removed by disabling the feature
  `PdfSaveToDrive` (`security/privacy.rs`): it needs a Google account in the browser.

## Consequences

- The viewer's toolbar, side panel, menus, dialogs, selection and annotation accents
  follow the theme, and change with it while a PDF is open.
- Not followed: the light variant (above), the font (the theme's font is not available
  in the extension's document), the density (the toolbar's height is declared inside a
  shadow root), and corners other than cards'. A PDF embedded in a page (`<embed>`,
  `<iframe>`) keeps Chromium's look: only the viewer of the tab's main frame is styled.
- The token names are Chromium's and may change with any CEF bump. The end-to-end check
  `navigation.pdfViewerTheme` reads the backgrounds the viewer draws with them and fails
  when they stop applying; on every CEF bump check the names in the viewer.
- While DevTools are open on a PDF tab, their frontend also receives the few messages
  of the viewer's session (all messages of the page's session with another session's id
  go to it, `developer::devtools::from_page`); it does not know that session and drops
  them (UNVERIFIED beyond reading the frontend's session router).
- Revisit if Chromium provides the viewer's colours from the browser's colour pipeline
  in CEF (then the browser could set them directly), if the plugin's background becomes
  stylable, or if a CEF bump removes `CSS.createStyleSheet`.
