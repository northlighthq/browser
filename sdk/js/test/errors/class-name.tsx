// A build error: a className prop. The build reports it at the element or expression below.

import { Badge, Stack, widget } from "@northlight/widgets";

export const broken = widget(
  { id: "broken", title: "Broken", placements: { "sidebar.top": { sizes: ["s", "m"] } } },
  () => (
    <Stack>
      {/* @ts-expect-error: no component has a className prop */}
      <Badge className="big">New</Badge>
    </Stack>
  ),
);
