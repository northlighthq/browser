// Settings, Plugins, Marketplaces (ADR 0037): the official marketplace and the ones the
// user added, adding one by its address and key fingerprint, and the plugins of the
// marketplace opened. The browser fetches and checks everything, and installing goes
// through the install card; this page draws what the browser sent.

import { createEffect, createSignal, For, Show } from "solid-js";
import type { UiListedPlugin } from "../bindings/UiListedPlugin";
import type { UiMarketplace } from "../bindings/UiMarketplace";
import type { UiMarketplaceView } from "../bindings/UiMarketplaceView";
import { plugins, runPlugin } from "./installed";

const market = () => plugins()?.marketplaces ?? null;

function AddForm(props: { onDone: () => void }) {
  let url!: HTMLInputElement;
  let fingerprint!: HTMLInputElement;
  // The form closes once the list holds one more marketplace than when it was sent.
  const [sentWith, setSentWith] = createSignal<number | null>(null);
  createEffect(() => {
    const at = sentWith();
    if (at !== null && (market()?.list.length ?? 0) > at) props.onDone();
  });
  return (
    <form
      class="engine-form marketplace-form"
      aria-label="Add a marketplace"
      onSubmit={(e) => {
        e.preventDefault();
        setSentWith(market()?.list.length ?? 0);
        void runPlugin({ do: "add_marketplace", url: url.value.trim(), fingerprint: fingerprint.value.trim() });
      }}
      onKeyDown={(e) => {
        // Escape cancels the form, not the whole settings view.
        e.stopPropagation();
        if (e.key === "Escape") props.onDone();
      }}
    >
      <label class="engine-field wide">
        <span>Address</span>
        <input
          ref={(el) => {
            url = el;
            queueMicrotask(() => el.focus());
          }}
          name="marketplace_url"
          placeholder="https://github.com/owner/repository"
          spellcheck={false}
          autocomplete="off"
        />
      </label>
      <label class="engine-field wide">
        <span>Key fingerprint</span>
        <input ref={fingerprint} name="marketplace_fingerprint" placeholder="ABCD-EFGH-IJKL-MNOP-QRST" spellcheck={false} autocomplete="off" />
      </label>
      <p class="setting-note wide">
        Anyone can run a marketplace. Its plugins are signed by their publishers, and you see what each asks for before it is
        installed, but the browser's maintainers have not reviewed them. The marketplace's maintainers publish its address and
        fingerprint together.
      </p>
      <div class="engine-form-actions wide">
        <button type="button" class="button" onClick={() => props.onDone()}>
          Cancel
        </button>
        <button type="submit" class="button primary" disabled={!!market()?.busy}>
          Add
        </button>
      </div>
    </form>
  );
}

function MarketplaceRow(props: { marketplace: UiMarketplace }) {
  const m = () => props.marketplace;
  return (
    <div class="setting marketplace" data-url={m().url} data-official={m().official ? "yes" : "no"}>
      <span class="setting-text">
        <span class="setting-label">
          {m().name} <span class="plugin-card-version">{m().official ? "official" : "third-party"}</span>
        </span>
        <span class="setting-note">
          {m().host}
          <Show when={m().fingerprint}>
            {(fingerprint) => (
              <>
                {" · key "}
                <code>{fingerprint()}</code>
              </>
            )}
          </Show>
          <Show when={!m().available}>{" · not available in this version yet"}</Show>
        </span>
      </span>
      <div class="setting-row plugin-actions">
        <button
          class="button marketplace-browse"
          disabled={!m().available || !!market()?.busy}
          onClick={() => runPlugin({ do: "open_marketplace", url: m().url, refresh: false })}
        >
          Browse
        </button>
        <Show when={!m().official}>
          <button class="button marketplace-remove" onClick={() => runPlugin({ do: "remove_marketplace", url: m().url })}>
            Remove
          </button>
        </Show>
      </div>
    </div>
  );
}

function ListedPlugin(props: { view: UiMarketplaceView; plugin: UiListedPlugin }) {
  const p = () => props.plugin;
  const label = () => (p().newer ? `Update to ${p().version}` : p().installed ? "Installed" : "Install");
  return (
    <div class="setting listed-plugin" data-plugin={p().id}>
      <span class="setting-text">
        <span class="setting-label">
          {p().name} <span class="plugin-card-version">{p().version}</span>
        </span>
        <span class="setting-note">{p().description}</span>
        <span class="setting-note">
          {p().publisher} · key <code>{p().fingerprint}</code>
        </span>
      </span>
      <button
        class="button listed-install"
        classList={{ primary: !p().installed || p().newer }}
        disabled={(!!p().installed && !p().newer) || !!market()?.busy}
        onClick={() => runPlugin({ do: "install_listed", url: props.view.url, plugin: p().id })}
      >
        {label()}
      </button>
    </div>
  );
}

function View(props: { view: UiMarketplaceView }) {
  const v = () => props.view;
  return (
    <section class="marketplace-view" data-url={v().url}>
      <div class="setting">
        <span class="setting-text">
          <span class="setting-label">{v().name}</span>
          <span class="setting-note">
            {v().host} · list valid until {v().expires}
          </span>
        </span>
        <div class="setting-row plugin-actions">
          <button
            class="button marketplace-refresh"
            disabled={!!market()?.busy}
            onClick={() => runPlugin({ do: "open_marketplace", url: v().url, refresh: true })}
          >
            Refresh
          </button>
          <button class="button marketplace-close" onClick={() => runPlugin({ do: "close_marketplace" })}>
            Close
          </button>
        </div>
      </div>
      <Show when={!v().official}>
        <p class="setting-note marketplace-third-party">
          A third-party marketplace: the browser's maintainers have not reviewed its plugins.
        </p>
      </Show>
      <For each={v().plugins} fallback={<p class="setting-note">This marketplace lists no plugins.</p>}>
        {(plugin) => <ListedPlugin view={v()} plugin={plugin} />}
      </For>
    </section>
  );
}

export function Marketplaces() {
  const [adding, setAdding] = createSignal(false);
  return (
    <div class="marketplaces">
      <div class="setting">
        <span class="setting-text">
          <span class="setting-label">Marketplaces</span>
          <span class="setting-note">Lists of plugins, fetched only when you open one</span>
        </span>
        <button class="button" id="marketplace-add" onClick={() => setAdding(true)} disabled={adding()}>
          Add…
        </button>
      </div>
      <Show when={market()?.busy}>{(busy) => <p class="setting-note marketplace-busy">{busy()[0]?.toUpperCase() + busy().slice(1)}…</p>}</Show>
      <Show when={market()?.error}>
        {(error) => (
          <p class="plugin-refusal marketplace-error" role="alert">
            {error()}
          </p>
        )}
      </Show>
      <For each={market()?.list ?? []}>{(m) => <MarketplaceRow marketplace={m} />}</For>
      <Show when={adding()}>
        <AddForm onDone={() => setAdding(false)} />
      </Show>
      <Show when={market()?.open}>{(view) => <View view={view()} />}</Show>
    </div>
  );
}
