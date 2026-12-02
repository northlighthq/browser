// Keyed patches between two trees of a widget (`widget_patch`, a proposal in
// docs/plugins/components.md, section 1.2): a subset of JSON Patch (RFC 6902) whose
// paths are JSON pointers into the last tree the browser holds. Lists whose elements
// all carry distinct keys (the rows of a `list`) are compared by key, so an inserted,
// removed or moved row is one operation the UI page can animate; every other list is
// compared by position. The operations apply in order.

/** One operation of a patch. */
export type Operation =
  | { op: "replace"; path: string; value: unknown }
  | { op: "add"; path: string; value: unknown }
  | { op: "remove"; path: string }
  | { op: "move"; from: string; path: string };

/** Escapes a JSON pointer token (RFC 6901). */
function token(text: string | number): string {
  return String(text).replaceAll("~", "~0").replaceAll("/", "~1");
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

/** The keys of `list` when every element is an object with a distinct string `key`. */
function keysOf(list: readonly unknown[]): string[] | undefined {
  const keys: string[] = [];
  for (const item of list) {
    if (!isRecord(item) || typeof item["key"] !== "string" || keys.includes(item["key"])) {
      return undefined;
    }
    keys.push(item["key"]);
  }
  return keys;
}

/** The operations that turn `before` into `after`; none when they are equal. */
export function diff(before: unknown, after: unknown, path = ""): Operation[] {
  const ops: Operation[] = [];
  compare(before, after, path, ops);
  return ops;
}

function compare(before: unknown, after: unknown, path: string, ops: Operation[]): void {
  if (Array.isArray(before) && Array.isArray(after)) {
    const beforeKeys = keysOf(before);
    const afterKeys = keysOf(after);
    if (beforeKeys !== undefined && afterKeys !== undefined && before.length > 0 && after.length > 0) {
      keyed(before, beforeKeys, after, afterKeys, path, ops);
    } else {
      positional(before, after, path, ops);
    }
    return;
  }
  if (isRecord(before) && isRecord(after) && before["kind"] === after["kind"]) {
    for (const field of Object.keys(before)) {
      if (!(field in after)) {
        ops.push({ op: "remove", path: `${path}/${token(field)}` });
      }
    }
    for (const [field, value] of Object.entries(after)) {
      if (field in before) {
        compare(before[field], value, `${path}/${token(field)}`, ops);
      } else {
        ops.push({ op: "add", path: `${path}/${token(field)}`, value });
      }
    }
    return;
  }
  if (!same(before, after)) {
    ops.push({ op: "replace", path, value: after });
  }
}

function positional(before: readonly unknown[], after: readonly unknown[], path: string, ops: Operation[]): void {
  const common = Math.min(before.length, after.length);
  for (let i = 0; i < common; i++) {
    compare(before[i], after[i], `${path}/${i}`, ops);
  }
  for (let i = before.length - 1; i >= after.length; i--) {
    ops.push({ op: "remove", path: `${path}/${i}` });
  }
  for (let i = before.length; i < after.length; i++) {
    ops.push({ op: "add", path: `${path}/${i}`, value: after[i] });
  }
}

function keyed(
  before: readonly unknown[],
  beforeKeys: readonly string[],
  after: readonly unknown[],
  afterKeys: readonly string[],
  path: string,
  ops: Operation[],
): void {
  // The keys in the order the browser's list has them while the operations apply.
  const current = [...beforeKeys];
  for (let i = current.length - 1; i >= 0; i--) {
    if (!afterKeys.includes(current[i] as string)) {
      ops.push({ op: "remove", path: `${path}/${i}` });
      current.splice(i, 1);
    }
  }
  // Placing each row at its final index never moves a row placed before it.
  afterKeys.forEach((key, j) => {
    const at = current.indexOf(key);
    if (at === -1) {
      ops.push({ op: "add", path: `${path}/${j}`, value: after[j] });
      current.splice(j, 0, key);
      return;
    }
    if (at !== j) {
      ops.push({ op: "move", from: `${path}/${at}`, path: `${path}/${j}` });
      current.splice(at, 1);
      current.splice(j, 0, key);
    }
    compare(before[beforeKeys.indexOf(key)], after[j], `${path}/${j}`, ops);
  });
}

function same(a: unknown, b: unknown): boolean {
  if (a === b) {
    return true;
  }
  if (Array.isArray(a) && Array.isArray(b)) {
    return a.length === b.length && a.every((item, i) => same(item, b[i]));
  }
  if (isRecord(a) && isRecord(b)) {
    const fields = Object.keys(a);
    return fields.length === Object.keys(b).length && fields.every((f) => f in b && same(a[f], b[f]));
  }
  return false;
}
