// A logic widget: a button handles its own press. The static build reports that it needs the plugin host.

import { Button, Stack, widget } from "@northlight/widgets";

export const clicker = widget(
  { id: "clicker", title: "Clicker", placements: { "sidebar.top": { sizes: ["s"] } } },
  () => (
    <Stack>
      <Button onPress={() => {}}>Press</Button>
    </Stack>
  ),
);
