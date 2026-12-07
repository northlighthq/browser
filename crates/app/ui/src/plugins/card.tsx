// The install card and the hold-to-confirm sheet, drawn over the settings while the
// browser has one on screen (`plugins().card`, `plugins().hold`).
//
// The page only reports: when Install was clicked, when the hold control was pressed
// and released, the name typed, the sheet's text read to its end. The browser times
// the arming and the hold from when it received each report and refuses an answer to
// a card that is not the one it shows (`token`). The disabled states here only mirror
// those rules so the user sees them.

import { createMemo, createSignal, For, onCleanup, onMount, Show } from "solid-js";
import type { HoldStep } from "../bindings/HoldStep";
import type { UiHold } from "../bindings/UiHold";
import type { UiInstallCard } from "../bindings/UiInstallCard";
import { plugins, refusal, runPlugin } from "./installed";

/** Enables a control `ms` after it is shown. */
function armedAfter(ms: number) {
  const [armed, setArmed] = createSignal(ms <= 0);
  onMount(() => {
    const timer = setTimeout(() => setArmed(true), ms);
    onCleanup(() => clearTimeout(timer));
  });
  return armed;
}

const GRADE_LABELS: Record<string, string> = {
  low: "Low",
  medium: "Medium",
  high: "High",
  critical: "Critical",
  sensitive: "Sensitive",
};

/**
 * More names of one kind than this (commands, widgets) are shown as a count that opens
 * to list them. Menu entries are always listed: each says which page data it gets.
 */
const LISTED_ADDS = 3;

function InstallCardView(props: { card: UiInstallCard }) {
  const card = () => props.card.card;
  const armed = armedAfter(props.card.arming_ms);
  const [fullKey, setFullKey] = createSignal(false);
  const answer = (install: boolean) => runPlugin({ do: "answer", token: props.card.token, install });
  return (
    <div class="plugin-install-backdrop" role="dialog" aria-modal="true" aria-labelledby="plugin-card-title">
      <div class="plugin-card">
        <header class="plugin-card-head">
          <h2 id="plugin-card-title">
            {props.card.replaces ? `Replace ${card().name} ${props.card.replaces} with ${card().version}?` : `Install ${card().name}?`}
          </h2>
          <span class="plugin-card-version">{card().version}</span>
        </header>
        <p class="plugin-card-description">{card().description}</p>
        <p class="plugin-card-publisher">
          Publisher (as stated by the package): {card().publisher}
          <br />
          Key{" "}
          <button class="link-button" onClick={() => setFullKey(!fullKey())}>
            <code>{fullKey() ? card().fingerprint_full : card().fingerprint}</code>
          </button>
          {card().also_signs.length > 0 ? ` also signs ${card().also_signs.join(", ")}` : " is new to this browser"}
        </p>
        <Show when={props.card.source}>
          {(source) => (
            <p class="plugin-card-sentence plugin-card-source" classList={{ warn: !source().official }} data-official={source().official ? "yes" : "no"}>
              {source().official
                ? "From the official marketplace."
                : `From a third-party marketplace at ${source().host}, which calls itself “${source().name}”. The browser's maintainers have not reviewed it.`}
            </p>
          )}
        </Show>
        <Show when={card().kind === "theme"}>
          <p class="plugin-card-sentence">Changes how the browser looks; cannot run code or read anything.</p>
        </Show>
        <Show when={props.card.changes.length > 0}>
          <section class="plugin-card-section emphasised">
            <h3>New in this version</h3>
            <ul>
              <For each={props.card.changes}>{(line) => <li>{line}</li>}</For>
            </ul>
          </section>
        </Show>
        <For each={card().sentences}>{(sentence) => <p class="plugin-card-sentence warn">{sentence}</p>}</For>
        <For each={card().grades}>
          {(grade) => (
            <section class="plugin-card-section" classList={{ emphasised: grade.emphasised }} data-grade={grade.grade}>
              <h3>{GRADE_LABELS[grade.grade] ?? grade.grade}</h3>
              <ul>
                <For each={grade.lines}>
                  {(line) => (
                    <li>
                      <span class="plugin-line-text">{line.text}</span>
                      <span class="plugin-line-note">
                        {line.required ? "required" : "optional, asked later"}
                        {line.asks_separately ? "; asks separately" : ""}
                      </span>
                      <Show when={line.details.length > 0}>
                        <span class="plugin-line-details">{line.details.join(", ")}</span>
                      </Show>
                    </li>
                  )}
                </For>
              </ul>
            </section>
          )}
        </For>
        <Show when={card().pieces.length > 0}>
          <section class="plugin-card-section">
            <h3>Replaces</h3>
            <ul>
              <For each={card().pieces}>{(piece) => <li>{piece}</li>}</For>
            </ul>
          </section>
        </Show>
        <For each={card().trust_pieces}>
          {(piece) => (
            <section class="plugin-card-section emphasised" data-grade="critical">
              <h3>Replaces {piece.piece}</h3>
              <p>{piece.sentence}</p>
            </section>
          )}
        </For>
        <Show when={card().events.length > 0}>
          <section class="plugin-card-section">
            <h3>Events it listens to</h3>
            <ul>
              <For each={card().events}>
                {(event) => (
                  <li>
                    <code>{event.kind}</code>
                    <Show when={event.off_by_default}>
                      <span class="plugin-line-note"> off until you switch it on</span>
                    </Show>
                  </li>
                )}
              </For>
            </ul>
          </section>
        </Show>
        <Show when={card().adds.length > 0}>
          <section class="plugin-card-section plugin-adds">
            <h3>Adds</h3>
            <ul>
              <For each={card().adds}>
                {(add) => (
                  <li>
                    <Show when={!add.listed_in_full && add.items.length > LISTED_ADDS} fallback={add.items.length > 0 ? `${add.what}: ${add.items.join(", ")}` : add.what}>
                      <details>
                        <summary>{`${add.items.length} ${add.what.toLowerCase()}`}</summary>
                        <ul>
                          <For each={add.items}>{(item) => <li>{item}</li>}</For>
                        </ul>
                      </details>
                    </Show>
                  </li>
                )}
              </For>
            </ul>
          </section>
        </Show>
        <Show when={card().memory_mib !== null}>
          <p class="plugin-line-note">Uses up to {card().memory_mib} MiB of memory.</p>
        </Show>
        <Show when={refusal()}>{(text) => <p class="plugin-refusal" role="alert">{text()}</p>}</Show>
        <footer class="plugin-card-actions">
          <button class="button" onClick={() => answer(false)}>
            Cancel
          </button>
          <button class="button primary" id="plugin-install" disabled={!armed()} onClick={() => answer(true)}>
            {props.card.replaces ? "Replace" : "Install"}
          </button>
        </footer>
      </div>
    </div>
  );
}

function HoldSheetView(props: { hold: UiHold }) {
  const step = (step: HoldStep) => runPlugin({ do: "hold", token: props.hold.token, step });
  const armed = armedAfter(props.hold.arming_ms);
  const [holding, setHolding] = createSignal(false);
  const [typed, setTyped] = createSignal("");
  let text: HTMLDivElement | undefined;
  onMount(() => {
    const overflows = !!text && text.scrollHeight > text.clientHeight + 1;
    void step({ step: "shown", overflows });
  });
  const press = () => {
    if (holding()) return;
    setHolding(true);
    void step({ step: "press" });
  };
  const release = () => {
    if (!holding()) return;
    setHolding(false);
    void step({ step: "release" });
  };
  const scrolled = (e: Event) => {
    const el = e.currentTarget as HTMLElement;
    if (el.scrollTop + el.clientHeight >= el.scrollHeight - 2) void step({ step: "read_to_end" });
  };
  return (
    <div class="plugin-install-backdrop" role="dialog" aria-modal="true" aria-labelledby="plugin-hold-title">
      <div class="plugin-card plugin-hold">
        <header class="plugin-card-head">
          <h2 id="plugin-hold-title">{props.hold.sheet.title}</h2>
          <Show when={props.hold.count > 1}>
            <span class="plugin-card-version">
              {props.hold.index} of {props.hold.count}
            </span>
          </Show>
        </header>
        <div class="plugin-hold-text" ref={text} onScroll={scrolled}>
          <p>{props.hold.sheet.allows}</p>
          <p class="warn">{props.hold.sheet.risk}</p>
          <Show when={props.hold.sheet.scope.length > 0}>
            <ul>
              <For each={props.hold.sheet.scope}>{(item) => <li>{item}</li>}</For>
            </ul>
          </Show>
          <p class="plugin-line-note">{props.hold.sheet.responsibility}</p>
        </div>
        <Show when={refusal()}>{(t) => <p class="plugin-refusal" role="alert">{t()}</p>}</Show>
        <button
          class="button danger plugin-hold-button"
          id="plugin-hold"
          classList={{ holding: holding() }}
          ref={(el) => el.style.setProperty("--hold-ms", `${props.hold.hold_ms}ms`)}
          disabled={!armed()}
          onPointerDown={press}
          onPointerUp={release}
          onPointerLeave={release}
          onPointerCancel={release}
          onKeyDown={(e) => (e.key === " " || e.key === "Enter") && !e.repeat && press()}
          onKeyUp={(e) => (e.key === " " || e.key === "Enter") && release()}
        >
          Hold to allow
        </button>
        <form
          class="plugin-hold-typed"
          onSubmit={(e) => {
            e.preventDefault();
            void step({ step: "typed", text: typed() });
          }}
        >
          <input
            class="text-input"
            id="plugin-hold-name"
            placeholder={`Or type ${props.hold.name}`}
            value={typed()}
            onInput={(e) => setTyped(e.currentTarget.value)}
            disabled={!armed()}
          />
          <button class="button" type="submit" disabled={!armed()}>
            Allow
          </button>
        </form>
        <footer class="plugin-card-actions">
          <button class="button" onClick={() => step({ step: "cancel" })}>
            Cancel
          </button>
        </footer>
      </div>
    </div>
  );
}

/**
 * The card or the sheet the browser has on screen, if any. Each is drawn anew only
 * when another one is shown (token, sheet index), not on every message, so a hold in
 * progress is not interrupted.
 */
export function PluginSheets() {
  const cardKey = createMemo(() => plugins()?.card?.token ?? null);
  const holdKey = createMemo(() => {
    const hold = plugins()?.hold;
    return hold ? `${hold.token}:${hold.index}` : null;
  });
  return (
    <>
      <Show when={cardKey()} keyed>
        {(_key) => <Show when={plugins()?.card}>{(card) => <InstallCardView card={card()} />}</Show>}
      </Show>
      <Show when={holdKey()} keyed>
        {(_key) => <Show when={plugins()?.hold}>{(hold) => <HoldSheetView hold={hold()} />}</Show>}
      </Show>
    </>
  );
}
