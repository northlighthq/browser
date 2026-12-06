// Moving around the settings as a user does: clicking the rows of the tree in the
// settings' sidebar (crates/app/ui/src/settings/view.tsx, tree.ts). A section's row
// opens the section, a page's row shows the page; a section with one page of its own
// (Search, Sync, a plugin without categories) is shown by its row.

import { ui, waitFor } from "./harness.mjs";

/**
 * Shows settings page `page` (a page id such as "privacy", "blocking" or
 * "plugin:<id>:<page>") by clicking its section's row while the section is closed, then
 * the page's row. The settings must be open. Fails when no such page is registered.
 */
export async function openSettingsPage(page, session = ui) {
  await waitFor("the settings tree", () => session.eval(`!!globalThis.settingsTree && !!document.querySelector(".settings-tree")`));
  const section = await session.eval(`globalThis.settingsTree.pages().find((p) => p.id === ${JSON.stringify(page)})?.section ?? null`);
  if (section === null) throw new Error(`no settings page ${page}`);
  await waitFor(`settings page ${page}`, () =>
    session.eval(`(() => {
      const page = ${JSON.stringify(page)};
      if (globalThis.settingsTree.shown() === page) return true;
      const row = document.querySelector('.settings-page-row[data-page="' + CSS.escape(page) + '"]');
      if (row) { row.click(); return false; }
      const head = document.querySelector('.settings-section-row[data-section="' + CSS.escape(${JSON.stringify(section)}) + '"]');
      if (head && head.getAttribute("aria-expanded") !== "true") head.click();
      return false;
    })()`),
  );
}

/** The page the settings show. */
export const shownSettingsPage = (session = ui) => session.eval(`globalThis.settingsTree?.shown() ?? null`);
