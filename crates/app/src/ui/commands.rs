//! Browser commands, as sent by the UI page or produced by keyboard shortcuts.

use crate::developer::dock::DockSide;
use crate::input::actions::Action;
use crate::input::keymap::Gesture;
use crate::input::menus::MenuTarget;
use crate::input::regions::Region;
use crate::navigation::bookmarks::{Node, Rule};
use crate::navigation::search::EngineId;
use crate::security::permissions::Permission;
use crate::security::relaunch::ProgramLinks;
use crate::security::shield::lists::FilterList;
use crate::security::site_data::{PermissionState, SiteContext};
use crate::security::sitecard::{CardKind, StorageType};
use crate::settings::{AddressBar, NewTabPosition, SidebarSide};
use crate::ui::theme::{Accent, Corners, Density};
use crate::workspace::saved_session::files::RestoreMode;
use crate::workspace::session::ContainerId;
use crate::workspace::spaces::{Color, GroupId, Icon, LinkTabs, WorkspaceId};
use crate::workspace::tabs::{SelectMode, TabId};
#[cfg(test)]
use plugins::events::EventKind;
use serde::{Deserialize, Serialize};

/// The answer to the offer of the tabs of earlier runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "snake_case")]
pub enum SessionAnswer {
    /// Opens them (after an unlock of the Passwords keyring they are sealed to), asleep
    /// except the one that was shown.
    Restore,
    /// Removes them.
    Discard,
    /// Keeps them for the next start; the settings still offer them in this run.
    Later,
}

/// What a plugin's control sent: a button or menu item, a switch's new state, a
/// select's option or a text field's text.
#[derive(Debug, PartialEq, Eq, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum PluginInput {
    Press {},
    Toggle { on: bool },
    Select { option: String },
    Text { text: String },
}

#[derive(Debug, PartialEq, Eq, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum Command {
    /// Persistent query: the UI receives every state change through it.
    Subscribe,
    NewTab,
    /// Opens a new tab in a private session of its own (see `session::Session`).
    NewPrivateTab,
    /// Opens a new private tab in a new group; tabs added to the group share its session.
    NewPrivateGroup,
    /// Opens a new tab at the end of a group, in the group's session when it is private.
    NewTabInGroup {
        group: GroupId,
    },
    /// Opens a new tab in a container. A protected container is refused (see
    /// `session::Containers::unlock`) and the UI shows why.
    NewContainerTab {
        container: ContainerId,
    },
    /// Adds a container with a default name and colour.
    NewContainer,
    RenameContainer {
        id: ContainerId,
        name: String,
    },
    SetContainerColor {
        id: ContainerId,
        color: Color,
    },
    /// Changes what a protected container keeps sealed (only "cookies" to
    /// "everything"); it applies from the container's next lock.
    SetContainerProtection {
        id: ContainerId,
        protection: crate::workspace::session::Protection,
    },
    /// Saves the downloads of container `id`'s tabs in `path` (absolute, checked before
    /// it is set; taken only on throwaway profiles, where automated tests run), or in
    /// the browser's download folder when `None`.
    SetContainerDownloadDir {
        id: ContainerId,
        path: Option<String>,
    },
    /// Forgets a container and closes its tabs; its data is removed at the next start.
    DeleteContainer {
        id: ContainerId,
    },
    /// Makes new tabs of a workspace open in `container` (`None`: the default session).
    SetWorkspaceContainer {
        id: WorkspaceId,
        container: Option<ContainerId>,
    },
    /// Removes one of the browser's messages (see `UiState::notices`): `id`, or the one
    /// shown first when it is absent.
    DismissNotice {
        #[serde(default)]
        id: Option<u32>,
    },
    /// Answers the offer to bring back the tabs a protected container had open when it
    /// was last locked or the browser closed: `restore` opens them; otherwise they stay
    /// sealed and are offered again at the next unlock.
    RestoreContainerTabs {
        container: ContainerId,
        restore: bool,
    },
    /// Answers the offer to bring back the tabs of earlier runs.
    RestoreSession {
        answer: SessionAnswer,
    },
    /// When the tabs of the last run are offered again; `never` also removes what was
    /// kept.
    SetRestoreMode {
        mode: RestoreMode,
    },
    /// Answers the question about link `id` another program handed over: `open` opens
    /// it, marked, in the group of such tabs. The address is the browser's: the page
    /// names only the question.
    AnswerProgramLink {
        id: u32,
        open: bool,
    },
    /// What links from other programs do: ask first, open, or refuse.
    SetProgramLinks {
        mode: ProgramLinks,
    },
    /// At most this many links from other programs a minute
    /// (`relaunch::MIN_PER_MINUTE..=relaunch::MAX_PER_MINUTE`).
    SetProgramLinksPerMinute {
        limit: u32,
    },
    /// Hides the notice that the browser started in safe mode after failed starts;
    /// `start_normally` forgets those starts, so the next start is a normal one.
    DismissCrashLoop {
        start_normally: bool,
    },
    /// Opens `url` (already a URL, not address-bar input) in a new tab.
    OpenTab {
        url: String,
    },
    /// Closes tab `id`; with `None` (Ctrl+W), the selection, or the active tab when
    /// nothing is selected.
    CloseTab {
        id: Option<TabId>,
    },
    /// Closes the tab of the escape chord's lock card without running its page's
    /// `beforeunload` handler.
    CloseTabUnprompted,
    /// Shows a tab. With `focus` false the keyboard focus stays where it is: a press on
    /// a tab row activates it at once, and moving the focus to the page then would
    /// release the mouse capture of the press and cancel a drag that starts with it.
    Activate {
        id: TabId,
        focus: bool,
    },
    /// Places a tab just before `before` (`None`: at the end of the list), in
    /// `workspace` (`None`: the one it is in) and in `group` (`None`: in no group). One
    /// command covers reordering, grouping and moving tabs between workspaces.
    MoveTab {
        id: TabId,
        before: Option<TabId>,
        workspace: Option<WorkspaceId>,
        group: Option<GroupId>,
    },
    /// Places tabs `ids` (a dropped stack, at most `tabs::MAX_STACK`), in that order,
    /// just before `before` (`None`: at the end of the list), in `workspace` and `group`
    /// as `MoveTab` places one tab; pinned tabs are unpinned first. Tabs that may not
    /// join `group` stay where they are (see `spaces::stack_landing`). The stack becomes
    /// the selection.
    MoveTabs {
        ids: Vec<TabId>,
        before: Option<TabId>,
        workspace: Option<WorkspaceId>,
        group: Option<GroupId>,
    },
    /// Opens a new window showing a new tab.
    NewWindow,
    /// Moves tabs `ids` (at most `tabs::MAX_STACK`), in that order, into a new window.
    /// With `screen`, a point on the screen in DIP where dragged tabs were let go
    /// outside every window, the new window's top left corner is placed near it.
    MoveTabsToNewWindow {
        ids: Vec<TabId>,
        screen: Option<(i32, i32)>,
    },
    /// The sidebar started dragging tabs `ids` (at most `tabs::MAX_STACK`) of its
    /// window, or picked up more on the way; another window's sidebar may take them
    /// with `MoveTabs`.
    StartTabDrag {
        ids: Vec<TabId>,
    },
    /// The sidebar's tab drag ended. With `screen`, a point on the screen in DIP where
    /// the tabs were let go outside the window, they move to a new window there unless
    /// another window's sidebar took them.
    EndTabDrag {
        screen: Option<(i32, i32)>,
    },
    /// Changes the selection of several tabs with a click on tab `id` (see
    /// `tabs::Selection::click`).
    SelectTab {
        id: TabId,
        mode: SelectMode,
    },
    /// Ends the selection of several tabs (Escape, a click elsewhere).
    ClearSelection,
    /// Closes tabs `ids` (at most `tabs::MAX_STACK`), showing first the nearest tab
    /// that stays when the active tab is among them.
    CloseTabs {
        ids: Vec<TabId>,
    },
    /// Closes the unpinned tabs of the workspace on screen ("Clear" under the pinned
    /// tabs); a notice offers to reopen them for a few seconds.
    ClearTabs,
    /// Pins a tab (listed above the other tabs) or unpins it.
    SetPinned {
        id: TabId,
        pinned: bool,
    },
    NextTab,
    PreviousTab,
    /// Creates a workspace with one new tab and shows it.
    NewWorkspace,
    /// Bookmarks the page of tab `id`, or removes its bookmark (see `bookmarks`).
    ToggleBookmark {
        id: TabId,
    },
    /// Bookmarks the page of tab `id` unless it is, and opens the bookmark card for it
    /// in the UI page, where it is filed or removed (Ctrl+D, ADR 0069).
    BookmarkCard {
        id: TabId,
    },
    /// Bookmarks the page of tab `id` at the top of bookmark folder `folder` (none: the
    /// top level), or moves its bookmark there (ADR 0069).
    BookmarkTab {
        id: TabId,
        folder: Option<String>,
    },
    /// Sets what the user can change of the bookmark of `url`; values that cannot be
    /// kept are dropped as when the settings are read.
    EditBookmark {
        url: String,
        title: String,
        colour: Option<String>,
        icon: Option<String>,
        tags: Vec<String>,
        note: String,
        favourite: bool,
        workspace: Option<String>,
    },
    /// Moves bookmarks and folders, in their order, into `folder` (none: the top level)
    /// before `before` (none: at the end).
    MoveBookmarks {
        nodes: Vec<Node>,
        folder: Option<String>,
        before: Option<Node>,
    },
    /// Removes bookmarks, and folders with everything in them.
    RemoveBookmarks {
        nodes: Vec<Node>,
    },
    /// Makes a bookmark folder at the end of `parent`, or a smart folder with `rule`.
    NewBookmarkFolder {
        name: String,
        parent: Option<String>,
        rule: Option<Rule>,
    },
    /// Sets what the user can change of bookmark folder `id`.
    EditBookmarkFolder {
        id: String,
        name: String,
        colour: Option<String>,
        icon: Option<String>,
        workspace: Option<String>,
        rule: Option<Rule>,
    },
    /// Closes or opens bookmark folder `id` in the sidebar.
    SetBookmarkFolderCollapsed {
        id: String,
        collapsed: bool,
    },
    /// Opens the bookmarks of folder `id` as a new tab group named after it.
    OpenBookmarkFolder {
        id: String,
    },
    /// Asks for a bookmark file (the format every browser exports) and imports it into
    /// a new folder named `folder` at the end of the top level (ADR 0069).
    ImportBookmarkFile {
        folder: String,
    },
    /// Asks where to save the bookmarks as a bookmark file, and saves them there.
    ExportBookmarkFile,
    /// Adds a workspace named and coloured after `container`, whose new tabs open in
    /// it, and switches to it.
    NewContainerWorkspace {
        container: ContainerId,
    },
    /// Shows a workspace. With `focus` false the keyboard focus stays in the UI, as when
    /// a dragged tab rests on the workspace (see `Activate`).
    SwitchWorkspace {
        id: u32,
        focus: bool,
    },
    /// Switches to the workspace at `index` (0-based, in creation order), if it exists.
    SwitchWorkspaceAt {
        index: usize,
    },
    /// Shows the tab at `index` (0-based) of the workspace on screen in the sidebar's
    /// order, pinned tabs first; `None` shows the last one. Nothing if there is none.
    ActivateTabAt {
        index: Option<usize>,
    },
    RenameWorkspace {
        id: u32,
        name: String,
    },
    /// Removes a workspace and closes its tabs. The last workspace cannot be removed.
    DeleteWorkspace {
        id: WorkspaceId,
    },
    /// Moves a workspace just before `before`, or to the end when it is `None`.
    MoveWorkspace {
        id: WorkspaceId,
        before: Option<WorkspaceId>,
    },
    StyleWorkspace {
        id: WorkspaceId,
        icon: Icon,
        color: Color,
    },
    /// Puts a tab in a new group of its own.
    NewGroup {
        tab: TabId,
    },
    RenameGroup {
        id: GroupId,
        name: String,
    },
    SetGroupColor {
        id: GroupId,
        color: Color,
    },
    SetGroupCollapsed {
        id: GroupId,
        collapsed: bool,
    },
    /// Moves a group with all its tabs, in order, just before tab `before` (`None`: at
    /// the end of the list), in `workspace` (`None`: the one it is in).
    MoveGroup {
        id: GroupId,
        before: Option<TabId>,
        workspace: Option<WorkspaceId>,
    },
    /// Dissolves a group; its tabs stay where they are.
    Ungroup {
        id: GroupId,
    },
    /// Closes every tab of a group.
    CloseGroup {
        id: GroupId,
    },
    /// Shows tab `id` next to the active tab.
    SplitWith {
        id: TabId,
    },
    CloseSplit,
    /// Moves the split between the two pages to the pointer's screen position (`None`:
    /// back to the middle). The only command the split view divider may send.
    DragSplit {
        screen_x: Option<i32>,
    },
    /// Opens the active tab's DevTools in the dock, or closes them when they are on
    /// screen. Refused, with a notice, on the real profile (see `dock`).
    ToggleDevTools,
    /// Closes the DevTools on screen (the dock's close button).
    CloseDevTools,
    /// Moves the dock to the right of the pages or below them.
    SetDockSide {
        side: DockSide,
    },
    /// Moves the dock's splitter to the pointer's screen position (`None`: back to the
    /// default size); only the coordinate across the splitter counts.
    DragDock {
        screen: Option<(i32, i32)>,
    },
    /// Raw address-bar input; resolved by `omnibox::resolve`.
    Navigate {
        input: String,
    },
    Back,
    Forward,
    Reload,
    /// Reloads the active tab and everything its page loads from the network, never
    /// from the cache.
    ReloadBypassingCache,
    Stop,
    /// Loads the search engine's start page (`omnibox::HOME_URL`) in the active tab.
    Home,
    FocusAddressBar,
    /// Opens the find bar in the UI.
    FocusFind,
    /// The UI page's part of F6 or Shift+F6 (`forward`, see `regions`): the region of
    /// the UI page that has the keyboard focus, if one has it, and the regions of the
    /// UI page that are open. The browser adds the page and the dock and moves the
    /// focus.
    CycleRegions {
        forward: bool,
        current: Option<Region>,
        open: Vec<Region>,
    },
    /// The UI page's answer to the browser's `hints-collect` (see `link_hints`): how
    /// many of its elements it labels.
    HintTargets {
        count: u32,
    },
    /// The user clicked while link hints were shown: they go away.
    CancelHints,
    /// Prints the active tab's page, which saves it as a PDF in the download folder once
    /// the user agrees (`shell::handlers::print`, ADR 0043).
    Print,
    /// Finds `text` in the active tab; `next` continues the current search instead of
    /// starting a new one, `forward` picks the direction.
    Find {
        text: String,
        forward: bool,
        next: bool,
    },
    /// Ends the search in the active tab and clears its highlights.
    StopFind,
    ZoomIn,
    ZoomOut,
    ZoomReset,
    /// Reopens the most recently closed tab.
    ReopenClosedTab,
    /// Mutes or unmutes a tab's audio.
    SetMuted {
        id: TabId,
        muted: bool,
    },
    /// Marks a tab "keep active", so the memory governor never freezes, compresses or
    /// discards it (a sleeping tab is woken), or removes the mark.
    SetKeepActive {
        id: TabId,
        keep: bool,
    },
    /// Narrows the sidebar to icons, or widens it back.
    SetCompact {
        compact: bool,
    },
    /// Shows the compact sidebar wide over the pages while the pointer is on it, or
    /// compact again; ignored while the sidebar is not compact.
    PeekSidebar {
        peek: bool,
    },
    /// Lets plugins draw the pieces of the interface the user accepted for them, or
    /// turns every replacement off (the escape chord's lock card).
    SetReplacements {
        enabled: bool,
    },
    /// Minimizes the window (the top bar's own window buttons, where the window has no
    /// frame of its own).
    MinimizeWindow,
    /// Maximizes the window, or restores it when it is maximized.
    ToggleMaximizeWindow,
    /// Closes the window, as its frame's close button would.
    CloseWindow,
    /// Closes every window and ends the browser, keeping the tabs of all windows for the
    /// next start as closing the last window does.
    Quit,
    /// Puts the address bar and the navigation buttons in the sidebar or above the pages.
    SetAddressBar {
        position: AddressBar,
    },
    /// Makes the appearance controls' choices that are given (accent colour, density,
    /// corners, glass) as overrides of the theme; `None` leaves a control as it is.
    SetAppearance {
        accent: Option<Accent>,
        density: Option<Density>,
        corners: Option<Corners>,
        glass: Option<bool>,
    },
    /// Puts the sidebar on the left or the right of the window.
    SetSidebarSide {
        side: SidebarSide,
    },
    /// Puts the sidebar's new tab row above the tabs or after the last one.
    SetNewTabPosition {
        position: NewTabPosition,
    },
    /// Chooses where links opened from a tab go (see `spaces::link_landing`).
    SetLinkTabs {
        links: LinkTabs,
    },
    /// Chooses what a page's request for files shows: the upload menu or the system's
    /// file chooser.
    SetFileChooser {
        chooser: crate::settings::FileChooser,
    },
    /// Turns the address's tints while the pointer is over the bar on or off.
    SetAddressColours {
        on: bool,
    },
    /// Asks for address-bar suggestions for what the user is typing (empty: none).
    Suggest {
        input: String,
    },
    /// Chooses row `index` of a plugin's address-bar suggestions (keyword or prefix mode:
    /// of the plugin's rows; live input: of the whole list); the browser looks the row
    /// up in what it showed.
    ChooseSuggestion {
        index: u32,
    },
    /// Sends the UI page this session's history matching `query` (every page for an
    /// empty one), most recent first, for the history sheet.
    ListHistory {
        query: String,
    },
    /// Forgets the visit to `url` in this session's history.
    ForgetVisit {
        url: String,
    },
    /// Forgets this session's whole history.
    ClearHistory,
    /// Sends the UI page the open tabs of the user's other devices, as sync last
    /// brought them (a `remote_tabs` message), for the history sheet.
    ListRemoteTabs,
    /// Switches between the dark and the light theme.
    SetTheme {
        light: bool,
    },
    /// Chooses an installed theme by its id (`ui::theme`); the user's overrides stay.
    ChooseTheme {
        id: String,
    },
    /// Overrides `token` (its name in `theme.json`) in the light or dark variant with
    /// `value`, written as `theme.json` writes it (JSON text), or removes the override
    /// with `None`. Refused, naming the variant, the token and the rule, when the look
    /// would break a rule.
    SetThemeOverride {
        light: bool,
        token: String,
        value: Option<String>,
    },
    /// Removes every override of both variants: the chosen theme as it is.
    ResetThemeOverrides,
    /// Writes the theme as it looks, the chosen theme with the overrides, as a
    /// `theme.json` named `name` to the download folder.
    ExportTheme {
        name: String,
    },
    /// The system asks for reduced motion, or no longer does (the UI page reports it):
    /// the browser's own fades then switch at once.
    SetReducedMotion {
        reduced: bool,
    },
    /// The system asks for more contrast (`prefers-contrast: more` or forced colours), or
    /// no longer does (the UI page reports it): the high contrast theme replaces the
    /// chosen one while `SetFollowSystemContrast` allows it.
    SetSystemContrast {
        more: bool,
    },
    /// Whether the high contrast theme replaces the chosen one while the system asks.
    SetFollowSystemContrast {
        follow: bool,
    },
    /// Follows the system's light or dark preference (the UI page reports it with
    /// `SetTheme`), or keeps the chosen theme.
    SetFollowSystemTheme {
        follow: bool,
    },
    /// Opens the settings over the page area, or closes them.
    SetSettingsOpen {
        open: bool,
    },
    /// Makes `engine` the default search engine.
    SetSearchEngine {
        engine: EngineId,
    },
    /// Adds a search engine (`id` is `None`) or changes the custom engine `id`. The
    /// browser validates it (`search::CustomEngine::check`) and answers the query with
    /// the problem when it is refused.
    SaveSearchEngine {
        id: Option<u32>,
        name: String,
        search_url: String,
        suggest_url: Option<String>,
        keyword: Option<String>,
    },
    /// Removes a custom engine; if it was the default, the built-in default takes over.
    RemoveSearchEngine {
        id: u32,
    },
    /// Turns suggestions from the search engine on or off (see `suggest`).
    SetRemoteSuggestions {
        enabled: bool,
    },
    SetAdBlocking {
        enabled: bool,
    },
    /// Replaces the privacy choices (Settings, Privacy). Component updates take effect at
    /// the next start; the rest at once, in every session.
    SetPrivacy {
        privacy: crate::security::privacy::Choices,
    },
    /// Uses a filter list from the catalog, or stops using it.
    SetFilterList {
        list: FilterList,
        enabled: bool,
    },
    /// Turns scriptlets on (which downloads uBlock Origin's code and turns on its lists)
    /// or off (which removes the downloaded code).
    SetScriptlets {
        enabled: bool,
    },
    /// Downloads the enabled filter lists now.
    UpdateFilterLists,
    /// Allows ads on the active tab's site for this session (and reloads it), or blocks
    /// them there again.
    SetSiteAllowed {
        allowed: bool,
    },
    /// Saves downloads in `path` (absolute, checked before it is set; taken only on
    /// throwaway profiles, where automated tests run), or in the system's folder when
    /// `None`.
    SetDownloadDir {
        path: Option<String>,
    },
    /// Opens the system's folder chooser for the download folder of `container`, or
    /// the browser's when `None`; the folder chosen is checked, then set, or the
    /// settings say why not.
    ChooseDownloadDir {
        #[serde(default)]
        #[cfg_attr(test, ts(optional))]
        container: Option<ContainerId>,
    },
    /// Memory budget of the tab governor in MiB (Linux), or the default when `None`.
    SetMemoryBudget {
        #[cfg_attr(test, ts(type = "number | null"))]
        mib: Option<u64>,
    },
    /// Turns an option of the Chromium catalog (`system::flags`) on or off, or back to
    /// its default (`None`). Features apply at the next start, preferences at once; an id
    /// that is not in the catalog is refused, with the reason when it is a refused one.
    SetChromiumOption {
        id: String,
        on: Option<bool>,
    },
    /// Puts every Chromium option back to its default.
    ResetChromiumOptions,
    /// Asks about or refuses links to other programs of `scheme` (lowercase), or puts it
    /// back to its default (`None`); only a policy that differs from the default is kept
    /// (`navigation::external`).
    SetExternalScheme {
        scheme: String,
        policy: Option<crate::navigation::external::SchemePolicy>,
    },
    /// Grants or revokes a capability its manifest lists to an unpacked plugin
    /// (`--load-plugin`, throwaway profiles only); sensitive capabilities are refused,
    /// and so is any installed plugin (its grants change through `Plugins`, by consent).
    PluginGrant {
        plugin: String,
        capability: String,
        granted: bool,
    },
    /// Installed plugins: installing a package file, the install card and the
    /// hold-to-confirm sheets, and each plugin's page.
    Plugins {
        action: PluginAction,
    },
    /// Places a copy of a plugin's widget; the browser checks the placement and size
    /// against the widget's file and the placement's limits.
    PlacePluginWidget {
        plugin: String,
        widget: String,
        placement: String,
        size: String,
    },
    /// Moves or resizes a placed copy of a plugin's widget.
    ChangePluginWidget {
        instance_key: String,
        placement: String,
        size: String,
    },
    RemovePluginWidget {
        instance_key: String,
    },
    /// Control `key` of a plugin's widget copy `instance_key`, or of the plugin modal
    /// on surface use `modal`, was used. Only keys the copy or modal last drew reach
    /// the plugin.
    PluginAction {
        #[serde(default)]
        instance_key: Option<String>,
        #[serde(default)]
        modal: Option<u32>,
        key: String,
        value: PluginInput,
    },
    /// The height plugin modal `token` was drawn at (DIP); the browser places it.
    LayoutPluginModal {
        token: u32,
        height: i32,
    },
    /// Plugin modal `token` was closed by the user (Escape, its close button, a click
    /// outside it, the focus leaving it).
    ClosePluginModal {
        token: u32,
        #[serde(default)]
        refocus: bool,
    },
    /// The control plugin menu `token` opens from is at `anchor` (x, y, width, height
    /// in the UI page's document, or the top bar's when `top_bar`, in DIP).
    OpenPluginMenu {
        token: u32,
        anchor: (i32, i32, i32, i32),
        #[serde(default)]
        top_bar: bool,
    },
    /// Changes one of a plugin's settings to `value`, JSON text checked against the
    /// plugin's schema.
    PluginSetting {
        plugin: String,
        key: String,
        value: String,
    },
    /// The user's answer for a host one of a plugin's settings names (`net:user`).
    PluginHost {
        plugin: String,
        host: String,
        allow: bool,
    },
    /// Turns one of the event kinds a plugin subscribed to on or off; an installed
    /// plugin's switch is kept in its install record.
    PluginEvent {
        plugin: String,
        kind: String,
        on: bool,
    },
    /// Lets a plugin holding `containers.protected` see the protected container
    /// `container` (`allowed`), or stops it (ADR 0065). An installed plugin's switch is
    /// kept in its install record; allowing asks to unlock the Passwords keyring so the
    /// plugin-set seal stays current, and is refused without the grant or for a
    /// container that is not protected. Turning one off is never refused.
    PluginContainer {
        plugin: String,
        container: ContainerId,
        allowed: bool,
    },
    /// Turns one of a plugin's filter lists (`lists/<id>`) or request rule files
    /// (`rules/<id>`) on or off; the switch is kept in the settings.
    PluginList {
        plugin: String,
        key: String,
        on: bool,
    },
    /// Turns the shortcut a plugin suggests for its `command` on or off; the answer is
    /// kept in the settings with the chord it was given for.
    PluginHotkey {
        plugin: String,
        command: String,
        on: bool,
    },
    /// Accepts (`accepted`) or takes back the piece of the interface `piece` (ADR 0032)
    /// for a plugin whose manifest replaces it; the answer is kept in the settings.
    PluginPiece {
        plugin: String,
        piece: String,
        accepted: bool,
    },
    /// Pauses (`paused`) a plugin on the site `site` (an exact host, as the lock card
    /// shows it), or lets it act there again: its lists, rules, styles and scripts do
    /// nothing in pages of that site from their next load. Kept in the settings.
    PluginPause {
        plugin: String,
        site: String,
        paused: bool,
    },
    /// Dismisses a plugin's notice, or chooses its button for `command`.
    PluginNotice {
        id: u32,
        command: Option<String>,
    },
    CancelDownload {
        id: u32,
    },
    /// Pauses a running download (`pause`), or resumes a paused or interrupted one.
    PauseDownload {
        id: u32,
        pause: bool,
    },
    /// Opens the download directory in the file manager.
    ShowDownloads,
    /// Opens a finished download in a new tab (never with another program: nothing
    /// downloaded is executed).
    OpenDownload {
        id: u32,
    },
    /// Deletes a finished or canceled download's file and removes it from the list.
    DeleteDownload {
        id: u32,
    },
    /// Gives the UI page a file for each finished download it does not hold yet
    /// (`held`), so that it can drag them out of the downloads sheet (see
    /// `shell::download_drag`).
    LendDownloads {
        held: Vec<u32>,
    },
    /// The user acted on upload menu `token`, which a page's request for files opened
    /// (see `shell::upload_menu`).
    UploadMenu {
        token: u32,
        action: UploadAction,
    },
    /// The size of upload menu `token` as the UI page drew it (DIP).
    LayoutUploadMenu {
        token: u32,
        size: (i32, i32),
    },
    /// Answers a page dialog or permission request; `text` is a `prompt()` reply. With
    /// `remember`, a permission request's answer is remembered for the site (see
    /// `security::permissions`).
    AnswerPrompt {
        id: u32,
        accept: bool,
        text: String,
        #[serde(default)]
        remember: bool,
    },
    /// Answers step `generation` of the active tab's WebAuthn request (ADR 0073).
    AnswerWebAuthn {
        request: i32,
        generation: i32,
        answer: WebAuthnAnswer,
    },
    /// Answers a scam warning (`docs/adr/0033-scam-prevention.md`).
    AnswerWarning {
        id: u32,
        answer: crate::security::scam::WarningAnswer,
    },
    /// Replaces the scam-protection choices (Settings, Security); they apply at once.
    SetScamProtection {
        scam: crate::security::scam::Choices,
    },
    /// Quits and starts the browser again with this start's switches, so that changed
    /// Chromium components apply (Settings, Privacy).
    RestartBrowser,
    /// Turns the daily check for a newer release on or off (Settings, Privacy).
    SetUpdateCheck {
        enabled: bool,
    },
    /// Hides the update notice until the next check or start (see `UiState::update`).
    DismissUpdateNotice,
    /// Replaces the SponsorBlock choices (Settings, SponsorBlock); they apply at once.
    SetSponsorBlock {
        sponsorblock: crate::media::sponsorblock::Choices,
    },
    /// Reopens the tabs a "Clear" closed (its notice's Undo).
    UndoClear {
        notice: u32,
    },
    /// Sets SponsorBlock's time-saved totals back to zero.
    ResetSponsorBlockStats,
    /// Runs a bindable action, as a hotkey or a menu entry bound to it does. Actions
    /// that need data only a gesture supplies (the clipboard) are refused.
    RunAction {
        action: Action,
    },
    /// A sidebar gesture the UI page recognised; the browser runs its binding.
    /// `clipboard` is the clipboard's text, which the UI page reads while handling the
    /// gesture, and only when the gesture is bound to an action that needs it. It is
    /// never logged or passed on in events.
    Gesture {
        gesture: Gesture,
        clipboard: Option<String>,
    },
    /// Takes the next key pressed in the UI as a new shortcut for `action` (Escape
    /// cancels), or with `None` stops waiting for one. While waiting, keys pressed in
    /// the UI run no shortcut.
    RecordShortcut {
        action: Option<Action>,
    },
    /// Adds `chord` (`Ctrl+Shift+T`) to `action`. A chord another action has is
    /// refused unless `replace`, which takes it from that action.
    BindShortcut {
        action: Action,
        chord: String,
        replace: bool,
    },
    /// Turns caret browsing on or off in every session (Settings, or the answer to
    /// F7's question).
    SetCaretBrowsing {
        on: bool,
    },
    /// Whether F7 asks before turning caret browsing on.
    SetCaretBrowsingAsk {
        ask: bool,
    },
    /// When animated new tab page backgrounds move (ADR 0071).
    SetLandingMotion {
        motion: crate::landing::Motion,
    },
    /// Opens a new tab whose page starts in edit mode, closing the settings.
    CustomizeNewTab,
    /// Turns Vim mode on or off (see `vim`).
    SetVimMode {
        on: bool,
    },
    /// Binds Vim keys `keys` (one or two characters) to `action`; with `replace`, takes
    /// them from the action that has them.
    BindVimKeys {
        action: Action,
        keys: String,
        replace: bool,
    },
    /// Removes Vim keys `keys` from `action`.
    UnbindVimKeys {
        action: Action,
        keys: String,
    },
    /// Restores the default Vim keys of `action`, or of every action.
    ResetVimKeys {
        action: Option<Action>,
    },
    /// Removes `chord` from `action`.
    UnbindShortcut {
        action: Action,
        chord: String,
    },
    /// Restores the default shortcuts of `action`, or of every action when `None`.
    ResetShortcuts {
        action: Option<Action>,
    },
    /// Binds a sidebar gesture to an action, or turns it off with `None`.
    SetGesture {
        gesture: Gesture,
        action: Option<Action>,
    },
    /// Opens the context menu for `target`, at `x`, `y` in the UI page (DIP), or in the
    /// top bar's document when `top_bar`.
    OpenMenu {
        target: MenuTarget,
        x: i32,
        y: i32,
        #[serde(default)]
        top_bar: bool,
    },
    /// Runs item `item` of menu `menu` (see `menus::Built`); the menu closes.
    ChooseMenuItem {
        menu: u32,
        item: u32,
    },
    /// Menu `menu` was closed without a choice. With `refocus` (Escape, Tab) the
    /// keyboard focus goes back to the view the menu was opened from.
    CloseMenu {
        menu: u32,
        #[serde(default)]
        refocus: bool,
    },
    /// The sizes of menu `menu`'s panels as the UI page drew them on the surface, in
    /// DIP: the root, and every submenu (see `MenuMeasure`). The browser places them.
    LayoutMenu {
        menu: u32,
        root: (i32, i32),
        subs: Vec<MenuMeasure>,
    },
    /// The submenus of menu `menu` open now, by path (see `MenuMeasure`): the surface
    /// covers the root and these.
    MenuPanels {
        menu: u32,
        open: Vec<Vec<u32>>,
    },
    /// The UI page has drawn surface use `token` (see `UiSurface`); it can be shown.
    /// `veil` is the backdrop it drew, as a JPEG `data:` URL, shown over the surface until
    /// the surface has drawn at its size (`SurfaceDrawn`).
    ShowSurface {
        token: u32,
        #[serde(default)]
        veil: Option<String>,
    },
    /// The UI page has drawn its first frame with the first state, and the top bar its
    /// own: the startup cover over the window lifts.
    UiDrawn,
    /// The surface has drawn use `token` at its size on the window: the veil goes.
    SurfaceDrawn {
        token: u32,
    },
    /// Surface use `token` has finished its closing animation; the surface is put away.
    ReleaseSurface {
        token: u32,
    },
    /// Shows the address-bar suggestions below the top bar's address field, over the
    /// page: `area` in the top bar's document (DIP), or `None` to hide them.
    PlaceDropdown {
        area: Option<(i32, i32, i32, i32)>,
    },
    /// Opens the shield or lock card of the active tab's page from the icon at
    /// `anchor`, below the address field at `field` (x, y, width, height in the UI
    /// page's document, or the top bar's when `top_bar`, in DIP). The card describes
    /// whatever page the tab shows then.
    OpenSiteCard {
        card: CardKind,
        anchor: (i32, i32, i32, i32),
        field: (i32, i32, i32, i32),
        #[serde(default)]
        top_bar: bool,
    },
    /// Site card `card` was closed (Escape, a click outside it). With `refocus` the
    /// keyboard focus goes back to the view the card was opened from.
    CloseSiteCard {
        card: u32,
        #[serde(default)]
        refocus: bool,
    },
    /// The size of site card `card` as the UI page drew it (DIP); the browser places it.
    LayoutSiteCard {
        card: u32,
        size: (i32, i32),
    },
    /// Clears the cookies and storage of the site lock card `card` was opened for, in
    /// its tab's session. The browser uses the site it recorded; the UI page cannot
    /// name one.
    ClearSiteData {
        card: u32,
    },
    /// A switch or button `key` of section `section` of shield card `card` was used;
    /// `on` is a switch's new state. Only keys the card last drew are accepted.
    SiteCardAction {
        card: u32,
        section: String,
        key: String,
        on: Option<bool>,
    },
    /// Deletes cookie `index` of the list lock card `card` shows (from the tab's jar).
    DeleteCookie {
        card: u32,
        index: u32,
    },
    /// Forgets the answer remembered for `permission` of the site lock card `card`
    /// shows; the site is asked again.
    ForgetPermission {
        card: u32,
        permission: Permission,
    },
    /// Clears one storage type of the site of lock card `card`.
    ClearSiteStorage {
        card: u32,
        storage: StorageType,
    },
    /// Copies certificate `index` of lock card `card`'s chain to the clipboard as PEM.
    CopyCertificate {
        card: u32,
        index: u32,
    },
    /// The user acted on password card `token` (a vault prompt, the save card or the
    /// login dropdown); see `CardAction`.
    PasswordCard {
        token: u32,
        action: CardAction,
    },
    /// The size of password card `token`, the login dropdown, as the UI page drew it
    /// (DIP).
    LayoutPasswordCard {
        token: u32,
        size: (i32, i32),
    },
    /// The settings' "Passwords & keys" section; a card the action opens asks in a
    /// sheet.
    Passwords {
        action: PasswordsAction,
    },
    /// The settings' "Import" category: importing from another browser's profile.
    Import {
        action: ImportAction,
    },
    /// Settings, Sites: the sites a context keeps data for, and deleting it.
    Sites {
        action: SitesAction,
    },
    /// Settings, Backups: exporting the profile's state to an encrypted file and
    /// importing one at the next start (ADR 0049).
    Backups {
        action: BackupAction,
    },
    /// Settings, Sync: connecting storage, turning sync on or joining, and what syncs
    /// (ADR 0057).
    Sync {
        action: SyncAction,
    },
    /// Installing the browser from its AppImage, and the installation's updates
    /// (`updates::install`, ADR 0058): every change runs the root-owned updater
    /// through `pkexec`, which asks for the administrator's password.
    Installation {
        action: InstallAction,
    },
    /// Settings, Advanced, Diagnostics: the report for a bug report, shown before it
    /// is copied (`crate::diagnostics`); with the plugins' ids only when `plugin_ids`.
    CollectDiagnostics {
        plugin_ids: bool,
    },
}

/// How releases reach an installation made from the AppImage, as the user chooses it
/// at install time and in Settings (`package::installation::Mode`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "snake_case")]
pub enum UpdateMode {
    /// Installed without asking, by a daily system timer (the default).
    Silent,
    /// The browser tells the user, who installs with one click and the administrator's
    /// password.
    Ask,
    /// The browser only tells the user.
    Notify,
}

impl UpdateMode {
    /// The mode in the installation's own words.
    pub fn mode(self) -> package::installation::Mode {
        use package::installation::Mode;
        match self {
            UpdateMode::Silent => Mode::Silent,
            UpdateMode::Ask => Mode::Ask,
            UpdateMode::Notify => Mode::Notify,
        }
    }

    /// The UI's word for an installation's mode.
    pub fn of(mode: package::installation::Mode) -> UpdateMode {
        use package::installation::Mode;
        match mode {
            Mode::Silent => UpdateMode::Silent,
            Mode::Ask => UpdateMode::Ask,
            Mode::Notify => UpdateMode::Notify,
        }
    }
}

/// What the user asks of the installation (the install card, Settings, the update and
/// restart sheets).
#[derive(Debug, PartialEq, Eq, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(tag = "do", rename_all = "snake_case", deny_unknown_fields)]
pub enum InstallAction {
    /// Installs this AppImage with update `mode` (the install card).
    Install { mode: UpdateMode },
    /// Runs this copy without installing it; `remember` keeps the install card from
    /// showing again in this copy's profile.
    RunPortable { remember: bool },
    /// Starts the installed copy and quits this one (after installing).
    OpenInstalled,
    /// Changes the installation's update mode.
    SetMode { mode: UpdateMode },
    /// Installs the newest release now.
    UpdateNow,
    /// Removes the installation (users' profiles stay).
    Uninstall,
    /// Quits and starts the installed copy again, now a newer version.
    Restart,
    /// Hides the notice asking for that restart until the next start.
    RestartLater,
    /// Checks for a newer release now (the browser's own update check).
    CheckNow,
    /// Hides the result of the last action.
    Dismiss,
}

/// What the Sites settings ask for. Sites are named by the registrable domain the
/// browser's listing gave, cookies by their position in the detail shown, and origins
/// by those the detail lists: the browser checks each against what it showed.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(tag = "do", rename_all = "snake_case")]
pub enum SitesAction {
    /// Lists the sites of `context`, or lists them again. Without one, the context
    /// already chosen (from the lock card) is kept, or the default profile is listed.
    List { context: Option<SiteContext> },
    /// Shows `site` of the listing in detail; `None` goes back to the list.
    Show { site: Option<String> },
    /// The settings closed: the listing is dropped.
    Close,
    /// Deletes cookie `index` of the detail shown.
    DeleteCookie { index: u32 },
    /// Deletes the cookies and storage of `site`, and with `permissions` the answers
    /// remembered for it.
    ClearSite { site: String, permissions: bool },
    /// Deletes the cookies and storage of every site of the context.
    ClearAll,
    /// Chooses what `origin` (an origin the detail lists) gets for `permission`.
    SetPermission {
        origin: String,
        permission: Permission,
        state: PermissionState,
    },
    /// Reloads the tabs showing `site`.
    Reload { site: String },
    /// Blocks `permission` for every site, or asks again.
    SetDefault { permission: Permission, block: bool },
    /// "Site settings" in lock card `card`: the settings open at its site.
    FromCard { card: u32 },
}

/// A step of importing from another browser, each one the user's own action in the
/// settings. Nothing is read before `Review` named the profile and the kinds of data
/// and the user then chose `Start`.
#[derive(Debug, PartialEq, Eq, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(tag = "do", rename_all = "snake_case")]
pub enum ImportAction {
    /// Looks for other browsers' profiles.
    Scan,
    /// Shows what importing these kinds from `profile` (a key the scan listed) would
    /// read, and whether its browser is running.
    Review {
        profile: String,
        bookmarks: bool,
        passwords: bool,
        tabs: bool,
        cookies: bool,
        settings: bool,
    },
    /// Imports what was reviewed. `primary_password` unlocks a Firefox profile that has
    /// one.
    Start {
        #[serde(default)]
        #[cfg_attr(test, ts(optional))]
        primary_password: Option<SecretText>,
    },
    /// Removes the imported passwords or cookies from the source profile.
    Clean { passwords: bool, cookies: bool },
    /// Back to the list of profiles.
    Close,
}

/// What the user did in Settings, Backups.
#[derive(Debug, PartialEq, Eq, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(tag = "do", rename_all = "snake_case", deny_unknown_fields)]
pub enum BackupAction {
    /// Writes a backup to the download folder, protected by `passphrase` or, without
    /// one, by a recovery code shown once.
    Export {
        #[serde(default)]
        #[cfg_attr(test, ts(optional))]
        passphrase: Option<SecretText>,
    },
    /// The user has seen the recovery code of the last export.
    DismissCode,
    /// Copies the recovery code of the last export; the clipboard is emptied later, as
    /// for a copied password.
    CopyCode,
    /// Chooses the backup file to import: the system's file chooser, or `path` on
    /// throwaway profiles (automated tests).
    Choose {
        #[serde(default)]
        #[cfg_attr(test, ts(optional))]
        path: Option<String>,
    },
    /// Opens the chosen file with a passphrase or recovery code and shows what it
    /// holds; nothing changes yet.
    Check { secret: SecretText },
    /// Imports the opened backup at the next start.
    Confirm,
    /// Drops the chosen or opened file and the import waiting for the next start.
    Cancel,
}

/// What the user did in Settings, Sync.
#[derive(Debug, PartialEq, Eq, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(tag = "do", rename_all = "snake_case", deny_unknown_fields)]
pub enum SyncAction {
    /// Connects a folder on this computer: the system's folder chooser, or `path` on
    /// throwaway profiles (automated tests).
    ChooseFolder {
        #[serde(default)]
        #[cfg_attr(test, ts(optional))]
        path: Option<String>,
    },
    /// Connects a WebDAV folder (Nextcloud, ownCloud) with an app password.
    ConnectWebDav {
        url: String,
        user: String,
        password: SecretText,
    },
    /// Leaves the connection being set up.
    Cancel,
    /// Starts a sync group in the connected storage, which has none yet: the vault card
    /// asks how to unlock it on this device and shows its recovery code once.
    TurnOn { name: String },
    /// Joins the group in the connected storage with its recovery code.
    Join { name: String, code: SecretText },
    /// What syncs.
    SetChoices {
        choices: crate::syncing::records::Choices,
    },
    /// Runs a round now.
    SyncNow,
    /// Asks for the sync keyring to be unlocked, then runs a round.
    Unlock,
    /// Hides what the last rounds reported.
    DismissAlerts,
    /// Stops sync on this device; with `delete_data`, deletes the synced files from the
    /// storage first, which stops it on every device.
    Stop { delete_data: bool },
}

/// A password, PIN or recovery code typed in the browser's own UI. Zeroed when dropped,
/// never printed and never copied.
#[derive(PartialEq, Eq)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS, type = "string"))]
pub struct SecretText(vault::Zeroizing<String>);

impl SecretText {
    /// The text, for the vault's thread.
    pub fn into_secret(self) -> crate::passwords::keys::Secret {
        crate::passwords::keys::Secret(self.0)
    }
}

impl std::fmt::Debug for SecretText {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SecretText([redacted])")
    }
}

impl<'de> Deserialize<'de> for SecretText {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = vault::Zeroizing::new(String::deserialize(deserializer)?);
        // Bounded like the longest password a login may have.
        if text.len() > crate::passwords::logins::record::MAX_NOTE_LEN {
            return Err(serde::de::Error::custom("the text is too long"));
        }
        Ok(SecretText(text))
    }
}

/// What the user chose on a WebAuthn request's card (`shell::webauthn`).
#[derive(Debug, PartialEq, Eq, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(tag = "do", rename_all = "snake_case")]
pub enum WebAuthnAnswer {
    Accept,
    Cancel,
    /// Back to the choice of security key, phone or passkey.
    OtherMechanism,
    /// One of the listed mechanisms, by its row.
    Mechanism {
        index: u32,
    },
    /// One of the listed accounts, by its row.
    Account {
        index: u32,
    },
    /// The security key's PIN; a new PIN comes with its repetition.
    Pin {
        pin: SecretText,
        confirmation: Option<SecretText>,
    },
}

/// What the user did on the upload menu (`shell::upload_menu`).
#[derive(Debug, PartialEq, Eq, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(tag = "do", rename_all = "snake_case")]
pub enum UploadAction {
    /// "From your computer": the system's file chooser.
    Computer,
    /// One of the last downloads, by its row in the menu.
    Recent { row: u32 },
    /// "From a link": fetch `url` (as typed; the browser checks it).
    Link { url: String },
    /// Stop fetching the link; the menu stays.
    StopLink,
    /// "From <storage>…": browse the user's files on the sync connection's storage,
    /// from its root.
    Remote,
    /// A row of the remote folder shown: a folder opens, a file goes to the page.
    RemoteRow { row: u32 },
    /// Back up to the folder `depth` names below the storage's root (0: the root).
    RemoteUp { depth: u32 },
    /// Back from the remote files to the menu's items.
    RemoteClose,
    /// Stop fetching a remote file; the folder stays.
    StopRemote,
    /// Closed without a file; with `refocus` the page gets the keyboard back.
    Cancel { refocus: bool },
}

/// What the user did on a password card.
#[derive(Debug, PartialEq, Eq, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(tag = "do", rename_all = "snake_case")]
pub enum CardAction {
    /// Chose an unlock method.
    Method {
        method: crate::passwords::keys::Method,
    },
    /// Typed a password, PIN or recovery code (already compared with its repetition
    /// where one is asked for).
    Secret {
        text: SecretText,
    },
    /// Saw the recovery code.
    Continue,
    /// Copies the recovery code the card shows (the browser holds it).
    CopyCode,
    /// Back to the choice of methods after a failure, or from a new keyring's password.
    Back,
    Cancel,
    /// Asks the system for access to the TPM device, the best way first (`tpm_access`).
    GrantAccess,
    /// Asks for access to the TPM device through `sudo` in a terminal window.
    OpenTerminal,
    /// Skips the way the TPM access card would ask next, for the one after it.
    OtherWay,
    /// Copies the command that gives access to the TPM device, to run by hand.
    CopyCommand,
    /// The save card's answers; `username` when the user corrected it.
    Save {
        #[serde(default)]
        username: Option<String>,
    },
    Never,
    NotNow,
    /// Chose a row of the login dropdown.
    Fill {
        row: u32,
    },
}

/// The settings' Plugins category (`shell::plugin_install`).
#[derive(Debug, PartialEq, Eq, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(tag = "do", rename_all = "snake_case")]
pub enum PluginAction {
    /// Opens a package file: the system's file chooser, or `path` on throwaway profiles
    /// (automated tests).
    Open {
        #[serde(default)]
        #[cfg_attr(test, ts(optional))]
        path: Option<String>,
    },
    /// The install card's answer.
    Answer { token: u32, install: bool },
    /// What happened on the hold-to-confirm sheet on screen.
    Hold { token: u32, step: HoldStep },
    /// Grants or revokes a capability the plugin's manifest lists (by its name, or
    /// `net:<host>`); a sensitive one is granted after its sheet.
    Grant {
        plugin: String,
        capability: String,
        granted: bool,
    },
    /// Switches one event kind the plugin subscribed to on or off.
    Switch {
        plugin: String,
        kind: String,
        on: bool,
    },
    /// Turns the plugin on or off.
    Enable { plugin: String, on: bool },
    /// Lets the browser check for the plugin's updates (once a source can be checked).
    AutoUpdate { plugin: String, on: bool },
    /// Shows the card for going back to the version kept for it.
    RollBack { plugin: String },
    /// Uninstalls the plugin and deletes its data.
    Uninstall { plugin: String },
    /// Adds the marketplace at `url` (a base URL or a GitHub repository's page) once its
    /// index verifies with the key whose `fingerprint` the user gave.
    AddMarketplace { url: String, fingerprint: String },
    /// Removes a marketplace the user added; plugins installed from it stay.
    RemoveMarketplace { url: String },
    /// Shows a marketplace's plugins, fetching its index unless it was fetched this
    /// session; `refresh` fetches it again.
    OpenMarketplace {
        url: String,
        #[serde(default)]
        refresh: bool,
    },
    /// Closes the marketplace shown.
    CloseMarketplace,
    /// Downloads the package the open marketplace lists for `plugin` and shows its
    /// install card.
    InstallListed { url: String, plugin: String },
    /// Sends the plugins' state again.
    Refresh,
    /// Asks for the Passwords keyring to be unlocked, so that the plugins waiting for
    /// the plugin-set seal's check can start.
    UnlockWaiting,
    /// Hides the notice about plugins waiting for that check for the rest of the
    /// session; they still wait.
    DismissWaiting,
}

/// A report from the hold-to-confirm sheet.
#[derive(Debug, PartialEq, Eq, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(tag = "step", rename_all = "snake_case")]
pub enum HoldStep {
    /// The sheet is on screen; `overflows` when its text must be scrolled to its end.
    Shown {
        overflows: bool,
    },
    ReadToEnd,
    Press,
    Release,
    /// The plugin's name was typed instead of holding.
    Typed {
        text: String,
    },
    Cancel,
}

/// The settings' "Passwords & keys" section. Keyring, slot and login ids are the hex
/// strings the state lists.
#[derive(Debug, PartialEq, Eq, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(tag = "do", rename_all = "snake_case")]
pub enum PasswordsAction {
    /// Creates the Passwords keyring (asks for its first method).
    Create,
    Unlock {
        keyring: String,
    },
    /// Locks every keyring now; protected containers' tabs are saved sealed and closed.
    Lock,
    /// Locks one keyring now (a protected container's: its tabs are saved sealed and
    /// closed).
    LockKeyring {
        keyring: String,
    },
    AddMethod {
        keyring: String,
        method: crate::passwords::keys::Method,
    },
    RemoveMethod {
        keyring: String,
        slot: String,
    },
    ChangePassword {
        keyring: String,
        slot: String,
    },
    /// Rotates the keyring's master secret.
    Rotate {
        keyring: String,
    },
    SetAutoLock {
        minutes: u32,
    },
    /// The settings show (or no longer show) the saved logins.
    ShowLogins {
        open: bool,
    },
    /// Shows a saved password, after a fresh unlock-method check.
    Reveal {
        id: String,
    },
    /// Copies a saved password, after a fresh unlock-method check.
    Copy {
        id: String,
    },
    Edit {
        id: String,
        username: String,
        #[serde(default)]
        password: Option<SecretText>,
        #[serde(default)]
        note: Option<SecretText>,
    },
    Delete {
        id: String,
    },
    /// Sets the saved passwords' options; their keyring must be unlocked.
    SetOptions {
        save_while_locked: bool,
        hints: bool,
    },
    /// Keeps a login saved while locked (review entry `id`), with the user's
    /// corrections.
    ReviewKeep {
        id: String,
        #[serde(default)]
        username: Option<String>,
        #[serde(default)]
        password: Option<SecretText>,
    },
    /// Discards a login saved while locked (review entry `id`).
    ReviewDiscard {
        id: String,
    },
    /// Keeps every login saved while locked that was added, and clears them from the
    /// review list.
    ReviewKeepAdded,
    /// Hides the notice that logins saved while locked were added.
    DismissLockedSaves,
    /// Adds a container protected by a keyring of its own (asks for its first method),
    /// keeping sealed what `protection` says.
    NewProtectedContainer {
        /// Absent: `Cookies`.
        #[serde(default)]
        #[cfg_attr(test, ts(optional))]
        protection: Option<crate::workspace::session::Protection>,
    },
}

/// A submenu's size, and the row it belongs to: `path` holds the index of the submenu
/// row in each menu from the root down, and `row` the row's top and bottom in its
/// panel (DIP from the panel's top).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
pub struct MenuMeasure {
    pub path: Vec<u32>,
    pub row: (i32, i32),
    pub size: (i32, i32),
}

/// Parses a UI request. Unknown or malformed commands are errors, never ignored. The
/// error never repeats the request, which can carry clipboard text or typed input.
pub fn parse(request: &str) -> Result<Command, String> {
    serde_json::from_str(request).map_err(|e| format!("invalid command: {e}"))
}

/// What a command reports on the event bus once it has taken effect.
#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Announced {
    /// The events the command can emit (which one depends on the outcome).
    Emits(&'static [EventKind]),
    /// It emits nothing, for the stated reason.
    Silent(&'static str),
}

/// The event decision for every command: a new command cannot be added without
/// deciding which events it emits or why it emits none (the match has no catch-all).
/// Compiled with the tests, which check it, so the decision is made before a change
/// passes them.
#[cfg(test)]
pub fn announced(command: &Command) -> Announced {
    use Announced::{Emits, Silent};
    use EventKind as K;
    match command {
        Command::Subscribe => Silent("opens the UI page's own channel; changes nothing"),
        // Tabs of private sessions report their events too, without a location
        // (`events::Location::of_tab`).
        Command::NewPrivateTab
        | Command::NewTabInGroup { .. }
        | Command::NewContainerTab { .. } => Emits(&[K::TabCreated, K::TabActivated]),
        Command::NewPrivateGroup => Emits(&[K::TabCreated, K::TabActivated, K::GroupCreated]),
        Command::NewContainer
        | Command::RenameContainer { .. }
        | Command::SetContainerColor { .. }
        | Command::SetContainerProtection { .. }
        | Command::SetContainerDownloadDir { .. }
        | Command::SetWorkspaceContainer { .. } => Silent(
            "containers are not in the event catalog: which identities the user keeps apart is not passed on",
        ),
        Command::DeleteContainer { .. } => Emits(&[K::TabClosed]),
        Command::DismissNotice { .. } | Command::DismissUpdateNotice => {
            Silent("hides a message in the UI page; nothing in the browser changes")
        }
        Command::RestoreContainerTabs { .. } => Emits(&[K::TabCreated, K::TabActivated]),
        // Restored tabs report themselves; a discarded offer changes nothing in the window.
        Command::RestoreSession { .. } => Emits(&[K::TabCreated, K::TabActivated]),
        Command::SetRestoreMode { .. } => Silent(
            "whether the browser keeps its tabs between runs is not in the event catalog: it is the user's own record of what they browse",
        ),
        Command::DismissCrashLoop { .. } => {
            Silent("about the browser's own starts; nothing in the window changes but a notice")
        }
        // The tab opened for a link another program handed over reports itself.
        Command::AnswerProgramLink { .. } => {
            Emits(&[K::TabCreated, K::TabActivated, K::GroupCreated])
        }
        Command::SetProgramLinks { .. } | Command::SetProgramLinksPerMinute { .. } => Silent(
            "what other programs may open is not in the event catalog: plugins have no say in it",
        ),
        Command::SetExternalScheme { .. } => Silent(
            "which links to other programs are asked about is not in the event catalog: plugins have no say in it",
        ),
        Command::NewTab
        | Command::OpenTab { .. }
        | Command::ReopenClosedTab
        | Command::CustomizeNewTab => Emits(&[K::TabCreated, K::TabActivated]),
        Command::CloseTab { .. } | Command::CloseTabUnprompted => Emits(&[K::TabClosed]),
        Command::CloseTabs { .. } => Emits(&[K::TabClosed, K::TabActivated]),
        Command::ClearTabs => Emits(&[K::TabClosed, K::TabCreated, K::TabActivated]),
        Command::UndoClear { .. } => Emits(&[K::TabCreated, K::TabActivated]),
        Command::Activate { .. } | Command::NextTab | Command::PreviousTab => {
            Emits(&[K::TabActivated, K::WorkspaceSwitched, K::SplitClosed])
        }
        Command::MoveTab { .. } => Emits(&[K::TabMoved]),
        Command::MoveTabs { .. } => Emits(&[
            K::TabMoved,
            K::TabPinned,
            // Tabs dropped from another window are shown in this one.
            K::TabActivated,
            K::SplitClosed,
        ]),
        Command::NewWindow => Emits(&[K::TabCreated, K::TabActivated]),
        Command::MoveTabsToNewWindow { .. } => {
            Emits(&[K::TabMoved, K::TabActivated, K::SplitClosed])
        }
        Command::StartTabDrag { .. } => {
            Silent("a drag changes nothing until it is dropped, which reports its own events")
        }
        Command::EndTabDrag { .. } => Emits(&[K::TabMoved, K::TabActivated, K::SplitClosed]),
        Command::SelectTab { .. } | Command::ClearSelection => Silent(
            "a selection changes nothing until an action runs on it, which reports its own events",
        ),
        Command::SetPinned { .. } => Emits(&[K::TabPinned]),
        Command::ToggleBookmark { .. }
        | Command::BookmarkTab { .. }
        | Command::BookmarkCard { .. }
        | Command::EditBookmark { .. }
        | Command::MoveBookmarks { .. }
        | Command::RemoveBookmarks { .. }
        | Command::NewBookmarkFolder { .. }
        | Command::EditBookmarkFolder { .. }
        | Command::SetBookmarkFolderCollapsed { .. }
        | Command::ImportBookmarkFile { .. }
        | Command::ExportBookmarkFile => {
            Silent("bookmarks are not in the event catalog: an event would carry the address")
        }
        Command::OpenBookmarkFolder { .. } => Emits(&[
            K::TabCreated,
            K::TabActivated,
            K::GroupCreated,
            K::GroupRenamed,
        ]),
        Command::NewWorkspace | Command::NewContainerWorkspace { .. } => {
            Emits(&[K::WorkspaceCreated, K::WorkspaceSwitched])
        }
        Command::ActivateTabAt { .. } => Emits(&[K::TabActivated]),
        Command::SwitchWorkspace { .. } | Command::SwitchWorkspaceAt { .. } => {
            Emits(&[K::WorkspaceSwitched])
        }
        Command::RenameWorkspace { .. } => Emits(&[K::WorkspaceRenamed]),
        Command::DeleteWorkspace { .. } => Emits(&[K::WorkspaceDeleted]),
        Command::MoveWorkspace { .. } => Emits(&[K::WorkspaceMoved]),
        Command::StyleWorkspace { .. } => Emits(&[K::WorkspaceStyled]),
        Command::NewGroup { .. } => Emits(&[K::GroupCreated]),
        Command::RenameGroup { .. } => Emits(&[K::GroupRenamed]),
        Command::SetGroupColor { .. } => Emits(&[K::GroupRecoloured]),
        Command::SetGroupCollapsed { .. } => Emits(&[K::GroupCollapsed]),
        Command::Ungroup { .. } => Emits(&[K::GroupDissolved]),
        Command::CloseGroup { .. } => Emits(&[K::GroupClosed]),
        // Moving the active tab's group away shows another tab of the workspace on screen.
        Command::MoveGroup { .. } => Emits(&[K::GroupMoved, K::TabActivated, K::SplitClosed]),
        Command::SplitWith { .. } => Emits(&[K::SplitOpened]),
        Command::CloseSplit => Emits(&[K::SplitClosed]),
        Command::DragSplit { .. } => Emits(&[K::SplitResized]),
        Command::ToggleDevTools
        | Command::CloseDevTools
        | Command::SetDockSide { .. }
        | Command::DragDock { .. } => Silent(
            "developer tools are not in the event catalog: they exist on throwaway profiles only, for the developer at the keyboard",
        ),
        Command::Navigate { .. }
        | Command::Back
        | Command::Forward
        | Command::Reload
        | Command::ReloadBypassingCache
        | Command::Home => Silent("the navigation reports itself (navigation.committed)"),
        Command::Stop => Silent("the tab reports its loading state (tab.loaded)"),
        Command::FocusAddressBar
        | Command::FocusFind
        | Command::CycleRegions { .. }
        | Command::HintTargets { .. }
        | Command::CancelHints => {
            Silent("moves the keyboard focus; typed text never produces events")
        }
        Command::Print => Silent("the saved PDF reports itself as a download (download.completed)"),
        Command::Find { .. } => Emits(&[K::FindStarted, K::FindEnded]),
        Command::StopFind => Emits(&[K::FindEnded]),
        Command::ZoomIn | Command::ZoomOut | Command::ZoomReset => {
            Emits(&[K::NavigationZoomChanged])
        }
        Command::SetMuted { .. } => Emits(&[K::TabMuted]),
        Command::SetKeepActive { .. } => {
            Silent("a mark for the memory governor; a woken tab reports itself (tab.woke)")
        }
        Command::SetCompact { .. } => Emits(&[K::WindowCompactChanged]),
        Command::PeekSidebar { .. } => {
            Silent("follows the pointer for a moment; the sidebar stays compact")
        }
        Command::SetReplacements { .. } => Silent(
            "the user's escape from plugins that replace pieces of the interface: no plugin is told, it only stops drawing them",
        ),
        Command::MinimizeWindow | Command::ToggleMaximizeWindow | Command::CloseWindow => {
            Silent("the window's own buttons; a native frame's buttons produce no events either")
        }
        Command::Quit => Silent("the browser ends: there is no plugin left to tell"),
        Command::Suggest { .. } => {
            Silent("address-bar input is typed text, which never produces events")
        }
        Command::ChooseSuggestion { .. } => Silent(
            "a plugin's suggestion runs its command, delivered to that plugin alone, or navigates (navigation.committed)",
        ),
        Command::ListHistory { .. } | Command::ForgetVisit { .. } | Command::ClearHistory => {
            Silent("the pages the user visited are not in the event catalog")
        }
        Command::ListRemoteTabs => {
            Silent("the user's other devices' tabs are not in the event catalog")
        }
        Command::SetTheme { .. } => Emits(&[K::WindowThemeChanged]),
        Command::SetSystemContrast { .. } => {
            Silent("a system preference the UI page reports; no setting changes")
        }
        Command::SetReducedMotion { .. } => {
            Silent("a system preference the UI page reports; no setting changes")
        }
        Command::ChooseDownloadDir { .. } => Silent(
            "opens the system's folder chooser; a folder chosen for the browser reports settings.changed once it is set, a container's is not passed on",
        ),
        Command::ExportTheme { .. } => {
            Silent("writes a file the user asked for; no setting changes")
        }
        Command::ChooseTheme { .. }
        | Command::SetFollowSystemContrast { .. }
        | Command::SetThemeOverride { .. }
        | Command::ResetThemeOverrides
        | Command::SetFollowSystemTheme { .. }
        | Command::SetSearchEngine { .. }
        | Command::SaveSearchEngine { .. }
        | Command::RemoveSearchEngine { .. }
        | Command::SetRemoteSuggestions { .. }
        | Command::SetAddressBar { .. }
        | Command::SetSidebarSide { .. }
        | Command::SetNewTabPosition { .. }
        | Command::SetLinkTabs { .. }
        | Command::SetFileChooser { .. }
        | Command::SetAddressColours { .. }
        | Command::SetAppearance { .. }
        | Command::SetAdBlocking { .. }
        | Command::SetPrivacy { .. }
        | Command::SetScamProtection { .. }
        | Command::SetSponsorBlock { .. }
        | Command::SetUpdateCheck { .. }
        | Command::SetFilterList { .. }
        | Command::SetScriptlets { .. }
        | Command::SetDownloadDir { .. }
        | Command::SetMemoryBudget { .. }
        | Command::SetChromiumOption { .. }
        | Command::ResetChromiumOptions
        | Command::BindShortcut { .. }
        | Command::SetCaretBrowsing { .. }
        | Command::SetCaretBrowsingAsk { .. }
        | Command::SetLandingMotion { .. }
        | Command::SetVimMode { .. }
        | Command::BindVimKeys { .. }
        | Command::UnbindVimKeys { .. }
        | Command::ResetVimKeys { .. }
        | Command::UnbindShortcut { .. }
        | Command::ResetShortcuts { .. }
        | Command::SetGesture { .. } => Emits(&[K::SettingsChanged]),
        Command::RecordShortcut { .. } => {
            Silent("waits for a key; the binding it makes reports settings.changed")
        }
        Command::PluginGrant { .. } => Silent(
            "a development grant to an unpacked plugin; the plugin is told through its own delivery, grants_changed",
        ),
        Command::Plugins { .. } => Silent(
            "which plugins are installed and what they may do is never passed on to plugins; a plugin learns of its own grants through grants_changed",
        ),
        Command::Backups { .. } => Silent(
            "backups hold the keyrings and saved logins; typed passphrases never produce events, and an import changes nothing until the next start",
        ),
        Command::Sync { .. } => Silent(
            "sync is not in the event catalog: where the user keeps synced data and which devices they own is not passed on; synced settings that change report as their own commands would",
        ),
        Command::RestartBrowser => Silent(
            "quits the browser and starts it again; no setting changes, and nothing of the restart is in the event catalog",
        ),
        Command::Installation { .. } => Silent(
            "installing and updating the browser change the system, not the window; nothing of it is in the event catalog",
        ),
        Command::CollectDiagnostics { .. } => Silent(
            "a report for the user to copy into a bug report; what it says about the system and the plugins is not passed on",
        ),
        Command::PlacePluginWidget { .. }
        | Command::ChangePluginWidget { .. }
        | Command::RemovePluginWidget { .. } => Silent(
            "where plugins' widgets sit is not in the event catalog; the plugin is told through its own widget deliveries",
        ),
        Command::PluginAction { .. }
        | Command::LayoutPluginModal { .. }
        | Command::ClosePluginModal { .. }
        | Command::OpenPluginMenu { .. } => Silent(
            "the use of a plugin's own interface reaches only that plugin, through its own deliveries",
        ),
        Command::PluginSetting { .. } => Silent(
            "a plugin's own setting; the plugin is told through its own delivery, config_changed",
        ),
        Command::PluginHost { .. } => Silent(
            "a host for a plugin's net:user grant; the plugin is told through grants_changed",
        ),
        Command::PluginEvent { .. } => {
            Silent("which events a plugin receives; plugins are not told of other plugins")
        }
        Command::PluginNotice { .. } => {
            Silent("a plugin's notice; a button runs the plugin's command, delivered to the plugin")
        }
        Command::PluginContainer { .. } => Silent(
            "which protected containers a plugin sees; plugins are not told, and an allowed container's tabs reach the plugin through their own events",
        ),
        Command::PluginList { .. } => Silent(
            "what a plugin's lists and rules block; plugins are not told, and read nothing of it",
        ),
        Command::PluginPiece { .. } => Silent(
            "which pieces of the interface a plugin draws; the plugin is not told of the consent, only asked to draw what it was accepted for",
        ),
        Command::PluginPause { .. } => Silent(
            "where a plugin may change pages; the plugin is not told, and its scripts are simply not run there",
        ),
        Command::PluginHotkey { .. } => Silent(
            "which keys run a plugin's command; the plugin is not told, and hears only its own command when the key is pressed",
        ),
        Command::SetSettingsOpen { .. } => Emits(&[K::SettingsOpened, K::SettingsClosed]),
        Command::UpdateFilterLists => {
            Silent("starts a download of the filter lists; no list or setting changes yet")
        }
        Command::SetSiteAllowed { .. } => Silent(
            "which sites the user allows ads on is not in the event catalog; the reload reports itself",
        ),
        Command::CancelDownload { .. } => Emits(&[K::DownloadCanceled]),
        Command::PauseDownload { .. } => Emits(&[K::DownloadProgressed]),
        Command::ShowDownloads => Silent("opens the file manager; nothing in the browser changes"),
        Command::OpenDownload { .. } => Silent("opens a tab, which reports itself (tab.created)"),
        Command::LendDownloads { .. } => {
            Silent("hands the UI page its own copies of finished downloads; nothing changes")
        }
        Command::UploadMenu { .. } | Command::LayoutUploadMenu { .. } => Silent(
            "which files a page is given, and from where, is never passed on; events never carry file names or paths",
        ),
        Command::DeleteDownload { .. } => {
            Silent("deletes a file the user downloaded; events never carry file names or paths")
        }
        Command::AnswerPrompt { .. } => {
            Silent("page dialogs and permission requests would reveal what sites ask for")
        }
        Command::AnswerWarning { .. } => {
            Silent("scam warnings would reveal which sites the user uses and was warned about")
        }
        Command::AnswerWebAuthn { .. } => Silent(
            "security key and passkey answers would reveal where the user signs in, and carry a PIN",
        ),
        Command::ResetSponsorBlockStats => {
            Silent("the time-saved totals say when the user watches videos; not a setting")
        }
        Command::RunAction { .. } => {
            Silent("runs the action's own command, which reports its events")
        }
        Command::OpenMenu { .. }
        | Command::CloseMenu { .. }
        | Command::LayoutMenu { .. }
        | Command::MenuPanels { .. }
        | Command::ShowSurface { .. }
        | Command::SurfaceDrawn { .. }
        | Command::ReleaseSurface { .. }
        | Command::PlaceDropdown { .. } => {
            Silent("shows or hides a menu or a dropdown; nothing in the browser changes")
        }
        Command::UiDrawn => Silent("lifts the startup cover; nothing in the browser changes"),
        // Built-in entries have no event of their own: plugin-owned
        // `contribution.menu_invoked` is for plugin entries, which do not exist yet.
        Command::ChooseMenuItem { .. } => {
            Silent("runs the chosen entry's action, whose command reports its own events")
        }
        Command::OpenSiteCard { .. }
        | Command::CloseSiteCard { .. }
        | Command::LayoutSiteCard { .. } => Silent(
            "shows or hides a card about the active page; what it shows (hosts, cookie names, storage) is browsing data and nothing in the browser changes",
        ),
        Command::SiteCardAction { .. } => Silent(
            "runs the switch's own command (the per-site exceptions), which are not in the event catalog: which sites the user makes exceptions for is browsing data",
        ),
        Command::CopyCertificate { .. } => {
            Silent("copies a certificate to the clipboard; nothing in the browser changes")
        }
        Command::ClearSiteData { .. }
        | Command::DeleteCookie { .. }
        | Command::ForgetPermission { .. }
        | Command::ClearSiteStorage { .. } => Silent(
            "which sites the user clears data of is browsing data, which is not in the event catalog; tabs and settings are unchanged",
        ),
        Command::PasswordCard {
            action: CardAction::GrantAccess | CardAction::OpenTerminal | CardAction::OtherWay,
            ..
        } => Silent(
            "asking the system for access to the TPM is never passed on: plugins must not learn when the user authenticated as an administrator or which groups they belong to",
        ),
        Command::PasswordCard { .. }
        | Command::LayoutPasswordCard { .. }
        | Command::Passwords { .. } => Silent(
            "saved passwords, keyrings and which sites have logins are never passed on; typed secrets never produce events",
        ),
        Command::Import {
            action: ImportAction::Start { .. },
        } => Emits(&[K::WorkspaceCreated, K::TabCreated, K::SettingsChanged]),
        Command::Import { .. } => Silent(
            "which other browsers and profiles the user has, and what was imported from them, is never passed on",
        ),
        Command::Sites {
            action: SitesAction::SetDefault { .. },
        } => Emits(&[K::SettingsChanged]),
        Command::Sites { .. } => Silent(
            "which sites keep data, and which ones the user clears or allows, is browsing data, which is not in the event catalog",
        ),
        Command::Gesture { gesture, .. } => Emits(match gesture {
            Gesture::SidebarEmptyMiddleClick => &[K::GestureSidebarEmptyMiddleClick],
            Gesture::SidebarEmptyDoubleClick => &[K::GestureSidebarEmptyDoubleClick],
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_dock_commands_and_refuses_malformed_ones() {
        assert_eq!(
            parse(r#"{"cmd":"toggle_dev_tools"}"#),
            Ok(Command::ToggleDevTools)
        );
        assert_eq!(
            parse(r#"{"cmd":"set_dock_side","side":"bottom"}"#),
            Ok(Command::SetDockSide {
                side: DockSide::Bottom
            })
        );
        assert_eq!(
            parse(r#"{"cmd":"drag_dock","screen":[10,-20]}"#),
            Ok(Command::DragDock {
                screen: Some((10, -20))
            })
        );
        assert_eq!(
            parse(r#"{"cmd":"drag_dock","screen":null}"#),
            Ok(Command::DragDock { screen: None })
        );
        for bad in [
            r#"{"cmd":"set_dock_side","side":"left"}"#,
            r#"{"cmd":"set_dock_side","side":"Bottom"}"#,
            r#"{"cmd":"set_dock_side"}"#,
            r#"{"cmd":"drag_dock","screen":[1]}"#,
            r#"{"cmd":"drag_dock","screen":[1,2,3]}"#,
            r#"{"cmd":"drag_dock","screen":[1.5,2]}"#,
            r#"{"cmd":"drag_dock","screen":[4294967296,0]}"#,
            r#"{"cmd":"drag_dock","screen":{"x":1,"y":2}}"#,
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn parses_ui_commands() {
        assert_eq!(parse(r#"{"cmd":"subscribe"}"#), Ok(Command::Subscribe));
        assert_eq!(
            parse(r#"{"cmd":"activate","id":3,"focus":false}"#),
            Ok(Command::Activate {
                id: 3,
                focus: false
            })
        );
        assert_eq!(
            parse(r#"{"cmd":"close_tab","id":null}"#),
            Ok(Command::CloseTab { id: None })
        );
        assert_eq!(
            parse(r#"{"cmd":"move_group","id":4,"before":null,"workspace":2}"#),
            Ok(Command::MoveGroup {
                id: 4,
                before: None,
                workspace: Some(2)
            })
        );
        assert_eq!(
            parse(r#"{"cmd":"navigate","input":"example.org"}"#),
            Ok(Command::Navigate {
                input: "example.org".into()
            })
        );
    }

    #[test]
    fn parses_selection_commands_and_refuses_unknown_modes() {
        assert_eq!(
            parse(r#"{"cmd":"select_tab","id":3,"mode":"range"}"#),
            Ok(Command::SelectTab {
                id: 3,
                mode: SelectMode::Range
            })
        );
        for bad in [
            r#"{"cmd":"select_tab","id":3,"mode":"Range"}"#,
            r#"{"cmd":"select_tab","id":3,"mode":"all"}"#,
            r#"{"cmd":"select_tab","id":3,"mode":"only"}"#,
            r#"{"cmd":"select_tab","id":-1,"mode":"only"}"#,
            r#"{"cmd":"move_tabs","ids":[1,"2"],"before":null,"workspace":null,"group":null}"#,
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
        assert_eq!(
            parse(r#"{"cmd":"move_tabs","ids":[5,2],"before":4,"workspace":null,"group":7}"#),
            Ok(Command::MoveTabs {
                ids: vec![5, 2],
                before: Some(4),
                workspace: None,
                group: Some(7)
            })
        );
    }

    #[test]
    fn filter_list_commands_name_catalog_lists_only() {
        assert_eq!(
            parse(r#"{"cmd":"set_filter_list","list":"ublock_filters","enabled":true}"#),
            Ok(Command::SetFilterList {
                list: FilterList::UblockFilters,
                enabled: true
            })
        );
        assert!(
            parse(r#"{"cmd":"set_filter_list","list":"https://evil.test/l.txt","enabled":true}"#)
                .is_err()
        );
        assert_eq!(
            parse(r#"{"cmd":"set_site_allowed","allowed":true}"#),
            Ok(Command::SetSiteAllowed { allowed: true })
        );
    }

    #[test]
    fn parses_menu_commands() {
        assert_eq!(
            parse(r#"{"cmd":"open_menu","target":{"kind":"group","id":4},"x":10,"y":-2}"#),
            Ok(Command::OpenMenu {
                target: MenuTarget::Group { id: 4 },
                x: 10,
                y: -2,
                top_bar: false,
            })
        );
        assert_eq!(
            parse(r#"{"cmd":"open_menu","target":{"kind":"sidebar"},"x":1,"y":2,"top_bar":true}"#),
            Ok(Command::OpenMenu {
                target: MenuTarget::Sidebar,
                x: 1,
                y: 2,
                top_bar: true,
            })
        );
        assert!(
            parse(r#"{"cmd":"open_menu","target":{"kind":"sidebar"},"x":1,"y":2,"top_bar":1}"#)
                .is_err()
        );
        assert_eq!(
            parse(r#"{"cmd":"choose_menu_item","menu":3,"item":0}"#),
            Ok(Command::ChooseMenuItem { menu: 3, item: 0 })
        );
        assert!(parse(r#"{"cmd":"open_menu","target":{"kind":"page"},"x":0,"y":0}"#).is_err());
        assert!(parse(r#"{"cmd":"choose_menu_item","menu":3,"item":-1}"#).is_err());
        assert!(parse(r#"{"cmd":"open_menu","x":0,"y":0}"#).is_err());
    }

    #[test]
    fn installation_actions_take_fixed_words_only() {
        assert_eq!(
            parse(r#"{"cmd":"installation","action":{"do":"install","mode":"silent"}}"#),
            Ok(Command::Installation {
                action: InstallAction::Install {
                    mode: UpdateMode::Silent
                }
            })
        );
        assert_eq!(
            parse(r#"{"cmd":"installation","action":{"do":"set_mode","mode":"notify"}}"#),
            Ok(Command::Installation {
                action: InstallAction::SetMode {
                    mode: UpdateMode::Notify
                }
            })
        );
        assert_eq!(
            parse(r#"{"cmd":"installation","action":{"do":"restart_later"}}"#),
            Ok(Command::Installation {
                action: InstallAction::RestartLater
            })
        );
        for mode in [UpdateMode::Silent, UpdateMode::Ask, UpdateMode::Notify] {
            assert_eq!(UpdateMode::of(mode.mode()), mode);
        }
        // No path, program or argument of the page's choosing is accepted. (serde ignores
        // extra fields of an internally tagged unit variant such as `update_now`; none
        // is ever read.)
        for malformed in [
            r#"{"cmd":"installation","action":{"do":"install","mode":"Silent"}}"#,
            r#"{"cmd":"installation","action":{"do":"install"}}"#,
            r#"{"cmd":"installation","action":{"do":"install","mode":"silent","path":"/tmp/x"}}"#,
            r#"{"cmd":"installation","action":{"do":"run"}}"#,
        ] {
            assert!(parse(malformed).is_err(), "{malformed}");
        }
    }

    #[test]
    fn sync_actions_parse_strictly() {
        assert_eq!(
            parse(r#"{"cmd":"sync","action":{"do":"choose_folder"}}"#),
            Ok(Command::Sync {
                action: SyncAction::ChooseFolder { path: None }
            })
        );
        assert!(matches!(
            parse(
                r#"{"cmd":"sync","action":{"do":"connect_web_dav","url":"https://h.example/dav/","user":"me","password":"app"}}"#
            ),
            Ok(Command::Sync {
                action: SyncAction::ConnectWebDav { .. }
            })
        ));
        assert_eq!(
            parse(
                r#"{"cmd":"sync","action":{"do":"set_choices","choices":{"bookmarks":true,"settings":false,"themes":true,"shortcuts":false,"tabs":true}}}"#
            ),
            Ok(Command::Sync {
                action: SyncAction::SetChoices {
                    choices: crate::syncing::records::Choices {
                        bookmarks: true,
                        settings: false,
                        themes: true,
                        shortcuts: false,
                        tabs: true,
                    }
                }
            })
        );
        assert_eq!(
            parse(r#"{"cmd":"sync","action":{"do":"stop","delete_data":true}}"#),
            Ok(Command::Sync {
                action: SyncAction::Stop { delete_data: true }
            })
        );
        for bad in [
            r#"{"cmd":"sync","action":{"do":"stop"}}"#,
            r#"{"cmd":"sync","action":{"do":"turn_on"}}"#,
            r#"{"cmd":"sync","action":{"do":"turn_on","name":"x","extra":1}}"#,
            r#"{"cmd":"sync","action":{"do":"set_choices","choices":{"passwords":true}}}"#,
            r#"{"cmd":"sync","action":{"do":"connect_web_dav","url":"https://h.example/","user":"me"}}"#,
            r#"{"cmd":"sync","action":{"do":"join","name":"laptop","code":7}}"#,
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn backup_actions_parse_strictly() {
        assert_eq!(
            parse(r#"{"cmd":"backups","action":{"do":"export"}}"#),
            Ok(Command::Backups {
                action: BackupAction::Export { passphrase: None }
            })
        );
        assert!(matches!(
            parse(r#"{"cmd":"backups","action":{"do":"export","passphrase":"long enough words"}}"#),
            Ok(Command::Backups {
                action: BackupAction::Export {
                    passphrase: Some(_)
                }
            })
        ));
        assert_eq!(
            parse(r#"{"cmd":"backups","action":{"do":"choose","path":"/home/u/a.backup"}}"#),
            Ok(Command::Backups {
                action: BackupAction::Choose {
                    path: Some("/home/u/a.backup".into())
                }
            })
        );
        assert_eq!(
            parse(r#"{"cmd":"backups","action":{"do":"copy_code"}}"#),
            Ok(Command::Backups {
                action: BackupAction::CopyCode
            })
        );
        for malformed in [
            r#"{"cmd":"backups","action":{"do":"check"}}"#,
            r#"{"cmd":"backups","action":{"do":"check","secret":7}}"#,
            r#"{"cmd":"backups","action":{"do":"export","passphrase":"x","to":"/home"}}"#,
            r#"{"cmd":"backups","action":{"do":"apply_now"}}"#,
            r#"{"cmd":"backups"}"#,
        ] {
            assert!(parse(malformed).is_err(), "accepted {malformed}");
        }
    }

    #[test]
    fn plugin_actions_parse_strictly() {
        assert_eq!(
            parse(r#"{"cmd":"plugins","action":{"do":"open"}}"#),
            Ok(Command::Plugins {
                action: PluginAction::Open { path: None }
            })
        );
        assert_eq!(
            parse(
                r#"{"cmd":"plugins","action":{"do":"open_marketplace","url":"https://example.org/"}}"#
            ),
            Ok(Command::Plugins {
                action: PluginAction::OpenMarketplace {
                    url: "https://example.org/".into(),
                    refresh: false
                }
            })
        );
        assert_eq!(
            parse(
                r#"{"cmd":"plugins","action":{"do":"install_listed","url":"https://example.org/","plugin":"org.example.weather"}}"#
            ),
            Ok(Command::Plugins {
                action: PluginAction::InstallListed {
                    url: "https://example.org/".into(),
                    plugin: "org.example.weather".into()
                }
            })
        );
        assert_eq!(
            parse(
                r#"{"cmd":"plugins","action":{"do":"hold","token":3,"step":{"step":"typed","text":"Tab counter"}}}"#
            ),
            Ok(Command::Plugins {
                action: PluginAction::Hold {
                    token: 3,
                    step: HoldStep::Typed {
                        text: "Tab counter".into()
                    }
                }
            })
        );
        for malformed in [
            r#"{"cmd":"plugins","action":{"do":"answer","token":1}}"#,
            r#"{"cmd":"plugins","action":{"do":"answer","token":-1,"install":true}}"#,
            r#"{"cmd":"plugins","action":{"do":"hold","token":1,"step":{"step":"shown"}}}"#,
            r#"{"cmd":"plugins","action":{"do":"hold","token":1,"step":"press"}}"#,
            r#"{"cmd":"plugins","action":{"do":"uninstall"}}"#,
            r#"{"cmd":"plugins","action":{"do":"install_everything"}}"#,
            r#"{"cmd":"plugins","action":{"do":"open","path":7}}"#,
            r#"{"cmd":"plugins","action":{"do":"add_marketplace","url":"https://example.org/"}}"#,
            r#"{"cmd":"plugins","action":{"do":"open_marketplace","url":"https://example.org/","refresh":"yes"}}"#,
            r#"{"cmd":"plugins","action":{"do":"install_listed","url":"https://example.org/"}}"#,
        ] {
            assert!(parse(malformed).is_err(), "{malformed}");
        }
    }

    #[test]
    fn a_plugin_action_names_one_control_and_a_known_kind_of_value() {
        assert_eq!(
            parse(
                r#"{"cmd":"plugin_action","instance_key":"k1","key":"inc","value":{"kind":"press"}}"#
            ),
            Ok(Command::PluginAction {
                instance_key: Some("k1".into()),
                modal: None,
                key: "inc".into(),
                value: PluginInput::Press {},
            })
        );
        assert_eq!(
            parse(
                r#"{"cmd":"plugin_action","modal":3,"key":"on","value":{"kind":"toggle","on":true}}"#
            ),
            Ok(Command::PluginAction {
                instance_key: None,
                modal: Some(3),
                key: "on".into(),
                value: PluginInput::Toggle { on: true },
            })
        );
        for bad in [
            r#"{"cmd":"plugin_action","key":"inc","value":{"kind":"script"}}"#,
            r#"{"cmd":"plugin_action","key":"inc","value":{"kind":"press","extra":1}}"#,
            r#"{"cmd":"plugin_action","key":"inc","value":{"kind":"toggle"}}"#,
            r#"{"cmd":"plugin_action","key":"inc"}"#,
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_plugin_grant_needs_the_plugin_the_capability_and_a_boolean() {
        assert_eq!(
            parse(
                r#"{"cmd":"plugin_grant","plugin":"org.example.a","capability":"tabs.read","granted":false}"#
            ),
            Ok(Command::PluginGrant {
                plugin: "org.example.a".into(),
                capability: "tabs.read".into(),
                granted: false,
            })
        );
        for malformed in [
            r#"{"cmd":"plugin_grant","plugin":"org.example.a","capability":"tabs.read"}"#,
            r#"{"cmd":"plugin_grant","plugin":"org.example.a","granted":true}"#,
            r#"{"cmd":"plugin_grant","capability":"tabs.read","granted":true}"#,
            r#"{"cmd":"plugin_grant","plugin":"org.example.a","capability":"tabs.read","granted":"yes"}"#,
            r#"{"cmd":"plugin_grant","plugin":1,"capability":"tabs.read","granted":true}"#,
        ] {
            assert!(parse(malformed).is_err(), "{malformed}");
        }
    }

    #[test]
    fn a_webauthn_pin_is_parsed_into_a_secret_that_never_prints() {
        let command = parse(
            r#"{"cmd":"answer_web_authn","request":3,"generation":7,"answer":{"do":"pin","pin":"4321","confirmation":"4321"}}"#,
        )
        .unwrap();
        let Command::AnswerWebAuthn {
            request: 3,
            generation: 7,
            answer: WebAuthnAnswer::Pin { pin, confirmation },
        } = &command
        else {
            panic!("{command:?}");
        };
        assert!(confirmation.is_some());
        assert!(!format!("{command:?} {pin:?}").contains("4321"));
        for hostile in [
            r#"{"cmd":"answer_web_authn","request":3,"generation":7,"answer":{"do":"mechanism","index":-1}}"#,
            r#"{"cmd":"answer_web_authn","request":3,"generation":7,"answer":{"do":"launch"}}"#,
            r#"{"cmd":"answer_web_authn","request":3,"answer":{"do":"accept"}}"#,
        ] {
            assert!(parse(hostile).is_err(), "{hostile}");
        }
    }

    #[test]
    fn permission_answers_are_remembered_only_when_asked_for() {
        assert_eq!(
            parse(r#"{"cmd":"answer_prompt","id":2,"accept":true,"text":""}"#),
            Ok(Command::AnswerPrompt {
                id: 2,
                accept: true,
                text: String::new(),
                remember: false,
            })
        );
        assert_eq!(
            parse(r#"{"cmd":"answer_prompt","id":2,"accept":false,"text":"","remember":true}"#),
            Ok(Command::AnswerPrompt {
                id: 2,
                accept: false,
                text: String::new(),
                remember: true,
            })
        );
        assert!(
            parse(r#"{"cmd":"answer_prompt","id":2,"accept":true,"text":"","remember":"yes"}"#)
                .is_err()
        );
    }

    #[test]
    fn forgetting_a_permission_names_a_known_one() {
        assert_eq!(
            parse(r#"{"cmd":"forget_permission","card":4,"permission":"camera"}"#),
            Ok(Command::ForgetPermission {
                card: 4,
                permission: Permission::Camera,
            })
        );
        for odd in [
            r#"{"cmd":"forget_permission","card":4,"permission":"Camera"}"#,
            r#"{"cmd":"forget_permission","card":4,"permission":"teleport"}"#,
            r#"{"cmd":"forget_permission","card":4}"#,
            r#"{"cmd":"forget_permission","card":-1,"permission":"camera"}"#,
        ] {
            assert!(parse(odd).is_err(), "{odd}");
        }
    }

    #[test]
    fn rejects_unknown_and_malformed_commands() {
        assert!(parse(r#"{"cmd":"format_disk"}"#).is_err());
        assert!(parse(r#"{"cmd":"activate"}"#).is_err());
        assert!(parse("not json").is_err());
    }

    #[test]
    fn search_engine_commands_take_built_in_names_or_custom_ids() {
        use crate::navigation::omnibox::SearchEngine;
        use crate::navigation::search::CustomRef;
        assert_eq!(
            parse(r#"{"cmd":"set_search_engine","engine":"brave"}"#),
            Ok(Command::SetSearchEngine {
                engine: EngineId::Builtin(SearchEngine::Brave)
            })
        );
        assert_eq!(
            parse(r#"{"cmd":"set_search_engine","engine":{"custom":2}}"#),
            Ok(Command::SetSearchEngine {
                engine: EngineId::Custom(CustomRef { custom: 2 })
            })
        );
        assert!(parse(r#"{"cmd":"set_search_engine","engine":"https://evil.test/?q="}"#).is_err());
        assert!(parse(r#"{"cmd":"save_search_engine","id":null,"name":"a"}"#).is_err());
    }

    #[test]
    fn set_pinned_requires_a_boolean_flag() {
        assert_eq!(
            parse(r#"{"cmd":"set_pinned","id":2,"pinned":true}"#),
            Ok(Command::SetPinned {
                id: 2,
                pinned: true
            })
        );
        assert!(parse(r#"{"cmd":"set_pinned","id":2}"#).is_err());
        assert!(parse(r#"{"cmd":"set_pinned","id":2,"pinned":"yes"}"#).is_err());
        assert!(parse(r#"{"cmd":"set_pinned","id":2,"pinned":1}"#).is_err());
    }

    #[test]
    fn a_tab_is_added_to_a_group_by_its_id() {
        assert_eq!(
            parse(r#"{"cmd":"new_tab_in_group","group":4}"#),
            Ok(Command::NewTabInGroup { group: 4 })
        );
        assert!(parse(r#"{"cmd":"new_tab_in_group"}"#).is_err());
        assert!(parse(r#"{"cmd":"new_tab_in_group","group":-1}"#).is_err());
    }

    #[test]
    fn layout_commands_take_only_known_values() {
        assert_eq!(
            parse(r#"{"cmd":"set_address_bar","position":"top"}"#),
            Ok(Command::SetAddressBar {
                position: AddressBar::Top
            })
        );
        assert_eq!(
            parse(r#"{"cmd":"set_sidebar_side","side":"right"}"#),
            Ok(Command::SetSidebarSide {
                side: SidebarSide::Right
            })
        );
        assert_eq!(
            parse(r#"{"cmd":"set_new_tab_position","position":"top"}"#),
            Ok(Command::SetNewTabPosition {
                position: NewTabPosition::Top
            })
        );
        assert!(parse(r#"{"cmd":"set_new_tab_position","position":"middle"}"#).is_err());
        assert_eq!(
            parse(r#"{"cmd":"set_link_tabs","links":"next_to_opener"}"#),
            Ok(Command::SetLinkTabs {
                links: LinkTabs::NextToOpener
            })
        );
        assert!(parse(r#"{"cmd":"set_link_tabs","links":"beside"}"#).is_err());
        assert_eq!(
            parse(r#"{"cmd":"answer_program_link","id":3,"open":true}"#),
            Ok(Command::AnswerProgramLink { id: 3, open: true })
        );
        assert_eq!(
            parse(r#"{"cmd":"set_program_links","mode":"refuse"}"#),
            Ok(Command::SetProgramLinks {
                mode: ProgramLinks::Refuse
            })
        );
        assert!(parse(r#"{"cmd":"set_program_links","mode":"always"}"#).is_err());
        assert_eq!(
            parse(r#"{"cmd":"set_program_links_per_minute","limit":20}"#),
            Ok(Command::SetProgramLinksPerMinute { limit: 20 })
        );
        assert!(parse(r#"{"cmd":"set_program_links_per_minute","limit":-1}"#).is_err());
        assert_eq!(
            parse(r#"{"cmd":"set_address_colours","on":false}"#),
            Ok(Command::SetAddressColours { on: false })
        );
        assert!(parse(r#"{"cmd":"set_address_colours","on":"no"}"#).is_err());
        assert!(parse(r#"{"cmd":"set_address_bar","position":"bottom"}"#).is_err());
        assert!(parse(r#"{"cmd":"set_address_bar","position":"Top"}"#).is_err());
        assert!(parse(r#"{"cmd":"set_sidebar_side","side":null}"#).is_err());
        assert!(parse(r#"{"cmd":"place_dropdown","area":[1,2,3]}"#).is_err());
        assert!(parse(r#"{"cmd":"place_dropdown","area":[1,2,3,1e10]}"#).is_err());
        assert!(parse(r#"{"cmd":"layout_menu","menu":1,"root":[1,2],"subs":[{"path":[-1],"row":[0,1],"size":[1,1]}]}"#).is_err());
    }

    #[test]
    fn find_requires_text_and_both_flags() {
        assert_eq!(
            parse(r#"{"cmd":"find","text":"rust","forward":true,"next":false}"#),
            Ok(Command::Find {
                text: "rust".into(),
                forward: true,
                next: false
            })
        );
        assert!(parse(r#"{"cmd":"find","text":"rust"}"#).is_err());
        assert!(parse(r#"{"cmd":"find","forward":true,"next":false}"#).is_err());
    }

    #[test]
    fn region_reports_name_only_known_regions() {
        assert_eq!(
            parse(
                r#"{"cmd":"cycle_regions","forward":false,"current":"tab_list","open":["address_bar","tab_list"]}"#
            ),
            Ok(Command::CycleRegions {
                forward: false,
                current: Some(Region::TabList),
                open: vec![Region::AddressBar, Region::TabList],
            })
        );
        assert!(
            parse(r#"{"cmd":"cycle_regions","forward":true,"current":"menu","open":[]}"#).is_err()
        );
        assert!(
            parse(r#"{"cmd":"cycle_regions","forward":true,"current":null,"open":["Page"]}"#)
                .is_err()
        );
        assert!(parse(r#"{"cmd":"cycle_regions","forward":true,"current":null}"#).is_err());
    }

    #[test]
    fn errors_never_repeat_the_request() {
        let secret = "https://bank.test/reset?token=s3cr3t";
        for request in [
            format!(r#"{{"cmd":"navigat","input":"{secret}"}}"#),
            format!(r#"{{"cmd":"navigate","input":"{secret}","extra":{{"#),
            format!(r#"{{"cmd":"navigate","text":"{secret}"}}"#),
        ] {
            let error = parse(&request).unwrap_err();
            assert!(!error.contains("s3cr3t"), "{error}");
        }
    }

    #[test]
    fn parses_gestures_and_shortcut_commands() {
        assert_eq!(
            parse(r#"{"cmd":"gesture","gesture":"sidebar_empty_middle_click","clipboard":null}"#),
            Ok(Command::Gesture {
                gesture: Gesture::SidebarEmptyMiddleClick,
                clipboard: None
            })
        );
        assert_eq!(
            parse(
                r#"{"cmd":"bind_shortcut","action":"reload","chord":"Ctrl+Alt+R","replace":false}"#
            ),
            Ok(Command::BindShortcut {
                action: Action::Reload,
                chord: "Ctrl+Alt+R".into(),
                replace: false
            })
        );
        assert!(parse(r#"{"cmd":"run_action","action":"navigate"}"#).is_err());
        assert!(parse(r#"{"cmd":"gesture","gesture":"triple_click","clipboard":null}"#).is_err());
        assert!(
            parse(r#"{"cmd":"set_gesture","gesture":"sidebar_empty_double_click","action":5}"#)
                .is_err()
        );
    }

    /// One command of every variant. `announced` has no catch-all arm, so a new variant
    /// does not compile without a decision; this list makes the test see it too.
    fn one_of_each() -> Vec<Command> {
        use crate::navigation::omnibox::SearchEngine;
        use crate::workspace::spaces::{Color, Icon};
        vec![
            Command::Subscribe,
            Command::NewTab,
            Command::NewPrivateTab,
            Command::NewPrivateGroup,
            Command::NewTabInGroup { group: 1 },
            Command::NewContainerTab { container: 1 },
            Command::NewContainer,
            Command::RenameContainer {
                id: 1,
                name: "a".into(),
            },
            Command::SetContainerColor {
                id: 1,
                color: Color::Red,
            },
            Command::SetContainerProtection {
                id: 1,
                protection: crate::workspace::session::Protection::Everything,
            },
            Command::SetContainerDownloadDir { id: 1, path: None },
            Command::DeleteContainer { id: 1 },
            Command::SetWorkspaceContainer {
                id: 1,
                container: None,
            },
            Command::DismissNotice { id: Some(1) },
            Command::RestoreContainerTabs {
                container: 1,
                restore: true,
            },
            Command::RestoreSession {
                answer: SessionAnswer::Restore,
            },
            Command::SetRestoreMode {
                mode: RestoreMode::AfterCrash,
            },
            Command::AnswerProgramLink { id: 1, open: true },
            Command::SetProgramLinks {
                mode: ProgramLinks::Refuse,
            },
            Command::SetProgramLinksPerMinute { limit: 5 },
            Command::DismissCrashLoop {
                start_normally: true,
            },
            Command::SetAddressBar {
                position: AddressBar::Top,
            },
            Command::SetSidebarSide {
                side: SidebarSide::Right,
            },
            Command::SetNewTabPosition {
                position: NewTabPosition::Top,
            },
            Command::SetFileChooser {
                chooser: crate::settings::FileChooser::System,
            },
            Command::SetLinkTabs {
                links: LinkTabs::AtEnd,
            },
            Command::SetAddressColours { on: false },
            Command::SetAppearance {
                accent: Some(Accent::Green),
                density: Some(Density::Compact),
                corners: None,
                glass: Some(false),
            },
            Command::SaveSearchEngine {
                id: None,
                name: "a".into(),
                search_url: "https://a.test/?q=%s".into(),
                suggest_url: None,
                keyword: None,
            },
            Command::RemoveSearchEngine { id: 1 },
            Command::SetRemoteSuggestions { enabled: true },
            Command::OpenTab {
                url: "https://a.test/".into(),
            },
            Command::CloseTab { id: None },
            Command::CloseTabUnprompted,
            Command::Activate { id: 1, focus: true },
            Command::MoveTab {
                id: 1,
                before: None,
                workspace: None,
                group: None,
            },
            Command::MoveTabs {
                ids: vec![1, 2],
                before: None,
                workspace: None,
                group: None,
            },
            Command::SelectTab {
                id: 1,
                mode: SelectMode::Toggle,
            },
            Command::ClearSelection,
            Command::CloseTabs { ids: vec![1, 2] },
            Command::SetPinned {
                id: 1,
                pinned: true,
            },
            Command::NextTab,
            Command::PreviousTab,
            Command::NewWorkspace,
            Command::NewContainerWorkspace { container: 1 },
            Command::ToggleBookmark { id: 1 },
            Command::BookmarkTab {
                id: 1,
                folder: None,
            },
            Command::BookmarkCard { id: 1 },
            Command::EditBookmark {
                url: "https://a.test/".into(),
                title: "A".into(),
                colour: None,
                icon: None,
                tags: Vec::new(),
                note: String::new(),
                favourite: false,
                workspace: None,
            },
            Command::MoveBookmarks {
                nodes: Vec::new(),
                folder: None,
                before: None,
            },
            Command::RemoveBookmarks { nodes: Vec::new() },
            Command::NewBookmarkFolder {
                name: "a".into(),
                parent: None,
                rule: None,
            },
            Command::EditBookmarkFolder {
                id: "f0000000000000001".into(),
                name: "a".into(),
                colour: None,
                icon: None,
                workspace: None,
                rule: None,
            },
            Command::SetBookmarkFolderCollapsed {
                id: "f0000000000000001".into(),
                collapsed: true,
            },
            Command::OpenBookmarkFolder {
                id: "f0000000000000001".into(),
            },
            Command::ImportBookmarkFile {
                folder: "Imported".into(),
            },
            Command::ExportBookmarkFile,
            Command::SwitchWorkspace { id: 1, focus: true },
            Command::SwitchWorkspaceAt { index: 0 },
            Command::ActivateTabAt { index: None },
            Command::RenameWorkspace {
                id: 1,
                name: "a".into(),
            },
            Command::DeleteWorkspace { id: 1 },
            Command::MoveWorkspace {
                id: 1,
                before: None,
            },
            Command::StyleWorkspace {
                id: 1,
                icon: Icon::Home,
                color: Color::Blue,
            },
            Command::NewGroup { tab: 1 },
            Command::RenameGroup {
                id: 1,
                name: "a".into(),
            },
            Command::SetGroupColor {
                id: 1,
                color: Color::Red,
            },
            Command::SetGroupCollapsed {
                id: 1,
                collapsed: true,
            },
            Command::Ungroup { id: 1 },
            Command::CloseGroup { id: 1 },
            Command::SplitWith { id: 1 },
            Command::CloseSplit,
            Command::DragSplit { screen_x: None },
            Command::ToggleDevTools,
            Command::CloseDevTools,
            Command::SetDockSide {
                side: DockSide::Bottom,
            },
            Command::DragDock {
                screen: Some((1, 2)),
            },
            Command::Navigate { input: "a".into() },
            Command::Back,
            Command::Forward,
            Command::Reload,
            Command::ReloadBypassingCache,
            Command::Stop,
            Command::Home,
            Command::FocusAddressBar,
            Command::FocusFind,
            Command::CycleRegions {
                forward: true,
                current: None,
                open: vec![Region::AddressBar],
            },
            Command::HintTargets { count: 3 },
            Command::CancelHints,
            Command::Print,
            Command::Find {
                text: "a".into(),
                forward: true,
                next: false,
            },
            Command::StopFind,
            Command::ZoomIn,
            Command::ZoomOut,
            Command::ZoomReset,
            Command::ReopenClosedTab,
            Command::SetMuted { id: 1, muted: true },
            Command::SetKeepActive { id: 1, keep: true },
            Command::SetCompact { compact: true },
            Command::PeekSidebar { peek: true },
            Command::SetReplacements { enabled: false },
            Command::MinimizeWindow,
            Command::ToggleMaximizeWindow,
            Command::CloseWindow,
            Command::Quit,
            Command::Suggest { input: "a".into() },
            Command::ChooseSuggestion { index: 0 },
            Command::ListHistory { query: "a".into() },
            Command::ForgetVisit {
                url: "https://a.test/".into(),
            },
            Command::ClearHistory,
            Command::ListRemoteTabs,
            Command::SetTheme { light: true },
            Command::ChooseTheme { id: "a.b".into() },
            Command::SetThemeOverride {
                light: true,
                token: "accent".into(),
                value: Some("\"#123456\"".into()),
            },
            Command::ResetThemeOverrides,
            Command::ExportTheme { name: "a".into() },
            Command::SetReducedMotion { reduced: true },
            Command::SetSystemContrast { more: true },
            Command::SetFollowSystemContrast { follow: false },
            Command::SetFollowSystemTheme { follow: true },
            Command::SetSettingsOpen { open: true },
            Command::SetSearchEngine {
                engine: EngineId::Builtin(SearchEngine::Brave),
            },
            Command::SetAdBlocking { enabled: true },
            Command::SetFilterList {
                list: FilterList::EasyList,
                enabled: false,
            },
            Command::SetScriptlets { enabled: true },
            Command::UpdateFilterLists,
            Command::SetSiteAllowed { allowed: true },
            Command::SetDownloadDir { path: None },
            Command::ChooseDownloadDir { container: None },
            Command::SetMemoryBudget { mib: None },
            Command::SetChromiumOption {
                id: "back-forward-cache".into(),
                on: Some(true),
            },
            Command::ResetChromiumOptions,
            Command::SetExternalScheme {
                scheme: "steam".into(),
                policy: Some(crate::navigation::external::SchemePolicy::Ask),
            },
            Command::PluginGrant {
                plugin: "org.example.a".into(),
                capability: "tabs.read".into(),
                granted: true,
            },
            Command::Plugins {
                action: PluginAction::Refresh,
            },
            Command::PluginContainer {
                plugin: "org.example.a".into(),
                container: 3,
                allowed: true,
            },
            Command::CancelDownload { id: 1 },
            Command::PauseDownload { id: 1, pause: true },
            Command::ShowDownloads,
            Command::OpenDownload { id: 1 },
            Command::DeleteDownload { id: 1 },
            Command::LendDownloads { held: vec![1] },
            Command::UploadMenu {
                token: 1,
                action: UploadAction::Cancel { refocus: true },
            },
            Command::LayoutUploadMenu {
                token: 1,
                size: (320, 180),
            },
            Command::AnswerPrompt {
                id: 1,
                accept: true,
                text: String::new(),
                remember: true,
            },
            Command::AnswerWarning {
                id: 1,
                answer: crate::security::scam::WarningAnswer::Dismiss,
            },
            Command::AnswerWebAuthn {
                request: 1,
                generation: 1,
                answer: WebAuthnAnswer::Cancel,
            },
            Command::SetScamProtection {
                scam: crate::security::scam::Choices::default(),
            },
            Command::SetSponsorBlock {
                sponsorblock: crate::media::sponsorblock::Choices::default(),
            },
            Command::SetUpdateCheck { enabled: false },
            Command::RestartBrowser,
            Command::DismissUpdateNotice,
            Command::ClearTabs,
            Command::UndoClear { notice: 1 },
            Command::Installation {
                action: InstallAction::UpdateNow,
            },
            Command::CollectDiagnostics { plugin_ids: false },
            Command::ResetSponsorBlockStats,
            Command::RunAction {
                action: Action::Reload,
            },
            Command::Gesture {
                gesture: Gesture::SidebarEmptyMiddleClick,
                clipboard: None,
            },
            Command::Gesture {
                gesture: Gesture::SidebarEmptyDoubleClick,
                clipboard: None,
            },
            Command::RecordShortcut { action: None },
            Command::SetCaretBrowsing { on: true },
            Command::SetCaretBrowsingAsk { ask: false },
            Command::SetLandingMotion {
                motion: crate::landing::Motion::Never,
            },
            Command::CustomizeNewTab,
            Command::SetVimMode { on: true },
            Command::BindVimKeys {
                action: Action::Reload,
                keys: "r".into(),
                replace: false,
            },
            Command::UnbindVimKeys {
                action: Action::ScrollDown,
                keys: "j".into(),
            },
            Command::ResetVimKeys { action: None },
            Command::BindShortcut {
                action: Action::Reload,
                chord: "F7".into(),
                replace: false,
            },
            Command::UnbindShortcut {
                action: Action::Reload,
                chord: "F5".into(),
            },
            Command::ResetShortcuts { action: None },
            Command::SetGesture {
                gesture: Gesture::SidebarEmptyMiddleClick,
                action: None,
            },
            Command::OpenMenu {
                target: MenuTarget::Sidebar,
                x: 0,
                y: 0,
                top_bar: false,
            },
            Command::ChooseMenuItem { menu: 1, item: 0 },
            Command::CloseMenu {
                menu: 1,
                refocus: false,
            },
            Command::LayoutMenu {
                menu: 1,
                root: (200, 300),
                subs: Vec::new(),
            },
            Command::MenuPanels {
                menu: 1,
                open: vec![vec![0]],
            },
            Command::ShowSurface {
                token: 1,
                veil: None,
            },
            Command::SurfaceDrawn { token: 1 },
            Command::UiDrawn,
            Command::ReleaseSurface { token: 1 },
            Command::PlaceDropdown { area: None },
            Command::OpenSiteCard {
                card: CardKind::Lock,
                anchor: (0, 0, 16, 16),
                field: (0, 0, 200, 34),
                top_bar: false,
            },
            Command::CloseSiteCard {
                card: 1,
                refocus: false,
            },
            Command::LayoutSiteCard {
                card: 1,
                size: (344, 400),
            },
            Command::ClearSiteData { card: 1 },
            Command::SiteCardAction {
                card: 1,
                section: "browser.site".into(),
                key: "block".into(),
                on: Some(false),
            },
            Command::DeleteCookie { card: 1, index: 0 },
            Command::ForgetPermission {
                card: 1,
                permission: Permission::Camera,
            },
            Command::ClearSiteStorage {
                card: 1,
                storage: StorageType::Indexeddb,
            },
            Command::CopyCertificate { card: 1, index: 0 },
            Command::PasswordCard {
                token: 1,
                action: CardAction::Cancel,
            },
            Command::LayoutPasswordCard {
                token: 1,
                size: (360, 200),
            },
            Command::Passwords {
                action: PasswordsAction::Lock,
            },
            Command::Sites {
                action: SitesAction::ClearAll,
            },
            Command::Sites {
                action: SitesAction::SetDefault {
                    permission: Permission::Camera,
                    block: true,
                },
            },
        ]
    }

    #[test]
    fn sites_commands_name_listed_things_and_never_a_private_session() {
        assert_eq!(
            parse(
                r#"{"cmd":"sites","action":{"do":"list","context":{"kind":"container","id":3}}}"#
            ),
            Ok(Command::Sites {
                action: SitesAction::List {
                    context: Some(SiteContext::Container { id: 3 })
                }
            })
        );
        assert_eq!(
            parse(r#"{"cmd":"sites","action":{"do":"list","context":null}}"#),
            Ok(Command::Sites {
                action: SitesAction::List { context: None }
            })
        );
        assert_eq!(
            parse(
                r#"{"cmd":"sites","action":{"do":"set_permission","origin":"https://a.test","permission":"camera","state":"block"}}"#
            ),
            Ok(Command::Sites {
                action: SitesAction::SetPermission {
                    origin: "https://a.test".into(),
                    permission: Permission::Camera,
                    state: PermissionState::Block,
                }
            })
        );
        for hostile in [
            r#"{"cmd":"sites","action":{"do":"list","context":{"kind":"private","id":1}}}"#,
            r#"{"cmd":"sites","action":{"do":"list","context":{"kind":"container","id":-1}}}"#,
            r#"{"cmd":"sites","action":{"do":"delete_cookie","index":-1}}"#,
            r#"{"cmd":"sites","action":{"do":"delete_cookie","name":"sid","domain":"a.test"}}"#,
            r#"{"cmd":"sites","action":{"do":"set_permission","origin":"https://a.test","permission":"Camera","state":"allow"}}"#,
            r#"{"cmd":"sites","action":{"do":"set_permission","origin":"https://a.test","permission":"camera","state":"always"}}"#,
            r#"{"cmd":"sites","action":{"do":"set_default","permission":"midi","block":true}}"#,
            r#"{"cmd":"sites","action":{"do":"clear_site","site":"a.test"}}"#,
            r#"{"cmd":"sites","action":{"do":"forget_everything"}}"#,
        ] {
            assert!(parse(hostile).is_err(), "{hostile}");
        }
    }

    #[test]
    fn every_command_emits_events_or_says_why_not() {
        for command in one_of_each() {
            match announced(&command) {
                Announced::Emits(kinds) => assert!(!kinds.is_empty(), "{command:?}"),
                Announced::Silent(reason) => assert!(reason.len() > 10, "{command:?}"),
            }
        }
    }

    #[test]
    fn commands_never_announce_internal_or_plugin_owned_events() {
        use plugins::events::{KindRules, Requirement};
        for command in one_of_each() {
            if let Announced::Emits(kinds) = announced(&command) {
                for kind in kinds {
                    assert!(
                        matches!(kind.requirement(), Requirement::Capability(_)),
                        "{command:?} {kind:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn site_card_commands_name_a_card_never_a_site() {
        assert_eq!(
            parse(
                r#"{"cmd":"open_site_card","card":"shield","anchor":[1,2,3,4],"field":[0,0,9,9]}"#
            ),
            Ok(Command::OpenSiteCard {
                card: CardKind::Shield,
                anchor: (1, 2, 3, 4),
                field: (0, 0, 9, 9),
                top_bar: false
            })
        );
        // Unknown cards, a site where a card is expected and malformed anchors.
        for hostile in [
            r#"{"cmd":"open_site_card","card":"cookies","anchor":[1,2,3,4],"field":[0,0,9,9]}"#,
            r#"{"cmd":"open_site_card","card":"lock","anchor":[1,2,3],"field":[0,0,9,9]}"#,
            r#"{"cmd":"open_site_card","card":"lock","anchor":[1,2,3,4]}"#,
            r#"{"cmd":"open_site_card","card":"lock","anchor":[1,2,3,99999999999],"field":[0,0,9,9]}"#,
            r#"{"cmd":"clear_site_data","card":"https://bank.test"}"#,
            r#"{"cmd":"clear_site_data","card":-1}"#,
            r#"{"cmd":"layout_site_card","card":1,"size":[1.5,2]}"#,
            r#"{"cmd":"clear_site_storage","card":1,"storage":"cookies; rm -rf"}"#,
            r#"{"cmd":"clear_site_storage","card":1,"storage":"all"}"#,
            r#"{"cmd":"delete_cookie","card":1,"index":-1}"#,
            r#"{"cmd":"delete_cookie","card":1,"name":"sid"}"#,
            r#"{"cmd":"copy_certificate","card":1,"index":"0"}"#,
        ] {
            assert!(parse(hostile).is_err(), "{hostile}");
        }
    }

    #[test]
    fn site_data_never_produces_events() {
        for command in [
            Command::OpenSiteCard {
                card: CardKind::Lock,
                anchor: (0, 0, 1, 1),
                field: (0, 0, 1, 1),
                top_bar: false,
            },
            Command::ClearSiteData { card: 1 },
            Command::DeleteCookie { card: 1, index: 0 },
            Command::ForgetPermission {
                card: 1,
                permission: Permission::Camera,
            },
            Command::ClearSiteStorage {
                card: 1,
                storage: StorageType::LocalStorage,
            },
        ] {
            assert!(
                matches!(announced(&command), Announced::Silent(_)),
                "{command:?}"
            );
        }
    }

    #[test]
    fn typed_secrets_are_parsed_bounded_and_never_printed() {
        let command =
            parse(r#"{"cmd":"password_card","token":3,"action":{"do":"secret","text":"hunter2"}}"#)
                .unwrap();
        assert!(!format!("{command:?}").contains("hunter2"));
        assert!(matches!(announced(&command), Announced::Silent(_)));
        let edit = parse(
            r#"{"cmd":"passwords","action":{"do":"edit","id":"ab","username":"u","password":"pw","note":null}}"#,
        )
        .unwrap();
        assert!(!format!("{edit:?}").contains("\"pw\""));
        let long = "x".repeat(crate::passwords::logins::record::MAX_NOTE_LEN + 1);
        let request = format!(
            r#"{{"cmd":"password_card","token":3,"action":{{"do":"secret","text":"{long}"}}}}"#
        );
        assert!(parse(&request).is_err());
        // Unknown actions, methods and fields are refused.
        for hostile in [
            r#"{"cmd":"password_card","token":3,"action":{"do":"reveal_all"}}"#,
            r#"{"cmd":"password_card","token":3,"action":{"do":"method","method":"fingerprint"}}"#,
            r#"{"cmd":"passwords","action":{"do":"export"}}"#,
            r#"{"cmd":"password_card","token":-1,"action":{"do":"cancel"}}"#,
            r#"{"cmd":"password_card","token":3,"action":{"do":"secret","text":7}}"#,
        ] {
            assert!(parse(hostile).is_err(), "{hostile}");
        }
    }

    #[test]
    fn asking_for_tpm_access_never_produces_events() {
        for action in [
            CardAction::GrantAccess,
            CardAction::OpenTerminal,
            CardAction::OtherWay,
            CardAction::CopyCommand,
        ] {
            let command = Command::PasswordCard { token: 1, action };
            assert!(
                matches!(announced(&command), Announced::Silent(_)),
                "{command:?}"
            );
        }
    }

    #[test]
    fn typed_text_never_produces_events() {
        for command in [
            Command::Navigate {
                input: "secret".into(),
            },
            Command::Suggest {
                input: "secret".into(),
            },
            Command::ListHistory {
                query: "secret".into(),
            },
            Command::AnswerPrompt {
                id: 1,
                accept: true,
                text: "secret".into(),
                remember: false,
            },
            parse(r#"{"cmd":"answer_web_authn","request":1,"generation":2,"answer":{"do":"pin","pin":"1234","confirmation":null}}"#).unwrap(),
        ] {
            assert!(
                matches!(announced(&command), Announced::Silent(_)),
                "{command:?}"
            );
        }
    }
}
