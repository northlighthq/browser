// The new tab page (ADR 0071): a board of widgets on a 12-column grid over a
// background. The browser keeps the board and applies every change; the page shows
// its answers, previews a drag or a resize with the same push-down rule
// (`grid.ts`), and animates widgets to their places (`flip.ts`).
//
// Edit mode: drag a widget by its body to move it, by its corner to resize it. With
// the keyboard, each widget is a stop for Tab: the arrows move it a cell, Shift and
// the arrows resize it, Delete removes it, Escape leaves edit mode.

import { For, Match, Show, Switch, batch, createEffect, createMemo, createSignal, on, onCleanup, onMount, untrack } from "solid-js";
import type { LandingWidget } from "../bindings/LandingWidget";
import { CloseIcon, EditIcon } from "../components/icons";
import { change, loadState } from "./api";
import { MOTION } from "../app/motion";
import { Background } from "./background";
import { EditBar } from "./edit";
import { appear, glide, glideFrom } from "./flip";
import { COLUMNS, ROWS, type Cell, arrange, clamp } from "./grid";
import { KIND_NAMES, editing, held, limitsOf, page, preview, say, setEditing, setHeld, setPreview, show, toast } from "./store";
import { Clock } from "./widgets/clock";
import { Favourites, Recent, Stats, Workspaces } from "./widgets/lists";
import { Notes, Todo } from "./widgets/notes";
import { PluginTile } from "./widgets/plugin";
import { Search, focusSearch } from "./widgets/search";

/** Widgets whose glide the next cell change must not start: a drop animates itself. */
const settled = new Set<number>();

/** The board's grid sizes in pixels, read from its style. */
function metrics(board: HTMLElement) {
  const style = getComputedStyle(board);
  const gap = parseFloat(style.getPropertyValue("--gap")) || 0;
  const row = parseFloat(style.getPropertyValue("--row")) || 1;
  const column = (board.getBoundingClientRect().width + gap) / COLUMNS;
  return { column, row: row + gap };
}

const cellsOf = (widgets: readonly LandingWidget[]) => widgets.map((w) => ({ ...w.cell }));

/** Where widget `w` is drawn now: its preview while something is held, else its cell. */
function shownCell(w: LandingWidget): Cell {
  return preview().get(w.id) ?? w.cell;
}

/** Sends a change and shows the answer; a refusal is said and the preview dropped. */
async function send(changed: Parameters<typeof change>[0]) {
  try {
    const next = await change(changed);
    batch(() => {
      show(next);
      setPreview(new Map());
    });
  } catch (e) {
    setPreview(new Map());
    say((e as Error).message, true);
  }
}

function Body(props: { widget: LandingWidget }) {
  const state = () => page.state!;
  return (
    <Switch>
      <Match when={props.widget.kind === "clock"}>
        <Clock />
      </Match>
      <Match when={props.widget.kind === "search"}>
        <Search engine={state().engine} />
      </Match>
      <Match when={props.widget.kind === "favourites"}>
        <Favourites />
      </Match>
      <Match when={props.widget.kind === "recent"}>
        <Recent />
      </Match>
      <Match when={props.widget.kind === "workspaces"}>
        <Workspaces />
      </Match>
      <Match when={props.widget.kind === "stats"}>
        <Stats />
      </Match>
      <Match when={props.widget.kind === "notes"}>
        <Notes id={props.widget.id} />
      </Match>
      <Match when={props.widget.kind === "todo"}>
        <Todo id={props.widget.id} />
      </Match>
      <Match when={props.widget.kind === "plugin"}>
        <PluginTile tile={state().plugins.find((p) => p.key === props.widget.plugin)} />
      </Match>
    </Switch>
  );
}

function Widget(props: { widget: LandingWidget; board: () => HTMLElement }) {
  let el!: HTMLElement;
  const name = () => {
    if (props.widget.kind !== "plugin") return KIND_NAMES[props.widget.kind];
    const tile = page.state?.plugins.find((p) => p.key === props.widget.plugin);
    return tile ? `${tile.title} (${tile.plugin})` : KIND_NAMES.plugin;
  };
  const place = (c: Cell) => {
    el.style.setProperty("--x", String(c.x));
    el.style.setProperty("--y", String(c.y));
    el.style.setProperty("--w", String(c.w));
    el.style.setProperty("--h", String(c.h));
  };
  onMount(() => {
    place(shownCell(props.widget));
    appear(el);
  });
  createEffect(
    on(
      () => {
        const c = shownCell(props.widget);
        return `${c.x},${c.y},${c.w},${c.h}`;
      },
      () => {
        const c = untrack(() => shownCell(props.widget));
        if (settled.delete(props.widget.id)) place(c);
        else glide(el, () => place(c));
      },
      { defer: true },
    ),
  );

  const index = () => page.state!.board.widgets.findIndex((w) => w.id === props.widget.id);
  const others = (cells: Cell[] | null) => {
    const map = new Map<number, Cell>();
    if (!cells) return map;
    page.state!.board.widgets.forEach((w, i) => {
      const c = cells[i];
      if (c && w.id !== props.widget.id) map.set(w.id, c);
    });
    return map;
  };

  // Drag to move (the body) or resize (the corner), with pointer capture.
  const hold = (e: PointerEvent, resize: boolean) => {
    if (!editing() || e.button !== 0 || page.state?.quiet) return;
    if (props.widget.kind === "plugin" && resize) return;
    e.preventDefault();
    const target = e.currentTarget as HTMLElement;
    target.setPointerCapture(e.pointerId);
    const m = metrics(props.board());
    const origin = { ...props.widget.cell };
    const start = { x: e.clientX, y: e.clientY };
    const [minW, minH, maxW, maxH] = limitsOf(props.widget.kind);
    let to = origin;
    const moveTo = (ev: PointerEvent) => {
      const dx = ev.clientX - start.x;
      const dy = ev.clientY - start.y;
      if (resize) {
        const w = clamp(origin.w + Math.round(dx / m.column), minW, Math.min(maxW, COLUMNS - origin.x));
        const h = clamp(origin.h + Math.round(dy / m.row), minH, Math.min(maxH, ROWS - origin.y));
        to = { ...origin, w, h };
      } else {
        el.style.setProperty("--dx", `${dx}px`);
        el.style.setProperty("--dy", `${dy}px`);
        const x = clamp(origin.x + Math.round(dx / m.column), 0, COLUMNS - origin.w);
        const y = clamp(origin.y + Math.round(dy / m.row), 0, ROWS - origin.h);
        to = { ...origin, x, y };
      }
      const cells = arrange(cellsOf(page.state!.board.widgets), index(), to);
      const shown = others(cells);
      if (resize && cells) shown.set(props.widget.id, to);
      batch(() => {
        setPreview(shown);
        setHeld({ id: props.widget.id, target: cells ? to : origin });
      });
    };
    const drop = () => {
      target.removeEventListener("pointermove", moveTo);
      target.removeEventListener("pointerup", drop);
      target.removeEventListener("pointercancel", drop);
      const from = el.getBoundingClientRect();
      const landed = held()?.target ?? origin;
      const same = landed.x === origin.x && landed.y === origin.y && landed.w === origin.w && landed.h === origin.h;
      settled.add(props.widget.id);
      batch(() => {
        const cells = arrange(cellsOf(page.state!.board.widgets), index(), landed);
        const shown = others(cells);
        if (!same && cells) shown.set(props.widget.id, landed);
        setPreview(same ? new Map() : shown);
        setHeld(null);
      });
      // The effect above did not run when the cell stayed the same.
      settled.delete(props.widget.id);
      el.style.removeProperty("--dx");
      el.style.removeProperty("--dy");
      glideFrom(el, from);
      if (same) return;
      void send(resize ? { op: "resize", id: props.widget.id, w: landed.w, h: landed.h } : { op: "move", id: props.widget.id, x: landed.x, y: landed.y });
    };
    target.addEventListener("pointermove", moveTo);
    target.addEventListener("pointerup", drop);
    target.addEventListener("pointercancel", drop);
  };

  const keys = (e: KeyboardEvent) => {
    if (!editing() || e.target !== el) return;
    const c = props.widget.cell;
    const step: Record<string, [number, number]> = { ArrowLeft: [-1, 0], ArrowRight: [1, 0], ArrowUp: [0, -1], ArrowDown: [0, 1] };
    const d = step[e.key];
    if (d) {
      e.preventDefault();
      if (e.shiftKey) {
        if (props.widget.kind === "plugin") return say("A plugin's widget takes the sizes its plugin offers.");
        const [minW, minH, maxW, maxH] = limitsOf(props.widget.kind);
        const w = clamp(c.w + d[0], minW, maxW);
        const h = clamp(c.h + d[1], minH, maxH);
        if (w !== c.w || h !== c.h) void send({ op: "resize", id: props.widget.id, w, h });
      } else {
        const x = c.x + d[0];
        const y = c.y + d[1];
        if (x >= 0 && y >= 0 && x + c.w <= COLUMNS && y + c.h <= ROWS) void send({ op: "move", id: props.widget.id, x, y });
      }
    } else if (e.key === "Delete" || e.key === "Backspace") {
      e.preventDefault();
      const next = el.nextElementSibling ?? el.previousElementSibling;
      void send({ op: "remove", id: props.widget.id }).then(() => (next as HTMLElement | null)?.focus());
    }
  };

  const label = () => {
    const c = props.widget.cell;
    return `${name()}: column ${c.x + 1}, row ${c.y + 1}, ${c.w} by ${c.h}. Arrows move it, Shift with the arrows resizes it, Delete removes it.`;
  };

  return (
    <section
      ref={el}
      class="widget"
      data-kind={props.widget.kind}
      data-id={props.widget.id}
      classList={{ held: held()?.id === props.widget.id }}
      tabindex={editing() ? 0 : undefined}
      role={editing() ? "group" : undefined}
      aria-label={editing() ? label() : name()}
      onKeyDown={keys}
      onPointerDown={(e) => hold(e, false)}
    >
      <div class="widget-body" inert={editing()}>
        <Body widget={props.widget} />
      </div>
      <Show when={editing()}>
        <div class="widget-chrome">
          <span class="widget-name">{name()}</span>
          <button
            class="widget-remove"
            aria-label={`Remove ${name()}`}
            tabindex={-1}
            onPointerDown={(e) => e.stopPropagation()}
            onClick={() => void send({ op: "remove", id: props.widget.id })}
          >
            <CloseIcon size={12} />
          </button>
          <Show when={props.widget.kind !== "plugin"}>
            <span
              class="widget-resize"
              aria-hidden="true"
              onPointerDown={(e) => {
                e.stopPropagation();
                hold(e, true);
              }}
            />
          </Show>
        </div>
      </Show>
    </section>
  );
}

/** Where the held widget would land, drawn under it while it moves. */
function Ghost() {
  let el!: HTMLDivElement;
  createEffect(() => {
    const h = held();
    if (!h || !el) return;
    el.style.setProperty("--x", String(h.target.x));
    el.style.setProperty("--y", String(h.target.y));
    el.style.setProperty("--w", String(h.target.w));
    el.style.setProperty("--h", String(h.target.h));
  });
  return <div ref={el} class="ghost" classList={{ shown: held() !== null }} aria-hidden="true" />;
}

export function Landing() {
  let board!: HTMLDivElement;
  const state = () => page.state;

  const refresh = () =>
    loadState()
      .then((next) => {
        show(next);
        if (next.edit && !next.quiet) setEditing(true);
      })
      .catch((e: Error) => say(e.message, true));
  onMount(() => {
    void refresh().then(() => {
      if (!editing()) focusSearch();
    });
  });
  // Tabs, bookmarks and counts change while the page is in the background.
  const visible = () => {
    if (!document.hidden && !editing() && held() === null) void refresh();
  };
  document.addEventListener("visibilitychange", visible);
  onCleanup(() => document.removeEventListener("visibilitychange", visible));

  const keys = (e: KeyboardEvent) => {
    if (e.key === "Escape" && editing()) {
      e.preventDefault();
      setEditing(false);
    }
  };
  document.addEventListener("keydown", keys);
  onCleanup(() => document.removeEventListener("keydown", keys));

  createEffect(() => {
    const s = state();
    if (!s) return;
    document.body.classList.toggle("light", s.light);
    document.body.dataset["density"] = s.board.density;
    document.body.dataset["align"] = s.board.align;
    document.body.dataset["background"] = s.board.background.kind;
    document.body.toggleAttribute("data-editing", editing());
    document.body.toggleAttribute("data-quiet", s.quiet);
  });

  // The edit bar stays while it slides out after Done.
  const [barShown, setBarShown] = createSignal(editing());
  let barTimer: number | undefined;
  createEffect(() => {
    clearTimeout(barTimer);
    if (editing()) setBarShown(true);
    else barTimer = window.setTimeout(() => setBarShown(false), MOTION.exit);
  });

  // The board is as tall as its lowest widget, and one row more while editing.
  const rows = createMemo(() => {
    const s = state();
    if (!s) return 1;
    const bottom = Math.max(1, ...s.board.widgets.map((w) => shownCell(w).y + shownCell(w).h));
    return Math.min(ROWS, bottom + (editing() ? 1 : 0));
  });
  // Set from the board's own ref: the board is created only once the state arrived, so
  // an effect here would run before it exists and not again while the rows stay put.
  const holdRows = (el: HTMLDivElement) => {
    board = el;
    createEffect(() => el.style.setProperty("--rows", String(rows())));
  };

  return (
    <Show when={state()}>
      {(s) => (
        <>
          <Background background={s().board.background} motion={s().motion} />
          <Show when={barShown()}>
            <EditBar closing={!editing()} />
          </Show>
          <main class="stage">
            <Show when={s().notice}>{(notice) => <p class="notice">{notice()}</p>}</Show>
            <div class="board" ref={holdRows} classList={{ editing: editing() }}>
              <Ghost />
              <For each={s().board.widgets}>{(w) => <Widget widget={w} board={() => board} />}</For>
            </div>
            <Show when={s().board.widgets.length === 0}>
              <p class="board-empty">This page has no widgets. Customize it to add some.</p>
            </Show>
          </main>
          <Show when={s().board.background.kind === "photo"}>
            <p class="credit">Photo: Lukas Neasi, CC0</p>
          </Show>
          <Show when={!s().quiet && !editing()}>
            <button class="customize" onClick={() => setEditing(true)}>
              <EditIcon />
              <span>Customize</span>
            </button>
          </Show>
          <div class="toast-region" role="status" aria-live="polite">
            <Show when={toast()}>{(t) => <p class="toast" classList={{ error: t().error }}>{t().text}</p>}</Show>
          </div>
        </>
      )}
    </Show>
  );
}
