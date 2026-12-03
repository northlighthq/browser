// The example of docs/plugins/widgets.md, section 1.2: a data-bound widget whose
// medium size also shows the forecast.

import { Badge, Button, For, Show, Stack, Text, format, widget } from "@northlight/widgets";

interface Weather {
  temp: number;
  alert: string | null;
  forecast: { day: string; max: number }[];
}

export const now = widget<Weather>(
  {
    id: "now",
    title: "Weather now",
    placements: { "sidebar.top": { sizes: ["s", "m"] } },
    default_placement: { placement: "sidebar.top", size: "s" },
    data: "current",
  },
  ({ data, size }) => (
    <Stack gap="small">
      <Text tone="accent">{format(data.temp, "decimal:0")} °C</Text>
      <Show when={size === "m"}>
        <For each={data.forecast} max={3}>
          {(d) => (
            <Text>
              {d.day}: {d.max}
            </Text>
          )}
        </For>
      </Show>
      <Show when={data.alert}>
        <Badge tone="warning">{data.alert}</Badge>
      </Show>
      <Button action="refresh">Refresh</Button>
    </Stack>
  ),
);
