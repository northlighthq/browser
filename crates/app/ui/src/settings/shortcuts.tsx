// The "Shortcuts" settings category: keyboard shortcuts and sidebar gestures.
//
// The browser owns the keymap (`keymap.rs`): this page shows it, and changes go back
// as commands. Recording a shortcut happens in the browser process too, which takes the
// next key pressed in this page while `ui.recording` is set: shortcuts are matched
// before any page sees a key, so this page could not record one that is already bound.

import { createMemo, createSignal, For, onCleanup, Show } from "solid-js";
import type { Action } from "../bindings/Action";
import type { Gesture } from "../bindings/Gesture";
import { send } from "../app/bridge";
import { ChevronRightIcon, CloseIcon, PlusIcon } from "../components/icons";
import { registerBrowserPage, type SettingItem, type SettingsSection } from "./registry";
import { ui } from "../app/store";

/** What each action does, in the words the settings use. */
export const ACTION_LABELS: Record<Action, string> = {
  new_tab: "New tab",
  new_window: "New window",
  quit: "Quit",
  new_private_tab: "New private tab",
  close_tab: "Close tab",
  reopen_closed_tab: "Reopen closed tab",
  next_tab: "Next tab",
  previous_tab: "Previous tab",
  back: "Back",
  forward: "Forward",
  reload: "Reload",
  reload_bypassing_cache: "Reload without the cache",
  stop: "Stop loading",
  home: "Home page",
  focus_address_bar: "Focus the address bar",
  focus_find: "Find in page",
  zoom_in: "Zoom in",
  zoom_out: "Zoom out",
  zoom_reset: "Actual size",
  new_workspace: "New workspace",
  switch_workspace_1: "Workspace 1",
  switch_workspace_2: "Workspace 2",
  switch_workspace_3: "Workspace 3",
  switch_workspace_4: "Workspace 4",
  switch_workspace_5: "Workspace 5",
  switch_workspace_6: "Workspace 6",
  switch_workspace_7: "Workspace 7",
  switch_workspace_8: "Workspace 8",
  switch_workspace_9: "Workspace 9",
  close_split: "Close split view",
  toggle_compact: "Compact sidebar on or off",
  open_settings: "Open settings",
  open_tab_from_clipboard: "Open the copied address",
  toggle_dev_tools: "Developer tools on or off",
  new_container_tab: "New tab in a container",
  show_history: "Show history",
  show_downloads: "Show downloads",
  select_tab_1: "Tab 1",
  select_tab_2: "Tab 2",
  select_tab_3: "Tab 3",
  select_tab_4: "Tab 4",
  select_tab_5: "Tab 5",
  select_tab_6: "Tab 6",
  select_tab_7: "Tab 7",
  select_tab_8: "Tab 8",
  select_last_tab: "Last tab",
  find_next: "Next match",
  find_previous: "Previous match",
  save_page: "Save page",
  toggle_bookmark: "Bookmark the page",
  toggle_fullscreen: "Full screen",
  search_tabs: "Search tabs",
  group_tab: "Put the tab in a new group",
  toggle_group: "Collapse or expand the tab's group",
  new_tab_in_group: "New tab in the tab's group",
  lock_everything: "Lock everything",
  print: "Print (saves a PDF)",
  focus_next_region: "Focus the next part of the window",
  focus_previous_region: "Focus the previous part of the window",
  toggle_caret_browsing: "Caret browsing on or off",
  show_hints: "Show link hints",
  show_hints_new_tab: "Show link hints, opening links in a new tab",
  scroll_down: "Scroll down",
  scroll_up: "Scroll up",
  scroll_half_page_down: "Scroll half a page down",
  scroll_half_page_up: "Scroll half a page up",
  scroll_to_top: "Scroll to the top",
  scroll_to_bottom: "Scroll to the bottom",
  pass_keys_to_page: "Insert mode: keys go to the page",
};

/** Shortcut groups; `folded` actions are alike and shown behind one row. */
const GROUPS: { title: string; actions: Action[]; folded?: { label: string; actions: Action[] } }[] = [
  {
    title: "Tabs",
    actions: ["new_tab", "new_private_tab", "new_container_tab", "close_tab", "reopen_closed_tab", "next_tab", "previous_tab", "search_tabs", "close_split", "group_tab", "toggle_group", "new_tab_in_group"],
    folded: {
      label: "Show tab 1 to 8, or the last tab",
      actions: ["select_tab_1", "select_tab_2", "select_tab_3", "select_tab_4", "select_tab_5", "select_tab_6", "select_tab_7", "select_tab_8", "select_last_tab"],
    },
  },
  { title: "Navigation", actions: ["back", "forward", "reload", "reload_bypassing_cache", "stop", "home", "focus_address_bar", "focus_find", "find_next", "find_previous", "print", "save_page", "toggle_bookmark", "show_history", "show_downloads"] },
  { title: "Zoom", actions: ["zoom_in", "zoom_out", "zoom_reset"] },
  {
    title: "Workspaces",
    actions: ["new_workspace"],
    folded: {
      label: "Switch to workspace 1 to 9",
      actions: [
        "switch_workspace_1",
        "switch_workspace_2",
        "switch_workspace_3",
        "switch_workspace_4",
        "switch_workspace_5",
        "switch_workspace_6",
        "switch_workspace_7",
        "switch_workspace_8",
        "switch_workspace_9",
      ],
    },
  },
  { title: "Interface", actions: ["new_window", "quit", "toggle_compact", "toggle_fullscreen", "open_settings", "toggle_dev_tools", "lock_everything"] },
  { title: "Keyboard navigation", actions: ["focus_next_region", "focus_previous_region", "toggle_caret_browsing", "show_hints", "show_hints_new_tab"],
    folded: {
      label: "Scrolling and insert mode",
      actions: ["scroll_down", "scroll_up", "scroll_half_page_down", "scroll_half_page_up", "scroll_to_top", "scroll_to_bottom", "pass_keys_to_page"],
    },
  },
];

const GESTURES: { gesture: Gesture; label: string }[] = [
  { gesture: "sidebar_empty_middle_click", label: "Middle-click on empty sidebar space" },
  { gesture: "sidebar_empty_double_click", label: "Double-click on empty sidebar space" },
];

/** What a gesture can do, as a compact choice; "off" stands for no action. */
const GESTURE_CHOICES: { value: Action | "off"; label: string }[] = [
  { value: "open_tab_from_clipboard", label: "Copied address" },
  { value: "new_tab", label: "New tab" },
  { value: "reopen_closed_tab", label: "Reopen" },
  { value: "off", label: "Off" },
];

/** Keys drawn as symbols; the rest keep the browser's names (`Ctrl`, `F5`, `T`). */
const KEY_SYMBOLS: Record<string, string> = {
  Plus: "+",
  Minus: "−",
  Left: "←",
  Right: "→",
  Up: "↑",
  Down: "↓",
  NumpadAdd: "Num +",
  NumpadSubtract: "Num −",
  NumpadMultiply: "Num ×",
  NumpadDivide: "Num ÷",
  NumpadDecimal: "Num .",
  Backquote: "`",
  Comma: ",",
  Period: ".",
  Slash: "/",
  Backslash: "\\",
  Semicolon: ";",
  Quote: "'",
  BracketLeft: "[",
  BracketRight: "]",
};

const keyLabel = (key: string) => KEY_SYMBOLS[key] ?? key.replace(/^Numpad(\d)$/, "Num $1");

/** A chord as key caps, with a button that removes it. */
function Chord(props: { chord: string; action: Action }) {
  return (
    <span class="chord" title={props.chord}>
      <For each={props.chord.split("+")}>{(key) => <kbd>{keyLabel(key)}</kbd>}</For>
      <button
        class="chord-remove"
        title={`Remove ${props.chord}`}
        aria-label={`Remove ${props.chord}`}
        onClick={() => send({ cmd: "unbind_shortcut", action: props.action, chord: props.chord })}
      >
        <CloseIcon size={9} />
      </button>
    </span>
  );
}

function ShortcutRow(props: { action: Action }) {
  const entry = createMemo(() => ui.shortcuts.find((s) => s.action === props.action));
  const recording = () => ui.recording === props.action;
  const notice = () => (ui.shortcutNotice?.action === props.action ? ui.shortcutNotice : null);
  // Leaving the settings (or the category) stops waiting for keys: they would otherwise
  // keep being taken as a shortcut.
  onCleanup(() => {
    if (recording() || notice()) send({ cmd: "record_shortcut", action: null });
  });
  return (
    <div class="setting shortcut" classList={{ recording: recording() }}>
      <span class="setting-text">
        <span class="setting-label">{ACTION_LABELS[props.action]}</span>
        <Show when={entry()?.customized}>
          <span class="setting-note">Changed</span>
        </Show>
      </span>
      <div class="chords">
        <For each={entry()?.chords ?? []}>{(chord) => <Chord chord={chord} action={props.action} />}</For>
        <Show
          when={recording()}
          fallback={
            <button
              class="chord-add"
              title="Add a shortcut"
              aria-label={`Add a shortcut for ${ACTION_LABELS[props.action]}`}
              onClick={() => send({ cmd: "record_shortcut", action: props.action })}
            >
              <PlusIcon />
            </button>
          }
        >
          <button
            class="chord-listening"
            title="Press the keys, or Esc to cancel"
            onClick={() => send({ cmd: "record_shortcut", action: null })}
          >
            Press keys…
          </button>
        </Show>
        <Show when={entry()?.customized}>
          <button class="button small" onClick={() => send({ cmd: "reset_shortcuts", action: props.action })}>
            Reset
          </button>
        </Show>
      </div>
      <Show when={notice()} keyed>
        {(n) => (
          <div class="shortcut-notice" role="status">
            <Show
              when={n.conflict}
              fallback={
                <>
                  <span>{n.reason}</span>
                  <button class="button small" onClick={() => send({ cmd: "record_shortcut", action: null })}>
                    OK
                  </button>
                </>
              }
            >
              {(other) => (
                <>
                  <span>
                    {n.chord} is used by <b>{ACTION_LABELS[other()]}</b>
                  </span>
                  <button
                    class="button small primary"
                    onClick={() => send({ cmd: "bind_shortcut", action: n.action, chord: n.chord, replace: true })}
                  >
                    Replace
                  </button>
                  <button class="button small" onClick={() => send({ cmd: "record_shortcut", action: null })}>
                    Cancel
                  </button>
                </>
              )}
            </Show>
          </div>
        )}
      </Show>
    </div>
  );
}

/**
 * An action's Vim keys (`vim.rs`): plain characters, typed into a small field rather
 * than recorded by the browser, since this page sees them as text. The browser checks
 * them and reports a clash, which this row offers to resolve.
 */
function VimRow(props: { action: Action }) {
  const entry = createMemo(() => ui.vimKeys.find((s) => s.action === props.action));
  const [adding, setAdding] = createSignal(false);
  const [dismissed, setDismissed] = createSignal<unknown>(null);
  const notice = () => (ui.vimNotice?.action === props.action && ui.vimNotice !== dismissed() ? ui.vimNotice : null);
  const label = ACTION_LABELS[props.action];
  const add = (input: HTMLInputElement) => {
    const keys = input.value;
    setAdding(false);
    if (keys) send({ cmd: "bind_vim_keys", action: props.action, keys, replace: false });
  };
  return (
    <div class="setting shortcut">
      <span class="setting-text">
        <span class="setting-label">{label}</span>
        <Show when={entry()?.customized}>
          <span class="setting-note">Changed</span>
        </Show>
      </span>
      <div class="chords">
        <For each={entry()?.chords ?? []}>
          {(keys) => (
            <span class="chord" title={keys}>
              <kbd class="vim-keys">{keys}</kbd>
              <button
                class="chord-remove"
                title={`Remove ${keys}`}
                aria-label={`Remove ${keys} from ${label}`}
                onClick={() => send({ cmd: "unbind_vim_keys", action: props.action, keys })}
              >
                <CloseIcon size={9} />
              </button>
            </span>
          )}
        </For>
        <Show
          when={adding()}
          fallback={
            <button class="chord-add" title="Add Vim keys" aria-label={`Add Vim keys for ${label}`} onClick={() => setAdding(true)}>
              <PlusIcon />
            </button>
          }
        >
          <input
            ref={(el) => queueMicrotask(() => el.focus())}
            class="vim-keys-input"
            maxLength={2}
            spellcheck={false}
            autocomplete="off"
            placeholder="keys"
            aria-label={`Vim keys for ${label}: one or two keys, then Enter`}
            onKeyDown={(e) => {
              if (e.key === "Enter") add(e.currentTarget);
              else if (e.key === "Escape") {
                e.stopPropagation();
                setAdding(false);
              }
            }}
            onBlur={() => setAdding(false)}
          />
        </Show>
        <Show when={entry()?.customized}>
          <button class="button small" onClick={() => send({ cmd: "reset_vim_keys", action: props.action })}>
            Reset
          </button>
        </Show>
      </div>
      <Show when={notice()} keyed>
        {(n) => (
          <div class="shortcut-notice" role="status">
            <Show
              when={n.conflict}
              fallback={
                <>
                  <span>{n.reason}</span>
                  <button class="button small" onClick={() => setDismissed(n)}>
                    OK
                  </button>
                </>
              }
            >
              {(other) => (
                <>
                  <span>
                    {n.chord} clashes with <b>{ACTION_LABELS[other()]}</b>
                  </span>
                  <button class="button small primary" onClick={() => send({ cmd: "bind_vim_keys", action: n.action, keys: n.chord, replace: true })}>
                    Replace
                  </button>
                  <button class="button small" onClick={() => setDismissed(n)}>
                    Cancel
                  </button>
                </>
              )}
            </Show>
          </div>
        )}
      </Show>
    </div>
  );
}

function vimItem(action: Action): SettingItem {
  return {
    kind: "custom",
    id: `vim-${action}`,
    label: ACTION_LABELS[action],
    note: () => ui.vimKeys.find((s) => s.action === action)?.chords.join(" ") ?? "",
    render: () => <VimRow action={action} />,
  };
}

function gestureItem(g: (typeof GESTURES)[number]): SettingItem {
  const current = () => ui.gestures.find((x) => x.gesture === g.gesture)?.action ?? null;
  return {
    kind: "choice",
    id: `gesture-${g.gesture}`,
    label: g.label,
    // Only the clipboard choice needs words; the others are named by the chosen option.
    note: () =>
      current() === "open_tab_from_clipboard"
        ? "Opens a copied web address in a new tab, or a blank tab when the clipboard holds none"
        : "",
    layout: "segmented",
    options: GESTURE_CHOICES,
    value: () => current() ?? "off",
    default: () => {
      const entry = ui.gestures.find((x) => x.gesture === g.gesture);
      return entry ? (entry.default ?? "off") : undefined;
    },
    set: (value) => send({ cmd: "set_gesture", gesture: g.gesture, action: value === "off" ? null : (value as Action) }),
  };
}

/** Whether a group's folded shortcuts are shown, by group title. */
const [unfolded, setUnfolded] = createSignal<string | null>(null);

function shortcutItem(action: Action): SettingItem {
  return {
    kind: "custom",
    id: `shortcut-${action}`,
    label: ACTION_LABELS[action],
    note: () => ui.shortcuts.find((s) => s.action === action)?.chords.join(" ") ?? "",
    render: () => <ShortcutRow action={action} />,
  };
}

/** The row that shows or hides a group's folded shortcuts, with their first and last keys. */
function foldItem(group: string, fold: { label: string; actions: Action[] }): SettingItem {
  const first = (action: Action | undefined) => ui.shortcuts.find((s) => s.action === action)?.chords[0];
  const range = () => {
    const [a, b] = [first(fold.actions[0]), first(fold.actions.at(-1))];
    return a && b ? `${a} to ${b}` : "";
  };
  return {
    kind: "custom",
    id: `shortcut-fold-${group}`,
    label: fold.label,
    // Searched like the rows it hides.
    note: () => fold.actions.map((a) => ACTION_LABELS[a]).join(" "),
    render: () => (
      <button
        class="setting shortcut-fold"
        classList={{ open: unfolded() === group }}
        aria-expanded={unfolded() === group}
        onClick={() => setUnfolded(unfolded() === group ? null : group)}
      >
        <span class="setting-text">
          <span class="setting-label">{fold.label}</span>
          <span class="setting-note">{range()}</span>
        </span>
        <span class="shortcut-fold-chevron">
          <ChevronRightIcon />
        </span>
      </button>
    ),
  };
}

/** Caret browsing, on the Accessibility page (appearance.tsx). */
export const readingSection = (): SettingsSection => ({
  title: "Reading with the keyboard",
  items: [
    {
      kind: "toggle",
      id: "caret-browsing",
      label: "Caret browsing",
      note: "A caret in the text of pages, moved with the arrow keys; Shift with them selects. F7 turns it on or off",
      value: () => ui.settings.caretBrowsing,
      default: () => ui.defaults?.caretBrowsing,
      set: (on) => send({ cmd: "set_caret_browsing", on }),
    },
    {
      kind: "toggle",
      id: "caret-browsing-ask",
      label: "Ask before F7 turns caret browsing on",
      value: () => ui.settings.caretBrowsingAsk,
      default: () => ui.defaults?.caretBrowsingAsk,
      set: (ask) => send({ cmd: "set_caret_browsing_ask", ask }),
    },
  ],
});

registerBrowserPage("shortcuts", {
  description: "Keys and sidebar gestures. Keys work in pages too and need Ctrl, Alt or a function key.",
  sections: (): SettingsSection[] => [
    ...GROUPS.map((group) => ({
      title: group.title,
      items: [
        ...group.actions.map(shortcutItem),
        ...(group.folded
          ? [foldItem(group.title, group.folded), ...(unfolded() === group.title ? group.folded.actions.map(shortcutItem) : [])]
          : []),
      ],
    })),
    { title: "Sidebar gestures", items: GESTURES.map(gestureItem) },
    {
      title: "Restore",
      items: [
        {
          kind: "custom",
          id: "shortcuts-reset",
          label: "Restore default shortcuts",
          render: () => (
            <div class="setting">
              <span class="setting-text">
                <span class="setting-label">Restore default shortcuts</span>
                <span class="setting-note">Every key goes back to the browser's; gestures keep their choice</span>
              </span>
              <button
                class="button"
                disabled={!ui.shortcuts.some((s) => s.customized)}
                onClick={() => send({ cmd: "reset_shortcuts", action: null })}
              >
                Restore all
              </button>
            </div>
          ),
        },
      ],
    },
  ],
});

registerBrowserPage("vim", {
  description: "Single keys that act in pages, as in Vimium: never while typing in a field, and only keys the page leaves.",
  sections: (): SettingsSection[] => [
    {
      items: [
        {
          kind: "toggle",
          id: "vim-mode",
          label: "Vim mode",
          note: "i sends keys to the page until Escape",
          value: () => ui.settings.vimMode,
          default: () => ui.defaults?.vimMode,
          set: (on) => send({ cmd: "set_vim_mode", on }),
        },
      ],
    },
    { title: "Keys", items: ui.vimKeys.map((k) => vimItem(k.action)) },
    {
      title: "Restore",
      items: [
        {
          kind: "custom",
          id: "vim-reset",
          label: "Restore default Vim keys",
          render: () => (
            <div class="setting">
              <span class="setting-text">
                <span class="setting-label">Restore default Vim keys</span>
                <span class="setting-note">Every action gets the keys it had at first</span>
              </span>
              <button class="button" disabled={!ui.vimKeys.some((k) => k.customized)} onClick={() => send({ cmd: "reset_vim_keys", action: null })}>
                Restore all
              </button>
            </div>
          ),
        },
      ],
    },
  ],
});
