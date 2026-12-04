// A menu's panels: measured out of sight, then drawn where the browser placed them,
// with keyboard and pointer navigation and submenus.

import { createEffect, createSignal, For, type JSX, onCleanup, onMount, Show } from "solid-js";
import type { MenuItem } from "../../bindings/MenuItem";
import type { MenuMeasure } from "../../bindings/MenuMeasure";
import type { UiMenu } from "../../bindings/UiMenu";
import { send } from "../../app/bridge";
import { moveHighlight } from "../../app/highlight";
import { CheckIcon, ChevronRightIcon, MinusIcon, PlusIcon, SearchIcon } from "../../components/icons";
import { ui } from "../../app/store";
import { layoutSize, visible } from "../../layout/surface";
import { ICONS } from "./icons";
import { choose, closing, dismiss, fieldTarget, openedAt, openSubs, panels, pathKey, placed, reportSubs } from "./state";

/** How long the pointer rests on a submenu's row before it opens, in ms. */
const HOVER_MS = 140;
/** How long a pointer heading for an open submenu may cross other rows, in ms. */
const AIM_MS = 260;
/** A right button released this long after the menu opened chooses the item under it. */
const RELEASE_CHOOSE_MS = 220;

/** A menu row that is not a separator or the zoom row. */
type Row = Exclude<MenuItem, { kind: "separator" } | { kind: "zoom" }>;
type ZoomItem = Extract<MenuItem, { kind: "zoom" }>;

/** Chromium's zoom range (`zoom::kPresetZoomFactors`), in percent. */
const ZOOM_MIN = 25;
const ZOOM_MAX = 500;

const enabledAction = (item: MenuItem | undefined) => item !== undefined && (item.kind === "submenu" || (item.kind === "action" && item.enabled));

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

/**
 * The active page's zoom: its buttons run the zoom commands and leave the menu open, and
 * the percentage is the page's, so each step shows. Not a choice of the menu: the
 * keyboard moves past it (the zoom shortcuts are in the buttons' tooltips).
 */
function ZoomRow(props: { item: ZoomItem; marks: boolean; icons: boolean }) {
  const tip = (what: string, shortcut: string | null) => (shortcut ? `${what} (${shortcut})` : what);
  const step = (cmd: "zoom_out" | "zoom_reset" | "zoom_in") => (e: MouseEvent) => {
    e.stopPropagation();
    send({ cmd });
  };
  return (
    <>
      <Show when={props.marks}>
        <span class="menu-mark" />
      </Show>
      <Show when={props.icons}>
        <span class="menu-icon">
          <SearchIcon />
        </span>
      </Show>
      <span class="menu-text">Zoom</span>
      <span class="menu-zoom" role="group" aria-label="Zoom">
        <button type="button" class="menu-zoom-step" title={tip("Zoom out", props.item.zoom_out)} aria-label="Zoom out" disabled={ui.zoom <= ZOOM_MIN} onClick={step("zoom_out")}>
          <MinusIcon />
        </button>
        <button type="button" class="menu-zoom-value" title={tip("Actual size", props.item.reset)} aria-label={`${ui.zoom}%, actual size`} onClick={step("zoom_reset")}>
          {ui.zoom}%
        </button>
        <button type="button" class="menu-zoom-step" title={tip("Zoom in", props.item.zoom_in)} aria-label="Zoom in" disabled={ui.zoom >= ZOOM_MAX} onClick={step("zoom_in")}>
          <PlusIcon />
        </button>
      </span>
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
          <Show
            when={item.kind === "zoom" && item}
            fallback={
              <div class="menu-item" data-color={(item as Row).color ?? undefined}>
                <RowContents item={item} marks={marks} icons={icons} />
              </div>
            }
          >
            {(zoom) => (
              <div class="menu-item menu-zoom-row">
                <ZoomRow item={zoom()} marks={marks} icons={icons} />
              </div>
            )}
          </Show>
        </Show>
      )}
    </For>
  );
}

const panelClasses = (items: MenuItem[]) => ({
  marks: items.some((i) => i.kind === "action" && i.checked !== null),
  icons: items.some((i) => (i.kind === "action" || i.kind === "submenu") && (i.icon !== null || i.color !== null)),
});

/**
 * Every panel of a menu, drawn out of sight to be measured: the browser places them
 * from these sizes (`LayoutMenu`), once, so no panel moves in the window while the menu
 * is open. The surface grows to an open submenu (`MenuPanels`) and shrinks back.
 */
export function Measure(props: { menu: UiMenu }) {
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
      subs.push({ path, row: [row.offsetTop, row.offsetTop + row.offsetHeight], size: layoutSize(el) });
    }
    send({ cmd: "layout_menu", menu: props.menu.token, root: layoutSize(root), subs });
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

export function Panel(props: PanelProps): JSX.Element {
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
        if (item && (item.kind === "action" || item.kind === "submenu") && enabledAction(item) && item.label.toLowerCase().startsWith(k)) {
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
    moveHighlight(highlight, row);
    if (!row) return;
    highlight.classList.toggle("jump", !wasVisible);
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
              <Show
                when={item.kind === "zoom" && item}
                fallback={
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
                }
              >
                {(zoom) => (
                  <div
                    ref={(r) => (rows[i()] = r)}
                    class="menu-item menu-zoom-row"
                    onPointerDown={(e) => e.preventDefault()}
                    onPointerMove={(e) => onMove(i(), e)}
                  >
                    <ZoomRow item={zoom()} marks={marks} icons={icons} />
                  </div>
                )}
              </Show>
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

