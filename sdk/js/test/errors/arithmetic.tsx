// A build error: arithmetic on a binding. The build reports it at the element or expression below.

import { Stack, Text, widget } from "@northlight/widgets";

export const broken = widget<{ temp: number }>(
  { id: "broken", title: "Broken", placements: { "sidebar.top": { sizes: ["s", "m"] } }, data: "current" },
  ({ data }) => (
    <Stack>
      {/* @ts-expect-error: a binding is not a number */}
      <Text>{data.temp * 2}</Text>
    </Stack>
  ),
);
