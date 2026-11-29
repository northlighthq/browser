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

/** What the address bar's leading icon shows for `url`. */
export function addressKind(url: string, focused: boolean): "search" | "secure" | "insecure" {
  if (focused || !url || url === "about:blank") return "search";
  try {
    return new URL(url).protocol === "https:" ? "secure" : "insecure";
  } catch {
    return "insecure";
  }
}

/** Byte count for people: `512 B`, `3.4 MB`, `120 MB`. */
export function formatBytes(n: number): string {
  if (n < 1024) return `${n} B`;
  const units = ["KB", "MB", "GB"];
  let value = n / 1024;
  let unit = 0;
  while (value >= 1024 && unit < units.length - 1) {
    value /= 1024;
    unit += 1;
  }
  return `${value.toFixed(value < 10 ? 1 : 0)} ${units[unit]}`;
}
