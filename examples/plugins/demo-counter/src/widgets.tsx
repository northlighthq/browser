// The demo plugin's widget: a counter with a button, a line that counts the tabs opened
// while the plugin runs (when it may read tabs), a button that asks for a notification
// and a menu. Every request can be refused; the widget says what happened.
//
// Build (from the repository root):
//   node sdk/js/bin/build.mjs --out examples/plugins/demo-counter/build \
//     --logic examples/plugins/demo-counter/src/logic.tsx \
//     examples/plugins/demo-counter/src/widgets.tsx

import {
  Badge,
  Button,
  RequestError,
  Stack,
  Text,
  notify,
  useEvent,
  useGrants,
  useMenu,
  useState,
  widget,
} from "@northlight/widgets";

/** What a refused request's code means to the user. */
function refusal(error: unknown): string {
  if (!(error instanceof RequestError)) return "failed";
  switch (error.code) {
    case 403:
      return "not allowed: grant notify";
    case 429:
      return "too many, try again";
    case 501:
    case 503:
      return `not available yet (${error.code})`;
    default:
      return `refused (${error.code})`;
  }
}

export const counter = widget(
  {
    id: "counter",
    title: "Demo counter",
    placements: { "sidebar.top": { sizes: ["s", "m"] }, "sidebar.bottom": { sizes: ["s", "m"] } },
    default_placement: { placement: "sidebar.top", size: "s" },
  },
  () => {
    const [count, setCount] = useState(0);
    const [tabs, setTabs] = useState(0);
    const [notice, setNotice] = useState<string | undefined>(undefined);
    const grants = useGrants();
    const menu = useMenu();
    useEvent("tab.created", () => setTabs((n) => n + 1));

    const tell = async () => {
      setNotice("sending…");
      try {
        await notify(`The counter is at ${count}`);
        setNotice("sent");
      } catch (error) {
        setNotice(refusal(error));
      }
    };

    return (
      <Stack gap="small">
        <Text tone={count > 0 ? "accent" : "neutral"}>Count: {count}</Text>
        <Stack direction="row" gap="small">
          <Button key="add" tone="accent" onPress={() => setCount((n) => n + 1)}>
            +1
          </Button>
          <Button key="notify" onPress={tell}>
            Notify me
          </Button>
          <Button
            key="more"
            onPress={(use) =>
              menu(
                "more",
                [
                  { key: "reset", title: "Reset counter", disabled: count === 0, onChoose: () => setCount(0) },
                  { key: "reset-tabs", title: "Reset tab count", disabled: tabs === 0, onChoose: () => setTabs(0) },
                ],
                use,
              )
            }
          >
            More
          </Button>
        </Stack>
        <Text size="small">
          {grants.includes("tabs.read") ? `Tabs opened: ${tabs}` : "Grant tabs.read to count tabs"}
        </Text>
        {notice !== undefined && <Badge tone={notice === "sent" ? "positive" : "warning"}>Notify: {notice}</Badge>}
      </Stack>
    );
  },
);
