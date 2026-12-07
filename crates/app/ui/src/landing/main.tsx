// The new tab page's entry (ADR 0069), built by `vite.landing.config.ts` into
// `dist/landing/landing.js` and `landing.css`, which the browser serves to its own
// new tab pages only. The page's document is written by the browser
// (`landing::page::document`): its policy allows these two files, the theme's tokens
// (`look.css`) and calls to the browser, nothing else.

import "../styles/fonts.css";
import "../styles/tokens.css";
import "../styles/landing-tokens.css";
import "../styles/landing.css";
import { render } from "solid-js/web";
import { Landing } from "./page";

render(() => <Landing />, document.body);
