// A build error: more than one root element. The build reports it at the element or expression below.

import { Text, widget } from "@northlight/widgets";

export const broken = widget(
  { id: "broken", title: "Broken", placements: { "sidebar.top": { sizes: ["s", "m"] } } },
  () => (
    <>
      <Text>One</Text>
      <Text>Two</Text>
    </>
  ),
);
