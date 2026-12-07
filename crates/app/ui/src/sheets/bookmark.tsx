// The bookmark card, a sheet rising in the sidebar (ADR 0068): Ctrl+D opens it for the
// shown page once the browser bookmarked it, and the edit button of a bookmark or
// folder row opens it for that item. A bookmark gets its title, folder, colour, icon,
// tags, note, favourite tile and workspace; a folder its name, colour, icon, workspace
// and, for a smart folder, its tag and site. Nothing changes until Save; Remove takes
// the item away at once.

import { createEffect, createMemo, createSignal, For, on, Show } from "solid-js";
import { send } from "../app/bridge";
import { ui } from "../app/store";
import type { Bookmark } from "../bindings/Bookmark";
import type { BookmarkFolder } from "../bindings/BookmarkFolder";
import { FolderIcon, GlobeIcon } from "../components/icons";
import { BOOKMARK_ICONS, library } from "../sidebar/bookmarks";
import { COLOR_NAMES } from "../sidebar/spaces";
import { Sheet, type SheetState } from "./sheet";

/** What the card shows: a bookmark by its address, or a folder by its id. */
export type Editing = { kind: "bookmark"; url: string } | { kind: "folder"; id: string };

const [editing, setEditing] = createSignal<Editing | null>(null);
/** The item the card edits, or `null` while it is closed. */
export { editing };
/** Opens the card for a bookmark or folder. */
export const editItem = (item: Editing) => setEditing(item);
/** Forgets the item once the card went down. */
export const doneEditing = () => setEditing(null);

/** The browser's request to open the card for the bookmark of `url` (Ctrl+D). */
export const onBookmarkCard = (message: { url: string }) => editItem({ kind: "bookmark", url: message.url });

/** The folders a bookmark can go into, in tree order, with their depth. */
function folderChoices(): { id: string; name: string; depth: number }[] {
  const { folders } = library();
  const out: { id: string; name: string; depth: number }[] = [];
  const walk = (parent: string | null, depth: number) => {
    const here = folders
      .filter((f) => (f.parent ?? null) === parent && !f.rule)
      .sort((a, b) => ((a.order ?? "") < (b.order ?? "") ? -1 : (a.order ?? "") > (b.order ?? "") ? 1 : 0));
    for (const f of here) {
      out.push({ id: f.id, name: f.name, depth });
      walk(f.id, depth + 1);
    }
  };
  walk(null, 0);
  return out;
}

/** Tags as the user types them: separated by commas, trimmed, lowercased by the browser. */
const parseTags = (text: string) =>
  text
    .split(",")
    .map((t) => t.trim())
    .filter((t) => t.length > 0);

function Choices(props: { colour: string | null; icon: string | null; setColour: (c: string | null) => void; setIcon: (i: string | null) => void; siteIcon?: string | null | undefined; folder?: boolean }) {
  return (
    <>
      <div class="bm-field">
        <span>Colour</span>
        <div class="swatches" role="radiogroup" aria-label="Colour">
          <button type="button" class="swatch" classList={{ selected: props.colour === null }} role="radio" aria-checked={props.colour === null} aria-label="No colour" title="No colour" onClick={() => props.setColour(null)}>
            <span class="bm-no-colour" aria-hidden="true" />
          </button>
          <For each={COLOR_NAMES}>
            {(c) => (
              <button
                type="button"
                class="swatch color-swatch"
                classList={{ selected: props.colour === c }}
                data-color={c}
                role="radio"
                aria-checked={props.colour === c}
                aria-label={c}
                title={c}
                onClick={() => props.setColour(c)}
              />
            )}
          </For>
        </div>
      </div>
      <div class="bm-field">
        <span>Icon</span>
        <div class="swatches bm-icons" role="radiogroup" aria-label="Icon" data-color={props.colour ?? undefined}>
          <button type="button" class="swatch icon-swatch" classList={{ selected: props.icon === null }} role="radio" aria-checked={props.icon === null} aria-label={props.folder ? "A folder" : "The site's icon"} title={props.folder ? "A folder" : "The site's icon"} onClick={() => props.setIcon(null)}>
            <Show when={props.siteIcon} fallback={props.folder ? <FolderIcon /> : <GlobeIcon />}>
              {(src) => <img class="favicon" alt="" src={src()} />}
            </Show>
          </button>
          <For each={Object.entries(BOOKMARK_ICONS)}>
            {([name, Icon]) => (
              <button type="button" class="swatch icon-swatch" classList={{ selected: props.icon === name }} role="radio" aria-checked={props.icon === name} aria-label={name} title={name} onClick={() => props.setIcon(name)}>
                <Icon size={14} />
              </button>
            )}
          </For>
        </div>
      </div>
    </>
  );
}

function WorkspaceField(props: { value: string | null; set: (w: string | null) => void }) {
  return (
    <label class="bm-field">
      <span>Show in</span>
      <select value={props.value ?? ""} onChange={(e) => props.set(e.currentTarget.value || null)}>
        <option value="">Every workspace</option>
        <For each={ui.workspaces}>{(w) => <option value={w.name}>{w.name}</option>}</For>
        <Show when={props.value && !ui.workspaces.some((w) => w.name === props.value)}>
          <option value={props.value ?? ""}>{props.value}</option>
        </Show>
      </select>
    </label>
  );
}

function BookmarkForm(props: { bookmark: Bookmark; close: () => void }) {
  const b = props.bookmark;
  const [title, setTitle] = createSignal(b.title);
  const [folder, setFolder] = createSignal<string | null>(b.folder ?? null);
  const [colour, setColour] = createSignal<string | null>(b.colour ?? null);
  const [icon, setIcon] = createSignal<string | null>(b.icon ?? null);
  const [tags, setTags] = createSignal((b.tags ?? []).join(", "));
  const [note, setNote] = createSignal(b.note ?? "");
  const [favourite, setFavourite] = createSignal(!!b.favourite);
  const [workspace, setWorkspace] = createSignal<string | null>(b.workspace ?? null);
  const save = (e: Event) => {
    e.preventDefault();
    send({ cmd: "edit_bookmark", url: b.url, title: title(), colour: colour(), icon: icon(), tags: parseTags(tags()), note: note(), favourite: favourite(), workspace: workspace() });
    if (folder() !== (b.folder ?? null)) send({ cmd: "move_bookmarks", nodes: [{ kind: "bookmark", id: b.url }], folder: folder(), before: null });
    props.close();
  };
  return (
    <form class="bm-form" onSubmit={save}>
      <label class="bm-field">
        <span>Name</span>
        <input type="text" id="bookmark-card-title" value={title()} maxLength={200} onInput={(e) => setTitle(e.currentTarget.value)} />
      </label>
      <p class="bm-address" title={b.url}>
        {b.url}
      </p>
      <label class="bm-field">
        <span>Folder</span>
        <select id="bookmark-card-folder" value={folder() ?? ""} onChange={(e) => setFolder(e.currentTarget.value || null)}>
          <option value="">Bookmarks</option>
          <For each={folderChoices()}>{(f) => <option value={f.id}>{`${" ".repeat(f.depth + 1)}${f.name}`}</option>}</For>
        </select>
      </label>
      <Choices colour={colour()} icon={icon()} setColour={setColour} setIcon={setIcon} siteIcon={b.favicon} />
      <label class="bm-field">
        <span>Tags</span>
        <input type="text" id="bookmark-card-tags" value={tags()} placeholder="Separated by commas" onInput={(e) => setTags(e.currentTarget.value)} />
      </label>
      <label class="bm-field">
        <span>Note</span>
        <textarea rows={2} maxLength={2000} value={note()} onInput={(e) => setNote(e.currentTarget.value)} />
      </label>
      <label class="bm-check">
        <input type="checkbox" checked={favourite()} onChange={(e) => setFavourite(e.currentTarget.checked)} />
        <span>Show as a tile above the folders</span>
      </label>
      <WorkspaceField value={workspace()} set={setWorkspace} />
      <div class="bm-buttons">
        <button
          type="button"
          class="button danger"
          id="bookmark-card-remove"
          onClick={() => {
            send({ cmd: "remove_bookmarks", nodes: [{ kind: "bookmark", id: b.url }] });
            props.close();
          }}
        >
          Remove
        </button>
        <button type="submit" class="button primary" id="bookmark-card-save">
          Save
        </button>
      </div>
    </form>
  );
}

function FolderForm(props: { folder: BookmarkFolder; close: () => void }) {
  const f = props.folder;
  const [name, setName] = createSignal(f.name);
  const [colour, setColour] = createSignal<string | null>(f.colour ?? null);
  const [icon, setIcon] = createSignal<string | null>(f.icon ?? null);
  const [workspace, setWorkspace] = createSignal<string | null>(f.workspace ?? null);
  const [tag, setTag] = createSignal(f.rule?.tag ?? "");
  const [site, setSite] = createSignal(f.rule?.site ?? "");
  // A folder that holds nothing can become a smart folder (the browser refuses one
  // that holds something, whose contents would be lost); counted over every workspace.
  const empty = () => !library().bookmarks.some((b) => b.folder === f.id) && !library().folders.some((c) => c.parent === f.id);
  const save = (e: Event) => {
    e.preventDefault();
    const rule = tag().trim() || site().trim() ? { tag: tag().trim() || null, site: site().trim() || null } : null;
    send({ cmd: "edit_bookmark_folder", id: f.id, name: name(), colour: colour(), icon: icon(), workspace: workspace(), rule });
    props.close();
  };
  return (
    <form class="bm-form" onSubmit={save}>
      <label class="bm-field">
        <span>Name</span>
        <input type="text" id="bookmark-card-title" value={name()} maxLength={100} required onInput={(e) => setName(e.currentTarget.value)} />
      </label>
      <Show when={f.rule || empty()}>
        <Show when={!f.rule}>
          <p class="bm-address">Give it a tag or a site to make it a smart folder, which lists those bookmarks.</p>
        </Show>
        <label class="bm-field">
          <span>Bookmarks tagged</span>
          <input type="text" value={tag()} onInput={(e) => setTag(e.currentTarget.value)} />
        </label>
        <label class="bm-field">
          <span>Of the site</span>
          <input type="text" value={site()} placeholder="example.org" onInput={(e) => setSite(e.currentTarget.value)} />
        </label>
      </Show>
      <Choices colour={colour()} icon={icon()} setColour={setColour} setIcon={setIcon} folder />
      <WorkspaceField value={workspace()} set={setWorkspace} />
      <div class="bm-buttons">
        <button
          type="button"
          class="button danger"
          id="bookmark-card-remove"
          title={f.rule ? "Remove the smart folder; its bookmarks stay" : "Remove the folder and everything in it"}
          onClick={() => {
            send({ cmd: "remove_bookmarks", nodes: [{ kind: "folder", id: f.id }] });
            props.close();
          }}
        >
          Remove
        </button>
        <button type="submit" class="button primary" id="bookmark-card-save">
          Save
        </button>
      </div>
    </form>
  );
}

/** The card while an item is being edited; closes itself if the item goes away. */
export function BookmarkSheet(props: { sheet: SheetState; ref: (el: HTMLElement) => void }) {
  const bookmark = createMemo(() => {
    const e = editing();
    return e?.kind === "bookmark" ? (library().bookmarks.find((b) => b.url === e.url) ?? null) : null;
  });
  const folder = createMemo(() => {
    const e = editing();
    return e?.kind === "folder" ? (library().folders.find((f) => f.id === e.id) ?? null) : null;
  });
  // The form takes the keyboard when it opens, on its first field.
  let el: HTMLElement | undefined;
  createEffect(
    on(editing, (e) => {
      if (e) queueMicrotask(() => el?.querySelector<HTMLInputElement>("#bookmark-card-title")?.focus({ preventScroll: true }));
    }),
  );
  return (
    <Sheet
      sheet={props.sheet}
      class="bookmark-sheet"
      title={editing()?.kind === "folder" ? "Folder" : "Bookmark"}
      closeLabel="Close the bookmark card"
      ref={(e) => {
        el = e;
        props.ref(e);
      }}
    >
      <div
        class="bookmark-sheet-body"
        onKeyDown={(e) => {
          if (e.key !== "Escape") return;
          e.preventDefault();
          e.stopPropagation();
          props.sheet.hide();
        }}
      >
        {/* Keyed by the item, so a card opened for another one starts from its values. */}
        <Show when={bookmark()} keyed>
          {(b) => <BookmarkForm bookmark={b} close={props.sheet.hide} />}
        </Show>
        <Show when={folder()} keyed>
          {(f) => <FolderForm folder={f} close={props.sheet.hide} />}
        </Show>
      </div>
    </Sheet>
  );
}
