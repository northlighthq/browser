// A build error: a prop the component does not have. The build reports it at the element below.

import { layout, Sidebar, TabList, Window } from "@northlight/widgets/layout";

export const broken = layout("broken", () => (
  <Window>
    {/* @ts-expect-error: the side comes from the layout, not a prop */}
    <Sidebar width={248} side="left">
      <TabList />
    </Sidebar>
  </Window>
));
