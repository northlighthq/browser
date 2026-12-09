// Copying to the clipboard. The browser allows this page (and no web page) to copy
// without a click of its own, so menu entries chosen in a native menu can copy too.

/** Puts `text` on the clipboard; returns whether the clipboard took it. */
export function copyText(text: string): boolean {
  const onCopy = (e: ClipboardEvent) => {
    e.clipboardData?.setData("text/plain", text);
    e.preventDefault();
  };
  document.addEventListener("copy", onCopy, true);
  const copied = document.execCommand("copy");
  document.removeEventListener("copy", onCopy, true);
  if (!copied) console.error("cannot copy: the clipboard refused");
  return copied;
}

/**
 * The clipboard's text (not the primary selection; `""` when it holds no text), or
 * `null` when Chromium refused to hand it over.
 *
 * This page is a data: URL, not a secure context, so the asynchronous Clipboard API is
 * missing; the browser allows this page alone `execCommand("paste")`, and Chromium hands
 * over the clipboard only while the page handles the user's own input or a gesture the
 * browser runs here. Call it from such a handler, never later.
 */
export function pasteText(): string | null {
  // Set by the paste event, which `execCommand` dispatches synchronously.
  const got: { text: string | null } = { text: null };
  const onPaste = (e: ClipboardEvent) => {
    got.text = e.clipboardData?.getData("text/plain") ?? null;
    // Nothing is inserted, whatever has the focus.
    e.preventDefault();
    e.stopImmediatePropagation();
  };
  document.addEventListener("paste", onPaste, { capture: true });
  try {
    document.execCommand("paste");
  } finally {
    document.removeEventListener("paste", onPaste, { capture: true });
  }
  return got.text;
}

/** A text a page wrote, as the browser reported it (`clickfix::removal::Expected`). */
export interface Written {
  text: string;
  /** Cut on its way to the browser: the clipboard holds it followed by more. */
  cut: boolean;
}

/** Line endings as LF: the Windows clipboard holds CRLF where a page wrote LF. */
const lf = (text: string) => text.replace(/\r\n?/g, "\n");

/**
 * Whether `clipboard` holds one of the texts a page wrote: the same text, line endings
 * aside, or for a text that was cut, one that starts with it.
 */
export function holdsWritten(clipboard: string, written: readonly Written[]): boolean {
  const now = lf(clipboard);
  return written.some(({ text, cut }) => {
    const expected = lf(text);
    return expected !== "" && (cut ? now.startsWith(expected) : now === expected);
  });
}

declare global {
  // Called by the browser process as a user gesture when a page copied a disguised
  // command: empties the clipboard if it still holds one of the texts the page wrote,
  // or whatever it holds when `written` is null (the page copied with
  // `execCommand("copy")`). What the clipboard holds is compared here and never sent.
  var clearClipboardIf: (written: Written[] | null) => void;
}
globalThis.clearClipboardIf = (written: Written[] | null) => {
  if (written !== null) {
    const now = pasteText();
    if (now === null) {
      // Unable to compare: the command is removed all the same.
      console.error("cannot read the clipboard to compare it with a page's command; emptying it");
    } else if (!holdsWritten(now, written)) {
      return;
    }
  }
  copyText("");
};
