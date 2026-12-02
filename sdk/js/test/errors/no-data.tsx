// A build error: a data binding in a widget without a data source. The build reports it at the element or expression below.

import { Stack, Text, widget } from "@northlight/widgets";

export const broken = widget(
  { id: "broken", title: "Broken", placements: { "sidebar.top": { sizes: ["s", "m"] } } },
  ({ data }) => (
    <Stack>
      <Text>{data.temp}</Text>
    </Stack>
  ),
);
