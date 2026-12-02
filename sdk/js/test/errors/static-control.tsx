// A build error: a control that needs logic to do anything. The build reports it at the element or expression below.

import { Stack, Toggle, widget } from "@northlight/widgets";

export const broken = widget(
  { id: "broken", title: "Broken", placements: { "sidebar.top": { sizes: ["s", "m"] } } },
  () => (
    <Stack>
      <Toggle key="dark" label="Dark" on={true} />
    </Stack>
  ),
);
