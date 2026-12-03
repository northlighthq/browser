// A build error: a layout that does not start with the window. The build reports it at the
// layout() call below.

import { layout, Page, Row } from "@northlight/widgets/layout";

export const broken = layout("broken", () => (
  <Row>
    <Page />
  </Row>
));
