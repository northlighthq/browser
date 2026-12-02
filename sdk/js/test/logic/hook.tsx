// A logic widget: it keeps state with a hook. The static build reports that it needs the plugin host.

import { Stack, Text, useState, widget } from "@northlight/widgets";

export const counter = widget(
  { id: "counter", title: "Counter", placements: { "sidebar.top": { sizes: ["s"] } } },
  () => {
    const [count] = useState(0);
    return (
      <Stack>
        <Text>{count}</Text>
      </Stack>
    );
  },
);
