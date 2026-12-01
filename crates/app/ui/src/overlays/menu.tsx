// Context menus. The browser builds every menu from its menu model (`menus.rs`): this
// page only says what was right-clicked and draws the menu the browser sends back on
// the surface over the window (surface.tsx), for this page, the top bar, pages and the
// split view divider alike. Its panels are measured out of sight first and placed by
// the browser, which sizes the surface once for the menu and all its submenus. When
// there is no surface the browser shows the menu natively and this page only marks
// what it belongs to. A choice goes back to the browser by item id; the few actions
// this page carries out itself (renaming in place, closing a tab with its animation)
// come back as "perform" messages.
//
// A text field's menu leaves the keyboard focus in the field, so the field keeps its
// selection for cut, copy and paste; otherwise the focus moves into the menu and the
// browser gives it back to where it was when the menu closes.

import { createEffect, createSignal, For, type JSX, onCleanup, onMount, Show, untrack } from "solid-js";
import { unwrap } from "solid-js/store";
import type { MenuIcon } from "../bindings/MenuIcon";
import type { MenuItem } from "../bindings/MenuItem";
import type { MenuMeasure } from "../bindings/MenuMeasure";
import type { MenuTarget } from "../bindings/MenuTarget";
import type { UiMenu } from "../bindings/UiMenu";
import type { UiPanel } from "../bindings/UiPanel";
import type { UiSurface } from "../bindings/UiSurface";
import { send } from "../app/bridge";
import {
  BackIcon,
  BookIcon,
  BoxIcon,
  BriefcaseIcon,
  CheckIcon,
  ChevronDownIcon,
  ChevronUpIcon,
  ChevronRightIcon,
  CloseIcon,
  CodeIcon,
  CopyIcon,
  DownloadIcon,
  EditIcon,
  FolderIcon,
  ForwardIcon,
  GearIcon,
  HeartIcon,
  HomeIcon,
  IncognitoIcon,
  LayersIcon,
  LinkIcon,
  LockIcon,
  MutedIcon,
  PinIcon,
  PlusIcon,
  ReloadIcon,
  SearchIcon,
  SidebarIcon,
  SpeakerIcon,
  SplitIcon,
  StarIcon,
  SunIcon,
  TrashIcon,
} from "../components/icons";
import { settingTarget } from "../settings/settings";
import { ui } from "../app/store";
import { current, endSurface, visible } from "../layout/surface";
import { topBarDoc } from "../layout/topbar";

/** How long a menu's closing animation runs, in ms; matches styles.css. */
const MENU_CLOSE_MS = 120;
/** How long the pointer rests on a submenu's row before it opens, in ms. */
const HOVER_MS = 140;
/** How long a pointer heading for an open submenu may cross other rows, in ms. */
const AIM_MS = 260;
/** A right button released this long after the menu opened chooses the item under it. */
const RELEASE_CHOOSE_MS = 220;
/** How long a text field's document may lose the focus to the menu before the menu
 * counts it as lost, in ms: the focus reaches the surface's document a little after it
 * leaves the field's. */
const BLUR_GRACE_MS = 60;

const ICONS: Record<MenuIcon, () => JSX.Element> = {
  plus: PlusIcon,
  pin: PinIcon,
  speaker: SpeakerIcon,
  muted: MutedIcon,
  split: SplitIcon,
  group: LayersIcon,
  copy: CopyIcon,
  link: LinkIcon,
  close: () => <CloseIcon size={12} />,
  folder: FolderIcon,
  gear: GearIcon,
  sidebar: SidebarIcon,
  sun: SunIcon,
  back: BackIcon,
  workspace: LayersIcon,
  home: HomeIcon,
  briefcase: BriefcaseIcon,
  book: BookIcon,
  code: CodeIcon,
  star: StarIcon,
  heart: HeartIcon,
  private: () => <IncognitoIcon size={14} />,
  container: BoxIcon,
  lock: LockIcon,
  forward: ForwardIcon,
  reload: ReloadIcon,
  search: SearchIcon,
  download: DownloadIcon,
  edit: EditIcon,
  trash: TrashIcon,
  collapse: ChevronUpIcon,
  expand: ChevronDownIcon,
};

// ------------------------------------------------------------------ opening

/** The element the open menu belongs to, marked while the menu is open. */
let invoker: HTMLElement | null = null;
/** Where the focus was before the menu opened. */
let returnFocus: HTMLElement | null = null;
/** The menu belongs to a text field, which keeps the focus. */
let fieldTarget = false;
/** The menu was opened from the keyboard: its first item is highlighted at once. */
let fromKeyboard = false;

// By tag name rather than `instanceof`: elements of the top bar's document belong to
// that window, whose classes are not this page's.
const isField = (el: Element): el is HTMLInputElement | HTMLTextAreaElement =>
  (el.tagName === "INPUT" && ["text", "search", "url", ""].includes((el as HTMLInputElement).type)) || el.tagName === "TEXTAREA";

/** What a right-click on `el` is about, and the element that stands for it. */
function targetOf(el: Element): [MenuTarget, HTMLElement | null] {
  if (isField(el)) {
    const start = el.selectionStart ?? 0;
    const end = el.selectionEnd ?? 0;
    const address = el.closest(".omnibox-wrap") !== null;
    return [{ kind: "field", address, selection: start !== end, empty: el.value === "" }, null];
  }
  const find = (selector: string) => el.closest<HTMLElement>(selector);
  let found: HTMLElement | null;
  if ((found = find("[data-setting]"))) {
    const target = settingTarget(found.dataset.setting ?? "");
    return [target ?? { kind: "settings" }, found];
  }
  if (find(".settings")) return [{ kind: "settings" }, null];
  if ((found = find(".tab[data-id], .tile[data-id], [data-tab]"))) {
    return [{ kind: "tab", id: Number(found.dataset.id ?? found.dataset.tab) }, found];
  }
  if ((found = find(".group-header[data-group]"))) return [{ kind: "group", id: Number(found.dataset.group) }, found];
  // The caret on the viewed workspace stands for the whole switcher (it opens the list).
  if ((found = find(".switch-caret"))) return [{ kind: "switcher" }, found.closest<HTMLElement>(".switcher")];
  if ((found = find("[data-workspace]"))) return [{ kind: "workspace", id: Number(found.dataset.workspace) }, found];
  if ((found = find(".switcher"))) return [{ kind: "switcher" }, found];
  if ((found = find(".profile"))) return [{ kind: "profile" }, found];
  if ((found = find(".new-container"))) return [{ kind: "container_picker" }, found];
  if ((found = find(".new-tab"))) return [{ kind: "new_tab_row" }, found];
  if ((found = find("[data-download]"))) return [{ kind: "download", id: Number(found.dataset.download) }, found];
  if ((found = find(".downloads"))) return [{ kind: "downloads" }, null];
  return [{ kind: "sidebar" }, null];
}

/**
 * Opens the menu for whatever was right-clicked (or chosen with the menu key or
 * Shift+F10). Installed on the document, and on the top bar's (`topBar`), so no element
 * of this page ever shows Chromium's own menu.
 */
export function onContextMenu(e: MouseEvent, topBar = false) {
  e.preventDefault();
  const doc = (e.target as Node | null)?.ownerDocument ?? document;
  const el = e.target && (e.target as Node).nodeType === Node.ELEMENT_NODE ? (e.target as Element) : doc.body;
  if (el.closest(".menu")) return;
  const [target, row] = targetOf(el);
  // Keyboard-opened menus report no pointer position: open below the focused element.
  fromKeyboard = e.clientX === 0 && e.clientY === 0;
  let { clientX: x, clientY: y } = e;
  if (fromKeyboard) {
    const box = row && row.getBoundingClientRect().width > 0 ? row : (el as HTMLElement);
    const r = box.getBoundingClientRect();
    x = r.left + Math.min(16, r.width / 2);
    y = r.bottom;
  }
  invoker?.classList.remove("menu-target");
  invoker = row;
  fieldTarget = target.kind === "field";
  returnFocus = (doc.activeElement as HTMLElement | null) ?? null;
  send({ cmd: "open_menu", target, x: Math.round(x), y: Math.round(y), top_bar: topBar });
}

// ------------------------------------------------------------------ actions carried out here

type Performer = (target: MenuTarget | null, value: string | null) => void;
const performers = new Map<string, Performer>();

/** Registers what this page does for a menu action it carries out itself. */
export function onPerform(action: string, run: Performer) {
  performers.set(action, run);
}

export function perform(action: string, target: MenuTarget | null, value: string | null) {
  const run = performers.get(action);
  if (run) run(target, value);
  else console.error(`no handler for menu action ${action}`);
}

/**
 * Puts `text` on the clipboard. The browser allows this page (and no web page) to copy
 * without a click of its own, so menu entries chosen in a native menu can copy too.
 */
export function copyText(text: string) {
  const onCopy = (e: ClipboardEvent) => {
    e.clipboardData?.setData("text/plain", text);
    e.preventDefault();
  };
  document.addEventListener("copy", onCopy, true);
  const copied = document.execCommand("copy");
  document.removeEventListener("copy", onCopy, true);
  if (!copied) console.error("cannot copy: the clipboard refused");
}

// ------------------------------------------------------------------ the open menu

/** Keyboard handlers of the open panels, the innermost last. */
const panels: { key: (e: KeyboardEvent) => boolean }[] = [];

const [shown, setShown] = createSignal<UiMenu | null>(null);
const [closing, setClosing] = createSignal(false);
/** Menus this page closed itself, ignored if the browser still lists them. */
let closedHere = -1;
let openedAt = 0;

/** A menu is open on the surface; the documents it was opened from must not close sheets
 * or forget their state when the focus moves into it. */
export const menuOpen = () => shown() !== null;

/** A text field's menu holds the field's state while the focus visits the surface. */
export const fieldMenuOpen = () => shown() !== null && fieldTarget;

function finish(focusBack: boolean) {
  const menu = untrack(shown);
  if (!menu) return;
  closedHere = menu.token;
  // A text field gets its focus back here; the browser gives it back to its view.
  if (focusBack) returnFocus?.focus({ preventScroll: true });
  setClosing(true);
  setTimeout(() => {
    if (untrack(shown)?.token === menu.token && untrack(closing)) {
      setShown(null);
      endSurface(menu.token, true);
    }
  }, MENU_CLOSE_MS);
}

/** Closes the menu without a choice; `refocus` gives the focus back to its opener. */
function dismiss(refocus = false) {
  const menu = untrack(shown);
  if (!menu || untrack(closing)) return;
  finish(refocus);
  send({ cmd: "close_menu", menu: menu.token, refocus });
}

function choose(id: number) {
  const menu = untrack(shown);
  if (!menu || untrack(closing)) return;
  // A text field gets its focus back before the browser cuts, copies or pastes there.
  finish(true);
  send({ cmd: "choose_menu_item", menu: menu.token, item: id });
}

/** A menu row that is not a separator. */
type Row = Exclude<MenuItem, { kind: "separator" }>;

const enabledAction = (item: MenuItem | undefined) => item !== undefined && item.kind !== "separator" && (item.kind === "submenu" || item.enabled);

function nextEnabled(items: MenuItem[], from: number, step: number): number {
  for (let n = 1; n <= items.length; n++) {
    const i = (((from + step * n) % items.length) + items.length) % items.length;
    if (enabledAction(items[i])) return i;
  }
  return -1;
}

/** Whether `p` lies in the triangle `a`, `b`, `c`. */
function inTriangle(p: DOMPoint, a: DOMPoint, b: DOMPoint, c: DOMPoint) {
  const side = (u: DOMPoint, v: DOMPoint, w: DOMPoint) => (u.x - w.x) * (v.y - w.y) - (v.x - w.x) * (u.y - w.y);
  const d1 = side(p, a, b);
  const d2 = side(p, b, c);
  const d3 = side(p, c, a);
  return !((d1 < 0 || d2 < 0 || d3 < 0) && (d1 > 0 || d2 > 0 || d3 > 0));
}

/** Where the browser placed each panel, by the path of submenu rows leading to it. */
const [placed, setPlaced] = createSignal<Map<string, UiPanel>>(new Map());
const pathKey = (path: number[]) => path.join(".");

/** The submenus open now, by path; the surface covers the root and these. */
const openSubs = new Map<string, number[]>();
let reportQueued = false;
/** Tells the browser which submenus are open, once for all the changes of a task. */
function reportSubs(token: number) {
  if (reportQueued) return;
  reportQueued = true;
  queueMicrotask(() => {
    reportQueued = false;
    if (untrack(shown)?.token !== token) return;
    send({ cmd: "menu_panels", menu: token, open: [...openSubs.values()] });
  });
}

/** What a row shows: its mark, icon or colour dot, label, shortcut and chevron. */
function RowContents(props: { item: MenuItem; marks: boolean; icons: boolean }) {
  const item = props.item;
  return (
    <>
      <Show when={props.marks}>
        <span class="menu-mark">
          <Show when={item.kind === "action" && item.checked}>
            <Show when={item.kind === "action" && item.radio} fallback={<CheckIcon />}>
              <span class="menu-radio" />
            </Show>
          </Show>
        </span>
      </Show>
      <Show when={props.icons}>
        <span class="menu-icon">
          <Show when={(item as Row).icon} fallback={<Show when={(item as Row).color}><span class="menu-dot" /></Show>}>
            {(icon) => ICONS[icon()]()}
          </Show>
        </span>
      </Show>
      <span class="menu-text">{(item as Row).label}</span>
      <Show when={item.kind === "action" && item.shortcut}>
        {(shortcut) => <kbd class="menu-shortcut">{shortcut()}</kbd>}
      </Show>
      <Show when={item.kind === "submenu"}>
        <span class="menu-chevron">
          <ChevronRightIcon />
        </span>
      </Show>
    </>
  );
}

/** The rows of a panel being measured: the same elements as a shown panel's. */
function Rows(props: { items: MenuItem[] }) {
  const { marks, icons } = panelClasses(props.items);
  return (
    <For each={props.items}>
      {(item) => (
        <Show when={item.kind !== "separator"} fallback={<div class="menu-separator" />}>
          <div class="menu-item" data-color={(item as Row).color ?? undefined}>
            <RowContents item={item} marks={marks} icons={icons} />
          </div>
        </Show>
      )}
    </For>
  );
}

const panelClasses = (items: MenuItem[]) => ({
  marks: items.some((i) => i.kind === "action" && i.checked !== null),
  icons: items.some((i) => i.kind !== "separator" && (i.icon !== null || i.color !== null)),
});

/**
 * Every panel of a menu, drawn out of sight to be measured: the browser places them
 * from these sizes (`LayoutMenu`), once, so no panel moves in the window while the menu
 * is open. The surface grows to an open submenu (`MenuPanels`) and shrinks back.
 */
function Measure(props: { menu: UiMenu }) {
  let box!: HTMLDivElement;
  const panel = (items: MenuItem[], path: number[]): JSX.Element => (
    <>
      <div class="menu" classList={{ sub: path.length > 0, ...panelClasses(items) }} data-path={pathKey(path)}>
        <Rows items={items} />
      </div>
      <For each={items}>{(item, i) => (item.kind === "submenu" ? panel(item.items, [...path, i()]) : null)}</For>
    </>
  );
  onMount(() => {
    const byPath = new Map<string, HTMLElement>();
    for (const el of box.querySelectorAll<HTMLElement>(".menu")) byPath.set(el.dataset.path ?? "", el);
    const root = byPath.get("");
    if (!root) return;
    const subs: MenuMeasure[] = [];
    for (const [key, el] of byPath) {
      if (key === "") continue;
      const path = key.split(".").map(Number);
      const parent = byPath.get(pathKey(path.slice(0, -1)));
      // One child per item, separators included.
      const row = parent?.children[path[path.length - 1] as number] as HTMLElement | undefined;
      if (!row) continue;
      subs.push({ path, row: [row.offsetTop, row.offsetTop + row.offsetHeight], size: [el.offsetWidth, el.offsetHeight] });
    }
    send({ cmd: "layout_menu", menu: props.menu.token, root: [root.offsetWidth, root.offsetHeight], subs });
  });
  return (
    <div ref={box} class="menu-measure" aria-hidden="true">
      {panel(props.menu.items, [])}
    </div>
  );
}

interface PanelProps {
  items: MenuItem[];
  path: number[];
  token: number;
  label: string;
  activateFirst: boolean;
  /** Closes this submenu (root menus close the whole menu). */
  onBack: () => void;
  /** The pointer reached this panel. */
  onEnter?: () => void;
  ref?: (el: HTMLDivElement) => void;
}

function Panel(props: PanelProps): JSX.Element {
  let el!: HTMLDivElement;
  let highlight!: HTMLSpanElement;
  let child: HTMLDivElement | undefined;
  const rows: HTMLElement[] = [];
  const level = props.path.length;
  const { marks, icons } = panelClasses(props.items);
  const [active, setActive] = createSignal(props.activateFirst ? nextEnabled(props.items, -1, 1) : -1);
  const [sub, setSub] = createSignal<{ index: number; first: boolean } | null>(null);
  let timer: ReturnType<typeof setTimeout> | undefined;
  let last: DOMPoint | null = null;
  const focusHere = !fieldTarget;

  const openSub = (index: number, first: boolean) => {
    clearTimeout(timer);
    setActive(index);
    setSub({ index, first });
  };
  const closeSub = () => {
    clearTimeout(timer);
    setSub(null);
    if (focusHere) el.focus({ preventScroll: true });
  };
  const activate = (index: number, first: boolean) => {
    const item = props.items[index];
    if (!item || !enabledAction(item)) return;
    if (item.kind === "submenu") openSub(index, first);
    else if (item.kind === "action") choose(item.id);
  };

  const hover = (index: number) => {
    const item = props.items[index];
    clearTimeout(timer);
    setActive(enabledAction(item) ? index : -1);
    if (item?.kind === "submenu") {
      if (sub()?.index !== index) timer = setTimeout(() => openSub(index, false), HOVER_MS);
    } else if (sub()) {
      timer = setTimeout(() => setSub(null), HOVER_MS);
    }
  };
  const onMove = (index: number, e: PointerEvent) => {
    const here = new DOMPoint(e.clientX, e.clientY);
    const open = sub();
    // Heading for the open submenu across other rows: keep it open a little longer.
    if (open && open.index !== index && child && last) {
      const r = child.getBoundingClientRect();
      const edge = r.left >= last.x ? r.left : r.right;
      if (inTriangle(here, last, new DOMPoint(edge, r.top - 8), new DOMPoint(edge, r.bottom + 8))) {
        last = here;
        clearTimeout(timer);
        timer = setTimeout(() => hover(index), AIM_MS);
        return;
      }
    }
    last = here;
    if (active() !== index || (props.items[index]?.kind === "submenu" && sub()?.index !== index)) hover(index);
  };

  const key = (e: KeyboardEvent): boolean => {
    const items = props.items;
    switch (e.key) {
      case "ArrowDown":
        setActive(nextEnabled(items, active(), 1));
        return true;
      case "ArrowUp":
        setActive(nextEnabled(items, active() < 0 ? 0 : active(), -1));
        return true;
      case "Home":
        setActive(nextEnabled(items, -1, 1));
        return true;
      case "End":
        setActive(nextEnabled(items, 0, -1));
        return true;
      case "ArrowRight":
        if (items[active()]?.kind === "submenu") activate(active(), true);
        return true;
      case "ArrowLeft":
        if (level > 0) props.onBack();
        return true;
      case "Escape":
        props.onBack();
        return true;
      case "Enter":
      case " ":
        if (active() >= 0) activate(active(), true);
        return true;
      case "Tab":
        dismiss(true);
        return true;
    }
    if (e.key.length === 1 && !e.ctrlKey && !e.altKey && !e.metaKey) {
      // Type-ahead: the next row whose label starts with the key.
      const k = e.key.toLowerCase();
      for (let n = 1; n <= items.length; n++) {
        const i = (active() + n) % items.length;
        const item = items[i];
        if (item && item.kind !== "separator" && enabledAction(item) && item.label.toLowerCase().startsWith(k)) {
          setActive(i);
          break;
        }
      }
      return true;
    }
    return false;
  };
  const handler = { key };

  // The highlight springs from row to row, like the active tab's in the sidebar.
  createEffect(() => {
    const row = rows[active()];
    const wasVisible = highlight.classList.contains("visible");
    highlight.classList.toggle("visible", !!row);
    if (!row) return;
    highlight.classList.toggle("jump", !wasVisible);
    highlight.style.setProperty("--y", `${row.offsetTop}px`);
    highlight.style.setProperty("--h", `${row.offsetHeight}px`);
    if (focusHere) el.setAttribute("aria-activedescendant", row.id);
  });

  // Placed by the browser (`Measure`); CSSOM properties are allowed by the page's
  // Content-Security-Policy.
  createEffect(() => {
    const place = placed().get(pathKey(props.path));
    if (!place) return;
    el.style.setProperty("--menu-x", `${place.x}px`);
    el.style.setProperty("--menu-y", `${place.y}px`);
    el.style.setProperty("--origin", `${place.fromBottom ? "bottom" : "top"} ${place.fromRight ? "right" : "left"}`);
  });

  // The focus moves into the menu when the surface is shown (`show_surface`), or, for a
  // submenu, at once.
  createEffect(() => {
    if (visible() && focusHere) el.focus({ preventScroll: true });
  });

  onMount(() => {
    panels.push(handler);
    if (level > 0) {
      openSubs.set(pathKey(props.path), props.path);
      reportSubs(props.token);
    }
  });
  onCleanup(() => {
    if (level > 0 && openSubs.delete(pathKey(props.path))) reportSubs(props.token);
    clearTimeout(timer);
    const i = panels.indexOf(handler);
    if (i >= 0) panels.splice(i, 1);
  });

  return (
    <>
      <div
        ref={(e) => {
          el = e;
          props.ref?.(e);
        }}
        class="menu"
        classList={{ sub: level > 0, closing: closing(), marks, icons }}
        role="menu"
        tabindex="-1"
        aria-label={props.label}
        onPointerEnter={() => props.onEnter?.()}
        onPointerLeave={() => {
          if (!sub()) {
            clearTimeout(timer);
            setActive(-1);
          }
        }}
        onContextMenu={(e) => e.preventDefault()}
      >
        <span ref={highlight} class="menu-highlight" aria-hidden="true" />
        <For each={props.items}>
          {(item, i) => (
            <Show when={item.kind !== "separator"} fallback={<div class="menu-separator" role="separator" />}>
              <div
                ref={(r) => (rows[i()] = r)}
                id={`menu-${props.token}-${pathKey(props.path)}-${i()}`}
                class="menu-item"
                classList={{
                  active: active() === i(),
                  disabled: !enabledAction(item),
                  open: sub()?.index === i(),
                }}
                role={item.kind === "action" && item.checked !== null ? (item.radio ? "menuitemradio" : "menuitemcheckbox") : "menuitem"}
                aria-checked={item.kind === "action" && item.checked !== null ? item.checked : undefined}
                aria-disabled={!enabledAction(item) || undefined}
                aria-haspopup={item.kind === "submenu" ? "menu" : undefined}
                aria-expanded={item.kind === "submenu" ? sub()?.index === i() : undefined}
                data-color={(item as Row).color ?? undefined}
                // Keep the focus where it is (a text field keeps its selection).
                onPointerDown={(e) => e.preventDefault()}
                onPointerMove={(e) => onMove(i(), e)}
                onPointerUp={(e) => {
                  if (e.button === 2 && performance.now() - openedAt > RELEASE_CHOOSE_MS && item.kind === "action") activate(i(), false);
                }}
                onClick={() => activate(i(), false)}
              >
                <RowContents item={item} marks={marks} icons={icons} />
              </div>
            </Show>
          )}
        </For>
      </div>
      <Show when={sub()} keyed>
        {(open) => {
          const item = props.items[open.index];
          return (
            <Show when={item?.kind === "submenu" && item}>
              {(s) => (
                <Panel
                  items={s().items}
                  path={[...props.path, open.index]}
                  token={props.token}
                  label={s().label}
                  activateFirst={open.first}
                  onBack={closeSub}
                  onEnter={() => {
                    clearTimeout(timer);
                    setActive(open.index);
                  }}
                  ref={(c) => (child = c)}
                />
              )}
            </Show>
          );
        }}
      </Show>
    </>
  );
}

/**
 * The open menu, drawn on the surface over the window; mounted once in the surface's
 * document. `opener` is the UI page's document and `topBar` the top bar's, which keep
 * the keyboard for a text field's menu.
 */
export function MenuLayer(props: { doc: Document }) {
  const doc = props.doc;
  const win = doc.defaultView as Window;
  createEffect(() => {
    const menu = ui.menu;
    const current = untrack(shown);
    if (menu && !menu.native && menu.token !== closedHere) {
      if (current?.token !== menu.token) {
        if (current) endSurface(current.token, false);
        setClosing(false);
        setPlaced(new Map());
        openSubs.clear();
        openedAt = performance.now();
        setShown(structuredClone(unwrap(menu)));
      }
    } else if (current && !untrack(closing) && menu?.token !== current.token) {
      // Closed by the browser (the target went away, or another menu opened natively).
      finish(false);
    }
    // Mark what the menu (drawn here or natively) belongs to while it is open.
    invoker?.classList.toggle("menu-target", !!menu);
    if (!menu) invoker = null;
  });

  const onKey = (e: KeyboardEvent) => {
    const panel = panels[panels.length - 1];
    if (!untrack(shown) || untrack(closing) || !panel) return;
    if (panel.key(e)) {
      e.preventDefault();
      e.stopPropagation();
    }
  };
  // A press on the surface outside the panels closes the menu; the press is not passed
  // on to what the surface covers.
  const onPointerDown = (e: PointerEvent) => {
    if (!((e.target as Element | null)?.closest?.(".menu"))) dismiss(fieldTarget);
  };
  const onBlur = () => {
    if (!fieldTarget) dismiss();
  };
  const onWheel = (e: WheelEvent) => {
    if (!((e.target as Element | null)?.closest?.(".menu"))) dismiss(fieldTarget);
  };
  // The menu of a text field leaves the keyboard in the field's document; it closes
  // when that document loses the focus to anything but the menu.
  const onOpenerBlur = () => {
    if (!fieldTarget || !untrack(shown)) return;
    setTimeout(() => {
      if (!doc.hasFocus()) dismiss();
    }, BLUR_GRACE_MS);
  };
  const onOpenerScroll = () => untrack(shown) && dismiss();
  const openers = () => [document, topBarDoc()].filter((d): d is Document => d !== null);
  doc.addEventListener("keydown", onKey, true);
  doc.addEventListener("pointerdown", onPointerDown, true);
  doc.addEventListener("wheel", onWheel, { capture: true, passive: true });
  win.addEventListener("blur", onBlur);
  const listening = new Set<Document>();
  createEffect(() => {
    for (const d of openers()) {
      if (listening.has(d)) continue;
      listening.add(d);
      d.addEventListener("keydown", onKey, true);
      d.addEventListener("scroll", onOpenerScroll, true);
      d.defaultView?.addEventListener("blur", onOpenerBlur);
    }
  });

  return (
    <div class="menu-layer">
      <Show when={shown()} keyed>
        {(menu) => (
          <>
            <Measure menu={menu} />
            <Show when={current()?.token === menu.token}>
              <Panel
                items={menu.items}
                path={[]}
                token={menu.token}
                label={`${menu.context.replaceAll("_", " ")} menu`}
                activateFirst={fromKeyboard}
                onBack={() => dismiss(true)}
              />
            </Show>
          </>
        )}
      </Show>
    </div>
  );
}

/** Takes in the panels' places the browser sent with a menu's surface. */
export function placeMenu(message: UiSurface) {
  if (message.dropdown || untrack(shown)?.token !== message.token) return;
  setPlaced(new Map(message.panels.map((p) => [pathKey(p.path), p])));
}
