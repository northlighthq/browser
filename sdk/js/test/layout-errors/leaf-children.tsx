// A build error: children in a piece, which holds none. The build reports it at the element below.

import { layout, Page, Row, TabList, Window } from "@northlight/widgets/layout";

export const broken = layout("broken", () => (
  <Window>
    <Row>
      {/* @ts-expect-error: a page holds no pieces */}
      <Page>
        <TabList />
      </Page>
    </Row>
  </Window>
));
