// A build error: a style prop. The build reports it at the element or expression below.

import { Stack, Text, widget } from "@northlight/widgets";

export const broken = widget(
  { id: "broken", title: "Broken", placements: { "sidebar.top": { sizes: ["s", "m"] } } },
  () => (
    <Stack>
      {/* @ts-expect-error: no component has a style prop */}
      <Text style="color: red">Red</Text>
    </Stack>
  ),
);
