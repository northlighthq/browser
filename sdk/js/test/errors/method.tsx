// A build error: a method call on a binding. The build reports it at the element or expression below.

import { Stack, Text, widget } from "@northlight/widgets";

export const broken = widget<{ items: string[] }>(
  { id: "broken", title: "Broken", placements: { "sidebar.top": { sizes: ["s", "m"] } }, data: "current" },
  ({ data }) => (
    <Stack>
      {/* @ts-expect-error: a bound list has no methods */}
      {data.items.map((item: string) => <Text>{item}</Text>)}
    </Stack>
  ),
);
