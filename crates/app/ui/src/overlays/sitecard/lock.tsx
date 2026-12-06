// The lock card: the connection, the certificate and the data the site keeps.

import { createSignal, For, Match, Show, Switch } from "solid-js";
import { formatBytes } from "../../app/address";
import type { LockCard } from "../../bindings/LockCard";
import type { PluginOnPage } from "../../bindings/PluginOnPage";
import type { UiSiteCard } from "../../bindings/UiSiteCard";
import { send } from "../../app/bridge";
import { ui } from "../../app/store";
import { CloseIcon, CopyIcon, FileIcon, InsecureIcon, LockIcon, TrashIcon, WarningIcon } from "../../components/icons";
import { Count, failed, Fold, Hero, ready, sessionNote, Stat, StatText } from "./parts";

/** Subject alternative names shown before "Show all". */
const NAMES_SHOWN = 4;

/** What a plugin does in the page, as one line of the lock card. */
function pluginDoes(p: PluginOnPage): string {
  if (p.paused) return "Paused on this site; it changes nothing here from the next load";
  const parts: string[] = [];
  if (p.scripts) parts.push("runs scripts");
  if (p.styles) parts.push("changes styles");
  if (p.requests > 0) parts.push(`blocked or changed ${p.requests} ${p.requests === 1 ? "request" : "requests"}`);
  const text = parts.join(", ");
  return text.charAt(0).toUpperCase() + text.slice(1);
}

const SECURITY_TITLES = {
  secure: "Connection is secure",
  mixed: "Partly secure",
  not_secure: "Not secure",
  local: "Local page",
} as const;

const SECURITY_ICONS = {
  secure: () => <LockIcon />,
  mixed: () => <WarningIcon size={15} />,
  not_secure: () => <InsecureIcon />,
  local: () => <FileIcon />,
} as const;

export function LockBody(props: { card: UiSiteCard; lock: LockCard }) {
  const l = () => props.lock;
  const security = () => l().connection.security;
  const [allNames, setAllNames] = createSignal(false);
  const [confirming, setConfirming] = createSignal(false);
  const cert = () => l().certificate;
  const cookies = () => ready(l().cookies);
  const storage = () => ready(l().storage);
  const problemCount = () => l().connection.problems.length + (l().connection.mixedContent ? 1 : 0) + (l().connection.obsoleteProtocol ? 1 : 0);
  const daysLeft = () => {
    const v = cert()?.validity ?? "";
    const m = /(\d+) more day/.exec(v);
    return m ? Number(m[1]) : null;
  };
  return (
    <>
      <Hero
        icon={SECURITY_ICONS[security()]()}
        title={SECURITY_TITLES[security()]}
        site={props.card.site}
        session={props.card.session}
      />
      {/* A secure connection says so in the title and the figures; the others explain. */}
      <Show when={security() !== "secure"}>
        <p class="card-summary">{l().connection.summary}</p>
      </Show>
      <Show when={l().fromProgram}>
        <p class="card-summary card-from-program">Opened by another program: you did not open this tab from the browser.</p>
      </Show>
      <Show when={props.card.escape}>
        <div class="card-escape">
          <p>
            <Show when={ui.safeMode}>Safe mode: no plugin draws any part of the interface now. </Show>
            {ui.replacements ? "Plugins may draw the parts of the interface you accepted for them." : "Plugins draw no part of the interface."}
          </p>
          <button class="button" onClick={() => send({ cmd: "set_replacements", enabled: !ui.replacements })}>
            {ui.replacements ? "Turn off" : "Turn back on"}
          </button>
        </div>
        <div class="card-escape">
          <p>The page's dialogs are no longer shown. Closing the tab here does not ask the page.</p>
          <button class="button" onClick={() => send({ cmd: "close_tab_unprompted" })}>
            Close this tab
          </button>
        </div>
      </Show>
      <div class="card-stats">
        <StatText value={l().connection.protocol ?? l().connection.scheme.toUpperCase()} label={l().connection.protocol ? "encrypted" : "unencrypted"} />
        <Show when={cert()}>
          {(c) => (
            <Show when={daysLeft() !== null} fallback={<StatText value={c().validity} label="" />}>
              <Stat value={daysLeft() ?? 0} label="days left" tone={(daysLeft() ?? 0) < 14 ? "warn" : undefined} />
            </Show>
          )}
        </Show>
      </div>
      <Show when={problemCount() > 0}>
        <Fold id="lock.problems" title="Problems" folded={false} summary={problemCount()}>
          <div class="card-problems">
            <For each={l().connection.problems}>
              {(p) => (
                <p class="card-problem" classList={{ minor: p.minor }}>
                  {p.text}
                </p>
              )}
            </For>
            <Show when={l().connection.mixedContent}>{(m) => <p class="card-problem minor">{m()}</p>}</Show>
            <Show when={l().connection.obsoleteProtocol}>
              <p class="card-problem">The protocol is obsolete and no longer considered secure.</p>
            </Show>
          </div>
        </Fold>
      </Show>
      <Show when={l().plugins.length > 0}>
        <Fold
          id="lock.plugins"
          title="Plugins on this page"
          folded={false}
          summary={String(l().plugins.filter((p) => !p.paused).length)}
        >
          <ul class="card-plugins">
            <For each={l().plugins}>
              {(p) => (
                <li class="card-plugin" classList={{ paused: p.paused }} data-plugin={p.plugin}>
                  <span class="card-plugin-text">
                    <span class="card-plugin-name">{p.name}</span>
                    <span class="card-quiet">{pluginDoes(p)}</span>
                  </span>
                  <Show when={l().pausable}>
                    <button
                      class="button"
                      aria-label={p.paused ? `Let ${p.name} change pages of ${props.card.site} again` : `Pause ${p.name} on ${props.card.site}`}
                      onClick={() => send({ cmd: "plugin_pause", plugin: p.plugin, site: props.card.site, paused: !p.paused })}
                    >
                      {p.paused ? "Resume" : "Pause on this site"}
                    </button>
                  </Show>
                </li>
              )}
            </For>
          </ul>
          <Show
            when={l().pausable}
            fallback={<p class="card-quiet card-more">These plugins may see private tabs. Pausing one is not offered here: the site would be kept in your settings.</p>}
          >
            <p class="card-quiet card-more">A pause or resume takes effect when the page loads again.</p>
          </Show>
        </Fold>
      </Show>
      <Show when={cert()}>
        {(c) => (
          <Fold id="lock.certificate" title="Certificate" folded={true} summary={c().issuer}>
            <dl class="card-facts">
              <dt>Issued to</dt>
              <dd>{c().subject}</dd>
              <dt>Issued by</dt>
              <dd>{c().issuer}</dd>
              <dt>Validity</dt>
              <dd>
                <span classList={{ "card-bad": c().expiredOrNotYet }}>{c().validity}</span>
                <span class="card-quiet">From {c().validFrom ?? "an unreadable date"}</span>
                <span class="card-quiet">Until {c().validUntil ?? "an unreadable date"}</span>
              </dd>
              <dt>Names</dt>
              <dd>
                <Show when={c().namesError === null} fallback={<span class="card-quiet">Could not be read: {c().namesError}</span>}>
                  <Show when={c().namesTotal > 0} fallback={<span class="card-quiet">None listed</span>}>
                    <For each={allNames() ? c().names : c().names.slice(0, NAMES_SHOWN)}>{(n) => <span class="card-mono">{n}</span>}</For>
                    <Show when={!allNames() && c().names.length > NAMES_SHOWN}>
                      <button class="card-link" onClick={() => setAllNames(true)}>
                        Show all {c().namesTotal}
                      </button>
                    </Show>
                    <Show when={allNames() && c().namesTotal > c().names.length}>
                      <span class="card-quiet">and {c().namesTotal - c().names.length} more</span>
                    </Show>
                  </Show>
                </Show>
              </dd>
              <dt>SHA-256</dt>
              <dd class="card-mono card-hash">
                <For each={c().sha256.split(":")}>
                  {(pair, i) => (
                    <>
                      {i() > 0 ? ":" : ""}
                      <wbr />
                      {pair}
                    </>
                  )}
                </For>
              </dd>
            </dl>
            {/* The chain the server sent, the site's certificate first. */}
            <ol class="card-chain">
              <For each={c().chainCerts}>
                {(entry, i) => (
                  <li class="card-chain-item">
                    <span class="card-chain-dot" aria-hidden="true" />
                    <span class="card-chain-text">
                      <span class="card-chain-name">{entry.subject}</span>
                      <span class="card-quiet">{i() === 0 ? "This site" : `Issued by ${entry.issuer}`}</span>
                    </span>
                    <button class="card-icon-button" title="Copy as PEM" aria-label={`Copy ${entry.subject} as PEM`} onClick={() => send({ cmd: "copy_certificate", card: props.card.token, index: i() })}>
                      <CopyIcon />
                    </button>
                  </li>
                )}
              </For>
            </ol>
          </Fold>
        )}
      </Show>
      <Show when={l().cookies.state !== "none"}>
        {/* While read, and when there is none, one row: the card keeps its height until
            there is a list to show. */}
        <Fold
          id="lock.cookies"
          title="Cookies"
          folded={false}
          empty={l().cookies.state === "loading" || cookies()?.cookies.length === 0}
          summary={cookies() ? <Count value={cookies()?.total ?? 0} /> : l().cookies.state === "loading" ? "Reading…" : undefined}
        >
          <Switch>
            <Match when={l().cookies.state === "loading"}>
              <p class="card-quiet">Reading…</p>
            </Match>
            <Match when={failed(l().cookies)}>{(why) => <p class="card-problem">{why()}</p>}</Match>
            <Match when={cookies()}>
              {(list) => (
                <Show when={list().cookies.length > 0} fallback={<p class="card-quiet">This site has no cookies in this session.</p>}>
                  <ul class="card-cookies">
                    <For each={list().cookies}>
                      {(cookie, i) => (
                        <li class="cookie">
                          <span class="cookie-text">
                            <span class="card-mono cookie-name">{cookie.name}</span>
                            <span class="cookie-meta">
                              <span>{cookie.domain + cookie.path}</span>
                              <span>{cookie.expires === null ? "session" : `until ${cookie.expires.slice(0, 10)}`}</span>
                            </span>
                            <span class="cookie-flags">
                              <Show when={cookie.secure}>
                                <span class="cm-tag">Secure</span>
                              </Show>
                              <Show when={cookie.httpOnly}>
                                <span class="cm-tag">HttpOnly</span>
                              </Show>
                              <Show when={cookie.sameSite !== "Unspecified"}>
                                <span class="cm-tag">SameSite={cookie.sameSite}</span>
                              </Show>
                            </span>
                          </span>
                          <button
                            class="card-icon-button"
                            title="Delete this cookie"
                            aria-label={`Delete the cookie ${cookie.name}`}
                            onClick={() => send({ cmd: "delete_cookie", card: props.card.token, index: i() })}
                          >
                            <CloseIcon size={11} />
                          </button>
                        </li>
                      )}
                    </For>
                  </ul>
                  <Show when={list().total > list().cookies.length}>
                    <p class="card-quiet card-more">and {list().total - list().cookies.length} more</p>
                  </Show>
                </Show>
              )}
            </Match>
          </Switch>
        </Fold>
      </Show>
      <Show when={l().storage.state !== "none"}>
        <Fold
          id="lock.storage"
          title="Storage"
          folded={false}
          empty={l().storage.state === "loading" || storage()?.parts.length === 0}
          summary={storage() ? (storage()?.bytes ? formatBytes(storage()?.bytes ?? 0) : "Empty") : l().storage.state === "loading" ? "Reading…" : undefined}
        >
          <Switch>
            <Match when={l().storage.state === "loading"}>
              <p class="card-quiet">Reading…</p>
            </Match>
            <Match when={failed(l().storage)}>{(why) => <p class="card-problem">{why()}</p>}</Match>
            <Match when={storage()}>
              {(use) => (
                <Show when={use().parts.length > 0} fallback={<p class="card-quiet">Nothing stored by this site.</p>}>
                  <ul class="cm-list">
                    <For each={use().parts}>
                      {(part, i) => (
                        <li class="cm-item storage-part" data-storage={part.storageType}>
                          <div class="cm-meter tone-accent">
                            <div class="cm-meter-head">
                              <span class="cm-meter-label">{part.what}</span>
                              <span class="cm-meter-value">{formatBytes(part.bytes)}</span>
                            </div>
                            <div class="cm-meter-track">
                              <span
                                class="cm-meter-fill"
                                ref={(el) => {
                                  el.style.setProperty("--fill", String(use().bytes > 0 ? part.bytes / use().bytes : 0));
                                  el.style.setProperty("--i", String(i()));
                                }}
                              />
                            </div>
                          </div>
                          <button
                            class="card-icon-button"
                            title={`Clear ${part.what}`}
                            aria-label={`Clear the site's ${part.what}`}
                            onClick={() => send({ cmd: "clear_site_storage", card: props.card.token, storage: part.storageType })}
                          >
                            <TrashIcon />
                          </button>
                        </li>
                      )}
                    </For>
                  </ul>
                </Show>
              )}
            </Match>
          </Switch>
        </Fold>
      </Show>
      <Show when={l().cookies.state !== "none"}>
        <Fold id="lock.permissions" title="Permissions" folded={true} summary={l().permissions.length > 0 ? String(l().permissions.length) : "None asked"}>
          <Show when={l().permissions.length > 0} fallback={<p class="card-quiet">No requests from this site while the browser runs, and nothing remembered.</p>}>
            <dl class="card-facts permissions">
              <For each={l().permissions}>
                {(p) => (
                  <>
                    <dt>{p.what.charAt(0).toUpperCase() + p.what.slice(1)}</dt>
                    <Show
                      when={p.remembered}
                      fallback={
                        <dd classList={{ "card-good": p.allowed }} title={p.reason ?? undefined}>
                          {p.allowed ? "Allowed" : p.reason ? "Not available" : p.automatic ? "Denied without asking" : "Blocked"}
                        </dd>
                      }
                    >
                      {(permission) => (
                        <dd class="remembered" classList={{ "card-good": p.allowed }}>
                          {p.allowed ? "Always allowed" : "Always blocked"}
                          <button
                            class="card-icon-button"
                            title="Forget this answer; the site is asked again"
                            aria-label={`Forget the answer to "${p.what}"`}
                            onClick={() => send({ cmd: "forget_permission", card: props.card.token, permission: permission() })}
                          >
                            <CloseIcon size={11} />
                          </button>
                        </dd>
                      )}
                    </Show>
                  </>
                )}
              </For>
            </dl>
          </Show>
        </Fold>
      </Show>
      <Show when={sessionNote(props.card.session)}>{(note) => <p class="card-note">{note()}</p>}</Show>
      <Show when={l().canClear}>
        <footer class="card-foot">
          <Show
            when={confirming()}
            fallback={
              <>
                <Show when={l().cleared}>
                  <span class="card-done">Site data cleared</span>
                </Show>
                <Show when={l().clearError}>{(e) => <span class="card-problem card-done">{e()}</span>}</Show>
                {/* Private tabs' sites are not listed in the settings: this card is their place. */}
                <Show when={props.card.session.kind !== "private"}>
                  <button class="button" onClick={() => send({ cmd: "sites", action: { do: "from_card", card: props.card.token } })}>
                    Site settings
                  </button>
                </Show>
                <button class="button" onClick={() => setConfirming(true)}>
                  Clear site data…
                </button>
              </>
            }
          >
            <p class="card-confirm">Delete the cookies and stored data of {props.card.site} in this session? You may be signed out.</p>
            <div class="card-actions">
              <button class="button" onClick={() => setConfirming(false)}>
                Cancel
              </button>
              <button
                class="button danger"
                onClick={() => {
                  setConfirming(false);
                  send({ cmd: "clear_site_data", card: props.card.token });
                }}
              >
                Clear
              </button>
            </div>
          </Show>
        </footer>
      </Show>
    </>
  );
}
