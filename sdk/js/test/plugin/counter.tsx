// A plugin whose logic is one logic widget: state, a click, a list keyed by row, an
// interval and a request that may be refused. Its bundle is the JavaScript host's
// fixture (`crates/host/tests/fixtures/counter.js`), kept current by
// test/logic.test.mjs.

import {
  Badge,
  Button,
  List,
  ListItem,
  logic,
  notify,
  RequestError,
  Stack,
  Text,
  useInterval,
  useState,
  widget,
} from "@northlight/widgets";

export const counter = widget(
  { id: "counter", title: "Counter", placements: { "sidebar.top": { sizes: ["s", "m"] } } },
  ({ size }) => {
    const [count, setCount] = useState(0);
    const [ticks, setTicks] = useState(0);
    const [refused, setRefused] = useState<number | undefined>(undefined);
    useInterval(() => setTicks(ticks + 1), 60_000);
    const tell = async () => {
      try {
        await notify(`Pressed ${count} times`);
      } catch (error) {
        setRefused(error instanceof RequestError ? error.code : 0);
      }
    };
    return (
      <Stack>
        <Text tone={count > 0 ? "accent" : "neutral"}>
          Pressed {count} times in {size}
        </Text>
        <Button key="add" onPress={() => setCount(count + 1)}>
          Add
        </Button>
        <Button key="tell" onPress={tell}>
          Tell
        </Button>
        <List>
          {Array.from({ length: count }, (_, i) => (
            <ListItem key={`row-${count - i}`}>
              <Text>Row {count - i}</Text>
            </ListItem>
          ))}
        </List>
        <Text size="small">{ticks} minutes</Text>
        {refused !== undefined && <Badge tone="danger">Refused: {refused}</Badge>}
      </Stack>
    );
  },
);

export const { start, handle } = logic([counter]);
