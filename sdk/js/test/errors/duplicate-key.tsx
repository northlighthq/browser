// A build error: two buttons running the same action without keys. The build reports it at the element or expression below.

import { Button, Stack, widget } from "@northlight/widgets";

export const broken = widget(
  { id: "broken", title: "Broken", placements: { "sidebar.top": { sizes: ["s", "m"] } } },
  () => (
    <Stack>
      <Button action="refresh">Refresh</Button>
      <Button action="refresh">Again</Button>
    </Stack>
  ),
);
