// Logic widgets for the runtime's unit tests (test/logic.test.mjs), one behaviour each.
// `make` starts a runtime for the named widgets with a test's own host.

import {
  Button,
  Select,
  Show,
  Stack,
  Text,
  TextInput,
  Toggle,
  log,
  logic,
  openModal,
  useConfig,
  useData,
  useEffect,
  useEvent,
  useGrants,
  useInterval,
  useMenu,
  useState,
  useStorage,
  widget,
  type Host,
  type Widget,
} from "@northlight/widgets";

// What the tests call directly, from the same bundle.
export { diff } from "../../src/patch.ts";
export { useState };
export { storage, onCommand, onOmniboxInput, suggest } from "@northlight/widgets";

const placements = { "sidebar.top": { sizes: ["s"] } } as const;

/** Every control with each of its handlers, which log what they got. */
export const controls = widget({ id: "controls", title: "Controls", placements }, () => {
  const [on, setOn] = useState(false);
  return (
    <Stack>
      <Toggle key="on" label="On" on={on} onChange={(next) => setOn(next)} />
      <Select
        key="pick"
        options={[{ key: "a", label: "A" }, { key: "b", label: "B" }]}
        value="a"
        onChange={(key) => log("info", `picked ${key}`)}
      />
      <TextInput
        key="q"
        max={20}
        onChange={(text) => log("info", `changed ${text}`)}
        onSubmit={(text) => log("info", `submitted ${text}`)}
      />
      <Button key="fail" onPress={async () => Promise.reject(new Error("handler failed"))}>
        Fail
      </Button>
    </Stack>
  );
});

/** Effects log when they run and when they are cleaned up. */
export const effects = widget({ id: "effects", title: "Effects", placements }, () => {
  const [count, setCount] = useState(0);
  const [other, setOther] = useState(0);
  useEffect(() => {
    log("info", `effect ${count}`);
    return () => log("info", `cleanup ${count}`);
  }, [count]);
  return (
    <Stack>
      <Button key="count" onPress={() => setCount(count + 1)}>
        {count}
      </Button>
      <Button key="other" onPress={() => setOther(other + 1)}>
        {other}
      </Button>
    </Stack>
  );
});

/** Data, configuration and an interval of 2 s. */
export const sources = widget({ id: "sources", title: "Sources", placements, data: "weather" }, ({ data }) => {
  const weather = useData<{ temp: number }>("weather");
  const config = useConfig<{ city?: string }>();
  useInterval(() => log("info", "tick"), 2000);
  return (
    <Text>
      {config.city ?? "nowhere"}: {weather?.temp ?? "none"} / {(data as unknown as { temp: number } | undefined)?.temp ?? "none"}
    </Text>
  );
});

/** Calls one more hook after its button is pressed. */
export const unordered = widget({ id: "unordered", title: "Unordered", placements }, () => {
  const [more, setMore] = useState(false);
  if (more) {
    useState(1);
  }
  return (
    <Button key="more" onPress={() => setMore(true)}>
      More
    </Button>
  );
});

/** Mistakes the runtime refuses before anything is sent, chosen by configuration. */
export const mistakes = widget({ id: "mistakes", title: "Mistakes", placements }, () => {
  const { mistake } = useConfig<{ mistake: string }>();
  switch (mistake) {
    case "key":
      return (
        <Button key="Add" onPress={() => {}}>
          Add
        </Button>
      );
    case "no-key":
      return <Button onPress={() => {}}>Add</Button>;
    case "show":
      return (
        <Show when={1 as never}>
          <Text>shown</Text>
        </Show>
      );
    case "interval":
      useInterval(() => {}, 999);
      return <Text>fast</Text>;
    default:
      return <Text>fine</Text>;
  }
});

/** Events, grants, the use of a control, a modal and a menu. */
export const iface = widget({ id: "iface", title: "Interface", placements }, () => {
  const [tabs, setTabs] = useState(0);
  const grants = useGrants();
  const menu = useMenu();
  useEvent("tab.created", () => setTabs((count) => count + 1));
  return (
    <Stack>
      <Text>{grants.includes("tabs.read") ? `tabs ${tabs}` : "no tabs.read"}</Text>
      <Button
        key="ask"
        onPress={(use) =>
          openModal(
            "m",
            () => (
              <Button key="yes" onPress={(u) => log("info", `yes ${u.gesture}`)}>
                Yes
              </Button>
            ),
            { use, onClose: (reason) => log("info", `closed ${reason}`) },
          )
        }
      >
        Ask
      </Button>
      <Button key="more" onPress={(use) => menu("more", [{ key: "reset", title: "Reset", onChoose: () => setTabs(0) }], use)}>
        More
      </Button>
    </Stack>
  );
});

/** A count kept in the plugin's storage under `count`. */
export const stored = widget({ id: "stored", title: "Stored", placements }, () => {
  const [count, setCount] = useStorage<number>("count");
  return (
    <Stack>
      <Text>{count === undefined ? "none" : String(count)}</Text>
      <Button key="more" onPress={() => setCount((count ?? 0) + 1)}>
        More
      </Button>
    </Stack>
  );
});

const all: Record<string, Widget> = { controls, effects, sources, unordered, mistakes, iface, stored };

export function make(names: string[], host: Host) {
  return logic(
    names.map((n) => all[n] as Widget),
    host,
  );
}
