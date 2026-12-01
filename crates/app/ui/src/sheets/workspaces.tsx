// The workspaces sheet: add, rename, restyle, reorder and delete workspaces (spaces.tsx).

import { SpacesList } from "../sidebar/spaces";
import { Sheet, type SheetState } from "./sheet";

export function WorkspacesSheet(props: { sheet: SheetState; ref: (el: HTMLElement) => void }) {
  return (
    <Sheet sheet={props.sheet} class="spaces-sheet" title="Workspaces" closeLabel="Close workspaces" ref={props.ref}>
      <SpacesList onDone={props.sheet.hide} />
    </Sheet>
  );
}
