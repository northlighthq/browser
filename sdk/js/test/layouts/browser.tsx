// The browser's own layout (crates/theme/layouts/default.json) written in JSX: the top
// bar with the navigation and, when the settings put it there, the address field; the
// sidebar on either side, 272 DIP wide or 52 compact; the dock beside or below the page.

import {
  Column,
  Dock,
  Downloads,
  eq,
  Footer,
  layout,
  NavButtons,
  Omnibox,
  Page,
  Row,
  Show,
  Sidebar,
  Spacer,
  TabList,
  TopBar,
  Window,
  Workspaces,
  type LayoutContext,
} from "@northlight/widgets/layout";

function Side({ settings }: LayoutContext) {
  const pieces = (
    <>
      <Show when={eq(settings.address_bar, "sidebar")}>
        <Omnibox />
      </Show>
      <TabList />
      <Footer />
      <Workspaces />
      <Downloads />
    </>
  );
  return (
    <Show when={settings.compact} fallback={<Sidebar width={272}>{pieces}</Sidebar>}>
      <Sidebar width={52}>{pieces}</Sidebar>
    </Show>
  );
}

export const browser = layout("default", (context) => (
  <Window>
    <TopBar height={40}>
      <NavButtons />
      <Spacer />
      <Show when={eq(context.settings.address_bar, "top")}>
        <Omnibox />
      </Show>
      <Spacer />
    </TopBar>
    <Row>
      <Show when={eq(context.settings.sidebar_side, "left")}>
        <Side {...context} />
      </Show>
      <Show
        when={eq(context.settings.dock_side, "right")}
        fallback={
          <Column>
            <Page />
            <Dock />
          </Column>
        }
      >
        <Row>
          <Page />
          <Dock />
        </Row>
      </Show>
      <Show when={eq(context.settings.sidebar_side, "right")}>
        <Side {...context} />
      </Show>
    </Row>
  </Window>
));
