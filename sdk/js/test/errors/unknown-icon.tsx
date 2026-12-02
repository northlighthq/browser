// A build error: a reserved icon. The build reports it at the element or expression below.

import { Icon, Stack, widget } from "@northlight/widgets";

export const broken = widget(
  { id: "broken", title: "Broken", placements: { "sidebar.top": { sizes: ["s", "m"] } } },
  () => (
    <Stack>
      {/* @ts-expect-error: the lock is the browser's */}
      <Icon name="lock" />
    </Stack>
  ),
);
