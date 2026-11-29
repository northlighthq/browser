/** Full URL while editing; only the host otherwise (less noise, harder to spoof). */
export function shownAddress(url: string, focused: boolean): string {
  if (!url || url === "about:blank") return "";
  if (focused) return url;
  try {
    return new URL(url).host || url;
  } catch {
    return url;
  }
}
