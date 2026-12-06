// A plugin's widget placed in `newtab.grid`. The browser writes its HTML from the
// copy's last tree (`plugins::newtab::render`); the page shows it in a sandboxed
// `srcdoc` frame without scripts, so that a mistake in that HTML can never reach the
// page's token or its calls. Its links open in the tab, as before. The tile always
// names its plugin.

import { Show } from "solid-js";
import type { LandingPluginTile } from "../../bindings/LandingPluginTile";
import { STYLE_URLS } from "../api";

/** The tile's document: the page's own styles, then the plugin's nodes, whose links
 * take the whole tab (the frame's sandbox lets them, on a click only). */
function document(html: string): string {
  const parsed = new DOMParser().parseFromString(`<body>${html}</body>`, "text/html");
  for (const link of parsed.querySelectorAll("a")) link.setAttribute("target", "_top");
  const styles = STYLE_URLS.map((href) => `<link rel="stylesheet" href="${href}">`).join("");
  return `<!doctype html><html><head><meta charset="utf-8">${styles}</head><body class="look plugin-tile-body">${parsed.body.innerHTML}</body></html>`;
}

export function PluginTile(props: { tile: LandingPluginTile | undefined }) {
  return (
    <Show when={props.tile} fallback={<p class="empty">This plugin's widget is not available.</p>}>
      {(tile) => (
        <div class="plugin-tile">
          <header class="plugin-head">
            <span class="plugin-name">{tile().plugin}</span>
            <span class="plugin-title">{tile().title}</span>
          </header>
          <Show when={tile().html} fallback={<p class="empty warn">Not shown: {tile().why}</p>}>
            {(html) => (
              <iframe
                class="plugin-frame"
                title={`${tile().title}, from ${tile().plugin}`}
                sandbox="allow-top-navigation-by-user-activation"
                srcdoc={document(html())}
              />
            )}
          </Show>
        </div>
      )}
    </Show>
  );
}
