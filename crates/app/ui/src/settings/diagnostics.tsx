// Diagnostics: the report a tester copies into a bug report. The browser decides what
// goes in (crate::diagnostics) and sends the text; the page shows it before anything
// is copied, and copies only what it shows.

import { createSignal, Show } from "solid-js";
import type { UiDiagnostics } from "../bindings/UiDiagnostics";
import { send } from "../app/bridge";
import { copyText } from "../app/clipboard";
import { registerBrowserPage } from "./registry";

const [report, setReport] = createSignal<string | null>(null);
const [pluginIds, setPluginIds] = createSignal(false);
const [copied, setCopied] = createSignal(false);

/** The report the browser gathered, for the preview. */
export function onDiagnostics(message: UiDiagnostics) {
  setReport(message.report);
  setCopied(false);
}

const collect = () => send({ cmd: "collect_diagnostics", plugin_ids: pluginIds() });

function Report() {
  return (
    <div class="setting diagnostics">
      <label class="setting-row diagnostics-option">
        <input
          type="checkbox"
          class="diagnostics-plugin-ids"
          checked={pluginIds()}
          onChange={(e) => {
            setPluginIds(e.currentTarget.checked);
            // A report on screen follows the box, so what is copied is what it says.
            if (report() !== null) collect();
          }}
        />
        <span class="setting-text">
          <span class="setting-label">Include plugin ids</span>
          <span class="setting-note">Otherwise the report only counts the plugins</span>
        </span>
      </label>
      <div class="setting-row">
        <button class="button diagnostics-show" onClick={collect}>
          {report() === null ? "Show report" : "Show again"}
        </button>
        <button
          class="button primary diagnostics-copy"
          disabled={report() === null}
          onClick={() => {
            const text = report();
            if (text !== null) setCopied(copyText(text));
          }}
        >
          Copy
        </button>
        <Show when={copied()}>
          <span class="setting-note diagnostics-copied">Copied</span>
        </Show>
      </div>
      <Show when={report()}>{(text) => <pre class="diagnostics-report">{text()}</pre>}</Show>
    </div>
  );
}

registerBrowserPage("diagnostics", {
  description:
    "A report for bug reports: this build, how it was installed, and what of the system the browser's features need. It names no page, file, account or key of yours.",
  sections: () => [
    {
      items: [
        {
          kind: "custom",
          id: "report",
          label: "Diagnostics report",
          keywords: "copy bug report version commit kernel sandbox plugins about",
          render: () => <Report />,
        },
      ],
    },
  ],
});
