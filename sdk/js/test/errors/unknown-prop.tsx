// A build error: a prop the component does not have. The build reports it at the element or expression below.

import { Stack, Text, widget } from "@northlight/widgets";

export const broken = widget(
  { id: "broken", title: "Broken", placements: { "sidebar.top": { sizes: ["s", "m"] } } },
  () => (
    // @ts-expect-error: Stack has no align prop
    <Stack align="center">
      <Text>Hello</Text>
    </Stack>
  ),
);
