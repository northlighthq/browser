// The sidebar's bookmarks (ADR 0069): favourite tiles on top, then the folder tree
// with the settings tree's guide lines. Only what belongs to the shown workspace, or to
// every workspace, is shown; the browser keeps the order and checks every change.

import { createMemo, createSignal, For, type JSX, Match, Show, Switch } from "solid-js";
import { send } from "../app/bridge";
import { editInline } from "../app/editinline";
import { draggable, target, type Payload } from "../app/interact";
import { ui } from "../app/store";
import type { Bookmark } from "../bindings/Bookmark";
import type { BookmarkFolder } from "../bindings/BookmarkFolder";
import type { BookmarkNode } from "../bindings/BookmarkNode";
import type { UiBookmarks } from "../bindings/UiBookmarks";
import {
  ArchiveIcon,
  BellIcon,
  BookIcon,
  BoxIcon,
  BriefcaseIcon,
  CameraIcon,
  ChevronRightIcon,
  CodeIcon,
  EditIcon,
  DiscIcon,
  FileIcon,
  FolderIcon,
  FolderOpenIcon,
  GearIcon,
  GlobeIcon,
  HeartIcon,
  HomeIcon,
  KeyIcon,
  LayersIcon,
  LinkIcon,
  MapPinIcon,
  MonitorIcon,
  PlusIcon,
  PuzzleIcon,
  ShieldIcon,
  SparkleIcon,
  StarIcon,
  UserIcon,
} from "../components/icons";
import { editItem } from "../sheets/bookmark";
import { viewedWorkspace } from "./tablist/state";

/** The icons a bookmark or folder can show, by the names `bookmarks::ICONS` allows. */
export const BOOKMARK_ICONS: Record<string, (props: { size?: number }) => JSX.Element> = {
  star: StarIcon,
  heart: HeartIcon,
  book: BookIcon,
  briefcase: BriefcaseIcon,
  code: CodeIcon,
  home: HomeIcon,
  globe: GlobeIcon,
  folder: FolderIcon,
  file: FileIcon,
  archive: ArchiveIcon,
  bell: BellIcon,
  camera: CameraIcon,
  map_pin: MapPinIcon,
  monitor: MonitorIcon,
  sparkle: SparkleIcon,
  key: KeyIcon,
  shield: ShieldIcon,
  puzzle: PuzzleIcon,
  disc: DiscIcon,
  user: UserIcon,
  gear: GearIcon,
  layers: LayersIcon,
  box: BoxIcon,
  link: LinkIcon,
};

const [library, setLibrary] = createSignal<UiBookmarks>({ type: "bookmarks", bookmarks: [], folders: [] });
/** The bookmarks and folders, as the browser last sent them. */
export { library };
export const onBookmarks = (message: UiBookmarks) => setLibrary(message);

const identity = (n: BookmarkNode) => n.id;

/** Whether an item of workspace `name` (none: every workspace) shows in the viewed one. */
const shownHere = (name: string | null | undefined) => {
  if (!name) return true;
  const viewed = ui.workspaces.find((w) => w.id === viewedWorkspace());
  // Kept by name: one of a workspace this device does not have shows everywhere.
  return viewed?.name === name || !ui.workspaces.some((w) => w.name === name);
};

/** What folder `parent` holds that shows here, in the browser's order (`tree::children`). */
export function childrenOf(parent: string | null): BookmarkNode[] {
  const { bookmarks, folders } = library();
  const items: [string, BookmarkNode][] = [
    ...folders.filter((f) => (f.parent ?? null) === parent && shownHere(f.workspace)).map((f): [string, BookmarkNode] => [f.order ?? "", { kind: "folder", id: f.id }]),
    // Favourites at the top level are the tiles above the tree.
    ...bookmarks.filter((b) => (b.folder ?? null) === parent && !(parent === null && b.favourite) && shownHere(b.workspace)).map((b): [string, BookmarkNode] => [b.order ?? "", { kind: "bookmark", id: b.url }]),
  ];
  items.sort((a, b) => (a[0] < b[0] ? -1 : a[0] > b[0] ? 1 : identity(a[1]) < identity(b[1]) ? -1 : identity(a[1]) > identity(b[1]) ? 1 : 0));
  return items.map(([, n]) => n);
}

const bookmarkOf = (url: string) => library().bookmarks.find((b) => b.url === url);
const folderOf = (id: string) => library().folders.find((f) => f.id === id);

/** A smart folder's bookmarks: the tag, the site (or a subdomain), or both (`smart::matches`). */
export function smartMembers(folder: BookmarkFolder): Bookmark[] {
  const rule = folder.rule;
  if (!rule || (!rule.tag && !rule.site)) return [];
  const site = rule.site;
  return library()
    .bookmarks.filter((b) => {
      if (rule.tag && !(b.tags ?? []).includes(rule.tag)) return false;
      if (site) {
        let host = "";
        try {
          host = new URL(b.url).hostname.toLowerCase();
        } catch {
          return false;
        }
        if (host !== site && !host.endsWith(`.${site}`)) return false;
      }
      return shownHere(b.workspace);
    })
    .sort((a, b) => a.title.toLowerCase().localeCompare(b.title.toLowerCase()));
}

/** The icon a bookmark shows: its chosen icon, or its site's favicon, or a globe. */
export function BookmarkIcon(props: { bookmark: Bookmark }) {
  return (
    <span class="bm-icon" data-color={props.bookmark.colour ?? undefined} classList={{ tinted: !!props.bookmark.colour }}>
      <Switch fallback={<GlobeIcon />}>
        <Match when={props.bookmark.icon ? BOOKMARK_ICONS[props.bookmark.icon] : undefined}>{(Icon) => Icon()({})}</Match>
        <Match when={props.bookmark.favicon}>{(src) => <img class="favicon" alt="" src={src()} />}</Match>
      </Switch>
    </span>
  );
}

/** The drag of bookmark rows: the nodes it carries. */
const bookmarkSource = (node: BookmarkNode) => ({
  payload: (): Payload => ({ kind: "bookmarks", nodes: [node] }),
  urls: () => (node.kind === "bookmark" ? [node.id] : []),
});

/** Whether `payload` can be dropped into folder `id`: tabs, and bookmarks not holding it. */
function acceptsInto(id: string | null, payload: Payload) {
  if (payload.kind === "tab") return true;
  if (payload.kind !== "bookmarks") return false;
  // A folder cannot go into itself or a folder inside it; the browser checks it too.
  for (let at: string | null = id; at !== null; at = folderOf(at)?.parent ?? null) {
    if (payload.nodes.some((n) => n.kind === "folder" && n.id === at)) return false;
  }
  return true;
}

/** Drops `payload` into folder `id` (null: the top level), before `before` if given. */
function dropInto(id: string | null, payload: Payload, before: BookmarkNode | null) {
  if (payload.kind === "tab") for (const tab of payload.ids) send({ cmd: "bookmark_tab", id: tab, folder: id });
  else if (payload.kind === "bookmarks") send({ cmd: "move_bookmarks", nodes: payload.nodes, folder: id, before });
  setLanded(before?.id ?? id);
  setTimeout(() => setLanded(null), 400);
}

/** The row a drop just landed on, which settles with a short bounce. */
const [landed, setLanded] = createSignal<string | null>(null);
/** The row a drag is over, and whether the drop goes into it or before it. */
const [dropAt, setDropAt] = createSignal<{ id: string; into: boolean } | null>(null);

function BookmarkRow(props: { bookmark: Bookmark; depth: number; smart?: boolean }) {
  const node = (): BookmarkNode => ({ kind: "bookmark", id: props.bookmark.url });
  return (
    <div
      ref={(el) => {
        if (props.smart) return;
        draggable(el, bookmarkSource(node()));
        target(el, {
          accepts: (p) => acceptsInto(props.bookmark.folder ?? null, p),
          over: () => setDropAt({ id: props.bookmark.url, into: false }),
          leave: () => setDropAt(null),
          drop: (p) => {
            setDropAt(null);
            dropInto(props.bookmark.folder ?? null, p, node());
          },
        });
      }}
      draggable={props.smart ? "false" : "true"}
      class="bm-row bookmark"
      classList={{
        "drop-before": dropAt()?.id === props.bookmark.url,
        landed: landed() === props.bookmark.url,
      }}
      data-depth={Math.min(props.depth, 8)}
      data-url={props.bookmark.url}
      role="treeitem"
      tabIndex={-1}
      title={`${props.bookmark.title || props.bookmark.url}\n${props.bookmark.url}${(props.bookmark.tags ?? []).length ? `\nTags: ${(props.bookmark.tags ?? []).join(", ")}` : ""}${props.bookmark.note ? `\n${props.bookmark.note}` : ""}`}
      onClick={() => send({ cmd: "open_tab", url: props.bookmark.url })}
      onKeyDown={(e) => {
        if (e.key === "Enter") send({ cmd: "open_tab", url: props.bookmark.url });
      }}
    >
      <BookmarkIcon bookmark={props.bookmark} />
      <span class="bm-title">{props.bookmark.title || props.bookmark.url}</span>
      <Show when={props.bookmark.colour}>{(c) => <span class="bm-dot" data-color={c()} aria-hidden="true" />}</Show>
      <button
        class="icon small bm-edit"
        title="Edit"
        aria-label={`Edit ${props.bookmark.title || props.bookmark.url}`}
        draggable="false"
        onPointerDown={(e) => e.stopPropagation()}
        onClick={(e) => {
          e.stopPropagation();
          editItem({ kind: "bookmark", url: props.bookmark.url });
        }}
      >
        <EditIcon />
      </button>
    </div>
  );
}

function FolderRow(props: { folder: BookmarkFolder; depth: number }) {
  const smart = () => !!props.folder.rule;
  const open = () => !props.folder.collapsed;
  const node = (): BookmarkNode => ({ kind: "folder", id: props.folder.id });
  const toggle = () => send({ cmd: "set_bookmark_folder_collapsed", id: props.folder.id, collapsed: open() });
  let name!: HTMLSpanElement;
  const rename = () =>
    editInline(name, props.folder.name, "Folder name", (value) =>
      send({
        cmd: "edit_bookmark_folder",
        id: props.folder.id,
        name: value,
        colour: props.folder.colour ?? null,
        icon: props.folder.icon ?? null,
        workspace: props.folder.workspace ?? null,
        rule: props.folder.rule ?? null,
      }),
    );
  const stop = (e: Event) => e.stopPropagation();
  const Icon = () => {
    const chosen = props.folder.icon ? BOOKMARK_ICONS[props.folder.icon] : undefined;
    if (chosen) return chosen({});
    if (smart()) return <SparkleIcon />;
    return open() ? <FolderOpenIcon /> : <FolderIcon />;
  };
  return (
    <div class="bm-folder" classList={{ open: open(), smart: smart() }} data-color={props.folder.colour ?? undefined} role="none">
      <div
        ref={(el) => {
          draggable(el, bookmarkSource(node()));
          target(el, {
            accepts: (p) => !smart() && acceptsInto(props.folder.id, p),
            over: () => setDropAt({ id: props.folder.id, into: true }),
            leave: () => setDropAt(null),
            // Resting on a closed folder opens it, as a group does for tabs.
            dwell: { ms: 550, run: () => !open() && toggle() },
            drop: (p) => {
              setDropAt(null);
              dropInto(props.folder.id, p, null);
            },
          });
        }}
        draggable="true"
        class="bm-row folder"
        classList={{ "drop-into": dropAt()?.id === props.folder.id, landed: landed() === props.folder.id, tinted: !!props.folder.colour }}
        data-depth={Math.min(props.depth, 8)}
        data-folder={props.folder.id}
        role="treeitem"
        aria-expanded={open()}
        tabIndex={-1}
        title={smart() ? `${props.folder.name}\nSmart folder: ${[props.folder.rule?.tag && `tag ${props.folder.rule.tag}`, props.folder.rule?.site && `site ${props.folder.rule.site}`].filter(Boolean).join(", ")}` : props.folder.name}
        onClick={toggle}
        onDblClick={(e) => {
          stop(e);
          rename();
        }}
        onKeyDown={(e) => {
          if (e.key === "Enter" || e.key === " ") toggle();
          else if (e.key === "F2") rename();
          else return;
          e.preventDefault();
        }}
      >
        <span class="bm-chevron" aria-hidden="true">
          <ChevronRightIcon />
        </span>
        <span class="bm-icon folder-icon">
          <Icon />
        </span>
        <span class="bm-title" ref={name}>
          {props.folder.name}
        </span>
        <button
          class="icon small bm-edit"
          title="Edit"
          aria-label={`Edit ${props.folder.name}`}
          draggable="false"
          onPointerDown={stop}
          onClick={(e) => {
            stop(e);
            editItem({ kind: "folder", id: props.folder.id });
          }}
        >
          <EditIcon />
        </button>
        <button
          class="icon small bm-open-group"
          title="Open as a tab group"
          aria-label={`Open ${props.folder.name} as a tab group`}
          draggable="false"
          onPointerDown={stop}
          onClick={(e) => {
            stop(e);
            send({ cmd: "open_bookmark_folder", id: props.folder.id });
          }}
        >
          <LayersIcon />
        </button>
      </div>
      {/* The contents fold with the row: a grid row that eases between none and all of
          its height, so nothing below jumps. */}
      <div class="bm-children" role="group">
        <div class="bm-children-inner">
          <Show when={smart()} fallback={<Nodes parent={props.folder.id} depth={props.depth + 1} />}>
            <For each={smartMembers(props.folder)}>{(b) => <BookmarkRow bookmark={b} depth={props.depth + 1} smart />}</For>
          </Show>
        </div>
      </div>
    </div>
  );
}

function Nodes(props: { parent: string | null; depth: number }) {
  const nodes = createMemo(() => childrenOf(props.parent));
  return (
    <For each={nodes()} fallback={<Show when={props.parent !== null}><div class="bm-empty" data-depth={Math.min(props.depth, 8)}>Empty</div></Show>}>
      {(n) => (
        <Switch>
          <Match when={n.kind === "folder" && folderOf(n.id)}>{(f) => <FolderRow folder={f()} depth={props.depth} />}</Match>
          <Match when={n.kind === "bookmark" && bookmarkOf(n.id)}>{(b) => <BookmarkRow bookmark={b()} depth={props.depth} />}</Match>
        </Switch>
      )}
    </For>
  );
}

/** Favourite bookmarks as tiles, then the tree. Hidden while there are no bookmarks. */
export function BookmarksSection() {
  const favourites = createMemo(() => library().bookmarks.filter((b) => b.favourite && shownHere(b.workspace)));
  const any = () => library().bookmarks.length > 0 || library().folders.length > 0;
  let heading!: HTMLSpanElement;
  const newFolder = () => {
    const name = heading;
    editInline(name, "", "New folder name", (value) => {
      if (value.trim()) send({ cmd: "new_bookmark_folder", name: value, parent: null, rule: null });
    });
  };
  return (
    <Show when={any()}>
      <section class="bookmarks" aria-label="Bookmarks">
        <Show when={favourites().length > 0}>
          <div class="bm-favourites" role="list">
            <For each={favourites()}>
              {(b) => (
                <button
                  ref={(el) => draggable(el, bookmarkSource({ kind: "bookmark", id: b.url }))}
                  draggable="true"
                  class="bm-tile"
                  data-color={b.colour ?? undefined}
                  title={`${b.title || b.url}\n${b.url}`}
                  aria-label={b.title || b.url}
                  role="listitem"
                  onClick={() => send({ cmd: "open_tab", url: b.url })}
                >
                  <BookmarkIcon bookmark={b} />
                </button>
              )}
            </For>
          </div>
        </Show>
        <div
          class="bm-heading"
          ref={(el) =>
            target(el, {
              accepts: (p) => acceptsInto(null, p),
              over: () => setDropAt({ id: "", into: true }),
              leave: () => setDropAt(null),
              drop: (p) => {
                setDropAt(null);
                dropInto(null, p, null);
              },
            })
          }
          classList={{ "drop-into": dropAt()?.id === "" }}
        >
          <span class="bm-heading-title" ref={heading}>
            Bookmarks
          </span>
          <button class="icon small" title="New folder" aria-label="New bookmark folder" onClick={newFolder}>
            <PlusIcon />
          </button>
        </div>
        <div class="bm-tree" role="tree" aria-label="Bookmark folders">
          <Nodes parent={null} depth={0} />
        </div>
      </section>
    </Show>
  );
}
