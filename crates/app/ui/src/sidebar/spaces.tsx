// Workspaces: the switcher at the bottom of the sidebar and the sheet that manages them.
//
// Dropping a tab or a group on a workspace in the switcher moves it there; resting on one
// during the drag shows its list, so it can be dropped at an exact place in it.
// Workspaces are reordered by dragging them in the switcher or in the sheet.

import { createSignal, For, type JSX, Show } from "solid-js";
import type { Color } from "../bindings/Color";
import type { Icon } from "../bindings/Icon";
import type { Workspace } from "../bindings/Workspace";
import { send } from "../app/bridge";
import { BookIcon, BoxIcon, BriefcaseIcon, CaretUpDownIcon, CloseIcon, CodeIcon, HeartIcon, HomeIcon, PlusIcon, StarIcon } from "../components/icons";
import { drag, draggable, type Payload, target } from "../app/interact";
import { ui } from "../app/store";
import { editInline } from "../app/editinline";
import { land, moveGroup, moveTabs, peekWorkspace, viewedWorkspace } from "./tablist/state";

/** How long a dragged tab rests on a workspace before it is shown, in ms. */
const SWITCH_DWELL_MS = 600;

const ICONS: Record<Icon, () => JSX.Element> = {
  home: HomeIcon,
  briefcase: BriefcaseIcon,
  book: BookIcon,
  code: CodeIcon,
  star: StarIcon,
  heart: HeartIcon,
};
/** In the order of `spaces::ICONS` and `spaces::COLORS`. */
const ICON_NAMES: Icon[] = ["home", "briefcase", "book", "code", "star", "heart"];
export const COLOR_NAMES: Color[] = ["blue", "green", "yellow", "orange", "red", "pink", "purple", "gray"];

/** A workspace's icon; it follows the workspace when its icon changes. */
export function WorkspaceIcon(props: { icon: Icon }) {
  return <>{ICONS[props.icon]()}</>;
}

const tabsIn = (workspace: number) => ui.tabs.filter((t) => t.workspace === workspace).length;

/** A drop target that moves dragged tabs or a group to `w`, or reorders a dragged workspace. */
function workspaceTarget(el: HTMLElement, w: () => Workspace, horizontal: boolean) {
  target(el, {
    accepts: (p: Payload) => (p.kind !== "workspace" && w().id !== viewedWorkspace()) || (p.kind === "workspace" && p.id !== w().id),
    dwell: {
      ms: SWITCH_DWELL_MS,
      run: (p) => p.kind !== "workspace" && peekWorkspace(w().id),
    },
    drop: (p, x, y) => {
      if (p.kind === "tab") {
        land(p, null, moveTabs(p.ids, { before: null, group: null }, w().id));
      } else if (p.kind === "group") {
        land(p, null, moveGroup(p.id, null, w().id));
      } else if (p.kind === "workspace") {
        const r = el.getBoundingClientRect();
        const after = horizontal ? x > r.left + r.width / 2 : y > r.top + r.height / 2;
        const list = ui.workspaces;
        const index = list.findIndex((s) => s.id === w().id);
        const before = after ? (list[index + 1]?.id ?? null) : w().id;
        if (before !== p.id) send({ cmd: "move_workspace", id: p.id, before });
      }
    },
  });
}

/** A workspace dragged to reorder it; outside the browser it carries its name. */
const workspaceSource = (w: () => Workspace) => ({
  payload: (): Payload => ({ kind: "workspace", id: w().id }),
});

/** One click to change workspace (or Alt+1..9); the active one shows its name. */
/**
 * The workspaces, in the sidebar's footer: icons, and the viewed one's name. Clicking the
 * viewed one opens the workspace list (`onManage`), where they are added and edited.
 */
export function Switcher(props: { onManage: () => void; manageOpen: boolean; manageRef: (el: HTMLButtonElement) => void }) {
  return (
    <div class="switcher" classList={{ armed: !!drag() && drag()?.payload.kind !== "workspace" }} role="tablist" aria-label="Workspaces">
      <For each={ui.workspaces}>
        {(w, i) => (
          <button
            ref={(el) => {
              workspaceTarget(el, () => w, true);
              draggable(el, workspaceSource(() => w));
              if (w.id === viewedWorkspace()) props.manageRef(el);
            }}
            draggable="true"
            class="switch"
            classList={{ active: w.id === viewedWorkspace(), open: w.id === viewedWorkspace() && props.manageOpen }}
            data-color={w.color}
            data-workspace={w.id}
            role="tab"
            aria-selected={w.id === ui.activeWorkspace}
            aria-label={w.name}
            title={
              w.id === viewedWorkspace()
                ? `${w.name}: click to add, edit or reorder workspaces\nDrop a tab here to move it`
                : `${w.name}${i() < 9 ? ` (Alt+${i() + 1})` : ""}\nDrop a tab here to move it`
            }
            aria-expanded={w.id === viewedWorkspace() ? props.manageOpen : undefined}
            onClick={() => (w.id === viewedWorkspace() ? props.onManage() : send({ cmd: "switch_workspace", id: w.id, focus: true }))}
          >
            <span class="switch-icon">
              <WorkspaceIcon icon={w.icon} />
              <Show when={w.container !== null && ui.containers.find((c) => c.id === w.container)}>
                {(c) => <span class="container-mark" data-color={c().color} role="img" aria-label={`Opens tabs in container ${c().name}`} />}
              </Show>
            </span>
            <Show when={w.id === viewedWorkspace()}>
              <span class="switch-label">{w.name}</span>
              <span class="switch-caret">
                <CaretUpDownIcon />
              </span>
            </Show>
          </button>
        )}
      </For>
    </div>
  );
}

/** The workspace whose delete is waiting for confirmation (it still has tabs). */
const [confirming, setConfirming] = createSignal<number | null>(null);

/** Starts renaming a workspace in the workspaces sheet, which must be open. */
export function renameWorkspace(id: number) {
  const label = document.querySelector<HTMLElement>(`.space-row[data-workspace="${id}"] .space-label`);
  const w = ui.workspaces.find((s) => s.id === id);
  if (label && w) editInline(label, w.name, "Workspace name", (name) => send({ cmd: "rename_workspace", id, name }));
}

/** Deletes a workspace, asking first on its row in the workspaces sheet if it still has
 * tabs, which go with it. */
export function deleteWorkspace(id: number) {
  if (tabsIn(id) === 0) return send({ cmd: "delete_workspace", id });
  setConfirming(id);
  queueMicrotask(() => document.querySelector<HTMLElement>(`.space-row[data-workspace="${id}"] .space-delete`)?.focus());
}

/** The containers a workspace's new tabs can open in, chosen with one click. */
function ContainerChoices(props: { workspace: Workspace; onDone: () => void }) {
  const w = () => props.workspace;
  const choose = (container: number | null) => {
    send({ cmd: "set_workspace_container", id: w().id, container });
    props.onDone();
  };
  return (
    <div class="space-containers" role="radiogroup" aria-label="New tabs open in">
    <span class="space-containers-label">New tabs open in</span>
    <button
      class="container-choice"
      classList={{ selected: w().container === null }}
      role="radio"
      aria-checked={w().container === null}
      onClick={() => choose(null)}
    >
      No container
    </button>
    {/* A protected container cannot be a default: it cannot be opened yet. */}
    <For each={ui.containers.filter((c) => !c.keyring)}>
      {(c) => (
        <button
          class="container-choice"
          classList={{ selected: w().container === c.id }}
          data-color={c.color}
          role="radio"
          aria-checked={w().container === c.id}
          onClick={() => choose(c.id)}
        >
          <span class="menu-dot" />
          {c.name}
        </button>
      )}
    </For>
  </div>
  );
}

function SpaceRow(props: { workspace: Workspace; onDone: () => void }) {
  const w = () => props.workspace;
  const [editing, setEditing] = createSignal(false);
  const [choosing, setChoosing] = createSignal(false);
  return (
    <div
      ref={(el) => {
        workspaceTarget(el, w, false);
        draggable(el, workspaceSource(w));
      }}
      draggable="true"
      class="space-row"
      classList={{ active: w().id === ui.activeWorkspace, editing: editing() }}
      data-color={w().color}
      data-workspace={w().id}
      role="tab"
      aria-selected={w().id === ui.activeWorkspace}
      onClick={(e) => {
        if ((e.target as Element).closest("button, input, .space-style, .space-containers")) return;
        send({ cmd: "switch_workspace", id: w().id, focus: true });
        props.onDone();
      }}
      onDblClick={() => renameWorkspace(w().id)}
    >
      <button
        class="space-icon"
        title="Icon and colour"
        aria-label="Change icon and colour"
        aria-expanded={editing()}
        onClick={() => setEditing(!editing())}
      >
        <WorkspaceIcon icon={w().icon} />
      </button>
      <span class="space-label" title="Double-click to rename">
        {w().name}
      </span>
      <Show when={ui.containers.length > 0}>
        {/* The container new tabs open in, when there is one; otherwise a button that
            shows on hover. */}
        <button
          class="space-container"
          classList={{ none: w().container === null }}
          title={w().container === null ? "Open this workspace's new tabs in a container" : "The container this workspace's new tabs open in; click to change"}
          aria-label="Container for new tabs"
          aria-expanded={choosing()}
          onClick={() => setChoosing(!choosing())}
        >
          <Show when={ui.containers.find((c) => c.id === w().container)} fallback={<BoxIcon />}>
            {(c) => (
              <>
                <span class="container-dot" data-color={c().color} />
                <span class="space-container-name">{c().name}</span>
              </>
            )}
          </Show>
        </button>
      </Show>
      <Show when={ui.workspaces.length > 1}>
        <button
          class="icon small space-delete"
          classList={{ confirm: confirming() === w().id }}
          title={confirming() === w().id ? `Click again to close its ${tabsIn(w().id)} tabs and delete it` : "Delete workspace"}
          aria-label={confirming() === w().id ? "Confirm deleting the workspace" : "Delete workspace"}
          draggable="false"
          onPointerDown={(e) => e.stopPropagation()}
          onClick={(e) => {
            e.stopPropagation();
            if (tabsIn(w().id) > 0 && confirming() !== w().id) return setConfirming(w().id);
            setConfirming(null);
            send({ cmd: "delete_workspace", id: w().id });
          }}
          onBlur={() => confirming() === w().id && setConfirming(null)}
        >
          <Show when={confirming() === w().id} fallback={<CloseIcon size={12} />}>
            <span class="confirm-label">Delete?</span>
          </Show>
        </button>
      </Show>
      <Show when={choosing()}>
        <ContainerChoices workspace={w()} onDone={() => setChoosing(false)} />
      </Show>
      <Show when={editing()}>
        <div class="space-style">
          <div class="swatches" role="radiogroup" aria-label="Icon">
            <For each={ICON_NAMES}>
              {(icon) => (
                <button
                  class="swatch icon-swatch"
                  title={`${icon.charAt(0).toUpperCase()}${icon.slice(1)} icon`}
                  classList={{ selected: w().icon === icon }}
                  role="radio"
                  aria-checked={w().icon === icon}
                  aria-label={icon}
                  onClick={() => send({ cmd: "style_workspace", id: w().id, icon, color: w().color })}
                >
                  <WorkspaceIcon icon={icon} />
                </button>
              )}
            </For>
          </div>
          <div class="swatches" role="radiogroup" aria-label="Colour">
            <For each={COLOR_NAMES}>
              {(color) => (
                <button
                  class="swatch color-swatch"
                  title={`${color.charAt(0).toUpperCase()}${color.slice(1)}`}
                  classList={{ selected: w().color === color }}
                  data-color={color}
                  role="radio"
                  aria-checked={w().color === color}
                  aria-label={color}
                  onClick={() => send({ cmd: "style_workspace", id: w().id, icon: w().icon, color })}
                />
              )}
            </For>
          </div>
        </div>
      </Show>
    </div>
  );
}

/** Workspace rows (rename, restyle, delete, reorder) and a button to add one. */
export function SpacesList(props: { onDone: () => void }) {
  const freeContainers = () => ui.containers.filter((c) => !c.keyring && !ui.workspaces.some((w) => w.container === c.id));
  return (
    <div class="sheet-list" role="tablist" aria-label="Workspaces">
      <For each={ui.workspaces}>{(w) => <SpaceRow workspace={w} onDone={props.onDone} />}</For>
      <button
        class="space-row add"
        onClick={() => {
          send({ cmd: "new_workspace" });
          props.onDone();
        }}
      >
        <span class="space-row-dot">
          <PlusIcon />
        </span>
        <span class="space-label">New workspace</span>
      </button>
      {/* One workspace per container, at a click: named and coloured after it. A
          protected container cannot be opened yet, so it gets none. */}
      <Show when={freeContainers().length > 0}>
        <div class="spaces-section">For a container</div>
        <For each={freeContainers()}>
          {(c) => (
            <button
              class="space-row add"
              title={`A new workspace whose new tabs open in ${c.name}`}
              onClick={() => {
                send({ cmd: "new_container_workspace", container: c.id });
                props.onDone();
              }}
            >
              <span class="space-row-dot">
                <span class="container-dot" data-color={c.color} />
              </span>
              <span class="space-label">{c.name}</span>
            </button>
          )}
        </For>
      </Show>
    </div>
  );
}
