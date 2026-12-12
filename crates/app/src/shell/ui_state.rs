//! The state pushed to the UI page: one JSON message describing everything the page shows,
//! built from the shell state and sent on the page's subscription after every change.
//!
//! A change only asks for a push ([`push_state`]); one posted task builds and sends the
//! state for all changes made until it runs, and leaves out a state identical to the
//! last one sent. Any other message to the page sends a pending state first, so the
//! page never sees a message before the state it depends on (see `ui_page::send`).
//! Favicons, most of a state's size, travel apart ([`UiFavicons`]): only those that
//! changed, before the state. So does the link target under the pointer ([`UiStatus`]),
//! which changes with every link the pointer crosses.
//!
//! These types are the wire format; `cargo test` generates their TypeScript for the UI
//! page (`ui/src/bindings/`).

use super::*;

/// State pushed to the UI page as JSON.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "camelCase")]
struct UiState<'a> {
    #[serde(rename = "type")]
    #[cfg_attr(test, ts(type = "\"state\""))]
    kind: &'static str,
    tabs: Vec<UiTab<'a>>,
    active: Option<TabId>,
    url: &'a str,
    loading: bool,
    can_go_back: bool,
    can_go_forward: bool,
    downloads: &'a [DownloadEntry],
    find: Option<UiFind>,
    /// Zoom of the active tab in percent.
    zoom: u32,
    compact: bool,
    /// The compact sidebar is wide while the pointer rests on it (`peek_sidebar`).
    sidebar_peek: bool,
    /// The width the sidebar narrows from while it narrows (`sidebar_narrowing_from`),
    /// at which the page keeps drawing its wide layout until the motion is over.
    sidebar_narrowing: Option<u32>,
    /// The window as the layout in use arranges it: which region holds each piece,
    /// and the regions' sizes and sides.
    arrangement: Option<&'a theme::layout::Arrangement>,
    /// Started with `--safe-mode` (see `Launch`).
    safe_mode: bool,
    /// Plugins may draw the pieces of the interface the user accepted for them.
    replacements: bool,
    /// The oldest question waiting in the active tab.
    prompt: Option<UiPrompt<'a>>,
    /// The WebAuthn request of the active tab.
    webauthn: Option<UiWebAuthn<'a>>,
    /// The oldest scam warning about the active tab's page.
    warning: Option<UiWarning<'a>>,
    /// This window's "Clear" closed tabs a moment ago; its Undo reopens them.
    clear_notice: Option<UiClearNotice>,
    /// A newer release exists (see `update_check`).
    update: Option<update_check::UiUpdateNotice>,
    /// No current release manifest could be had for too long (see `update_check`).
    update_stale: Option<update_check::UiUpdateStale>,
    /// The card offering to install a copy started from an AppImage (`installation`).
    install_offer: Option<installation::UiInstallOffer>,
    /// A newer version was installed under the running one: restart to use it.
    restart_update: Option<installation::UiRestart>,
    /// The first link another program handed over that waits for an answer.
    program_link: Option<program_links::UiProgramLink<'a>>,
    light: bool,
    /// The resolved look of the current variant.
    theme: UiTheme<'a>,
    suggestions: &'a [UiSuggestion],
    /// The plugin whose keyword or prefix mode the address bar is in, by name.
    keyword: Option<String>,
    workspaces: &'a [Workspace],
    groups: &'a [Group],
    settings: UiSettings<'a>,
    /// The settings' defaults; only while the settings are open.
    defaults: Option<UiDefaults>,
    settings_open: bool,
    /// The settings are open for the first-run flow, which the UI page shows in their
    /// place until it is finished or skipped.
    onboarding: bool,
    /// The theme gallery and editor; only while the settings are open.
    themes: Option<UiThemes<'a>>,
    /// Settings, Chromium; only while the settings are open.
    chromium: Option<UiChromium>,
    /// Settings › Advanced › Links to other programs; only while the settings are open.
    external_schemes: Option<UiExternalSchemes>,
    /// Settings, Backups; only while the settings are open.
    backups: Option<backups::UiBackups<'a>>,
    /// Settings, Sync; only while the settings are open.
    sync: Option<syncing::UiSync<'a>>,
    /// The dock shows the active tab's DevTools (see `dock`).
    dock_open: bool,
    active_workspace: WorkspaceId,
    split: Option<TabId>,
    /// Tabs selected together in the sidebar, in the order they were picked; empty
    /// when fewer than two are (see `tabs::Selection`).
    selection: Vec<TabId>,
    containers: &'a [Container],
    /// The browser's messages, such as why a container cannot be opened, in the order
    /// they are shown; each stays until the UI dismisses it.
    notices: Vec<&'a notices::Notice>,
    /// Every notice waiting in the window, in its place and order (`notices::arrange`).
    notice_order: Vec<notices::Slot>,
    /// Every action a hotkey can run, with its chords.
    shortcuts: Vec<UiShortcut>,
    gestures: Vec<UiGesture>,
    /// The action waiting for a new shortcut (`Command::RecordShortcut`).
    recording: Option<actions::Action>,
    shortcut_notice: Option<UiShortcutNotice>,
    /// The actions Vim mode can run, with their keys (in `chords`; see `vim_mode`):
    /// those with default keys and any the user gave keys.
    vim_keys: Vec<UiShortcut>,
    vim_notice: Option<UiShortcutNotice>,
    /// Blocking in the active tab.
    shield: UiShield,
    /// Plugins changing the page in the active tab, those paused on its site left out;
    /// the address bar marks them, and the lock card lists them.
    page_plugins: u32,
    /// The context menu on screen.
    menu: Option<UiMenu<'a>>,
    /// The site card on screen (its contents come in `UiSiteCard`).
    card: Option<UiCardRef>,
    /// Plugins' widgets and modal (their trees come in `UiPluginTree`).
    plugin_widgets: plugin_widgets::UiPluginWidgets,
    /// The "Passwords & keys" settings.
    passwords: passwords::UiPasswords,
    /// Tabs of a protected container the user may bring back, once it was unlocked.
    restore_offer: Option<passwords::UiRestoreOffer>,
    /// The open tabs kept between runs, the offer of earlier runs' tabs, and how the
    /// last runs ended.
    session_restore: session_restore::UiSessionRestore,
    /// Logins saved while the saved passwords were locked were merged at an unlock.
    locked_saves: Option<passwords::UiLockedSaves>,
    /// The names of installed plugins waiting for the Passwords keyring to be unlocked,
    /// so that the plugin-set seal is checked before they start (ADR 0084); empty when
    /// none waits or the user hid the notice.
    plugins_waiting: Vec<String>,
    /// The window has no frame of its own: the top bar draws minimize, maximize and
    /// close (see `FRAMELESS`).
    window_buttons: bool,
    /// Plugins' settings categories (`plugin_ui`).
    plugins: Vec<UiPlugin>,
    /// Plugins' notices, each named after its plugin.
    plugin_notices: Vec<UiPluginNotice>,
}

/// The notice after "Clear" closed tabs, as the sidebar shows it.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "camelCase")]
struct UiClearNotice {
    id: u32,
    /// How many tabs it closed.
    count: u32,
    /// Its Undo has tabs to reopen: not when every closed tab was private.
    undoable: bool,
}

/// Blocking in the active tab, as the address bar shows it.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "camelCase")]
struct UiShield {
    /// Requests blocked since the page started loading.
    blocked: u32,
    /// The page is a web page, so blocking can be allowed on its site.
    applies: bool,
    /// Blocking is allowed on the page's site for this session.
    allowed: bool,
}

/// A folder chosen for downloads that was refused, and why.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
struct UiFolderProblem<'a> {
    /// The container whose folder it was to be; `None`: the browser's.
    container: Option<ContainerId>,
    /// What is wrong with it, as a sentence.
    message: &'a str,
}

/// The settings as the UI shows them.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "camelCase")]
struct UiSettings<'a> {
    search: EngineId,
    custom_engines: &'a [CustomEngine],
    remote_suggestions: bool,
    follow_system: bool,
    /// The high contrast theme replaces the chosen one while the system asks for more
    /// contrast, and whether the system asks now.
    follow_system_contrast: bool,
    system_contrast: bool,
    ad_blocking: bool,
    privacy: crate::security::privacy::Choices,
    /// The permissions denied to every site without asking (Settings, Sites).
    blocked_permissions: &'a [Permission],
    /// Which scam protections are on.
    scam: crate::security::scam::Choices,
    /// Whether SponsorBlock is on and what it does with each category.
    sponsorblock: crate::media::sponsorblock::Choices,
    /// What SponsorBlock skipped so far: two totals.
    sponsorblock_stats: crate::media::sponsorblock::Stats,
    /// The update check: the setting, whether it can run, and its last result.
    updates: update_check::UiUpdates,
    /// The installation: its update mode, the root-owned updater's last check, and
    /// what Settings can do about it (`installation`).
    installation: installation::UiInstallation,
    /// The Chromium components this start applied, and Widevine's state.
    components: components::UiComponents,
    /// The filter lists and their state.
    filters: &'a shield::FilterStatus,
    /// The folder downloads go to, and whether it was chosen in the settings.
    download_dir: &'a str,
    custom_download_dir: bool,
    /// Why the folder last chosen for downloads was refused, and whose folder it was to
    /// be; `None` once a folder is chosen again.
    folder_problem: Option<UiFolderProblem<'a>>,
    /// The memory budget in MiB; `None` where the platform has no memory budget.
    #[cfg_attr(test, ts(type = "number | null"))]
    memory_budget_mb: Option<u64>,
    address_bar: AddressBar,
    sidebar_side: SidebarSide,
    new_tab_position: NewTabPosition,
    /// Where links opened from a tab go.
    link_tabs: LinkTabs,
    /// What links from other programs do, and at most how many a minute.
    program_links: crate::security::relaunch::ProgramLinks,
    program_links_per_minute: u32,
    /// What a page's request for files shows.
    file_chooser: settings::FileChooser,
    /// The address's pieces take their tints while the pointer is over the bar.
    address_colours: bool,
    /// Caret browsing is on, and whether F7 asks before turning it on (`caret`).
    caret_browsing: bool,
    caret_browsing_ask: bool,
    /// Vim mode is on (`vim_mode`).
    vim_mode: bool,
    /// When animated new tab page backgrounds move.
    landing_motion: crate::landing::Motion,
    dock_side: DockSide,
    /// The appearance controls' choices; `None` where the theme editor set values no
    /// choice of the control gives.
    accent: Option<Accent>,
    density: Density,
    corners: Option<Corners>,
    glass: bool,
}

/// The settings' default values, named as in `UiSettings`: what a new profile has, and
/// what "Reset to default" goes back to. Built from `Settings::default()`, so the UI
/// page never writes a default of its own; sent only while the settings are open.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "camelCase")]
struct UiDefaults {
    search: EngineId,
    remote_suggestions: bool,
    light: bool,
    follow_system: bool,
    follow_system_contrast: bool,
    compact: bool,
    ad_blocking: bool,
    scriptlets: bool,
    /// The filter lists that are on.
    filter_lists: Vec<FilterList>,
    privacy: crate::security::privacy::Choices,
    blocked_permissions: Vec<Permission>,
    scam: crate::security::scam::Choices,
    sponsorblock: crate::media::sponsorblock::Choices,
    update_check: bool,
    /// Downloads go to the system's folder: none was chosen.
    custom_download_dir: bool,
    /// The governor's own budget in MiB; `None` where the platform has none.
    #[cfg_attr(test, ts(type = "number | null"))]
    memory_budget_mb: Option<u64>,
    address_bar: AddressBar,
    sidebar_side: SidebarSide,
    new_tab_position: NewTabPosition,
    link_tabs: LinkTabs,
    program_links: crate::security::relaunch::ProgramLinks,
    program_links_per_minute: u32,
    file_chooser: settings::FileChooser,
    address_colours: bool,
    caret_browsing: bool,
    caret_browsing_ask: bool,
    vim_mode: bool,
    landing_motion: crate::landing::Motion,
    dock_side: DockSide,
    restore_session: crate::workspace::saved_session::files::RestoreMode,
    auto_lock_minutes: u32,
    /// A keyring's options (`logins::options::Options`).
    save_while_locked: bool,
    hints_while_locked: bool,
    /// What syncs once sync is on.
    sync_choices: crate::syncing::records::Choices,
    /// The appearance controls without overrides: the chosen theme's own look.
    accent: Option<Accent>,
    density: Density,
    corners: Option<Corners>,
    glass: bool,
}

/// The defaults of the settings; the appearance controls' are those of `base`, the
/// chosen theme's look in `variant`, without the user's overrides.
fn ui_defaults(base: &theme::Look, variant: theme::Variant) -> UiDefaults {
    let d = settings::Settings::default();
    let appearance = Overrides::default().appearance(base, variant);
    let keyring = crate::passwords::logins::options::Options::default();
    UiDefaults {
        search: d.search,
        remote_suggestions: d.remote_suggestions,
        light: d.light,
        follow_system: d.follow_system,
        follow_system_contrast: d.follow_system_contrast,
        compact: d.compact,
        ad_blocking: d.ad_blocking,
        scriptlets: d.scriptlets,
        filter_lists: d.filter_lists,
        privacy: d.privacy,
        blocked_permissions: crate::security::site_data::blocked_from_names(&d.blocked_permissions)
            .0,
        scam: d.scam,
        sponsorblock: d.sponsorblock,
        update_check: d.update_check,
        custom_download_dir: d.download_dir.is_some(),
        // `None` in the settings is the governor's own budget.
        memory_budget_mb: cfg!(target_os = "linux")
            .then_some(Policy::default().budget_bytes / (1024 * 1024)),
        address_bar: d.address_bar,
        sidebar_side: d.sidebar_side,
        new_tab_position: d.new_tab_position,
        link_tabs: d.link_tabs,
        program_links: d.program_links,
        program_links_per_minute: d.program_links_per_minute,
        file_chooser: d.file_chooser,
        address_colours: d.address_colours,
        caret_browsing: d.caret_browsing,
        caret_browsing_ask: d.caret_browsing_ask,
        vim_mode: d.vim_mode,
        landing_motion: d.landing.motion,
        dock_side: d.dock_side,
        restore_session: d.restore_session,
        auto_lock_minutes: d.auto_lock_minutes,
        save_while_locked: keyring.save_while_locked,
        hints_while_locked: keyring.hints,
        sync_choices: crate::syncing::records::Choices::default(),
        accent: appearance.accent,
        density: appearance.density,
        corners: appearance.corners,
        glass: appearance.glass,
    }
}

/// What Settings, Appearance shows of themes: sent only while the settings are open.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "camelCase")]
struct UiThemes<'a> {
    /// The installed themes, each as choosing it would show it now.
    installed: Vec<UiThemeCard<'a>>,
    /// The theme editor's rows for the variant shown.
    tokens: Vec<UiToken>,
    /// The accent swatches' colours in the variant shown.
    swatches: Vec<UiSwatch>,
    /// Where the last export went, or why it failed.
    exported: Option<UiExported<'a>>,
}

/// An installed theme in the gallery.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "camelCase")]
struct UiThemeCard<'a> {
    id: &'a str,
    name: &'a str,
    /// The custom properties of its look in the variant shown, with the user's
    /// overrides when they fit it, as `UiTheme::properties`.
    properties: Vec<(String, String)>,
    /// Why it cannot be chosen: the rule the user's overrides break over it.
    refusal: Option<String>,
}

/// A row of the theme editor.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "camelCase")]
struct UiToken {
    /// The token's name in `theme.json`.
    name: &'static str,
    /// `colour`, `number`, `density`, `curve` or `font`.
    kind: &'static str,
    /// The value shown and the theme's own, as `theme.json` writes them (JSON text);
    /// `None` for a radius left to each element.
    value: Option<String>,
    theme_value: Option<String>,
    overridden: bool,
    /// A number's range.
    #[cfg_attr(test, ts(type = "[number, number] | null"))]
    range: Option<(f64, f64)>,
}

/// An accent swatch and its colour, `#rrggbb`.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "camelCase")]
struct UiSwatch {
    accent: Accent,
    colour: String,
}

/// The outcome of a theme export: the file written, or the error.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "camelCase")]
struct UiExported<'a> {
    path: Option<&'a str>,
    error: Option<&'a str>,
}

/// The kind of value a token takes, for the theme editor's input.
fn token_kind(token: theme::Token) -> &'static str {
    use theme::{Other, Token};
    match token {
        Token::Colour(_) => "colour",
        Token::Other(Other::Density) => "density",
        Token::Other(Other::MotionCurve) => "curve",
        Token::Other(Other::Font) => "font",
        Token::Other(_) => "number",
    }
}

/// The themes as Settings, Appearance shows them in `variant`.
fn ui_themes(s: &Shell, variant: theme::Variant) -> UiThemes<'_> {
    UiThemes {
        installed: s
            .themes
            .iter()
            .map(|t| UiThemeCard {
                id: &t.id,
                name: &t.name,
                properties: looks::properties(
                    &looks::resolve(&s.themes, &t.id, &s.theme_overrides, variant).0,
                ),
                refusal: looks::check(&s.themes, &t.id, &s.theme_overrides)
                    .err()
                    .map(|e| e.to_string()),
            })
            .collect(),
        tokens: looks::editor_tokens(&s.themes, &s.theme, &s.theme_overrides, variant)
            .into_iter()
            .map(|t| UiToken {
                name: t.token.name(),
                kind: token_kind(t.token),
                value: t.value,
                theme_value: t.theme_value,
                overridden: t.overridden,
                range: match t.token {
                    theme::Token::Other(o) => o.range().map(|r| (*r.start(), *r.end())),
                    theme::Token::Colour(_) => None,
                },
            })
            .collect(),
        swatches: Accent::SWATCHES
            .into_iter()
            .filter_map(|accent| {
                accent.swatch().map(|sw| UiSwatch {
                    accent,
                    colour: sw.colour(variant).to_string(),
                })
            })
            .collect(),
        exported: s.theme_exported.as_ref().map(|outcome| match outcome {
            Ok(path) => UiExported {
                path: Some(path),
                error: None,
            },
            Err(e) => UiExported {
                path: None,
                error: Some(e),
            },
        }),
    }
}

/// The theme as the UI page applies it.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "camelCase")]
struct UiTheme<'a> {
    /// The chosen theme's id.
    id: &'a str,
    /// Custom properties to set on every document's body, `[name, value]`, written by
    /// the browser from typed values (`ui::theme::properties`).
    properties: Vec<(String, String)>,
    /// The look's density: `compact`, `regular` or `spacious`.
    density: &'static str,
    /// Floating surfaces are frosted glass; off when the look's glass blur is 0.
    glass: bool,
}

/// Matches of the current search in the active tab.
#[derive(Serialize, Clone, Copy)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
pub(super) struct UiFind {
    /// 1-based index of the highlighted match, 0 when there is none.
    pub(super) current: i32,
    pub(super) count: i32,
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
struct UiTab<'a> {
    id: TabId,
    title: &'a str,
    url: &'a str,
    loading: bool,
    /// Frozen or discarded.
    sleeping: bool,
    pinned: bool,
    /// Kept active by the user: never frozen, compressed or discarded.
    keep_active: bool,
    audible: bool,
    muted: bool,
    /// A question from this tab is waiting for the user.
    waiting: bool,
    /// Its DevTools are open (shown in the dock while the tab is active).
    devtools: bool,
    workspace: WorkspaceId,
    group: Option<GroupId>,
    session: Session,
    /// Its page is bookmarked.
    bookmarked: bool,
    /// Another program handed its address over (`program_links`).
    from_program: bool,
}

/// The bookmarks and their folders, sent before the state when they changed (compared
/// each time the settings are saved, `Shell::bookmarks_rev`): with their favicons they
/// are too large to go with every state.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
struct UiBookmarks<'a> {
    #[serde(rename = "type")]
    #[cfg_attr(test, ts(type = "\"bookmarks\""))]
    kind: &'static str,
    bookmarks: &'a [bookmarks::Bookmark],
    folders: &'a [bookmarks::Folder],
}

/// Tabs' favicons that changed since the last push, sent before the state: a tab's
/// favicon is `None` when it has none any more or the tab is gone.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
struct UiFavicons<'a> {
    #[serde(rename = "type")]
    #[cfg_attr(test, ts(type = "\"favicons\""))]
    kind: &'static str,
    favicons: Vec<UiFavicon<'a>>,
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
struct UiFavicon<'a> {
    tab: TabId,
    /// A PNG `data:` URL re-encoded by the browser process.
    favicon: Option<&'a str>,
}

/// The target of the link under the pointer in the active tab (empty: none).
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
struct UiStatus<'a> {
    #[serde(rename = "type")]
    #[cfg_attr(test, ts(type = "\"status\""))]
    kind: &'static str,
    text: &'a str,
}

/// Sends the link target under the pointer (`Shell::status`) to the UI page, if it
/// listens.
pub(super) fn send_status(w: WindowId) {
    let message = with_shell(|s| {
        let subscriber = s.win(w).subscriber.clone()?;
        let json = serde_json::to_string(&UiStatus {
            kind: "status",
            text: &s.win(w).status,
        });
        Some((subscriber, json))
    });
    match message {
        Some((subscriber, Ok(json))) => send(&subscriber, &json),
        Some((_, Err(e))) => eprintln!("error: cannot serialize the link status: {e}"),
        None => {}
    }
}

/// Whether a push is waiting and what was sent last, kept so that changes made in one
/// go cause one push and an unchanged state or favicon is not sent again. Sent content
/// is kept as 64-bit SipHash values, not copies.
#[derive(Default)]
struct Pushes {
    /// A push was asked for and has not been sent yet.
    pending: bool,
    /// Hash of the last state sent; `None` until the current subscriber got one.
    last_state: Option<u64>,
    /// Hash of each tab's favicon as last sent; tabs without one are absent.
    favicons: HashMap<TabId, u64>,
    /// `Shell::bookmarks_rev` when the bookmarks were last compared with those sent.
    bookmarks_rev: Option<u64>,
    /// Hash of the bookmarks last sent; `None` until the current subscriber got them.
    bookmarks: Option<u64>,
}

impl Pushes {
    /// Records that the state changed. True when no push was pending yet, so a task
    /// must be posted to send it.
    fn request(&mut self) -> bool {
        !std::mem::replace(&mut self.pending, true)
    }

    /// Takes the pending push: true when one was asked for since the last take.
    fn take(&mut self) -> bool {
        std::mem::take(&mut self.pending)
    }

    /// Whether the state with `hash` differs from the last one sent; it counts as sent.
    fn state_changed(&mut self, hash: u64) -> bool {
        self.last_state.replace(hash) != Some(hash)
    }

    /// Whether the settings were saved since the bookmarks were last compared at
    /// `Shell::bookmarks_rev` `rev`, so they may have changed; they count as compared.
    fn bookmarks_saved(&mut self, rev: u64) -> bool {
        self.bookmarks_rev.replace(rev) != Some(rev)
    }

    /// Whether the bookmarks with `hash` differ from those last sent; they count as sent.
    /// Any save asks for a comparison, and resending an unchanged library before the
    /// state would delay the state behind a large message.
    fn bookmarks_changed(&mut self, hash: u64) -> bool {
        self.bookmarks.replace(hash) != Some(hash)
    }

    /// The tabs whose favicon differs from the one last sent, given each current
    /// favicon's hash (tabs without one are absent): new, changed and gone ones, in tab
    /// id order. They count as sent.
    fn favicon_changes(&mut self, current: HashMap<TabId, u64>) -> Vec<TabId> {
        let mut changed: Vec<TabId> = current
            .iter()
            .filter(|(id, hash)| self.favicons.get(id) != Some(hash))
            .map(|(id, _)| *id)
            .chain(
                self.favicons
                    .keys()
                    .filter(|id| !current.contains_key(id))
                    .copied(),
            )
            .collect();
        changed.sort_unstable();
        self.favicons = current;
        changed
    }

    /// A new subscriber has seen nothing yet: the next state and every favicon go out
    /// whatever they are.
    fn restart(&mut self) {
        self.last_state = None;
        self.favicons.clear();
        self.bookmarks_rev = None;
        self.bookmarks = None;
    }
}

thread_local! {
    // UI thread only, like the shell state. One per window, for its UI page.
    static PUSHES: RefCell<HashMap<WindowId, Pushes>> = RefCell::default();
}

/// Window `w` is gone: nothing more is pushed to it.
pub(super) fn forget_pushes(w: WindowId) {
    PUSHES.with(|p| p.borrow_mut().remove(&w));
}

/// Asks for the state to be sent to the UI page. The push runs as a UI-thread task
/// once the current work is done, so many changes in a row cause one push.
pub(super) fn push_state() {
    session_restore::changed();
    syncing::tabs_changed();
    let windows = with_shell(|s| s.window_ids());
    let first = PUSHES.with(|p| {
        let mut pushes = p.borrow_mut();
        pushes.retain(|w, _| windows.contains(w));
        windows.iter().fold(false, |first, w| {
            pushes.entry(*w).or_default().request() | first
        })
    });
    if first {
        let mut task = PushStateTask::new();
        if post_task(ThreadId::UI, Some(&mut task)) != 1 {
            eprintln!("error: cannot post the UI state to the UI thread");
            send_pending_state();
        }
    }
}

/// The UI page subscribed (again): it gets the whole state at the next push, even if
/// it equals the last one sent.
pub(super) fn restart_pushes(w: WindowId) {
    PUSHES.with(|p| p.borrow_mut().entry(w).or_default().restart());
}

wrap_task! {
    struct PushStateTask {}

    impl Task {
        fn execute(&self) {
            send_pending_state();
        }
    }
}

/// Sends each window's state if a push is pending and it changed since the last one
/// sent.
pub(super) fn send_pending_state() {
    for w in with_shell(|s| s.window_ids()) {
        if PUSHES.with(|p| p.borrow_mut().get_mut(&w).is_some_and(Pushes::take)) {
            send_state(w);
        }
    }
}

/// The plugin whose keyword or prefix mode window `w`'s address bar is in.
/// How many plugins change the page `entry` shows (`plugin_hosts::facts_on_page`), not
/// counting those paused on its site (in a private tab only those granted
/// `tabs.private`); none on systems without plugins.
fn page_plugins(s: &Shell, entry: &TabEntry) -> u32 {
    #[cfg(target_os = "linux")]
    {
        let counts = entry
            .browser
            .as_ref()
            .map(|b| shield::plugin_counts(b.identifier()))
            .unwrap_or_default();
        let facts = super::plugin_hosts::facts_on_page(s, &entry.url, entry.session, &counts);
        let acting = crate::security::sitecard::plugins_on_page(facts)
            .iter()
            .filter(|p| !p.paused)
            .count();
        u32::try_from(acting).unwrap_or(u32::MAX)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (s, entry);
        0
    }
}

fn keyword_mode(w: WindowId) -> Option<String> {
    #[cfg(target_os = "linux")]
    return super::plugin_omnibox::keyword_name(w);
    #[cfg(not(target_os = "linux"))]
    {
        let _ = w;
        None
    }
}

/// Sends window `w`'s state if it changed since the last one sent.
fn send_state(w: WindowId) {
    let message = with_shell(|s| {
        let subscriber = s.win(w).subscriber.clone()?;
        let active = s.win(w).tabs.active();
        let current = active.and_then(|id| s.entries.get(&id));
        let variant = variant();
        let theme_look = looks::theme_look(&s.themes, &s.theme, variant);
        let appearance = s.theme_overrides.appearance(&theme_look, variant);
        #[cfg_attr(not(target_os = "linux"), allow(unused_mut))]
        let (mut plugins, plugin_notices) = plugins_for_ui();
        #[cfg(target_os = "linux")]
        super::plugin_hotkeys::fill(s, &mut plugins);
        #[cfg(target_os = "linux")]
        super::plugin_hosts::fill_pieces(s, &mut plugins);
        let mut state = UiState {
            kind: "state",
            plugins,
            plugin_notices,
            tabs: s
                .win(w)
                .tabs
                .ids()
                .iter()
                .filter_map(|id| {
                    s.entries.get(id).map(|e| UiTab {
                        id: *id,
                        title: &e.title,
                        url: &e.url,
                        loading: e.loading,
                        sleeping: e.frozen || e.discarded() || e.discarded_in_place,
                        pinned: e.pinned,
                        keep_active: e.keep_active,
                        audible: e.audible,
                        muted: e.muted,
                        waiting: s.prompts.iter().any(|p| p.tab == *id) || webauthn_waits(s, *id),
                        devtools: e.devtools.is_some(),
                        workspace: e.workspace,
                        group: e.group,
                        session: e.session,
                        bookmarked: bookmarks::contains(&s.bookmarks, &e.url),
                        from_program: e.from_program,
                    })
                })
                .collect(),
            active,
            url: current.map_or("", |e| e.url.as_str()),
            loading: current.is_some_and(|e| e.loading),
            can_go_back: current.is_some_and(|e| e.can_go_back),
            can_go_forward: current.is_some_and(|e| e.can_go_forward),
            downloads: &s.downloads,
            find: s.win(w).find,
            // Bounded by the largest zoom step (500 %).
            zoom: current.map_or(100, |e| zoom::percent(e.zoom).round() as u32),
            compact: s.compact,
            sidebar_peek: s.win(w).sidebar_peek,
            sidebar_narrowing: sidebar_narrowing_from(s, w).and_then(|v| u32::try_from(v).ok()),
            arrangement: s.win(w).arrangement.as_ref(),
            safe_mode: s.safe_mode,
            replacements: s.consent.enabled(),
            light: LIGHT_THEME.load(Ordering::Relaxed),
            theme: UiTheme {
                id: &s.theme,
                properties: s.look.as_ref().map(looks::properties).unwrap_or_default(),
                density: s.look.as_ref().map_or("regular", |l| l.density().name()),
                glass: s.look.as_ref().is_none_or(|l| l.glass_blur() > 0.0),
            },
            suggestions: &s.suggestions,
            keyword: keyword_mode(w),
            workspaces: s.spaces.workspaces(),
            groups: s.spaces.groups(),
            settings: UiSettings {
                search: s.search,
                custom_engines: &s.custom_engines,
                remote_suggestions: s.remote_suggestions,
                follow_system: s.follow_system,
                follow_system_contrast: s.follow_system_contrast,
                system_contrast: SYSTEM_CONTRAST.load(Ordering::Relaxed),
                ad_blocking: s.ad_blocking,
                privacy: s.privacy,
                blocked_permissions: &s.sites.blocked,
                scam: s.scam,
                sponsorblock: s.sponsorblock.choices,
                sponsorblock_stats: s.sponsorblock.stats,
                updates: s.updates.ui(),
                installation: s.installation.ui(),
                components: s.components.ui(),
                filters: &s.filters,
                download_dir: s
                    .download_dir
                    .as_deref()
                    .and_then(|d| d.to_str())
                    .unwrap_or(""),
                custom_download_dir: s.custom_download_dir.is_some(),
                folder_problem: s.folder_problem.as_ref().map(|(container, message)| {
                    UiFolderProblem {
                        container: *container,
                        message,
                    }
                }),
                memory_budget_mb: cfg!(target_os = "linux")
                    .then_some(s.policy.budget_bytes / (1024 * 1024)),
                address_bar: s.address_bar,
                sidebar_side: s.sidebar_side,
                new_tab_position: s.new_tab_position,
                link_tabs: s.link_tabs,
                program_links: s.program_links.mode,
                program_links_per_minute: s.program_links.per_minute,
                file_chooser: s.file_chooser,
                address_colours: s.address_colours,
                caret_browsing: s.caret_browsing,
                caret_browsing_ask: s.caret_browsing_ask,
                vim_mode: s.vim_mode,
                landing_motion: s.landing.motion,
                dock_side: s.win(w).dock.setting,
                accent: appearance.accent,
                density: appearance.density,
                corners: appearance.corners,
                glass: appearance.glass,
            },
            defaults: s
                .win(w)
                .settings_open
                .then(|| ui_defaults(&theme_look, variant)),
            settings_open: s.win(w).settings_open,
            onboarding: s.win(w).settings_open && !s.onboarded,
            themes: s.win(w).settings_open.then(|| ui_themes(s, variant)),
            chromium: s.win(w).settings_open.then(|| ui_chromium(s)),
            external_schemes: s.win(w).settings_open.then(|| ui_external_schemes(s)),
            backups: s.win(w).settings_open.then(|| backups::ui_backups(s)),
            sync: s.win(w).settings_open.then(|| syncing::ui_sync(s)),
            dock_open: s.win(w).dock.open,
            active_workspace: s.win(w).active_workspace,
            split: s.win(w).split,
            selection: selected(s, w),
            window_buttons: FRAMELESS,
            containers: s.containers.list(),
            notices: s.notices.ordered(),
            notice_order: Vec::new(),
            shortcuts: actions::Action::ALL
                .into_iter()
                .filter(|a| a.bindable_to_keys())
                .map(|action| UiShortcut {
                    action,
                    chords: s
                        .keymap
                        .chords(action)
                        .iter()
                        .map(Chord::to_string)
                        .collect(),
                    customized: s.keymap.is_customized(action),
                })
                .collect(),
            gestures: Gesture::ALL
                .into_iter()
                .map(|gesture| UiGesture {
                    gesture,
                    action: s.gestures.action(gesture),
                    customized: s.gestures.is_customized(gesture),
                    default: gesture.default_action(),
                })
                .collect(),
            recording: s.recording,
            shortcut_notice: s.shortcut_notice.clone(),
            vim_keys: actions::Action::ALL
                .into_iter()
                .filter(|&a| {
                    a.bindable_to_keys()
                        && (crate::input::vim::default_actions().contains(&a)
                            || !s.vim.keys(a).is_empty())
                })
                .map(|action| UiShortcut {
                    action,
                    chords: s.vim.keys(action),
                    customized: s.vim.is_customized(action),
                })
                .collect(),
            vim_notice: s.vim_notice.clone(),
            shield: {
                let site = current.and_then(|e| shield::site(&e.url));
                UiShield {
                    blocked: current
                        .and_then(|e| e.browser.as_ref())
                        .map_or(0, |b| shield::blocked(b.identifier())),
                    applies: site.is_some(),
                    allowed: site.is_some_and(|s| shield::is_site_allowed(&s)),
                }
            },
            page_plugins: current.map_or(0, |e| page_plugins(s, e)),
            menu: s.win(w).menu.as_ref().filter(|m| m.open).map(|m| UiMenu {
                token: m.token,
                items: &m.built.items,
                x: m.x,
                y: m.y,
                native: m.native,
                keep_focus: m.keep_focus,
                target: match &m.target {
                    MenuSubject::Ui { target, .. } => Some(target),
                    _ => None,
                },
                context: m.context,
            }),
            passwords: passwords::ui_state(s),
            restore_offer: passwords::ui_offer(s),
            session_restore: session_restore::ui_session_restore(s),
            locked_saves: passwords::ui_locked_saves(s),
            #[cfg(target_os = "linux")]
            plugins_waiting: super::plugin_install::waiting_names(),
            #[cfg(not(target_os = "linux"))]
            plugins_waiting: Vec::new(),
            plugin_widgets: plugin_widgets::ui_plugin_widgets(),
            card: s
                .win(w)
                .card
                .as_ref()
                .filter(|c| c.open)
                .map(|c| UiCardRef {
                    token: c.token,
                    card: c.kind,
                }),
            warning: ui_warning(s, active),
            clear_notice: s
                .cleared
                .as_ref()
                .filter(|c| c.window == w)
                .map(|c| UiClearNotice {
                    id: c.id,
                    count: u32::try_from(c.count).unwrap_or(u32::MAX),
                    undoable: !c.tabs.is_empty(),
                }),
            update: s.updates.notice_ui().map(|mut notice| {
                if let Some(how) = s.installation.how_to_update() {
                    notice.how = how;
                }
                notice
            }),
            update_stale: s.updates.stale_ui(),
            install_offer: s.installation.offer_ui(),
            restart_update: s.installation.restart_ui(),
            program_link: s.program_links.ui(),
            webauthn: webauthn_ui(s, active),
            prompt: s
                .prompts
                .iter()
                .find(|p| Some(p.tab) == active)
                .map(|p| UiPrompt {
                    id: p.id,
                    kind: p.kind,
                    origin: &p.origin,
                    message: &p.message,
                    default_text: &p.default_text,
                    remember: remember_scope(s, p.tab, &p.origin, p.permissions()),
                    permissions: p.permissions(),
                }),
        };
        state.notice_order = notices::arrange(&waiting(&state));
        let current = s
            .entries
            .iter()
            .filter_map(|(id, e)| Some((*id, hash_of(e.favicon.as_deref()?))))
            .collect();
        let changed = PUSHES.with(|p| {
            p.borrow_mut()
                .entry(w)
                .or_default()
                .favicon_changes(current)
        });
        let favicons = (!changed.is_empty()).then(|| {
            let favicons = changed
                .into_iter()
                .map(|tab| UiFavicon {
                    tab,
                    favicon: s.entries.get(&tab).and_then(|e| e.favicon.as_deref()),
                })
                .collect();
            serde_json::to_string(&UiFavicons {
                kind: "favicons",
                favicons,
            })
        });
        let rev = s.bookmarks_rev;
        let library = PUSHES
            .with(|p| p.borrow_mut().entry(w).or_default().bookmarks_saved(rev))
            .then(|| {
                serde_json::to_string(&UiBookmarks {
                    kind: "bookmarks",
                    bookmarks: &s.bookmarks,
                    folders: &s.bookmark_folders,
                })
            });
        let library = match library.transpose() {
            Ok(library) => library.filter(|json| {
                PUSHES.with(|p| {
                    p.borrow_mut()
                        .entry(w)
                        .or_default()
                        .bookmarks_changed(hash_of(json))
                })
            }),
            Err(e) => {
                eprintln!("error: cannot serialize the bookmarks for the UI: {e}");
                None
            }
        };
        match (serde_json::to_string(&state), favicons.transpose()) {
            (Ok(json), Ok(favicons)) => Some((subscriber, json, favicons, library)),
            (Err(e), _) | (_, Err(e)) => {
                eprintln!("error: cannot serialize UI state: {e}");
                None
            }
        }
    });
    let Some((subscriber, json, favicons, library)) = message else {
        return;
    };
    if let Some(library) = library {
        deliver(&subscriber, &library);
    }
    if let Some(favicons) = favicons {
        deliver(&subscriber, &favicons);
    }
    if PUSHES.with(|p| {
        p.borrow_mut()
            .entry(w)
            .or_default()
            .state_changed(hash_of(&json))
    }) {
        deliver(&subscriber, &json);
    }
}

/// What `state` has waiting to be shown, for `notices::arrange`.
fn waiting<'a>(state: &UiState<'a>) -> notices::Waiting<'a> {
    let (crash_loop, session_offer) = state.session_restore.waiting();
    notices::Waiting {
        prompt: state.prompt.is_some(),
        webauthn: state.webauthn.is_some(),
        warning: state.warning.is_some(),
        notices: state.notices.clone(),
        crash_loop,
        session_offer,
        install_offer: state.install_offer.is_some(),
        container_restore: state.restore_offer.is_some(),
        plugins_waiting: !state.plugins_waiting.is_empty(),
        locked_saves: state.locked_saves.is_some(),
        update: state
            .update
            .as_ref()
            .map(update_check::UiUpdateNotice::required),
        update_stale: state.update_stale.is_some(),
        restart_update: state.restart_update.is_some(),
        plugin_notices: state.plugin_notices.iter().map(|n| n.id).collect(),
        clear_notice: state.clear_notice.is_some(),
        program_link: state.program_link.is_some(),
    }
}

/// SipHash of `text`: equal texts give equal hashes; different ones collide with a
/// chance of about 2^-64.
fn hash_of(text: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changes_in_a_row_post_one_push() {
        let mut pushes = Pushes::default();
        assert!(pushes.request());
        assert!(!pushes.request());
        assert!(!pushes.request());
        assert!(pushes.take());
        // Already sent: a second task for the same push sends nothing.
        assert!(!pushes.take());
        assert!(pushes.request());
    }

    #[test]
    fn an_unchanged_state_is_not_sent_again() {
        let mut pushes = Pushes::default();
        assert!(pushes.state_changed(1));
        assert!(!pushes.state_changed(1));
        assert!(pushes.state_changed(2));
        assert!(pushes.state_changed(1));
    }

    #[test]
    fn a_new_subscriber_gets_the_state_even_if_unchanged() {
        let mut pushes = Pushes::default();
        assert!(pushes.state_changed(1));
        pushes.restart();
        assert!(pushes.state_changed(1));
        assert!(!pushes.state_changed(1));
    }

    #[test]
    fn bookmarks_are_sent_only_when_saved_and_different() {
        let mut pushes = Pushes::default();
        assert!(pushes.bookmarks_saved(1));
        assert!(pushes.bookmarks_changed(10));
        // Nothing saved since: not even compared.
        assert!(!pushes.bookmarks_saved(1));
        // Another setting was saved: the same bookmarks are not sent again.
        assert!(pushes.bookmarks_saved(2));
        assert!(!pushes.bookmarks_changed(10));
        assert!(pushes.bookmarks_saved(3));
        assert!(pushes.bookmarks_changed(11));
        // A new subscriber gets them even if unchanged.
        pushes.restart();
        assert!(pushes.bookmarks_saved(3));
        assert!(pushes.bookmarks_changed(11));
    }

    #[test]
    fn only_new_changed_and_removed_favicons_are_sent() {
        let mut pushes = Pushes::default();
        let map = |pairs: &[(TabId, u64)]| pairs.iter().copied().collect::<HashMap<_, _>>();
        assert_eq!(pushes.favicon_changes(map(&[(2, 20), (1, 10)])), [1, 2]);
        assert_eq!(
            pushes.favicon_changes(map(&[(1, 10), (2, 20)])),
            [] as [TabId; 0]
        );
        // Tab 1 changed, tab 2 lost its favicon or closed, tab 3 got one.
        assert_eq!(pushes.favicon_changes(map(&[(1, 11), (3, 30)])), [1, 2, 3]);
        assert_eq!(
            pushes.favicon_changes(map(&[(1, 11), (3, 30)])),
            [] as [TabId; 0]
        );
        // A new subscriber gets every favicon again.
        pushes.restart();
        assert_eq!(pushes.favicon_changes(map(&[(1, 11), (3, 30)])), [1, 3]);
    }

    /// The keys of the object type `T` declares, read from its TypeScript declaration
    /// (doc comments removed; commas inside nested types skipped).
    fn declared_keys<T: ts_rs::TS>() -> Vec<String> {
        let mut decl = T::decl(&ts_rs::Config::default());
        while let Some(start) = decl.find("/**") {
            let end = start + decl[start..].find("*/").unwrap() + 2;
            decl.replace_range(start..end, "");
        }
        let body = &decl[decl.find('{').unwrap() + 1..decl.rfind('}').unwrap()];
        let key = |field: &str| field.split(':').next().unwrap().trim().to_string();
        let (mut keys, mut depth, mut field) = (Vec::new(), 0, String::new());
        for c in body.chars() {
            match c {
                '{' | '[' | '<' | '(' => depth += 1,
                '}' | ']' | '>' | ')' => depth -= 1,
                ',' if depth == 0 => {
                    keys.push(key(&field));
                    field.clear();
                    continue;
                }
                _ => {}
            }
            field.push(c);
        }
        if !field.trim().is_empty() {
            keys.push(key(&field));
        }
        keys
    }

    #[test]
    fn every_setting_the_ui_shows_has_a_default() {
        // What `UiSettings` holds that the user does not choose, so it has no default:
        // lists the user fills, states and counts.
        const NOT_SETTINGS: [&str; 9] = [
            // Engines the user added; which one searches is `search`.
            "customEngines",
            // Whether the system asks for more contrast now.
            "systemContrast",
            // Counts of what was skipped.
            "sponsorblockStats",
            // The update check's state; its switch is `updateCheck`.
            "updates",
            // The installation's state and the system updater's.
            "installation",
            // What this start applied of the component choices, which are in `privacy`.
            "components",
            // The lists' state; which are on is `filterLists` and `scriptlets`.
            "filters",
            // The folder in use; whether one was chosen is `customDownloadDir`.
            "downloadDir",
            // Why a folder chosen for downloads was refused.
            "folderProblem",
        ];
        // Defaults of settings the UI page reads elsewhere than in `UiSettings`.
        const ELSEWHERE: [&str; 10] = [
            "light",
            "compact",
            "scriptlets",
            "filterLists",
            "updateCheck",
            "restoreSession",
            "autoLockMinutes",
            "saveWhileLocked",
            "hintsWhileLocked",
            "syncChoices",
        ];
        let variant = theme::Variant::Dark;
        let base = theme::builtin::default_look(variant);
        let defaults = serde_json::to_value(ui_defaults(&base, variant)).unwrap();
        let defaults = defaults.as_object().unwrap();
        let settings = declared_keys::<UiSettings<'static>>();
        // The reading of the declaration found the fields (`search` is the first).
        assert_eq!(settings.first().map(String::as_str), Some("search"));
        assert!(settings.contains(&"glass".to_string()), "{settings:?}");
        for key in &settings {
            assert_ne!(
                defaults.contains_key(key),
                NOT_SETTINGS.contains(&key.as_str()),
                "{key}: a setting needs a default in `UiDefaults`; anything else is listed in \
                 NOT_SETTINGS"
            );
        }
        for key in defaults.keys() {
            assert!(
                settings.contains(key) || ELSEWHERE.contains(&key.as_str()),
                "{key} is not a setting the UI page shows"
            );
        }
    }

    #[test]
    fn defaults_are_those_of_a_new_profile() {
        let variant = theme::Variant::Light;
        let base = theme::builtin::default_look(variant);
        let d = serde_json::to_value(ui_defaults(&base, variant)).unwrap();
        // Values from `Settings::default()` and the governor's policy, by hand.
        assert_eq!(d["adBlocking"], true);
        assert_eq!(d["remoteSuggestions"], false);
        assert_eq!(d["followSystemContrast"], true);
        assert_eq!(d["customDownloadDir"], false);
        assert_eq!(d["updateCheck"], true);
        assert_eq!(d["linkTabs"], "in_group");
        assert_eq!(d["programLinks"], "ask");
        assert_eq!(d["programLinksPerMinute"], 10);
        assert_eq!(d["accent"], "theme");
        assert_eq!(d["corners"], "normal");
        assert_eq!(d["blockedPermissions"], serde_json::json!([]));
        assert_eq!(
            d["syncChoices"],
            serde_json::json!({"bookmarks": true, "settings": true, "themes": true, "shortcuts": true, "tabs": false})
        );
        let budget = if cfg!(target_os = "linux") {
            serde_json::json!(1024)
        } else {
            serde_json::Value::Null
        };
        assert_eq!(d["memoryBudgetMb"], budget);
    }
}
