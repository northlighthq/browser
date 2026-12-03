// The demo plugin's logic: the SDK's runtime for its one logic widget. Bundled into
// build/logic.js, which the manifest names.

import { logic } from "@northlight/widgets";
import { counter } from "./widgets.tsx";

export const { start, handle } = logic([counter]);
