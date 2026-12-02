// A build error: a button with nothing to run. The build reports it at the element or expression below.

import { Button, Stack, widget } from "@northlight/widgets";

export const broken = widget(
  { id: "broken", title: "Broken", placements: { "sidebar.top": { sizes: ["s", "m"] } } },
  () => (
    <Stack>
      <Button>Go</Button>
    </Stack>
  ),
);
