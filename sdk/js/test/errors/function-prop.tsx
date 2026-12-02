// A build error: a function where a value belongs. The build reports it at the element or expression below.

import { Meter, Stack, widget } from "@northlight/widgets";

export const broken = widget(
  { id: "broken", title: "Broken", placements: { "sidebar.top": { sizes: ["s", "m"] } } },
  () => (
    <Stack>
      {/* @ts-expect-error: a label is text, not a function */}
      <Meter label={() => "Disk"} value={1} max={2} />
    </Stack>
  ),
);
