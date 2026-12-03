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

/** A piece of an address as the unfocused address field draws it. */
export type AddressPart = {
  kind: "host" | "path" | "query" | "fragment" | "sep";
  text: string;
  /** The whole piece, when `text` shortens it. */
  full?: string;
};

/** Shortest piece that can count as random: shorter ones are shown as they are. */
const RANDOM_MIN = 16;

/**
 * Whether `piece` of an address looks like a token or an id rather than words: 16
 * characters or more that are not words and short numbers split by `-`, `_`, `.`, `~`,
 * `+`, `,` or brackets (`my-long-article-title-2024` and `Rust_(language)` are words;
 * `a8f5f167f44f4964e6c998dee827110c`, a UUID or `eyJhbGciOiJIUzI1NiJ9` are not).
 */
export function looksRandom(piece: string): boolean {
  if (piece.length < RANDOM_MIN) return false;
  const words = piece.split(/[-_.~+,()]+/).filter((w) => w !== "");
  const wordLike = (w: string) =>
    /^\d{1,8}$/.test(w) ||
    // Letters with few capitals: words, CamelCase titles; not a case-mixed token.
    (/^[a-z]+$/i.test(w) && (w.match(/[A-Z]/g)?.length ?? 0) <= Math.max(1, w.length / 4));
  return !words.every(wordLike);
}

/**
 * The pieces of `url` the unfocused address field draws: the host first and never
 * shortened, then the path's segments, the query's keys and values and the fragment,
 * which the field dims; a piece that `looksRandom` is drawn as "…" with the whole piece
 * in `full`. Characters stay as the address has them (percent-encoded), so no decoded
 * control or look-alike character can change what the host appears to be. Only http
 * and https addresses are split; for others the result is empty and the field shows
 * `shownAddress`.
 */
export function addressParts(url: string): AddressPart[] {
  let u: URL;
  try {
    u = new URL(url);
  } catch {
    return [];
  }
  if ((u.protocol !== "https:" && u.protocol !== "http:") || !u.host) return [];
  const piece = (kind: AddressPart["kind"], text: string): AddressPart =>
    looksRandom(text) ? { kind, text: "…", full: text } : { kind, text };
  const parts: AddressPart[] = [{ kind: "host", text: u.host }];
  if (u.pathname !== "/") {
    for (const segment of u.pathname.split("/").slice(1)) {
      parts.push({ kind: "sep", text: "/" });
      if (segment !== "") parts.push(piece("path", segment));
    }
  }
  if (u.search.length > 1) {
    u.search
      .slice(1)
      .split("&")
      .forEach((pair, i) => {
        parts.push({ kind: "sep", text: i === 0 ? "?" : "&" });
        const at = pair.indexOf("=");
        if (at < 0) {
          parts.push(piece("query", pair));
          return;
        }
        if (at > 0) parts.push(piece("query", pair.slice(0, at)));
        parts.push({ kind: "sep", text: "=" });
        if (at < pair.length - 1) parts.push(piece("query", pair.slice(at + 1)));
      });
  }
  if (u.hash.length > 1) {
    parts.push({ kind: "sep", text: "#" });
    parts.push(piece("fragment", u.hash.slice(1)));
  }
  return parts;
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
