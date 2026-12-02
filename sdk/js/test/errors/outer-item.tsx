// A build error: the item of an outer For inside an inner one. The build reports it at the element or expression below.

import { For, Stack, Text, widget } from "@northlight/widgets";

export const broken = widget<{ days: { name: string; hours: number[] }[] }>(
  { id: "broken", title: "Broken", placements: { "sidebar.top": { sizes: ["s", "m"] } }, data: "current" },
  ({ data }) => (
    <Stack>
      <For each={data.days}>
        {(day) => (
          <Stack>
            <For each={day.hours}>
              {(hour) => (
                <Text>
                  {day.name} {hour}
                </Text>
              )}
            </For>
          </Stack>
        )}
      </For>
    </Stack>
  ),
);
