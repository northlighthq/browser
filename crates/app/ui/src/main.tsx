import { createEffect, createSignal, For } from "solid-js";
import { createStore, reconcile } from "solid-js/store";
import { render } from "solid-js/web";
import { shownAddress } from "./address";
import type { UiState } from "./bindings/UiState";
import type { UiTab } from "./bindings/UiTab";
import { send, subscribe } from "./bridge";
import "./styles.css";

declare global {
  // The latest state, read by the end-to-end tests through DevTools. The UI page is
  // never reachable from web content.
  var state: UiState;
}

const [ui, setUi] = createStore<UiState>({
  type: "state",
  tabs: [],
  active: null,
  url: "",
  loading: false,
  canGoBack: false,
  canGoForward: false,
});

function Tab(props: { tab: UiTab }) {
  const active = () => props.tab.id === ui.active;
  const label = () => props.tab.title || shownAddress(props.tab.url, false) || "New tab";
  return (
    <div
      class="tab"
      classList={{ active: active(), sleeping: props.tab.sleeping }}
      role="tab"
      aria-selected={active()}
      title={props.tab.title ? `${props.tab.title}\n${props.tab.url}` : props.tab.url}
      onMouseDown={(e) => {
        if (e.button === 1) send({ cmd: "close_tab", id: props.tab.id });
        else if (e.button === 0) send({ cmd: "activate", id: props.tab.id });
      }}
    >
      <span class="title">{label()}</span>
      <button
        title="Close tab (Ctrl+W)"
        aria-label="Close tab"
        onMouseDown={(e) => e.stopPropagation()}
        onClick={() => send({ cmd: "close_tab", id: props.tab.id })}
      >
        ×
      </button>
    </div>
  );
}

function Bar() {
  let address!: HTMLInputElement;
  // True while the user types: pushed state must not overwrite their input.
  const [editing, setEditing] = createSignal(false);
  const [focused, setFocused] = createSignal(false);

  createEffect(() => {
    const url = ui.url;
    if (!editing()) address.value = shownAddress(url, focused());
  });

  subscribe((message) => {
    if (message.type === "state") {
      globalThis.state = message;
      // Keyed by tab id: unchanged tabs keep their DOM nodes, changed fields update in place.
      setUi(reconcile(message, { key: "id" }));
    } else {
      setEditing(false);
      address.focus();
    }
  });

  return (
    <div class="bar">
      <button
        title="Back (Alt+Left)"
        aria-label="Back"
        disabled={!ui.canGoBack}
        onClick={() => send({ cmd: "back" })}
      >
        ‹
      </button>
      <button
        title="Forward (Alt+Right)"
        aria-label="Forward"
        disabled={!ui.canGoForward}
        onClick={() => send({ cmd: "forward" })}
      >
        ›
      </button>
      <button
        title={ui.loading ? "Stop" : "Reload (Ctrl+R)"}
        aria-label={ui.loading ? "Stop" : "Reload"}
        onClick={() => send({ cmd: ui.loading ? "stop" : "reload" })}
      >
        {ui.loading ? "✕" : "↻"}
      </button>
      <input
        ref={address}
        class="address"
        classList={{ loading: ui.loading }}
        type="text"
        spellcheck={false}
        autocomplete="off"
        placeholder="Search or enter address"
        aria-label="Address and search bar"
        onFocus={() => {
          setFocused(true);
          address.value = shownAddress(ui.url, true);
          address.select();
        }}
        onInput={() => setEditing(true)}
        onBlur={() => {
          setEditing(false);
          setFocused(false);
        }}
        onKeyDown={(e) => {
          if (e.key === "Enter") {
            // Read the input before `setEditing` lets the effect show the current URL.
            send({ cmd: "navigate", input: address.value });
            setEditing(false);
          } else if (e.key === "Escape") {
            setEditing(false);
            address.select();
          }
        }}
      />
      <div class="tabs" role="tablist" aria-label="Tabs">
        <For each={ui.tabs}>{(tab) => <Tab tab={tab} />}</For>
      </div>
      <button title="New tab (Ctrl+T)" aria-label="New tab" onClick={() => send({ cmd: "new_tab" })}>
        +
      </button>
    </div>
  );
}

render(() => <Bar />, document.body);
