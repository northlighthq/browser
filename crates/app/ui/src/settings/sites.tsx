// Sites: what each site keeps in a session (cookies, storage, remembered permissions),
// per request context, and the permissions blocked for every site. The browser reads
// and deletes everything (`shell::sites`); this page draws what it was sent and names
// sites, cookies and origins by what the browser listed. No cookie value is ever sent.

import { createMemo, createSignal, For, onCleanup, onMount, Show, type JSX } from "solid-js";
import { createStore, reconcile } from "solid-js/store";
import type { ListedContext } from "../bindings/ListedContext";
import type { OriginDetail } from "../bindings/OriginDetail";
import type { Permission } from "../bindings/Permission";
import type { PermissionRow } from "../bindings/PermissionRow";
import type { PermissionState } from "../bindings/PermissionState";
import type { SiteContext } from "../bindings/SiteContext";
import type { SitesAction } from "../bindings/SitesAction";
import type { StorageType } from "../bindings/StorageType";
import type { UiDetail } from "../bindings/UiDetail";
import type { UiSite } from "../bindings/UiSite";
import type { UiSites } from "../bindings/UiSites";
import { formatBytes } from "../app/address";
import { ask } from "../app/bridge";
import { ui } from "../app/store";
import {
  BackIcon,
  BellIcon,
  CameraIcon,
  ChevronRightIcon,
  ClipboardIcon,
  CloseIcon,
  CursorIcon,
  DownloadIcon,
  GlobeIcon,
  LockIcon,
  MapPinIcon,
  MicrophoneIcon,
  MonitorIcon,
  ReloadIcon,
  RestoreIcon,
  SearchIcon,
  SpeakerIcon,
  UserIcon,
  WindowIcon,
} from "../components/icons";
import { ago } from "./blocking";
import { ConfirmButton } from "./items";
import { registerCategory, type SettingItem } from "./registry";

// Kept in a store and reconciled by site, so rows that did not change keep their
// elements (and the keyboard focus) when a new state comes.
const [store, setStore] = createStore<{ sites: UiSites | null }>({ sites: null });
const state = () => store.sites;
/** A command the browser refused; its reason also comes with the next state. */
const [failed, setFailed] = createSignal<string | null>(null);

declare global {
  // The latest Sites state, read by the end-to-end tests through DevTools. The UI page
  // is never reachable from web content.
  var sitesState: UiSites | undefined;
}

export function onSites(message: UiSites) {
  globalThis.sitesState = message;
  setStore("sites", reconcile(message, { key: "site" }));
}

function run(action: SitesAction): Promise<void> {
  setFailed(null);
  return ask({ cmd: "sites", action }).catch((e: Error) => {
    setFailed(e.message);
  });
}

type Sort = "name" | "size" | "used";
const [query, setQuery] = createSignal("");
const [sort, setSort] = createSignal<Sort>("name");

const SORTS: { value: Sort; label: string }[] = [
  { value: "name", label: "Name" },
  { value: "size", label: "Size" },
  { value: "used", label: "Last used" },
];

/** How the list names each storage type, shortest first. */
const KIND_NAMES: Record<StorageType, string> = {
  local_storage: "local storage",
  indexeddb: "IndexedDB",
  cache_storage: "cache",
  service_workers: "service workers",
  file_systems: "files",
  websql: "Web SQL",
  shared_storage: "shared storage",
  storage_buckets: "storage buckets",
  interest_groups: "interest groups",
};

const PERMISSION_ICONS: Record<Permission, () => JSX.Element> = {
  camera: () => <CameraIcon />,
  microphone: () => <MicrophoneIcon />,
  location: () => <MapPinIcon />,
  notifications: () => <BellIcon />,
  clipboard: () => <ClipboardIcon />,
  multiple_downloads: () => <DownloadIcon />,
  pointer_lock: () => <CursorIcon />,
  screen: () => <MonitorIcon />,
  system_audio: () => <SpeakerIcon />,
  popups: () => <WindowIcon />,
};

/**
 * The permissions that can be blocked for every site, in the order the browser keeps
 * them (`site_data::DEFAULTABLE`): pop-ups are blocked already, and location is never
 * available.
 */
const DEFAULTABLE: { permission: Permission; label: string; note: string }[] = [
  { permission: "camera", label: "Camera", note: "Video calls and photo sites" },
  { permission: "microphone", label: "Microphone", note: "Calls and voice input" },
  { permission: "screen", label: "Screen sharing", note: "Asked every time a site wants to capture the screen" },
  { permission: "system_audio", label: "System audio", note: "Shared together with the screen" },
  { permission: "notifications", label: "Notifications", note: "Messages a site shows outside its tab" },
  { permission: "clipboard", label: "Clipboard", note: "Reading what you copied" },
  { permission: "multiple_downloads", label: "Automatic downloads", note: "Several files at once without a click each" },
  { permission: "pointer_lock", label: "Pointer lock", note: "Games and remote desktops hiding the pointer" },
];

const sameContext = (a: SiteContext | null | undefined, b: SiteContext | null | undefined) =>
  !!a && !!b && a.kind === b.kind && (a.kind === "default" || (b.kind === "container" && a.id === b.id));

const contextKey = (c: SiteContext) => (c.kind === "default" ? "default" : `container-${c.id}`);

/** "3 cookies", "1 cookie". */
const count = (n: number, one: string, many = `${one}s`) => `${n} ${n === 1 ? one : many}`;

/** The first letter of a site, for a site without a favicon. */
const monogram = (site: string) => (site.match(/[a-z0-9]/i)?.[0] ?? "?").toUpperCase();

function SiteIconOf(props: { site: string; favicon: string | null; large?: boolean }) {
  return (
    <span class="site-badge" classList={{ large: props.large }} aria-hidden="true">
      <Show when={props.favicon} fallback={<span class="site-monogram">{monogram(props.site)}</span>}>
        {(src) => <img class="favicon" alt="" src={src()} />}
      </Show>
    </span>
  );
}

/** One request context to choose: the profile and each container. */
function ContextChip(props: { context: ListedContext }) {
  const c = () => props.context;
  const chosen = () => sameContext(state()?.context, c().context);
  const sealed = () => c().state === "sealed";
  return (
    <button
      type="button"
      class="sites-context"
      classList={{ selected: chosen(), sealed: sealed() }}
      data-color={c().color ?? undefined}
      data-context={contextKey(c().context)}
      role="radio"
      aria-checked={chosen()}
      title={
        sealed()
          ? "Protected: unlock it to see its sites"
          : c().state === "closed"
            ? "Not open now; choosing it opens its storage to read it"
            : undefined
      }
      onClick={() => !chosen() && run({ do: "list", context: c().context })}
    >
      <Show when={c().context.kind === "container"} fallback={<UserIcon />}>
        <Show when={sealed()} fallback={<span class="sites-context-dot" />}>
          <LockIcon />
        </Show>
      </Show>
      <span>{c().name}</span>
    </button>
  );
}

/** The sites of the listing, filtered by the search and sorted. */
const shown = createMemo(() => {
  const words = query().trim().toLowerCase().split(/\s+/).filter(Boolean);
  const sites = (state()?.listed?.sites ?? []).filter((s) => words.every((w) => s.site.includes(w)));
  const by = sort();
  return [...sites].sort((a, b) => {
    if (by === "size" && a.bytes !== b.bytes) return b.bytes - a.bytes;
    if (by === "used" && a.lastUsed !== b.lastUsed) return (b.lastUsed ?? 0) - (a.lastUsed ?? 0);
    return a.site.localeCompare(b.site);
  });
});

/** What a site keeps, in a line: "2 cookies · 1.2 MB in IndexedDB · 1 permission". */
function siteLine(s: UiSite): string {
  const parts: string[] = [];
  if (s.cookies) parts.push(count(s.cookies, "cookie"));
  if (s.bytes > 0) parts.push(`${formatBytes(s.bytes)}${s.kinds.length ? ` in ${s.kinds.map((k) => KIND_NAMES[k]).join(", ")}` : ""}`);
  if (s.permissions) parts.push(count(s.permissions, "permission"));
  return parts.join(" · ") || "Remembered data";
}

function SiteRow(props: { site: UiSite; index: number }) {
  const s = () => props.site;
  return (
    <button
      type="button"
      class="site-row"
      data-site={s().site}
      ref={(el) => el.style.setProperty("--i", String(Math.min(props.index, 12)))}
      onClick={() => run({ do: "show", site: s().site })}
    >
      <SiteIconOf site={s().site} favicon={s().favicon} />
      <span class="setting-text">
        <span class="setting-label site-name">{s().site}</span>
        <span class="setting-note">{siteLine(s())}</span>
      </span>
      <Show when={s().openTabs > 0}>
        <span class="cm-tag site-open">Open</span>
      </Show>
      <Show when={s().lastUsed}>{(used) => <span class="site-used">{ago(used())}</span>}</Show>
      <span class="site-chevron">
        <ChevronRightIcon />
      </span>
    </button>
  );
}

/** The listing of the chosen context. */
function SiteList() {
  const listed = () => state()?.listed;
  const name = () => state()?.contexts.find((c) => sameContext(c.context, state()?.context))?.name ?? "this profile";
  const sealed = () => state()?.contexts.find((c) => sameContext(c.context, state()?.context))?.state === "sealed";
  const total = () => (listed()?.sites ?? []).reduce((n, s) => n + s.bytes, 0);
  return (
    <>
      <div class="sites-tools">
        <label class="settings-search sites-search">
          <SearchIcon />
          <input
            placeholder="Search sites"
            aria-label="Search sites"
            value={query()}
            onInput={(e) => setQuery(e.currentTarget.value)}
            onKeyDown={(e) => {
              if (e.key === "Escape" && query()) {
                e.stopPropagation();
                setQuery("");
              }
            }}
          />
        </label>
        <div class="segmented" role="radiogroup" aria-label="Sort sites by">
          <For each={SORTS}>
            {(o) => (
              <button
                type="button"
                class="segment"
                classList={{ selected: sort() === o.value }}
                role="radio"
                aria-checked={sort() === o.value}
                onClick={() => setSort(o.value)}
              >
                {o.label}
              </button>
            )}
          </For>
        </div>
      </div>
      <Show when={!sealed()} fallback={<p class="sites-empty">This container is protected. Unlock it to see what its sites keep.</p>}>
        <Show when={listed()} fallback={<p class="sites-empty">{state()?.opening ? "Opening the container…" : "Reading…"}</p>}>
          {(l) => (
            <>
              <p class="sites-summary" aria-live="polite">
                {count(l().sites.length, "site")}
                <Show when={total() > 0}> · {formatBytes(total())}</Show>
                <Show when={state()?.busy}>
                  <span class="sites-busy"> · Reading…</span>
                </Show>
              </p>
              <Show when={l().unmeasured}>{(why) => <p class="setting-note sites-caveat">{why()}</p>}</Show>
              <Show when={l().leftOut > 0}>
                <p class="setting-note sites-caveat">{count(l().leftOut, "address", "addresses")} could not be measured.</p>
              </Show>
              <Show when={l().cookiesLeftOut > 0}>
                <p class="setting-note sites-caveat">{count(l().cookiesLeftOut, "cookie")} over the limit were not read.</p>
              </Show>
              <Show when={l().diskError}>{(why) => <p class="setting-error">{why()}</p>}</Show>
              <div class="sites-list" role="list" aria-label={`Sites of ${name()}`}>
                <For
                  each={shown()}
                  fallback={
                    <p class="sites-empty">{query().trim() ? `No site matches “${query().trim()}”` : "No site keeps anything here."}</p>
                  }
                >
                  {(s, i) => (
                    <div role="listitem">
                      <SiteRow site={s} index={i()} />
                    </div>
                  )}
                </For>
              </div>
              <Show when={l().sites.length > 0}>
                <div class="sites-actions">
                  <ConfirmButton
                    label="Delete all site data"
                    question={`Delete the cookies and stored data of every site in ${name()}? You will be signed out of them. Remembered permissions are kept.`}
                    disabled={!!state()?.busy}
                    onConfirm={() => void run({ do: "clear_all" })}
                  />
                </div>
              </Show>
            </>
          )}
        </Show>
      </Show>
    </>
  );
}

/** The three answers, or why none can be chosen. */
function PermissionChoice(props: { origin: string; row: PermissionRow }) {
  const r = () => props.row;
  const choose = (wanted: PermissionState) => wanted !== r().state && run({ do: "set_permission", origin: props.origin, permission: r().permission, state: wanted });
  const askLabel = () => (r().blockedByDefault ? "Block (default)" : "Ask");
  return (
    <div class="site-permission" data-permission={r().permission} data-state={r().state}>
      <span class="site-permission-icon" aria-hidden="true">
        {PERMISSION_ICONS[r().permission]()}
      </span>
      <span class="setting-text">
        <span class="setting-label">{r().name}</span>
        <Show when={r().fixed ?? (r().blockedByDefault && r().state === "ask" ? "Blocked for every site in Default permissions" : null)}>
          {(note) => <span class="setting-note">{note()}</span>}
        </Show>
      </span>
      <Show when={!r().fixed}>
        <Show when={r().state !== "ask"}>
          <button
            type="button"
            class="card-icon-button"
            title="Reset: the site is asked again"
            aria-label={`Reset ${r().name} for ${props.origin}`}
            onClick={() => choose("ask")}
          >
            <RestoreIcon />
          </button>
        </Show>
        <div class="segmented" role="radiogroup" aria-label={`${r().name} for ${props.origin}`}>
          <For each={["ask", "allow", "block"] as PermissionState[]}>
            {(value) => (
              <button
                type="button"
                class="segment"
                classList={{ selected: r().state === value }}
                data-value={value}
                role="radio"
                aria-checked={r().state === value}
                onClick={() => choose(value)}
              >
                {value === "ask" ? askLabel() : value === "allow" ? "Allow" : "Block"}
              </button>
            )}
          </For>
        </div>
      </Show>
    </div>
  );
}

function OriginSection(props: { origin: OriginDetail }) {
  const o = () => props.origin;
  const [all, setAll] = createSignal(false);
  /** Remembered answers first; the rest folds away until asked for. */
  const rows = () => (all() ? o().permissions : o().permissions.filter((r) => r.state !== "ask"));
  const hidden = () => o().permissions.length - o().permissions.filter((r) => r.state !== "ask").length;
  return (
    <section class="site-origin" data-origin={o().origin}>
      <h3 class="site-origin-name card-mono">{o().origin}</h3>
      <Show when={o().storage}>
        {(use) => (
          <Show when={use().parts.length > 0}>
            <ul class="cm-list site-storage">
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
                  </li>
                )}
              </For>
            </ul>
          </Show>
        )}
      </Show>
      <div class="site-permissions">
        <For each={rows()}>{(row) => <PermissionChoice origin={o().origin} row={row} />}</For>
        <Show when={hidden() > 0}>
          <button type="button" class="site-more" aria-expanded={all()} onClick={() => setAll(!all())}>
            {all() ? "Show only remembered permissions" : rows().length ? `All permissions (${hidden()} more)` : "Permissions"}
          </button>
        </Show>
      </div>
    </section>
  );
}

/** One site: its open tabs, cookies, storage and permissions per origin, and deletion. */
function SiteDetailView(props: { detail: UiDetail }) {
  const d = () => props.detail;
  const back = () => run({ do: "show", site: null });
  let top!: HTMLButtonElement;
  onMount(() => top.focus({ preventScroll: true }));
  const bytes = () => d().origins.reduce((n, o) => n + (o.storage?.bytes ?? 0), 0);
  return (
    <div
      class="site-detail"
      onKeyDown={(e) => {
        if (e.key === "Backspace" && !(e.target instanceof HTMLInputElement)) {
          e.preventDefault();
          void back();
        }
      }}
    >
      <header class="site-head">
        <button type="button" class="icon" ref={top} title="All sites (Backspace)" aria-label="Back to all sites" onClick={() => void back()}>
          <BackIcon />
        </button>
        <SiteIconOf site={d().site} favicon={d().favicon} large />
        <span class="setting-text">
          <span class="site-title">{d().site}</span>
          <span class="setting-note">
            {[d().cookies.total ? count(d().cookies.total, "cookie") : null, bytes() > 0 ? formatBytes(bytes()) : null].filter(Boolean).join(" · ") || "No cookies or storage"}
          </span>
        </span>
      </header>
      <Show when={d().openTabs > 0}>
        <div class="site-open-banner" role="status">
          <span class="setting-text">
            <span class="setting-label">Open in {count(d().openTabs, "tab")}</span>
            <span class="setting-note">A page that is open keeps what it read until it loads again.</span>
          </span>
          <button type="button" class="button" onClick={() => void run({ do: "reload", site: d().site })}>
            <ReloadIcon /> Reload
          </button>
        </div>
      </Show>
      <section class="site-part">
        <h2>Cookies</h2>
        <Show when={d().cookies.cookies.length > 0} fallback={<p class="sites-empty">No cookies.</p>}>
          <ul class="card-cookies site-cookies">
            <For each={d().cookies.cookies}>
              {(cookie, i) => (
                <li class="cookie" data-cookie={cookie.name}>
                  <span class="cookie-text">
                    <span class="card-mono cookie-name">{cookie.name}</span>
                    <span class="cookie-meta">
                      <span>{cookie.domain + cookie.path}</span>
                      <span>{cookie.expires === null ? "until the browser closes" : `until ${cookie.expires.slice(0, 10)}`}</span>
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
                    type="button"
                    class="card-icon-button"
                    title="Delete this cookie"
                    aria-label={`Delete the cookie ${cookie.name}`}
                    disabled={!!state()?.busy}
                    onClick={() => void run({ do: "delete_cookie", index: i() })}
                  >
                    <CloseIcon size={11} />
                  </button>
                </li>
              )}
            </For>
          </ul>
          <Show when={d().cookies.total > d().cookies.cookies.length}>
            <p class="setting-note">and {d().cookies.total - d().cookies.cookies.length} more</p>
          </Show>
        </Show>
      </section>
      <section class="site-part">
        <h2>Storage and permissions</h2>
        <Show when={!d().measured}>
          <p class="setting-note sites-caveat">{state()?.listed?.unmeasured ?? "Storage was not measured."}</p>
        </Show>
        <For each={d().origins} fallback={<p class="sites-empty">No address of this site keeps storage or permissions.</p>}>
          {(o) => <OriginSection origin={o} />}
        </For>
      </section>
      <div class="sites-actions">
        <ConfirmButton
          label="Delete site data"
          question={`Delete the cookies and stored data of ${d().site}? You may be signed out. Its permissions are kept.`}
          disabled={!!state()?.busy}
          onConfirm={() => void run({ do: "clear_site", site: d().site, permissions: false })}
        />
        <ConfirmButton
          label="Delete everything"
          question={`Delete the cookies, stored data and remembered permissions of ${d().site}? It will ask again for what it needs.`}
          disabled={!!state()?.busy}
          onConfirm={() => void run({ do: "clear_site", site: d().site, permissions: true })}
        />
      </div>
    </div>
  );
}

/** How many managers are mounted (one, or two for a moment while the page is redrawn). */
let managers = 0;

/** The whole manager: contexts, then the list or one site. */
function SitesManager() {
  // Opening the page keeps what the browser already shows (a site from the lock card, a
  // container chosen before the page was drawn again) or lists the profile.
  onMount(() => {
    managers += 1;
    void run({ do: "list", context: null });
  });
  // The settings draw a page again whenever a category's sections change (a container
  // renamed), which unmounts this one and mounts another in the same pass: the listing
  // is dropped only when no page shows it a moment later.
  onCleanup(() => {
    managers -= 1;
    setTimeout(() => {
      if (managers > 0) return;
      void run({ do: "close" });
      setStore("sites", null);
      globalThis.sitesState = undefined;
      setQuery("");
    }, 0);
  });
  const message = () => state()?.error ?? failed();
  return (
    <div class="setting column sites-manager">
      <div class="sites-contexts" role="radiogroup" aria-label="Session">
        <For each={state()?.contexts ?? []}>{(c) => <ContextChip context={c} />}</For>
      </div>
      <Show when={state()?.notice}>
        {(notice) => (
          <p class="sites-notice" role="status">
            {notice()}
          </p>
        )}
      </Show>
      <Show when={message()}>{(why) => <p class="setting-error">{why()}</p>}</Show>
      <Show when={state()?.detail} fallback={<SiteList />}>
        {(detail) => <SiteDetailView detail={detail()} />}
      </Show>
    </div>
  );
}

const blocked = (p: Permission) => ui.settings.blockedPermissions.includes(p);

const DEFAULT_ITEMS: SettingItem[] = DEFAULTABLE.map((d) => ({
  kind: "choice",
  id: `default-${d.permission.replace(/_/g, "-")}`,
  label: d.label,
  note: () => (blocked(d.permission) ? "Blocked: sites are denied without asking" : d.note),
  layout: "segmented",
  options: [
    { value: "ask", label: "Ask" },
    { value: "block", label: "Block" },
  ],
  value: () => (blocked(d.permission) ? "block" : "ask"),
  default: () => ui.defaults ? (ui.defaults.blockedPermissions.includes(d.permission) ? "block" : "ask") : undefined,
  set: (value: string) => void run({ do: "set_default", permission: d.permission, block: value === "block" }),
}));

registerCategory({
  id: "sites",
  title: "Sites",
  description: "What each site keeps: cookies, storage and the permissions you answered",
  icon: GlobeIcon,
  order: 41,
  sections: () => [
    {
      items: [
        {
          kind: "custom",
          id: "manager",
          label: "Site data and permissions",
          keywords: "cookies storage local indexeddb cache delete clear permissions camera microphone notifications container",
          render: () => <SitesManager />,
        },
      ],
      footer:
        "Listed: sites with cookies, storage or remembered permissions in the profile and in each container. Private tabs are " +
        "never listed; their lock card shows their data. A protected container is listed only while it is unlocked. Cookie " +
        "values are never shown. Storage sizes come from Chromium's quota manager and leave out local storage.",
    },
    {
      title: "Default permissions",
      items: DEFAULT_ITEMS,
      footer:
        "Block denies a permission to every site without asking; a site you allowed keeps its answer. A default can only " +
        "deny: nothing is allowed without your answer.",
    },
  ],
});
