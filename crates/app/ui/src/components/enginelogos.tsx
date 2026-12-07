// The built-in search engines' own favicons, in full colour (`assets/engines/`, see the
// README there). The marks are their owners' trademarks; they are shown only to name the
// engine. Vite inlines them as data: URLs, so the page loads nothing.

import type { SearchEngine } from "../bindings/SearchEngine";
import bing from "../assets/engines/bing.png";
import brave from "../assets/engines/brave.png";
import duckDuckGo from "../assets/engines/duck_duck_go.png";
import ecosia from "../assets/engines/ecosia.png";
import google from "../assets/engines/google.png";
import startpage from "../assets/engines/startpage.png";

const LOGOS: Record<SearchEngine, string> = {
  duck_duck_go: duckDuckGo,
  // Search is DuckDuckGo's page in the browser's look.
  search: duckDuckGo,
  brave,
  startpage,
  ecosia,
  google,
  bing,
};

/** The logo of a built-in engine. */
export function EngineLogo(props: { engine: SearchEngine }) {
  return <img class="engine-logo" src={LOGOS[props.engine]} width="20" height="20" alt="" />;
}
