// The system clipboard, written from the UI page.

import { devtoolsPort, ui } from "./harness.mjs";
import { click } from "./input.mjs";
import { emptySpace } from "./sidebar.mjs";

// Puts text on the system clipboard from the UI page, inside a real (DevTools) input
// event, as Chromium requires; the press lands on empty space, which a single left
// click leaves alone. Other test runs may share the clipboard, so values are unique.
export const copy = async (text) => {
  await ui.call((text) => {
    document.addEventListener("mousedown", () => {
      const put = (e) => { e.clipboardData.setData("text/plain", text); e.preventDefault(); };
      document.addEventListener("copy", put, { once: true });
      window.__copied = document.execCommand("copy");
    }, { capture: true, once: true });
  }, text);
  await click(ui, await emptySpace(), "left");
  if (!(await ui.eval("window.__copied"))) throw new Error("copy refused");
};

export const marker = `clip-${devtoolsPort}`;
