// Not valid TSX (outside the type check): the attribute on line 6 has no value.

import { Stack, widget } from "@uqlock/widgets";

export const broken = widget({ id: "broken", title: "Broken", placements: { "sidebar.top": { sizes: ["s"] } } }, () => (
  <Stack gap= />
));
