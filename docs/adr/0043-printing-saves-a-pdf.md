# 0043. Printing saves a PDF

Status: Proposed
Date: 2026-12-04

## Context

`window.print()`, the PDF viewer's print button and Chromium's print shortcut did
nothing: CEF's Alloy style has no print preview and no print dialog of its own. On
Linux CEF leaves printing to the embedder through `CefPrintHandler`
(`include/cef_print_handler.h`): it asks for default settings (`OnPrintSettings`), for
the dialog (`OnPrintDialog`, answered through a callback with the settings to print
with), then renders the job into a PDF file and hands over its path (`OnPrintJob`),
which it deletes once the job's callback runs. The cef crate's defaults answer 0 to the
dialog and the job, which cancels printing without a word.

Sending the PDF to a printer would need a printer dialog (printers, paper, copies,
pages) and a way to submit the job: CUPS directly, or the desktop's print portal
(`org.freedesktop.portal.Print`). Neither exists in the browser yet.

What CEF 158 does, found on a throwaway profile (Xvfb, debug build, a two-page PDF and an
HTML page served locally):

- The three print paths reach the handler: the viewer's button, `window.print()` and
  `CefBrowserHost::Print` (the browser's own Print), each with `OnPrintStart`,
  `OnPrintSettings` with defaults, then `OnPrintDialog`.
- With Chromium's defaults the job never arrives: out-of-process printing
  (`EnableOopPrintDrivers`) renders the job in a print backend service that does not
  know CEF's handler, logs `Error rendering printed document via service ... kFailed`
  and shows Chromium's "Something went wrong when trying to print" dialog. With the
  feature disabled, `OnPrintJob` receives the PDF.
- Printing a tab that shows a PDF prints the document (PDFium lays it out again, every
  page), not the viewer's toolbar. An HTML page prints through Skia's PDF backend
  without headers or footers (no address or date on the pages).
- The viewer's download button already works through the browser's download handler:
  it saves the file as served. Saving a PDF with the viewer's annotations needs a file
  chooser, which the browser does not have yet (ADR 0041 adds one through the desktop
  portal).

## Decision

Printing saves the job as a PDF in the download folder, after the user agrees in the
browser's own sheet, which says that printing to a printer is not supported yet.

- `shell::handlers::print` answers CEF: defaults of the locale's paper (A4, or US
  Letter in the territories CLDR lists) at 300 dpi, portrait, one copy; the dialog is
  the prompt sheet (`PromptKind::Print`, "Save as PDF" or "Cancel"); a page whose
  dialogs are suppressed prints nothing, unless the user asked (below). The job's file is copied on the downloads
  thread to a new file named after the document (`navigation::printing::file_name`),
  never replacing one, and listed as a finished download; then CEF may delete its own.
  A failed copy is printed to stderr and shown as a notice.
- `Ctrl+P` (action `print`, bindable like the others) and Print… in the page menu call
  `CefBrowserHost::Print` on the active tab. Such a job is the user's, not the page's:
  it is not counted among the page's dialogs (ADR 0033's dialog limit) and is asked
  about even on a page whose dialogs are suppressed.
- On Linux only, `EnableOopPrintDrivers` is disabled
  (`tuning::PLATFORM_DISABLED_FEATURES`). Observed: with it on, every job failed inside
  the print backend service, so no working print path moves into the browser process.
  What runs there now is CEF writing the job's PDF to a file and the browser copying
  it. That no printer driver or CUPS code runs in the browser process along this path
  is read from CEF's design (its handler replaces the print dialog and the printing
  back end) and is UNVERIFIED by tracing. Security-sensitive: it changes a process
  flag, so it needs both maintainers' review. Elsewhere the feature stays on: on
  Windows CEF uses the system's print dialog and printer drivers, which the service
  isolates.
- Linux only: CEF calls the print handler on Linux. On Windows, Print and `Ctrl+P` call
  the same `CefBrowserHost::Print`, which shows the system's print dialog there
  (UNVERIFIED: not run on Windows).

## Consequences

- Every print path produces something the user can find and print elsewhere; the sheet
  and `README.md` say that printing to a printer is not supported.
- There is no choice of pages, paper, margins, scale or headers; Chromium's defaults
  apply.
- `Ctrl+P` is taken by the browser before the page sees it, as `Ctrl+F` is: a web
  application that binds it for itself no longer receives it.
- A page can ask to print as often as it can show dialogs; the prompt queue and the
  dialog suppression that limit `alert()` limit it too.
- The end-to-end check `downloads.printSavesPdf` prints through each path and fails if
  the handler stops receiving jobs, for example if a CEF bump makes printing
  out-of-process in a way the feature switch no longer turns off.
- Revisit when the browser gets a printer dialog (likely the desktop's print portal,
  which takes a PDF): printing to printers then needs either the portal, which keeps
  drivers out of the browser, or `EnableOopPrintDrivers` back on with a CEF that
  supports it.
