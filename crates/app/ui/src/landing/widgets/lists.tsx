// The widgets that list what the browser knows: favourites (bookmarks, then the
// workspace's pinned tabs), recent and recently closed tabs, workspaces, and the
// session's counts. Links are ordinary navigations of the tab; the rest asks the
// browser through `act`.

import { For, Show, type JSX } from "solid-js";
import { BookIcon, BriefcaseIcon, CodeIcon, HeartIcon, HomeIcon, MoonIcon, RestoreIcon, ShieldIcon, StarIcon } from "../../components/icons";
import type { LandingSite } from "../../bindings/LandingSite";
import { act } from "../api";
import { editing, page, say, show } from "../store";

/** The site's host, for a site without a title. */
export const hostOf = (url: string) => {
  try {
    return new URL(url).host;
  } catch {
    return url;
  }
};

/** A site's favicon, or its host's first letter. */
function SiteIcon(props: { url: string; favicon: string | null }) {
  return (
    <span class="site-icon" aria-hidden="true">
      <Show when={props.favicon} fallback={hostOf(props.url).replace(/^www\./, "").charAt(0).toUpperCase()}>
        {(src) => <img alt="" src={src()} />}
      </Show>
    </span>
  );
}

/**
 * Arrow keys move the focus between the links or buttons of a list, as in a toolbar:
 * Tab still reaches every item; the arrows are a quicker way along the list.
 */
export function arrows(e: KeyboardEvent & { currentTarget: HTMLElement }) {
  const keys = ["ArrowRight", "ArrowDown", "ArrowLeft", "ArrowUp", "Home", "End"];
  if (!keys.includes(e.key)) return;
  const items = [...e.currentTarget.querySelectorAll<HTMLElement>("a, button")];
  const at = items.indexOf(document.activeElement as HTMLElement);
  if (at < 0) return;
  e.preventDefault();
  const next =
    e.key === "Home" ? 0 : e.key === "End" ? items.length - 1 : e.key === "ArrowRight" || e.key === "ArrowDown" ? (at + 1) % items.length : (at - 1 + items.length) % items.length;
  items[next]?.focus();
}

function Tiles(props: { sites: LandingSite[]; label: string }) {
  return (
    <nav class="tiles" aria-label={props.label} onKeyDown={arrows}>
      <For each={props.sites}>
        {(site) => (
          <a class="tile" href={site.url} title={site.title || hostOf(site.url)} tabindex={editing() ? -1 : 0}>
            <SiteIcon url={site.url} favicon={site.favicon} />
            <span class="tile-name">{site.title || hostOf(site.url)}</span>
          </a>
        )}
      </For>
    </nav>
  );
}

/**
 * Bookmarks, then the pinned tabs under their heading. With both, a wide widget shows
 * them side by side, so that a few of each fit the widget's usual height.
 */
export function Favourites() {
  const s = () => page.state!;
  const both = () => s().favourites.length > 0 && s().pinned.length > 0;
  return (
    <div class="list-widget favourites" classList={{ both: both() }}>
      <Show when={s().favourites.length + s().pinned.length > 0} fallback={<p class="empty">Bookmarks and pinned tabs show here.</p>}>
        <Show when={s().favourites.length > 0}>
          <div class="favourites-group">
            <Show when={both()}>
              <h3 class="widget-heading">Bookmarks</h3>
            </Show>
            <Tiles sites={s().favourites} label="Bookmarks" />
          </div>
        </Show>
        <Show when={s().pinned.length > 0}>
          <div class="favourites-group">
            <h3 class="widget-heading">Pinned tabs</h3>
            <Tiles sites={s().pinned} label="Pinned tabs" />
          </div>
        </Show>
      </Show>
    </div>
  );
}

/** Asks the browser for `action`, showing its answer or its refusal. */
const ask = (action: Parameters<typeof act>[0]) =>
  act(action)
    .then(show)
    .catch((e: Error) => say(e.message, true));

export function Recent() {
  const s = () => page.state!;
  return (
    <div class="list-widget recent">
      <h3 class="widget-heading">Recent tabs</h3>
      <Show when={s().recent.length > 0} fallback={<p class="empty">No other tabs in this workspace.</p>}>
        <ul class="rows" onKeyDown={arrows}>
          <For each={s().recent}>
            {(tab) => (
              <li>
                <button class="row" classList={{ asleep: tab.asleep }} tabindex={editing() ? -1 : 0} onClick={() => ask({ do: "show_tab", id: tab.id })}>
                  <SiteIcon url={tab.url} favicon={tab.favicon} />
                  <span class="row-title">{tab.title || hostOf(tab.url)}</span>
                  <span class="row-host">{hostOf(tab.url)}</span>
                </button>
              </li>
            )}
          </For>
        </ul>
      </Show>
      <Show when={s().closed.length > 0}>
        <h3 class="widget-heading">Recently closed</h3>
        <ul class="rows" onKeyDown={arrows}>
          <For each={s().closed}>
            {(tab) => (
              <li>
                <button class="row" tabindex={editing() ? -1 : 0} onClick={() => ask({ do: "reopen", index: tab.index })}>
                  <span class="site-icon" aria-hidden="true">
                    <RestoreIcon />
                  </span>
                  <span class="row-title">{hostOf(tab.url)}</span>
                </button>
              </li>
            )}
          </For>
        </ul>
      </Show>
    </div>
  );
}

const SPACE_ICONS: Record<string, () => JSX.Element> = {
  home: HomeIcon,
  briefcase: BriefcaseIcon,
  book: BookIcon,
  code: CodeIcon,
  star: StarIcon,
  heart: HeartIcon,
};

export function Workspaces() {
  const s = () => page.state!;
  return (
    <div class="list-widget workspaces">
      <ul class="rows" onKeyDown={arrows}>
        <For each={s().workspaces}>
          {(space) => (
            <li>
              <button
                class="row space"
                data-color={space.color}
                aria-current={space.current ? "true" : undefined}
                tabindex={editing() ? -1 : 0}
                onClick={() => !space.current && ask({ do: "show_workspace", id: space.id })}
              >
                <span class="space-icon" aria-hidden="true">
                  {(SPACE_ICONS[space.icon] ?? HomeIcon)()}
                </span>
                <span class="row-title">{space.name}</span>
                <span class="row-host">
                  {space.tabs} {space.tabs === 1 ? "tab" : "tabs"}
                </span>
              </button>
            </li>
          )}
        </For>
      </ul>
    </div>
  );
}

export function Stats() {
  const s = () => page.state!.stats;
  return (
    <p class="stats">
      <span class="stat">
        <ShieldIcon />
        <strong>{s().blocked}</strong> {s().blocked === 1 ? "ad or tracker" : "ads and trackers"} blocked
      </span>
      <span class="stat">
        <MoonIcon />
        <strong>{s().asleep}</strong> of {s().tabs} {s().tabs === 1 ? "tab" : "tabs"} asleep
      </span>
    </p>
  );
}
