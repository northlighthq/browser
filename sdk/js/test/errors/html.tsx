// A build error: an HTML element. The build reports it at the element or expression below.

import { Stack, widget } from "@northlight/widgets";

export const broken = widget(
  { id: "broken", title: "Broken", placements: { "sidebar.top": { sizes: ["s", "m"] } } },
  () => (
    <Stack>
      {/* @ts-expect-error: there are no HTML elements */}
      <div>Hello</div>
    </Stack>
  ),
);
