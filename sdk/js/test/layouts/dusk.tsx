// A theme's own layout: the address field always in a taller top bar, the sidebar on
// the right whatever the setting, narrower in narrow windows and when compact, and
// widget placements in the bar and the sidebar. The dock stays beside the page.

import {
  Dock,
  Downloads,
  eq,
  Footer,
  layout,
  Match,
  NavButtons,
  Omnibox,
  Page,
  Placement,
  Row,
  Sidebar,
  Spacer,
  Switch,
  TabList,
  TopBar,
  Window,
  Workspaces,
} from "@northlight/widgets/layout";

export const dusk = layout("dusk", ({ settings, window }) => (
  <Window>
    <TopBar height={48}>
      <NavButtons />
      <Placement id="titlebar.leading" />
      <Spacer />
      <Omnibox />
      <Spacer />
    </TopBar>
    <Row>
      <Row>
        <Page />
        <Dock />
      </Row>
      <Switch
        fallback={
          <Sidebar width={320}>
            <Placement id="sidebar.top" />
            <TabList />
            <Footer />
            <Workspaces />
            <Downloads />
          </Sidebar>
        }
      >
        <Match when={eq(window.width, "narrow")}>
          <Sidebar width={200}>
            <TabList />
            <Footer />
          </Sidebar>
        </Match>
        <Match when={settings.compact}>
          <Sidebar width={64}>
            <TabList />
          </Sidebar>
        </Match>
      </Switch>
    </Row>
  </Window>
));
