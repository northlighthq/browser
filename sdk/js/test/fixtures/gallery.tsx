// Every node a static widget can produce, the author's own components, static
// branching and lists, nested <For>, <Switch>, every test, and configuration bindings.

import {
  Badge,
  Chart,
  Divider,
  For,
  Grid,
  Icon,
  Image,
  Link,
  List,
  ListItem,
  Match,
  Meter,
  Num,
  Progress,
  Show,
  Spacer,
  Sparkline,
  Stack,
  Switch,
  Text,
  Time,
  eq,
  gt,
  lt,
  ne,
  widget,
  type Bound,
} from "@northlight/widgets";

interface Feed {
  status: string;
  load: number;
  quota: { used: number; total: number };
  history: number[];
  rain: number[];
  days: string[];
  size: number;
  updated: number;
  "rate/s": number;
  logo: string;
  items: { title: string; tags: string[] }[];
}

/** An author's own component: a label and a whole number in a row. */
function Row(props: { label: string; children: Bound<number> }) {
  return (
    <Stack direction="row" gap="medium">
      <Text size="small">{props.label}</Text>
      <Num value={props.children} format="integer" />
    </Stack>
  );
}

export const gallery = widget<Feed>(
  {
    id: "gallery",
    title: "Every node",
    placements: { "sidebar.panel": { sizes: ["panel"] } },
    data: "feed",
    multiple: false,
    pause_when_hidden: true,
  },
  ({ data }) => (
    <Stack>
      <Grid columns={2}>
        <Icon name="star" tone="accent" />
        <Icon asset="icons/feed.png" />
        <Image asset="images/banner.png" max_px={128} />
        <Image data={data.logo} fit="cover" max_px={64} />
      </Grid>
      <Divider />
      <Spacer size="large" />
      <Row label="Load">{data.load}</Row>
      <Progress value={data.quota.used} max={data.quota.total} label="Quota" />
      <Meter label="Disk" value={3} max={4} tone="warning" tags={["ssd"]} />
      <Sparkline values={data.history} />
      <Chart
        chart="bar"
        labels={data.days}
        series={[
          { label: "Rain", tone: "accent", values: data.rain },
          { label: "Fixed", tone: "neutral", values: [1, 2.5] },
        ]}
      />
      <Num value={data.size} format="bytes" />
      <Time value={data.updated} format="relative" />
      <Text>{data["rate/s"]} per second</Text>
      <Link url="https://example.org/status">Status page</Link>
      <Switch fallback={<Text>Unknown</Text>}>
        <Match when={eq(data.status, "ok")}>
          <Text tone="positive">All good</Text>
        </Match>
        <Match when={gt(data.load, 0.9)}>
          <Text tone="danger">Overloaded</Text>
        </Match>
        <Match when={false}>
          <Text>Never</Text>
        </Match>
      </Switch>
      <Show when={lt(data.load, 0.1)} fallback={<Text size="small">Busy</Text>}>
        <Text size="small">Idle</Text>
      </Show>
      <Show when={ne(data.status, "down")}>
        <Text>Up</Text>
      </Show>
      <List>
        <ListItem key="header">
          <Text>Latest</Text>
        </ListItem>
        <For each={data.items} max={5}>
          {(item) => (
            <ListItem key="item">
              <Text>{item.title}</Text>
              <Stack direction="row">
                <For each={item.tags} max={3}>
                  {(tag) => <Badge>{tag}</Badge>}
                </For>
              </Stack>
            </ListItem>
          )}
        </For>
      </List>
      {[1, 2].map((n) => (
        <Text key={String(n)}>Static {n}</Text>
      ))}
    </Stack>
  ),
);

interface Settings {
  city: string;
  units: "c" | "f";
}

export const city = widget<unknown, Settings>(
  {
    id: "city",
    title: "City",
    placements: { "titlebar.trailing": { sizes: ["chip"] } },
    config: "widgets/city.schema.json",
  },
  ({ config }) => (
    <Stack direction="row">
      <Icon name="globe" />
      <Text>{config.city}</Text>
      <Show when={eq(config.units, "f")}>
        <Badge>°F</Badge>
      </Show>
    </Stack>
  ),
);
