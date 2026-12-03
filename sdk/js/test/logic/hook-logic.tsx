// The logic of hook.tsx's widget. The widgets live in a module of their own, which the
// static build imports; this one calls logic(), which needs the plugin host.

import { logic } from "@northlight/widgets";
import { counter } from "./hook.tsx";

export const { start, handle } = logic([counter]);
