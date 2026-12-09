//! The shell's state: one `Shell` value per process, owned by the CEF UI thread.
//!
//! Every part of the shell reads and changes it through `with_shell`, which borrows it for
//! the length of one closure. CEF calls can re-enter our handlers synchronously, so no CEF
//! call that may do so is ever made inside `with_shell`: take what the call needs out of
//! the state, release it, then call CEF. Only views the shell rearranges are kept here,
//! never decorations such as the corner masks' buttons: a view whose last reference goes
//! after CEF shut down (with the thread-local state) is destroyed then, and Chromium's
//! accessibility code aborts.

use super::*;

/// Live browsers (UI + tabs). The message loop quits when the count reaches zero.
pub(super) static OPEN_BROWSERS: AtomicUsize = AtomicUsize::new(0);

thread_local! {
    static SHELL: RefCell<Shell> = RefCell::new(Shell::default());
}

/// Tabs a window's sidebar is dragging. Only the browser knows which tabs a drag
/// carries: another window's page accepts a drop of tabs only while one is registered,
/// so a drag a web page forges with the browser's media type moves nothing.
pub(super) struct TabDrag {
    /// The window the tabs are in.
    pub(super) from: WindowId,
    pub(super) ids: Vec<TabId>,
    /// Tells this drag from a later one, for the tasks that end it.
    pub(super) serial: u64,
}

/// Tabs closed together by "Clear" under the pinned tabs (`dispatch::tab::clear_tabs`).
pub(super) struct Cleared {
    pub(super) id: u32,
    pub(super) window: WindowId,
    /// How many tabs it closed, private ones included.
    pub(super) count: usize,
    /// The URL and session of each tab its Undo reopens, in list order; private tabs are
    /// not among them, since their session ends with them.
    pub(super) tabs: Vec<(String, Session)>,
    /// The new tab it opened because nothing else was left; its Undo closes it again
    /// while it still shows the new tab page.
    pub(super) placeholder: Option<TabId>,
}

#[derive(Default)]
pub(super) struct Shell {
    /// The browser's windows, in the order they opened (see `WindowState`).
    pub(super) windows: std::collections::BTreeMap<WindowId, WindowState>,
    /// What a window that is gone is written to (see `win_mut`).
    pub(super) gone: WindowState,
    /// Last window id handed out; ids are never reused.
    pub(super) last_window: WindowId,
    /// The window the user last activated: where what has no window of its own (a
    /// notice, a card no tab asked for) is shown.
    pub(super) focused: WindowId,
    /// Tabs being dragged out of a window's sidebar, which another window's sidebar may
    /// take (see `windows::start_tab_drag`).
    pub(super) tab_drag: Option<TabDrag>,
    /// Last drag serial handed out.
    pub(super) last_tab_drag: u64,
    /// The user asked to quit: closing a window ends the browser even while others are
    /// open.
    pub(super) quitting: bool,
    /// Pages' pop-ups waiting for their view delegate (see `take_popup`).
    pub(super) popup_requests: std::collections::VecDeque<PopupRequest>,
    /// Pop-ups waiting for their view, in order, with their opener and CEF's pop-up id
    /// (see `show_popup`, `popup_aborted`).
    pub(super) popup_views: std::collections::VecDeque<((TabId, i32), PopupView)>,
    /// Open pop-up windows by key (see `popup_windows`).
    pub(super) popups: HashMap<u32, PopupWindow>,
    pub(super) next_popup: u32,
    pub(super) address_bar: AddressBar,
    pub(super) sidebar_side: SidebarSide,
    /// Where the sidebar's new tab row is.
    pub(super) new_tab_position: NewTabPosition,
    /// Where links opened from a tab go (see `spaces::link_landing`).
    pub(super) link_tabs: LinkTabs,
    /// Links other programs hand over: the setting, the questions waiting, the rate.
    pub(super) program_links: program_links::ProgramLinksState,
    /// What a page's request for files shows (see `upload_menu`).
    pub(super) file_chooser: settings::FileChooser,
    /// Whether the address takes its tints under the pointer (see `settings`).
    pub(super) address_colours: bool,
    /// The browser's own layout (`theme::builtin::default_layout`), read when the
    /// browser starts.
    pub(super) own_layout: Option<theme::layout::Layout>,
    /// The chosen theme's id, the themes there are to choose from and the user's
    /// overrides (see `ui::theme`).
    pub(super) theme: String,
    pub(super) themes: Vec<theme::Theme>,
    pub(super) theme_overrides: Overrides,
    /// The look they resolve to in the current variant (see `refresh_look`); `None`
    /// until the settings are read.
    pub(super) look: Option<theme::Look>,
    /// Where the last theme export went, or why it failed; shown in the settings
    /// until they close.
    pub(super) theme_exported: Option<Result<String, String>>,
    /// Settings, Backups (see `backups`).
    pub(super) backups: backups::Backups,
    /// Settings, Sync (see `syncing`).
    pub(super) sync: syncing::SyncShell,
    /// DevTools frontends being given the browser's appearance, by browser id (see
    /// `style_devtools`).
    pub(super) devtools_styles: HashMap<i32, StyleRun>,
    /// The stylesheet holding the browser's appearance in each DevTools frontend, by
    /// browser id, refilled when the theme changes (see `restyle_devtools`).
    pub(super) devtools_sheets: HashMap<i32, String>,
    pub(super) ui_url: String,
    pub(super) entries: HashMap<TabId, TabEntry>,
    pub(super) next_id: TabId,
    pub(super) closing: bool,
    pub(super) policy: Policy,
    pub(super) memory: Option<Monitor>,
    pub(super) last_discard: Option<Instant>,
    /// Last compression: when, the governed memory before it, and the bytes requested.
    pub(super) last_compress: Option<(Instant, u64, u64)>,
    pub(super) compress_backoff_until: Option<Instant>,
    /// Frozen tabs whose renderers were compressed since they were last frozen (see
    /// `governor::compress_after_freeze`).
    pub(super) compressed_frozen: HashSet<TabId>,
    pub(super) download_dir: Option<std::path::PathBuf>,
    /// Downloads of this session, oldest first.
    pub(super) downloads: Vec<DownloadEntry>,
    /// Downloads waiting for the downloads thread to choose their file, by download id.
    pub(super) naming: HashMap<u32, BeforeDownloadCallback>,
    /// Why downloads that are still being named look like programs in disguise (see
    /// `disguise`), until their entry is listed.
    pub(super) download_warnings: HashMap<u32, String>,
    /// The browser's ids of CEF's downloads, which repeat across sessions.
    pub(super) download_ids: downloads::DownloadIds,
    /// File choosers waiting for the portal's answer, by request id (see
    /// `handlers::file_dialog`), and the last id given.
    pub(super) file_dialogs: HashMap<u32, FileDialogCallback>,
    pub(super) last_file_dialog: u32,
    /// The requests of `file_dialogs` handed to the portal, with the identifier of the
    /// browser whose page asked: withdrawn when that page goes.
    #[cfg(target_os = "linux")]
    pub(super) portal_choosers: HashMap<u32, i32>,
    /// The sidebar shows icons only.
    pub(super) compact: bool,
    /// URLs of closed tabs and their sessions, most recent last, for Ctrl+Shift+T.
    pub(super) closed: Vec<(String, Session)>,
    /// The tabs the last "Clear" closed, while its notice can still bring them back.
    pub(super) cleared: Option<Cleared>,
    pub(super) next_cleared: u32,
    /// Questions waiting for the user, oldest first.
    pub(super) prompts: Vec<Prompt>,
    /// WebAuthn requests waiting for the user (`webauthn`).
    pub(super) webauthn: Vec<WebAuthnRequest>,
    pub(super) next_prompt: u32,
    /// Scam warnings waiting for the user (see `warnings`).
    pub(super) warnings: Vec<Warning>,
    pub(super) next_warning: u32,
    /// Pairs of page site and saved site whose password-reuse warning the user
    /// dismissed; memory only.
    pub(super) reuse_dismissed: Vec<(String, String)>,
    /// Page sites whose "may be" password-reuse warning (while the saved passwords are
    /// locked) the user dismissed; memory only.
    pub(super) reuse_maybe_dismissed: Vec<String>,
    /// Tabs and what the user chose to continue to in them after the browser stopped it:
    /// a look-alike site, a host on a threat list; memory only.
    pub(super) continued: Vec<(TabId, String)>,
    /// What each tab's page did to keep the user from leaving (see `flood`): its
    /// dialogs and the permission requests the user refused; memory only.
    pub(super) pressure: HashMap<TabId, crate::security::flood::Pressure>,
    /// Each tab's open round of checks for a disguised command its page copied (see
    /// `clickfix::removal`); a round's entry goes with its last check, even after its
    /// tab closed.
    pub(super) clipboard_removals: HashMap<TabId, crate::security::clickfix::removal::Removal>,
    /// Where interface preferences are saved; `None` until `open`.
    pub(super) settings_file: Option<std::path::PathBuf>,
    /// Pages visited in this session (memory only, see `history`).
    pub(super) history: Vec<Visit>,
    /// Address-bar suggestions for the input the UI last asked about.
    pub(super) suggestions: Vec<UiSuggestion>,
    /// Counts address-bar inputs, so an answer for older input is recognised and dropped.
    pub(super) suggest_generation: u64,
    /// The remote suggestion request for the current input, waiting or running.
    pub(super) suggest_pending: Option<PendingSuggest>,
    /// Suggestion requests of new tab pages' search boxes, by their own generation
    /// number (`suggestions::answer_new_tab`).
    pub(super) new_tab_suggest: HashMap<u64, NewTabSuggest>,
    pub(super) new_tab_suggest_generation: u64,
    /// Settings the UI shows and changes (see `settings::Settings`).
    pub(super) search: EngineId,
    pub(super) custom_engines: Vec<CustomEngine>,
    /// The user's bookmarks, their folders and the read-later list (see `bookmarks`).
    pub(super) bookmarks: Vec<bookmarks::Bookmark>,
    pub(super) bookmark_folders: Vec<bookmarks::Folder>,
    pub(super) read_later: Vec<bookmarks::ReadLater>,
    /// Goes up each time the settings are saved, which every change to the bookmarks
    /// does: the UI page is sent the bookmarks again when it changed.
    pub(super) bookmarks_rev: u64,
    pub(super) remote_suggestions: bool,
    pub(super) follow_system: bool,
    /// Use the high contrast theme while the system asks for more contrast
    /// (`window::SYSTEM_CONTRAST`).
    pub(super) follow_system_contrast: bool,
    pub(super) ad_blocking: bool,
    /// Privacy signals, cookies and tracking parameters (see `privacy`).
    pub(super) privacy: crate::security::privacy::Choices,
    /// Which scam protections are on (see `scam`).
    pub(super) scam: crate::security::scam::Choices,
    /// SponsorBlock's choices, totals, answers and what each tab was sent.
    pub(super) sponsorblock: sponsorblock::SponsorBlock,
    /// The update check: its setting, the last manifest accepted and the notice.
    pub(super) updates: update_check::UpdateCheck,
    /// Installing from the AppImage and the installation's updates (`installation`).
    pub(super) installation: installation::Installation,
    /// The Chromium components this start applied and the Widevine check's verdict.
    pub(super) components: components::ComponentsState,
    /// The Chromium options the user chose (see `flags`), and the feature choices this
    /// start applied (none in safe mode), which tell what waits for a restart.
    pub(super) chromium: crate::system::flags::Choices,
    pub(super) chromium_started: crate::system::flags::Choices,
    /// The user's changes to which links to other programs are asked about and which
    /// are refused (`navigation::external`).
    pub(super) external_schemes: crate::navigation::external::Overrides,
    /// The user's switches for plugins' filter lists and rule files
    /// (`Settings::plugin_lists`), kept for plugins that are not loaded too.
    pub(super) plugin_lists:
        std::collections::BTreeMap<String, std::collections::BTreeMap<String, bool>>,
    /// The user's answers to plugins' suggested shortcuts (`Settings::plugin_hotkeys`),
    /// kept for plugins that are not loaded too.
    pub(super) plugin_hotkeys:
        std::collections::BTreeMap<String, std::collections::BTreeMap<String, String>>,
    pub(super) filter_lists: Vec<FilterList>,
    /// Scriptlets are on (`Settings::scriptlets`).
    pub(super) scriptlets: bool,
    /// What the filter-lists worker last reported.
    pub(super) filters: shield::FilterStatus,
    /// The download folder chosen in the settings, if any (`download_dir` is the one used).
    pub(super) custom_download_dir: Option<std::path::PathBuf>,
    /// Why the folder last chosen for downloads was refused, and for which container
    /// (`None`: the browser's folder); shown in the settings until a folder is chosen
    /// again.
    pub(super) folder_problem: Option<(Option<ContainerId>, String)>,
    pub(super) memory_budget_mb: Option<u64>,
    /// The first-run flow was finished or skipped (`Settings::onboarded`). While it is
    /// not, the settings are open and the UI page shows the flow in their place.
    pub(super) onboarded: bool,
    /// The new tab page's shared board and choices (`Settings::landing`, ADR 0071).
    pub(super) landing: crate::landing::Landing,
    /// What the user wrote on new tab pages, kept in `landing-notes.json`
    /// (`landing_page`); `None` until the file was read, or when it could not be.
    pub(super) landing_notes: Option<crate::landing::notes::Notes>,
    /// The tab whose new tab page opens in edit mode (asked for from the settings).
    pub(super) landing_edit_next: Option<TabId>,
    /// Workspaces and tab groups (see `spaces`), and the workspace on screen.
    pub(super) spaces: Spaces,
    /// Service worker versions, followed through DevTools on the UI browser.
    pub(super) workers: Workers,
    pub(super) worker_observer: Option<WindowId>,
    /// Tabs being discarded whose service workers are stopped once the tab is closed.
    pub(super) worker_stops: Vec<TabId>,
    pub(super) next_menu: u32,
    /// Id of the next DevTools message of a tab's lock question (see `lock_probe`).
    pub(super) next_probe_message: i32,
    /// Id of the next DevTools message lending files to a UI page (see `download_drag`).
    pub(super) next_lend_message: i32,
    /// Id of the next DevTools message asking a page where its file input is (see
    /// `upload_menu`).
    pub(super) next_upload_message: i32,
    /// Number of the next file the upload menu fetches from a link: its directory's name.
    pub(super) next_upload_slot: u32,
    /// The directories of files fetched from links that pages were given, by the
    /// identifier of the tab's browser; removed when that browser closes (see
    /// `upload_menu`).
    pub(super) upload_dirs: HashMap<i32, Vec<std::path::PathBuf>>,
    /// The image being copied from a page, and the ids of the copies and of their
    /// DevTools messages (see `image_copy`).
    pub(super) image_copy: Option<ImageCopy>,
    pub(super) next_image_copy: u32,
    pub(super) latest_image_copy: u32,
    pub(super) next_image_message: i32,
    /// The link hints shown in a window, and the ids of the sessions and of their
    /// DevTools messages (see `link_hints`).
    pub(super) link_hints: Option<LinkHints>,
    pub(super) next_link_hints: u32,
    pub(super) next_hints_message: i32,
    /// The page being saved, and the id of the next snapshot message (see `page_save`).
    pub(super) page_save: Option<PageSave>,
    pub(super) next_save_message: i32,
    /// Id of the next DevTools message that styles a PDF viewer (see `pdf_viewer`).
    pub(super) next_viewer_message: i32,
    /// Print jobs whose PDF is being copied to the download folder, by download id,
    /// with the callback that ends each (see `save_print_job`).
    pub(super) print_jobs: HashMap<u32, PrintJobCallback>,
    /// Download id of the next print job (see `save_print_job`).
    pub(super) next_print: u32,
    /// Tabs whose next print job the user asked for, not the page (see `print_page`).
    pub(super) user_prints: HashSet<TabId>,
    /// Where the tab of each file the browser is saving (pages, print jobs) lives for
    /// plugins, by download id, until the file is listed; a file without one is never
    /// reported to plugins.
    pub(super) save_scopes: HashMap<u32, plugins::scope::Scope>,
    /// Counts the pages' fullscreens, so a hint's timer from an earlier one hides
    /// nothing (see `fullscreen`).
    pub(super) fullscreen_generation: u64,
    /// Answers to permission requests while the browser runs, for the lock card.
    pub(super) permission_answers: Vec<prompts::Answer>,
    /// Answers the user chose to remember for sites (see `site_permissions`).
    pub(super) site_permissions: permissions::Decisions,
    /// The Sites settings and the permissions blocked for every site (see `sites`).
    pub(super) sites: sites::Sites,
    /// Answers Chromium records for a visit only, by session, origin and content setting:
    /// cleared once no tab of the session shows the site
    /// (`site_permissions::release_visit_answers`).
    pub(super) visit_answers: Vec<(Session, String, ContentSettingTypes)>,
    /// The profile is a throwaway one (`guard::is_throwaway`): developer entries show.
    pub(super) throwaway: bool,
    /// The desktop session is Wayland (`permissions::wayland_session`): a page's request
    /// for the screen is refused with a notice (`handlers::permission`).
    pub(super) wayland_session: bool,
    /// Hotkeys and sidebar gestures (see `keymap`).
    pub(super) keymap: Keymap,
    /// Whether plugins may replace pieces of the interface, and the pieces the user
    /// accepted for each (see `pieces`).
    pub(super) consent: plugins::pieces::Consent,
    /// Where the user paused plugins (`Settings::plugin_paused`), kept for plugins that
    /// are not loaded too.
    pub(super) paused: plugins::pause::Paused,
    /// Started with `--safe-mode`: nothing is replaced and the window has the browser's
    /// own layout, whatever the settings say.
    pub(super) safe_mode: bool,
    /// The open tabs kept between runs (see `session_restore`).
    pub(super) session_restore: session_restore::SessionRestore,
    pub(super) gestures: Gestures,
    /// The action whose new shortcut the next key pressed in the UI becomes.
    pub(super) recording: Option<actions::Action>,
    /// Why the last shortcut the user recorded was not bound, until the next attempt.
    pub(super) shortcut_notice: Option<UiShortcutNotice>,
    /// Caret browsing is on in every session (see `caret`).
    pub(super) caret_browsing: bool,
    /// F7 asks before turning caret browsing on.
    pub(super) caret_browsing_ask: bool,
    /// Vim mode (see `vim_mode`): whether it is on, its keys, why the last keys the
    /// user chose were not bound, the first key of a sequence being typed, the tab in
    /// insert mode, the world pages are scrolled from and its next message id.
    pub(super) vim_mode: bool,
    pub(super) vim: crate::input::vim::VimMap,
    pub(super) vim_notice: Option<UiShortcutNotice>,
    pub(super) vim_pending: Option<crate::input::vim::Pending>,
    pub(super) vim_insert: Option<TabId>,
    pub(super) vim_world: Option<VimWorld>,
    pub(super) next_vim_message: i32,
    /// Request contexts of the sessions other than the default one, kept while any tab
    /// (discarded ones included) belongs to the session. Dropping a private session's
    /// context, once its browsers are gone, is what discards its data.
    pub(super) contexts: HashMap<Session, RequestContext>,
    /// Watches of each session's per-host zoom (`page_zoom`), the default session's
    /// included; removed with the session's context, which they would keep alive.
    pub(super) zoom_watches: HashMap<Session, Registration>,
    /// Sessions whose context CEF has initialized and that use the profile directory
    /// they were given: only their contexts take browsers (see `tab_views::session_context`).
    pub(super) ready: HashSet<Session>,
    /// Sessions whose context is being prepared (its directory seeded, or CEF still
    /// initializing it); their tabs wait (`TabEntry::awaiting`).
    pub(super) preparing: HashSet<Session>,
    /// Last private session id handed out; ids are never reused.
    pub(super) last_private: PrivateId,
    /// The profile's containers (see `session::Containers`).
    pub(super) containers: Containers,
    /// Containers deleted whose data directories are removed at the next start; kept in
    /// `settings.json` until then (see `session::remove_leftovers`).
    pub(super) deleted_containers: Vec<ContainerId>,
    /// Root of the profile, where containers keep their data.
    pub(super) data_dir: std::path::PathBuf,
    /// The browser's messages for the user, shown until dismissed (see `ui::notices`).
    pub(super) notices: notices::Queue,
    /// Saved passwords and keyrings (see `passwords`).
    pub(super) passwords: passwords::Passwords,
}

/// A window's number, unique for the browser's life.
pub(super) type WindowId = u32;

/// What belongs to one window: its views, its UI page and what that page shows, and
/// its tabs. Workspaces, containers and settings are the browser's; every window shows
/// one workspace at a time, with the tabs of that workspace that are its own.
#[derive(Default)]
pub(super) struct WindowState {
    pub(super) window: Option<Window>,
    /// The page column next to the sidebar: the top bar (when shown) above the stage.
    pub(super) column: Option<Panel>,
    /// The pages (`content`) and, on throwaway profiles, the dock after them (see
    /// `create_dock`).
    pub(super) stage: Option<Panel>,
    pub(super) stage_layout: Option<BoxLayout>,
    pub(super) content: Option<Panel>,
    pub(super) content_layout: Option<BoxLayout>,
    /// The row below the top bar: the sidebar's room and the page column.
    pub(super) row: Option<Panel>,
    /// The sidebar's room in the row; the UI view is drawn over it (see `place_sidebar`).
    pub(super) sidebar_room: Option<Panel>,
    /// The overlay that holds the UI view, over the sidebar's room or, while the settings
    /// are open, over the whole window.
    pub(super) sidebar_overlay: Option<OverlayController>,
    /// The compact sidebar shows wide over the pages while the pointer is on it.
    pub(super) sidebar_peek: bool,
    /// How much of the wide sidebar the peek shows, 0 to 1, and its motion there.
    pub(super) peek_shown: f64,
    pub(super) peek_motion: Option<PeekMotion>,
    /// The sidebar moving to its width after `compact` changed (see `set_compact`).
    pub(super) sidebar_motion: Option<SidebarMotion>,
    /// The top bar: a window the UI page opens and draws into (see `adopt_top_bar`).
    /// Created the first time the address bar moves to the top; hidden, not closed,
    /// when it moves back.
    pub(super) top_bar: Option<BrowserView>,
    pub(super) top_bar_browser: Option<Browser>,
    /// DevTools message asking the UI page to open the top bar, until it answers.
    pub(super) top_bar_request: Option<i32>,
    /// The surface over the window that menus and dropdowns are drawn on (see
    /// `adopt_surface`): only its overlay controller is kept, the view tree owns the view.
    pub(super) surface: Option<OverlayController>,
    pub(super) surface_browser: Option<Browser>,
    pub(super) surface_request: Option<i32>,
    /// Search's sources card beside the page (see `search_card::adopt`): a view of the
    /// page area, hidden but where no card is shown.
    pub(super) search_card: Option<BrowserView>,
    pub(super) search_card_browser: Option<Browser>,
    pub(super) search_card_request: Option<i32>,
    /// The windows the UI page is opening, in order, from `on_before_popup` until their
    /// views exist: at startup it may open the top bar and the surface back to back.
    pub(super) opening: std::collections::VecDeque<Popup>,
    /// What the surface shows now (see `SurfaceUse`).
    pub(super) surface_use: Option<SurfaceUse>,
    /// The overlay that covers the surface while it gets its size (see `add_veil`), and
    /// the use it covers.
    pub(super) veil: Option<OverlayController>,
    pub(super) veil_token: Option<u32>,
    /// The cover over the window until the UI page has drawn (see `startup_cover`).
    pub(super) startup_cover: Option<StartupCover>,
    /// The window as the layout in use arranges it for the layout settings and the
    /// window's width now (see `arrange`). Set before the window is created.
    pub(super) arrangement: Option<theme::layout::Arrangement>,
    /// Corner masks, one set per page (two in split view).
    pub(super) corner_masks: Vec<CornerMask>,
    /// Share of the page area the left page takes in split view; `None`: half.
    pub(super) split_ratio: Option<f64>,
    /// The divider between split pages while split view is on, and its browser.
    pub(super) divider: Option<(BrowserView, OverlayController)>,
    pub(super) divider_browser: Option<Browser>,
    /// The panel of developer tools beside or below the pages (see `dock`).
    pub(super) dock: Dock,
    pub(super) ui_view: Option<BrowserView>,
    pub(super) ui_browser: Option<Browser>,
    pub(super) subscriber: Option<Arc<Mutex<dyn BrowserSideCallback>>>,
    pub(super) tabs: TabList,
    /// Result of the search in the active tab while the find bar is open.
    pub(super) find: Option<UiFind>,
    /// The tab being searched since the search started (`find.started`), so that each
    /// typed letter does not report a new search.
    pub(super) searching: Option<TabId>,
    /// Target of the link under the pointer in the active tab (empty: none).
    pub(super) status: String,
    /// The settings cover the page area.
    pub(super) settings_open: bool,
    /// The view that had the focus when F6 asked the UI page for its regions, until
    /// it answers (see `focus_regions`).
    pub(super) region_from: Option<FocusedView>,
    pub(super) active_workspace: WorkspaceId,
    /// Tab shown next to the active one in split view.
    pub(super) split: Option<TabId>,
    /// Tabs selected together in the sidebar (see `tabs::Selection`); read through
    /// `selected`, which leaves out tabs that closed or left the workspace on screen.
    pub(super) selection: Selection,
    /// The open context menu, or the last one (see `OpenMenu`).
    pub(super) menu: Option<OpenMenu>,
    /// The page that has the whole window, and what its fullscreen hid (see
    /// `fullscreen`).
    pub(super) fullscreen: Option<PageFullscreen>,
    /// The open site card, or the last one (see `OpenCard`).
    pub(super) card: Option<OpenCard>,
    /// Files of finished downloads on their way to the UI page (see `download_drag`).
    pub(super) lend: Option<Lend>,
    /// The upload menu on screen, or the last one (see `upload_menu`).
    pub(super) upload: Option<UploadMenu>,
    /// The escape chord was pressed and the UI page was asked for the lock card; the
    /// next card opened is marked as the escape chord's (`site_cards::escape`).
    pub(super) escape_pending: bool,
    /// The observer of the UI page's DevTools messages (see `observe_ui_devtools`).
    pub(super) ui_observer: Option<Registration>,
    /// The window is closing: its browsers were asked to close.
    pub(super) closing: bool,
    /// When this window alone began to close, while others stay open (see
    /// `windows::close_one_window`).
    pub(super) closing_since: Option<Instant>,
}

/// The windows the UI page may open.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Popup {
    TopBar,
    Surface,
    DockHeader,
    DockSplitter,
    SearchCard,
}

pub(super) struct TabEntry {
    /// `None` while the tab is discarded.
    pub(super) view: Option<BrowserView>,
    pub(super) browser: Option<Browser>,
    pub(super) title: String,
    pub(super) url: String,
    pub(super) loading: bool,
    pub(super) can_go_back: bool,
    pub(super) can_go_forward: bool,
    pub(super) frozen: bool,
    /// The user pinned this tab; the UI lists pinned tabs above the others.
    pub(super) pinned: bool,
    /// The user marked this tab "keep active": the memory governor leaves it alone.
    pub(super) keep_active: bool,
    /// The page's favicon as a PNG `data:` URL, re-encoded by the browser process.
    pub(super) favicon: Option<String>,
    /// The browser is being closed to discard the tab; keep the tab entry.
    pub(super) discarding: bool,
    /// The page was discarded in place (`system::contents`): the browser and its view
    /// stay, its renderer is gone, and the page reloads from its history entry when the
    /// tab wakes. DevTools calls to the page wait until then.
    pub(super) discarded_in_place: bool,
    /// The page's renderer ended without the browser asking (a crash, the kernel's
    /// out-of-memory killer) and the crash page was not shown yet: it is shown when the
    /// tab is (see `tab_views::renderer_ended`).
    pub(super) crashed: bool,
    /// The page started an audio stream since it last navigated.
    pub(super) played_audio: bool,
    /// The page sounds now, as far as the browser can tell (see
    /// `tab_governor::poll_audible`; `played_audio` remembers any stream since navigation).
    pub(super) audible: bool,
    /// When the page last sounded or started an audio stream; the governor leaves it
    /// awake for a while after (`tab_governor::AUDIBLE_GRACE`).
    pub(super) last_audible: Option<Instant>,
    pub(super) muted: bool,
    /// Zoom level requested for this tab (see `zoom`).
    pub(super) zoom: f64,
    /// Workspace the tab belongs to.
    pub(super) workspace: WorkspaceId,
    /// Group the tab belongs to, always one of its workspace.
    pub(super) group: Option<GroupId>,
    /// The tab it was opened from as a link, so links opened one after another from the
    /// same tab keep their order (see `spaces::link_landing`).
    pub(super) opener: Option<TabId>,
    /// Another program handed its address to the browser (`program_links`): its row,
    /// tooltip and lock card say so for as long as the tab is open.
    pub(super) from_program: bool,
    /// The user typed into an editable field since the page last navigated.
    pub(super) user_input: bool,
    /// The last characters typed into the page's editable fields, compared with saved
    /// passwords (see `reuse`); cleared when the page navigates.
    pub(super) typed: crate::security::reuse::Typed,
    /// The last question to the page about its locks (see `lock_probe`), since it
    /// last navigated.
    pub(super) lock_probe: Option<LockProbe>,
    /// The PDF viewer the tab shows and the browser's style sheet in it (see
    /// `pdf_viewer`), since the page last navigated.
    pub(super) pdf_viewer: Option<PdfViewer>,
    pub(super) background_since: Option<Instant>,
    /// Cookie jar and storage of the tab, fixed for its life (see `session`).
    pub(super) session: Session,
    /// DevTools for this tab, shown in the dock while the tab is active (throwaway
    /// profiles only), their browser, and the connection between them and the page.
    pub(super) devtools: Option<BrowserView>,
    pub(super) devtools_browser: Option<Browser>,
    pub(super) bridge: Option<Bridge>,
    /// The address to load once the tab's session can take browsers: CEF initializes a
    /// request context asynchronously, and a browser created before fails.
    pub(super) awaiting: Option<String>,
}

impl TabEntry {
    pub(super) fn new(url: &str, session: Session) -> Self {
        Self {
            session,
            view: None,
            browser: None,
            title: String::new(),
            url: url.to_string(),
            loading: true,
            can_go_back: false,
            can_go_forward: false,
            frozen: false,
            pinned: false,
            keep_active: false,
            favicon: None,
            discarding: false,
            discarded_in_place: false,
            crashed: false,
            played_audio: false,
            audible: false,
            last_audible: None,
            muted: false,
            zoom: 0.0,
            workspace: 0,
            group: None,
            opener: None,
            from_program: false,
            user_input: false,
            typed: Default::default(),
            lock_probe: None,
            pdf_viewer: None,
            background_since: None,
            devtools: None,
            devtools_browser: None,
            bridge: None,
            awaiting: None,
        }
    }

    /// The tab has no browser because it was discarded (not because its session is
    /// still opening).
    pub(super) fn discarded(&self) -> bool {
        self.view.is_none() && self.awaiting.is_none()
    }
}

pub(super) fn with_shell<R>(f: impl FnOnce(&mut Shell) -> R) -> R {
    SHELL.with(|s| f(&mut s.borrow_mut()))
}

/// Applies `f` to window `w`'s state; `None` once the window is gone (a task posted
/// before it closed).
pub(super) fn with_window<R>(w: WindowId, f: impl FnOnce(&mut WindowState) -> R) -> Option<R> {
    with_shell(|s| s.windows.get_mut(&w).map(f))
}

thread_local! {
    /// What a window that is gone reads as: no views, no tabs. Leaked once per thread,
    /// so it is never dropped after CEF shut down.
    static NO_WINDOW: &'static WindowState = Box::leak(Box::default());
}

impl Shell {
    /// Registers a new window's state under a new id, which it returns. The window
    /// counts as the one last activated until another is.
    pub(super) fn add_window_state(&mut self, win: WindowState) -> WindowId {
        self.last_window += 1;
        let w = self.last_window;
        self.windows.insert(w, win);
        self.focused = w;
        w
    }

    /// Window `w`'s state; once the window is gone (a task posted before it closed), an
    /// empty one, as the window's own state read after its views were released.
    pub(super) fn win(&self, w: WindowId) -> &WindowState {
        match self.windows.get(&w) {
            Some(win) => win,
            None => NO_WINDOW.with(|empty| *empty),
        }
    }

    /// Window `w`'s state to change; once the window is gone, an empty one that is
    /// emptied again at the next call, so what is written to it goes nowhere.
    pub(super) fn win_mut(&mut self, w: WindowId) -> &mut WindowState {
        match self.windows.get_mut(&w) {
            Some(win) => win,
            None => {
                self.gone = WindowState::default();
                &mut self.gone
            }
        }
    }

    /// Adds tab `id` and records for the event bus where it lives for plugins
    /// (`Containers::plugin_scope`); every tab enters the shell here, so no tab's
    /// events can reach a plugin unrecorded.
    pub(super) fn insert_tab(&mut self, id: TabId, entry: TabEntry) {
        event_bus::note_tab(id, self.containers.plugin_scope(entry.session));
        self.entries.insert(id, entry);
    }

    /// Adds a group (`Spaces::add_group`) and records for the event bus whether it is
    /// private; every group is made here. A group belongs to no container: the tabs of
    /// a protected container in it are hidden from plugins one by one.
    pub(super) fn add_group(
        &mut self,
        workspace: WorkspaceId,
        private: Option<PrivateId>,
    ) -> Result<GroupId, String> {
        let id = self.spaces.add_group(workspace, private)?;
        let scope = match private {
            Some(_) => plugins::scope::Scope::Private,
            None => plugins::scope::Scope::Open,
        };
        event_bus::note_group(id, scope);
        Ok(id)
    }

    /// The tabs of window `w` from `before` to the end of the list, in order
    /// (`events::About::following`): where `before` puts a tab for a plugin that does
    /// not know of `before` is the first of them it knows of. Empty for the end of the
    /// list.
    pub(super) fn following(&self, w: WindowId, before: Option<TabId>) -> Vec<TabId> {
        let ids = self.win(w).tabs.ids();
        before
            .and_then(|before| ids.iter().position(|t| *t == before))
            .map(|at| ids[at..].to_vec())
            .unwrap_or_default()
    }

    /// The tabs of window `w`'s split, the active one first; empty without a split.
    pub(super) fn split_tabs(&self, w: WindowId) -> Vec<TabId> {
        let win = self.win(w);
        match win.split {
            Some(split) => win.tabs.active().into_iter().chain([split]).collect(),
            None => Vec::new(),
        }
    }

    /// The window that holds tab `id`.
    pub(super) fn window_of_tab(&self, id: TabId) -> Option<WindowId> {
        self.windows
            .iter()
            .find(|(_, win)| win.tabs.ids().contains(&id))
            .map(|(&w, _)| w)
    }

    /// Every tab of every window, window by window in the order they opened.
    pub(super) fn all_tabs(&self) -> Vec<TabId> {
        self.windows
            .values()
            .flat_map(|win| win.tabs.ids().iter().copied())
            .collect()
    }

    /// The tabs on screen: each window's active tab and the other page of its split
    /// view.
    pub(super) fn shown_tabs(&self) -> Vec<TabId> {
        self.windows
            .values()
            .flat_map(|win| win.tabs.active().into_iter().chain(win.split))
            .collect()
    }

    /// The windows, in the order they opened.
    pub(super) fn window_ids(&self) -> Vec<WindowId> {
        self.windows.keys().copied().collect()
    }

    /// The window for what has no window of its own: the one the user last activated,
    /// or else the first.
    pub(super) fn focused_window(&self) -> Option<WindowId> {
        if self.windows.contains_key(&self.focused) {
            Some(self.focused)
        } else {
            self.windows.keys().next().copied()
        }
    }

    /// The window whose UI page, or a window that page opened (the top bar, the surface,
    /// the dock's parts, the split view's divider), is `browser`.
    pub(super) fn window_of_ui(&self, browser: &Browser) -> Option<WindowId> {
        let id = browser.identifier();
        let is = |b: &Option<Browser>| b.as_ref().is_some_and(|b| b.identifier() == id);
        self.windows
            .iter()
            .find(|(_, win)| {
                is(&win.ui_browser)
                    || is(&win.top_bar_browser)
                    || is(&win.surface_browser)
                    || is(&win.divider_browser)
                    || is(&win.dock.header_browser)
                    || is(&win.dock.splitter_browser)
                    || is(&win.search_card_browser)
            })
            .map(|(&w, _)| w)
    }
}

/// The window of the tab that owns `browser`.
pub(super) fn tab_window(browser: &Browser) -> Option<WindowId> {
    let tab = tab_of(browser)?;
    with_shell(|s| s.window_of_tab(tab))
}

/// The window `browser` is in: a tab's, its DevTools' (also after their tab closed,
/// while they leave the dock), or the UI page's or one of the windows that page opened.
pub(super) fn browser_window(browser: &Browser) -> Option<WindowId> {
    let id = browser.identifier();
    let is = |b: &Option<Browser>| b.as_ref().is_some_and(|b| b.identifier() == id);
    with_shell(|s| {
        s.window_of_ui(browser)
            .or_else(|| {
                let (&tab, _) = s
                    .entries
                    .iter()
                    .find(|(_, e)| is(&e.browser) || is(&e.devtools_browser))?;
                s.window_of_tab(tab)
            })
            .or_else(|| {
                s.windows
                    .iter()
                    .find(|(_, win)| win.dock.closing.iter().any(|(b, _)| is(b)))
                    .map(|(&w, _)| w)
            })
    })
}

/// Whether tab `id` is on screen (its window's active tab or other split page).
pub(super) fn is_shown_tab(id: TabId) -> bool {
    with_shell(|s| s.shown_tabs().contains(&id))
}

/// The tab window `w` shows, if any.
pub(super) fn active_tab(w: WindowId) -> Option<TabId> {
    with_shell(|s| s.win(w).tabs.active())
}

pub(super) fn with_active_browser(w: WindowId, f: impl FnOnce(&Browser)) {
    let browser = with_shell(|s| {
        let id = s.win(w).tabs.active()?;
        s.entries.get(&id).and_then(|e| e.browser.clone())
    });
    if let Some(browser) = browser {
        f(&browser);
    }
}

/// Applies `f` to the tab entry owning `browser`, then refreshes the UI.
/// Returns whether that tab is the one its window shows, or `None` if no tab owns
/// `browser`.
pub(super) fn update_tab(
    browser: Option<&mut Browser>,
    f: impl FnOnce(&mut TabEntry),
) -> Option<bool> {
    let browser_id = browser.map(|b| b.identifier())?;
    let is_active = with_shell(|s| {
        let (&id, entry) = s.entries.iter_mut().find(|(_, e)| {
            e.browser
                .as_ref()
                .is_some_and(|b| b.identifier() == browser_id)
        })?;
        f(entry);
        Some(s.windows.values().any(|win| win.tabs.active() == Some(id)))
    })?;
    push_state();
    Some(is_active)
}

/// Updates a tab's entry without refreshing the UI.
pub(super) fn mark_tab(browser: Option<&mut Browser>, f: impl FnOnce(&mut TabEntry)) {
    let Some(browser_id) = browser.map(|b| b.identifier()) else {
        return;
    };
    with_shell(|s| {
        if let Some(entry) = s.entries.values_mut().find(|e| {
            e.browser
                .as_ref()
                .is_some_and(|b| b.identifier() == browser_id)
        }) {
            f(entry);
        }
    });
}

/// Whether pages of `session` may appear in the address bar's suggestions and the
/// reopen-closed-tab list: not private ones, and not a protected container's, whose
/// pages must not be knowable while it is locked.
pub(super) fn records_history(s: &Shell, session: Session) -> bool {
    let protected = match session {
        Session::Container { id } => s.containers.get(id).is_some_and(|c| c.keyring.is_some()),
        Session::Default | Session::Private { .. } => false,
    };
    session.records_history() && !protected
}

/// The tab that owns `browser`.
pub(super) fn tab_of(browser: &Browser) -> Option<TabId> {
    let browser_id = browser.identifier();
    with_shell(|s| {
        s.entries
            .iter()
            .find(|(_, e)| {
                e.browser
                    .as_ref()
                    .is_some_and(|b| b.identifier() == browser_id)
            })
            .map(|(&id, _)| id)
    })
}

pub(super) fn browser_closed() {
    if OPEN_BROWSERS.fetch_sub(1, Ordering::SeqCst) == 1 {
        // Request contexts are CEF objects: released after CEF shut down (with the
        // thread-local shell), they would crash.
        // So are the callbacks of file choosers still open in the portal; their pages
        // are gone, so they are cancelled.
        let (contexts, ready, choosers) = with_shell(|s| {
            s.preparing.clear();
            (
                std::mem::take(&mut s.contexts),
                std::mem::take(&mut s.ready),
                std::mem::take(&mut s.file_dialogs),
            )
        });
        // Chromium writes each context's preferences when CEF shuts down; its records of
        // the sites visited go first.
        if let Some(global) = request_context_get_global_context() {
            clear_site_records(&global);
        }
        for (_, context) in contexts.iter().filter(|(k, _)| ready.contains(k)) {
            clear_site_records(context);
        }
        drop(contexts);
        for callback in choosers.into_values() {
            callback.cancel();
        }
        // Their helpers end too, which closes the choosers on the desktop.
        #[cfg(target_os = "linux")]
        crate::system::portal::withdraw_all();
        quit_message_loop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A window whose tab list holds `tabs`, showing `active` and, in split view, `split`.
    fn window_with(tabs: &[TabId], active: TabId, split: Option<TabId>) -> WindowState {
        let mut win = WindowState::default();
        for &id in tabs {
            win.tabs.add(id);
            win.tabs.move_before(id, None);
        }
        win.tabs.activate(active);
        win.split = split;
        win
    }

    fn two_windows() -> (Shell, WindowId, WindowId) {
        let mut s = Shell::default();
        let first = s.add_window_state(window_with(&[1, 2, 3], 2, None));
        let second = s.add_window_state(window_with(&[4, 5, 6], 6, Some(4)));
        (s, first, second)
    }

    #[test]
    fn every_window_shows_its_active_tab_and_its_split_page() {
        let (s, _, _) = two_windows();
        let mut shown = s.shown_tabs();
        shown.sort_unstable();
        // The governor keeps these awake: a background tab of one window may be the
        // page another window shows.
        assert_eq!(shown, vec![2, 4, 6]);
    }

    #[test]
    fn tabs_belong_to_the_window_whose_list_holds_them() {
        let (s, first, second) = two_windows();
        assert_eq!(s.window_of_tab(3), Some(first));
        assert_eq!(s.window_of_tab(4), Some(second));
        assert_eq!(s.window_of_tab(7), None);
        assert_eq!(s.all_tabs(), vec![1, 2, 3, 4, 5, 6]);
    }

    #[test]
    fn new_windows_get_new_ids_and_count_as_last_activated() {
        let (s, first, second) = two_windows();
        assert_ne!(first, second);
        assert_eq!(s.focused_window(), Some(second));
        assert_eq!(s.window_ids(), vec![first, second]);
    }

    #[test]
    fn a_closed_focused_window_hands_over_to_the_first_one() {
        let (mut s, first, second) = two_windows();
        s.windows.remove(&second);
        assert_eq!(s.focused_window(), Some(first));
        s.windows.remove(&first);
        assert_eq!(s.focused_window(), None);
    }

    #[test]
    fn a_move_names_the_tabs_from_its_place_to_the_end_of_the_list() {
        let mut s = Shell::default();
        let w = s.add_window_state(window_with(&[1, 2, 3, 4, 5], 1, None));
        assert_eq!(s.following(w, Some(1)), [1, 2, 3, 4, 5]);
        assert_eq!(s.following(w, Some(3)), [3, 4, 5]);
        assert_eq!(s.following(w, Some(5)), [5]);
        // The end of the list, or a tab that is not in the window.
        assert_eq!(s.following(w, None), Vec::<TabId>::new());
        assert_eq!(s.following(w, Some(9)), Vec::<TabId>::new());
    }

    #[test]
    fn a_split_is_its_active_tab_and_the_tab_beside_it() {
        let (s, first, second) = two_windows();
        assert_eq!(s.split_tabs(first), Vec::<TabId>::new());
        assert_eq!(s.split_tabs(second), vec![6, 4]);
    }

    #[test]
    fn a_window_that_is_gone_reads_empty_and_takes_no_writes() {
        let (mut s, first, _) = two_windows();
        let gone = 99;
        assert!(s.win(gone).tabs.ids().is_empty());
        s.win_mut(gone).tabs.add(42);
        assert!(s.win(gone).tabs.ids().is_empty());
        assert_eq!(s.window_of_tab(42), None);
        assert_eq!(s.win(first).tabs.ids(), &[1, 2, 3]);
    }
}
