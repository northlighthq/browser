// A build error: a binding in a template string, which TypeScript allows. The build reports it at the element or expression below.

import { Stack, Text, widget } from "@northlight/widgets";

export const broken = widget<{ temp: number }>(
  { id: "broken", title: "Broken", placements: { "sidebar.top": { sizes: ["s", "m"] } }, data: "current" },
  ({ data }) => (
    <Stack>
      <Text>{`${data.temp} °C`}</Text>
    </Stack>
  ),
);
