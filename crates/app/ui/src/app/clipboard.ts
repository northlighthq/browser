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
