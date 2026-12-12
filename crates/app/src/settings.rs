//! Interface preferences kept between sessions.
//!
//! Only preferences that say nothing about what the user browses are stored here, in
//! plain JSON in the profile. Browsing data is never written here, since readable
//! browsing data on disk is what infostealers collect: the open tabs are kept sealed
//! to the vault (`workspace::saved_session`, ADR 0048), and history not at all.

use crate::developer::dock::{self, DockSide};
use crate::input::keymap::{Gestures, Keymap};
use crate::input::vim::VimMap;
use crate::navigation::bookmarks::{self, Bookmark, Folder, ReadLater};
use crate::navigation::search::{self, CustomEngine, CustomRef, EngineId};
use crate::security::relaunch::{self, ProgramLinks};
use crate::security::shield::lists::FilterList;
use crate::ui::theme::{self as looks, Overrides};
use crate::workspace::saved_session::files::RestoreMode;
use crate::workspace::session::{Container, ContainerId, Containers, MAX_DELETED_CONTAINERS};
use crate::workspace::spaces::{LinkTabs, SavedWorkspace};
use plugins::pieces::Consent;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// File name of the preferences, inside the profile root.
pub const FILE_NAME: &str = "settings.json";

/// What a page's request for files (`<input type=file>`, `showOpenFilePicker()`) shows:
/// the browser's upload menu, anchored at the page's input, or the system's file chooser
/// at once. Saving and choosing a folder always use the system's chooser.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "snake_case")]
pub enum FileChooser {
    /// The upload menu: the system's chooser, a link, the last downloads.
    #[default]
    Menu,
    /// The system's file chooser (through the desktop portal on Linux).
    System,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
// Declared for the record of the profile's formats (`system::generation`).
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    /// Light theme instead of the dark one.
    pub light: bool,
    /// Follow the system's light or dark preference; `light` then holds the last one.
    pub follow_system: bool,
    /// The system asked for reduced motion when the UI page last reported it: the
    /// startup cover shows before the page can report it again.
    pub reduced_motion: bool,
    /// The system asked for more contrast (`prefers-contrast: more` or forced colours)
    /// when the UI page last reported it, so that the next start draws with the high
    /// contrast theme from the first frame.
    pub system_contrast: bool,
    /// Use the high contrast theme in place of the chosen one while the system asks for
    /// more contrast.
    pub follow_system_contrast: bool,
    /// Sidebar shows icons only.
    pub compact: bool,
    /// Where address-bar searches go: a built-in engine or one of `custom_engines`.
    pub search: EngineId,
    /// Search engines added by the user, validated when loaded (`sanitized`).
    pub custom_engines: Vec<CustomEngine>,
    /// Pages the user bookmarked, newest first, validated when loaded
    /// (`bookmarks::sanitized`; ADR 0028 and 0069).
    pub bookmarks: Vec<Bookmark>,
    /// The folders bookmarks are filed in, smart folders included, validated with the
    /// bookmarks (ADR 0069).
    pub bookmark_folders: Vec<Folder>,
    /// Pages kept to read later; their offline copies are files in the profile's
    /// `read-later` directory (ADR 0069). Not synced.
    pub read_later: Vec<ReadLater>,
    /// Ask the search engine for suggestions while typing (see `suggest`). Off unless
    /// the user turns it on: it sends what is typed before Enter is pressed.
    pub remote_suggestions: bool,
    /// Block ads and trackers.
    pub ad_blocking: bool,
    /// Filter lists in use, from the fixed catalog (never a URL: see `shield::lists`).
    pub filter_lists: Vec<FilterList>,
    /// Run scriptlets (`##+js` rules) with uBlock Origin's code, which is downloaded only
    /// once this is on (see `shield::scriptlets`). Off unless the user turns it on.
    pub scriptlets: bool,
    /// Where downloads are saved; `None`: the system's download directory.
    pub download_dir: Option<PathBuf>,
    /// Memory budget of the tab governor in MiB (Linux); `None`: the default.
    pub memory_budget_mb: Option<u64>,
    /// Names, icons and colours of the workspaces, but not their tabs (see
    /// `spaces::SavedWorkspace`). Validated by `spaces::Spaces::restore` when loaded.
    pub workspaces: Vec<SavedWorkspace>,
    /// The user's keyboard shortcuts by action name, replacing that action's defaults
    /// (`"reload": ["Ctrl+R"]`). Names and chords are kept as text and validated by
    /// `keymap::Keymap::restore`, so one unknown entry is dropped instead of making the
    /// whole file unreadable.
    pub shortcuts: BTreeMap<String, Vec<String>>,
    /// The user's sidebar gesture bindings by gesture name (`null`: off), validated by
    /// `keymap::Gestures::restore`.
    pub gestures: BTreeMap<String, Option<String>>,
    /// Caret browsing: a caret in pages' text that the arrow keys move (F7; Chromium's
    /// `settings.a11y.caretbrowsing.enabled`, set on every session's context).
    pub caret_browsing: bool,
    /// F7 asks before it turns caret browsing on, until the user says not to.
    pub caret_browsing_ask: bool,
    /// Vim mode: single keys (`j`, `gg`) run actions in pages (see `input::vim`).
    pub vim_mode: bool,
    /// The user's Vim keys by action name, replacing that action's defaults
    /// (`"reload": ["r"]`), validated by `vim::VimMap::restore`.
    pub vim_keys: BTreeMap<String, Vec<String>>,
    /// What sync carries to the user's other devices (`syncing::records`). Only the
    /// choices: whether sync is on, and where to, is in the profile's `sync` directory,
    /// sealed.
    pub sync: crate::syncing::records::Choices,
    /// Names, colours and keyring ids of the containers, but nothing of what they hold
    /// (see `session::Container`).
    pub containers: Vec<Container>,
    /// Containers the user deleted whose data directories are still to be removed at
    /// the next start (`session::remove_leftovers`). Only these are ever removed.
    pub deleted_containers: Vec<ContainerId>,
    /// Where the address bar and the navigation buttons sit.
    pub address_bar: AddressBar,
    /// Which side of the window the sidebar is on.
    pub sidebar_side: SidebarSide,
    /// Where the sidebar's new tab row is.
    pub new_tab_position: NewTabPosition,
    /// Where links opened from a tab go: in a group with it, next to it or at the end.
    pub link_tabs: LinkTabs,
    /// What a page's request for files shows: the browser's upload menu or the system's
    /// file chooser.
    pub file_chooser: FileChooser,
    /// Tint the address's host, path, query and fragment while the pointer is over the
    /// address bar.
    pub address_colours: bool,
    /// The chosen theme's id (see `ui::theme`). A theme that is not installed shows as
    /// the default one, with a warning, and is kept so that it returns once installed.
    pub theme: String,
    /// The user's overrides of the theme's tokens, per variant: the accent swatch,
    /// density, corners and glass of the appearance settings, and the theme editor's.
    pub theme_overrides: Overrides,
    /// Minutes without use after which unlocked keyrings lock (`keys::AUTO_LOCK_MINUTES`).
    pub auto_lock_minutes: u32,
    /// When the tabs of the last run are offered again (`saved_session::files`).
    pub restore_session: RestoreMode,
    /// What a link another program hands over does (`security::relaunch`): asks first
    /// unless the user chose otherwise. Not synced: another device must not decide what
    /// this one's programs may open.
    pub program_links: ProgramLinks,
    /// At most this many links from other programs a minute, held to
    /// `relaunch::MIN_PER_MINUTE..=relaunch::MAX_PER_MINUTE` by `sanitized`.
    pub program_links_per_minute: u32,
    /// The first-run flow was finished or skipped (the two are not told apart). False
    /// only for a new profile ([`is_new_profile`]) until then; a file without the field
    /// was written by a profile that is not new, so it takes the default, true.
    pub onboarded: bool,
    /// Which side of the pages the developer tools' dock is on (see `dock`).
    pub dock_side: DockSide,
    /// The dock's share of the room beside the pages (its width) and below them (its
    /// height), in permille, held to `dock::MIN_SHARE..=dock::MAX_SHARE` by `sanitized`.
    pub dock_width: u32,
    pub dock_height: u32,
    /// Privacy signals, cookies, tracking parameters and the connections Chromium makes
    /// on its own (see `privacy`).
    pub privacy: crate::security::privacy::Choices,
    /// Which scam protections are on (see `scam`).
    pub scam: crate::security::scam::Choices,
    /// Whether SponsorBlock segments are looked up and what is done with each category
    /// (see `media::sponsorblock`). Off unless the user turns it on.
    pub sponsorblock: crate::media::sponsorblock::Choices,
    /// What SponsorBlock skipped so far: a count and seconds, nothing about videos.
    pub sponsorblock_stats: crate::media::sponsorblock::Stats,
    /// Check once a day whether a newer release of the browser exists (see `updates`).
    /// On by default; it makes no request while the release key and the manifest's
    /// address are not configured, or in a developer build.
    pub update_check: bool,
    /// Permissions denied to every site without asking, by name (`"camera"`); a site's
    /// remembered "allow" still applies. Kept as text and validated by
    /// `site_data::blocked_from_names`, so an unknown name is dropped alone; a name
    /// dropped only makes the browser ask again, never allow.
    pub blocked_permissions: Vec<String>,
    /// Chromium options the user changed, by catalog id (`system::flags`): on or off.
    /// Checked against the catalog by `flags::restore`, so an id that is not in it is
    /// dropped alone instead of making the whole file unreadable.
    pub chromium: BTreeMap<String, bool>,
    /// The user's changes to the policy for links to other programs, by lowercase
    /// scheme (`navigation::external`): only those that differ from the default.
    /// Checked by `external::restore`, so a name that is no scheme is dropped alone; a
    /// policy that is not `ask` or `refuse` is dropped alone before the typed parse.
    pub external_schemes: crate::navigation::external::Overrides,
    /// Plugins may draw the pieces of the interface the user accepted for them (ADR
    /// 0032). Turned off, every piece is the browser's; the accepted ones are kept.
    pub replacements: bool,
    /// The pieces of the interface the user accepted per plugin id
    /// (`"org.example.tabs": ["tab_list"]`). Kept as text and validated by
    /// `pieces::Consent::restore`, so one unknown piece is dropped instead of making the
    /// whole file unreadable. Any program of the user can write this file: consent read
    /// from it is no stronger than the profile's protection.
    pub replaced_pieces: BTreeMap<String, Vec<String>>,
    /// Where the user placed plugins' widgets (`plugins::widgets::Placed`). Kept as
    /// written and checked against a plugin's widget files when it loads, so entries
    /// of plugins that are not loaded survive, and one bad entry is dropped alone.
    #[cfg_attr(test, ts(type = "Array<unknown>"))]
    pub plugin_widgets: Vec<serde_json::Value>,
    /// The user's switches for plugins' filter lists and request rule files, per plugin
    /// id, by `lists/<id>` and `rules/<id>` (ADR 0035). A list or rule file without a
    /// switch is as its manifest says: lists off, rule files as `enabled`. Entries of
    /// plugins that are not loaded are kept; malformed ones are dropped alone.
    pub plugin_lists: BTreeMap<String, BTreeMap<String, bool>>,
    /// The sites where the user paused a plugin ("Pause on this site", ADR 0035), per
    /// plugin id, as exact hosts. Validated by `plugins::pause::Paused::restore`, so one
    /// malformed site is dropped alone; entries of plugins that are not loaded are kept.
    pub plugin_paused: BTreeMap<String, Vec<String>>,
    /// The plugins' suggested shortcuts the user turned on, per plugin id, by command
    /// id, with the chord as it was suggested then: a plugin that suggests another
    /// chord later is asked about again. Entries of plugins that are not loaded are
    /// kept; malformed ones and chords no plugin may bind are dropped alone.
    pub plugin_hotkeys: BTreeMap<String, BTreeMap<String, String>>,
    /// The new tab page: its shared board, the format's version and when animated
    /// backgrounds move (ADR 0071). A workspace's own board is kept with the workspace.
    /// Not synced.
    pub landing: crate::landing::Landing,
    /// Choices `parse` dropped because the file held unknown values, as warnings for
    /// `sanitized` to report; never written back.
    #[serde(skip)]
    pub rejected: Vec<String>,
}

/// Where the address bar and the navigation buttons sit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "snake_case")]
pub enum AddressBar {
    /// At the top of the sidebar, above the tabs.
    #[default]
    Sidebar,
    /// In a bar above the pages.
    Top,
}

/// Where the sidebar's new tab row is: above the tabs, where it is always in the same
/// place, or after the last tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "snake_case")]
pub enum NewTabPosition {
    #[default]
    Top,
    Bottom,
}

/// Which side of the window the sidebar is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "snake_case")]
pub enum SidebarSide {
    #[default]
    Left,
    Right,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            light: false,
            follow_system: false,
            reduced_motion: false,
            system_contrast: false,
            follow_system_contrast: true,
            compact: false,
            search: EngineId::default(),
            custom_engines: Vec::new(),
            bookmarks: Vec::new(),
            bookmark_folders: Vec::new(),
            read_later: Vec::new(),
            remote_suggestions: false,
            ad_blocking: true,
            filter_lists: FilterList::DEFAULT.to_vec(),
            scriptlets: false,
            download_dir: None,
            memory_budget_mb: None,
            workspaces: Vec::new(),
            containers: Vec::new(),
            deleted_containers: Vec::new(),
            address_bar: AddressBar::default(),
            sidebar_side: SidebarSide::default(),
            new_tab_position: NewTabPosition::default(),
            link_tabs: LinkTabs::default(),
            file_chooser: FileChooser::default(),
            address_colours: true,
            theme: looks::default_id(),
            theme_overrides: Overrides::default(),
            auto_lock_minutes: crate::passwords::keys::DEFAULT_AUTO_LOCK_MINUTES,
            restore_session: RestoreMode::default(),
            program_links: ProgramLinks::default(),
            program_links_per_minute: relaunch::DEFAULT_PER_MINUTE,
            onboarded: true,
            dock_side: DockSide::default(),
            dock_width: dock::DEFAULT_SHARE_RIGHT,
            dock_height: dock::DEFAULT_SHARE_BOTTOM,
            privacy: crate::security::privacy::Choices::default(),
            scam: crate::security::scam::Choices::default(),
            sponsorblock: crate::media::sponsorblock::Choices::default(),
            sponsorblock_stats: crate::media::sponsorblock::Stats::default(),
            update_check: true,
            blocked_permissions: Vec::new(),
            chromium: BTreeMap::new(),
            external_schemes: BTreeMap::new(),
            replacements: true,
            replaced_pieces: BTreeMap::new(),
            plugin_widgets: Vec::new(),
            plugin_lists: BTreeMap::new(),
            plugin_paused: BTreeMap::new(),
            plugin_hotkeys: BTreeMap::new(),
            landing: crate::landing::Landing::default(),
            rejected: Vec::new(),
            shortcuts: BTreeMap::new(),
            gestures: BTreeMap::new(),
            caret_browsing: false,
            caret_browsing_ask: true,
            vim_mode: false,
            vim_keys: BTreeMap::new(),
            sync: crate::syncing::records::Choices::default(),
        }
    }
}

/// Smallest memory budget accepted, in MiB; the same floor as `--memory-budget-mb`.
pub const MIN_MEMORY_BUDGET_MB: u64 = 128;

impl Settings {
    /// Drops values that cannot be used, with a warning for each: the file is in the
    /// profile, which other programs can write.
    pub fn sanitized(mut self) -> (Self, Vec<String>) {
        let mut warnings = std::mem::take(&mut self.rejected);
        let (kept, folders, bookmark_warnings) = bookmarks::sanitized(
            std::mem::take(&mut self.bookmarks),
            std::mem::take(&mut self.bookmark_folders),
        );
        self.bookmarks = kept;
        self.bookmark_folders = folders;
        warnings.extend(bookmark_warnings);
        let (read_later, bookmark_warnings) =
            bookmarks::sanitized_read_later(std::mem::take(&mut self.read_later));
        self.read_later = read_later;
        warnings.extend(bookmark_warnings);
        if let Some(dir) = &self.download_dir
            && let Some(problem) = crate::navigation::downloads::spelling_problem(dir)
        {
            warnings.push(format!(
                "ignoring the download folder {}: {problem}",
                dir.display()
            ));
            self.download_dir = None;
        }
        let (landing, landing_warnings) = std::mem::take(&mut self.landing).sanitized();
        self.landing = landing;
        warnings.extend(landing_warnings);
        for workspace in &mut self.workspaces {
            if let Some(board) = &mut workspace.landing {
                warnings.extend(std::mem::take(&mut board.rejected));
            }
        }
        let (sponsorblock, warning) = self.sponsorblock.sanitized();
        self.sponsorblock = sponsorblock;
        warnings.extend(warning);
        self.sponsorblock_stats = self.sponsorblock_stats.sanitized();
        let (minutes, warning) = crate::passwords::keys::auto_lock_minutes(self.auto_lock_minutes);
        self.auto_lock_minutes = minutes;
        warnings.extend(warning);
        let (per_minute, warning) = relaunch::per_minute(self.program_links_per_minute);
        self.program_links_per_minute = per_minute;
        warnings.extend(warning);
        if let Some(mb) = self.memory_budget_mb
            && mb < MIN_MEMORY_BUDGET_MB
        {
            warnings.push(format!(
                "ignoring the memory budget of {mb} MiB: it is below {MIN_MEMORY_BUDGET_MB} MiB"
            ));
            self.memory_budget_mb = None;
        }
        let (containers, dropped) = Containers::restore(&self.containers, &[]);
        warnings.extend(dropped);
        // A workspace opens its new tabs in its container, so the container must exist
        // and open without a passphrase.
        for workspace in &mut self.workspaces {
            if let Some(id) = workspace.container
                && let Err(e) = containers.bindable(id, &[])
            {
                warnings.push(format!(
                    "workspace {:?} opens new tabs without a container: {e}",
                    workspace.name
                ));
                workspace.container = None;
            }
        }
        self.containers = containers.saved();
        let mut deleted: Vec<ContainerId> = Vec::new();
        for id in std::mem::take(&mut self.deleted_containers) {
            if id == 0 || deleted.contains(&id) {
                continue;
            }
            if self.containers.iter().any(|c| c.id == id) {
                warnings.push(format!(
                    "container {id} is both defined and deleted; it is kept"
                ));
            } else if deleted.len() >= MAX_DELETED_CONTAINERS {
                warnings.push(format!(
                    "more than {MAX_DELETED_CONTAINERS} deleted containers; the data of container {id} is kept"
                ));
            } else {
                deleted.push(id);
            }
        }
        self.deleted_containers = deleted;
        let mut engines: Vec<CustomEngine> = Vec::new();
        for engine in std::mem::take(&mut self.custom_engines) {
            let problem = if engines.len() >= search::MAX_CUSTOM_ENGINES {
                Err(format!(
                    "there are more than {} engines",
                    search::MAX_CUSTOM_ENGINES
                ))
            } else if engines.iter().any(|e| e.id == engine.id) {
                Err(format!("its id {} is used twice", engine.id))
            } else {
                engine.check(&engines)
            };
            match problem {
                Ok(()) => engines.push(engine),
                // The name is shown truncated: it comes from a file anyone could write.
                Err(e) => warnings.push(format!(
                    "ignoring the search engine {:?}: {e}",
                    engine
                        .name
                        .chars()
                        .take(search::MAX_NAME_CHARS)
                        .collect::<String>()
                )),
            }
        }
        self.custom_engines = engines;
        if let EngineId::Custom(CustomRef { custom }) = self.search
            && search::engine(self.search, &self.custom_engines).is_none()
        {
            warnings.push(format!(
                "the default search engine (custom engine {custom}) is not available; searching with {} instead",
                crate::navigation::omnibox::SearchEngine::default().name()
            ));
            self.search = EngineId::default();
        }
        let (keymap, keymap_warnings) = Keymap::restore(&self.shortcuts);
        warnings.extend(keymap_warnings);
        self.shortcuts = keymap.saved();
        let (gestures, gesture_warnings) = Gestures::restore(&self.gestures);
        warnings.extend(gesture_warnings);
        self.gestures = gestures.saved();
        let (vim, vim_warnings) = VimMap::restore(&self.vim_keys);
        warnings.extend(vim_warnings);
        self.vim_keys = vim.saved();
        let (chromium, chromium_warnings) = crate::system::flags::restore(&self.chromium);
        warnings.extend(chromium_warnings);
        self.chromium = chromium;
        let (external_schemes, scheme_warnings) =
            crate::navigation::external::restore(&self.external_schemes);
        warnings.extend(scheme_warnings);
        self.external_schemes = external_schemes;
        let (consent, consent_warnings) =
            Consent::restore(self.replacements, &self.replaced_pieces);
        warnings.extend(consent_warnings);
        self.replaced_pieces = consent.saved();
        let (paused, paused_warnings) = plugins::pause::Paused::restore(&self.plugin_paused);
        warnings.extend(paused_warnings);
        self.plugin_paused = paused.saved();
        let (blocked, blocked_warnings) =
            crate::security::site_data::blocked_from_names(&self.blocked_permissions);
        warnings.extend(blocked_warnings);
        self.blocked_permissions = crate::security::site_data::blocked_names(&blocked);
        for (share, what) in [
            (&mut self.dock_width, "width"),
            (&mut self.dock_height, "height"),
        ] {
            let held = (*share).clamp(dock::MIN_SHARE, dock::MAX_SHARE);
            if held != *share {
                warnings.push(format!(
                    "the developer tools' {what} of {share} permille is outside {}..={}; using {held}",
                    dock::MIN_SHARE,
                    dock::MAX_SHARE
                ));
                *share = held;
            }
        }
        self.plugin_lists.retain(|plugin, switches| {
            if let Err(e) = package::manifest::check_id(plugin) {
                warnings.push(format!(
                    "ignoring the list switches of plugin {:?}: its id {e}",
                    plugin.chars().take(64).collect::<String>()
                ));
                return false;
            }
            switches.retain(|key, _| {
                let known = is_list_key(key);
                if !known {
                    warnings.push(format!(
                        "ignoring a list switch of plugin {plugin}: {:?} is not lists/<id> or rules/<id>",
                        key.chars().take(80).collect::<String>()
                    ));
                }
                known
            });
            !switches.is_empty()
        });
        self.plugin_hotkeys.retain(|plugin, hotkeys| {
            if let Err(e) = package::manifest::check_id(plugin) {
                warnings.push(format!(
                    "ignoring the shortcuts of plugin {:?}: its id {e}",
                    plugin.chars().take(64).collect::<String>()
                ));
                return false;
            }
            hotkeys.retain(|command, chord| {
                let usable = is_contribution_id(command)
                    && chord
                        .parse::<crate::input::keymap::Chord>()
                        .is_ok_and(|c| crate::input::keymap::plugin_may_bind(c).is_ok());
                if !usable {
                    warnings.push(format!(
                        "ignoring a shortcut of plugin {plugin}: {:?} for {:?} is not a command id and a chord plugins may bind",
                        chord.chars().take(40).collect::<String>(),
                        command.chars().take(40).collect::<String>()
                    ));
                }
                usable
            });
            !hotkeys.is_empty()
        });
        let mut seen = Vec::with_capacity(self.filter_lists.len());
        self.filter_lists.retain(|list| {
            let first = !seen.contains(list);
            seen.push(*list);
            first
        });
        (self, warnings)
    }
}

/// Whether `key` names a plugin's filter list or rule file: `lists/` or `rules/` and a
/// contribution id (`[a-z0-9_-]`, 1 to `package::manifest::MAX_CONTRIBUTION_ID` bytes).
fn is_list_key(key: &str) -> bool {
    let id = key
        .strip_prefix("lists/")
        .or_else(|| key.strip_prefix("rules/"));
    id.is_some_and(is_contribution_id)
}

/// Whether `id` has the form of a contribution id: `[a-z0-9_-]`, 1 to
/// `package::manifest::MAX_CONTRIBUTION_ID` bytes.
fn is_contribution_id(id: &str) -> bool {
    (1..=package::manifest::MAX_CONTRIBUTION_ID).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
}

/// Where the preferences live for a profile rooted at `root`.
pub fn path(root: &Path) -> PathBuf {
    root.join(FILE_NAME)
}

/// Whether the profile rooted at `root` is new, and so gets the first-run flow: it has
/// neither preferences nor the Chromium profile CEF creates at the first start
/// (`Default`). Call it before anything creates either. A profile used before has
/// `Default` even without preferences, which are written only once one changes. A
/// check that fails counts as an existing profile: the flow is then not shown, and
/// every step of it is in the settings.
pub fn is_new_profile(root: &Path) -> bool {
    let missing = |p: PathBuf| matches!(p.try_exists(), Ok(false));
    missing(path(root)) && missing(root.join("Default"))
}

/// Parses stored preferences. Fields missing from the file take their defaults; unknown
/// fields, values of the wrong type or malformed JSON are errors. An unknown value of a
/// layout choice drops only that choice, recorded in `Settings::rejected`: a layout
/// written by a newer version must not cost the user the rest of the file.
pub fn parse(text: &str) -> Result<Settings, String> {
    let invalid = |e: serde_json::Error| format!("invalid settings: {e}");
    let mut value: serde_json::Value = serde_json::from_str(text).map_err(invalid)?;
    let mut rejected = Vec::new();
    let mut migrated = false;
    if let Some(fields) = value.as_object_mut() {
        drop_unknown::<AddressBar>(fields, "address_bar", "address bar position", &mut rejected);
        drop_unknown::<SidebarSide>(fields, "sidebar_side", "sidebar side", &mut rejected);
        drop_unknown::<NewTabPosition>(
            fields,
            "new_tab_position",
            "new tab row position",
            &mut rejected,
        );
        drop_unknown::<LinkTabs>(
            fields,
            "link_tabs",
            "place of links opened from a tab",
            &mut rejected,
        );
        drop_unknown::<FileChooser>(fields, "file_chooser", "file chooser", &mut rejected);
        // Settings written before themes held the look in four fields of their own.
        migrated = looks::migrate(fields, &mut rejected)?;
        migrated |= looks::drop_invalid_overrides(fields, &mut rejected);
        // SponsorBlock's first version kept one boolean per category.
        migrated |= crate::media::sponsorblock::migrate_settings(fields, &mut rejected);
        drop_unknown::<DockSide>(fields, "dock_side", "developer tools' side", &mut rejected);
        drop_unknown::<RestoreMode>(
            fields,
            "restore_session",
            "choice of when to restore tabs",
            &mut rejected,
        );
        drop_unknown::<ProgramLinks>(
            fields,
            "program_links",
            "choice for links from other programs",
            &mut rejected,
        );
        if let Some(schemes) = fields
            .get_mut("external_schemes")
            .and_then(|s| s.as_object_mut())
        {
            let unknown: Vec<String> = schemes
                .iter()
                .filter(|(_, v)| {
                    v.is_string()
                        && serde_json::from_value::<crate::navigation::external::SchemePolicy>(
                            (*v).clone(),
                        )
                        .is_err()
                })
                .map(|(k, _)| k.clone())
                .collect();
            for scheme in unknown {
                schemes.remove(&scheme);
                let shown: String = scheme.chars().take(64).collect();
                rejected.push(format!(
                    "ignoring an unknown policy for links to {shown:?}; they follow the default"
                ));
            }
        }
        if let Some(privacy) = fields.get_mut("privacy").and_then(|p| p.as_object_mut()) {
            // One choice for every Chromium component before each became optional.
            migrated |= crate::security::components::migrate_settings(privacy);
            drop_unknown::<crate::security::privacy::WebRtc>(
                privacy,
                "webrtc",
                "WebRTC network policy",
                &mut rejected,
            );
        }
    }
    let mut settings: Settings = if rejected.is_empty() && !migrated {
        // From the text, so errors keep their line and column.
        serde_json::from_str(text)
    } else {
        serde_json::from_value(value)
    }
    .map_err(invalid)?;
    settings.rejected = rejected;
    Ok(settings)
}

/// Removes `key` from `fields` if it holds a string that is not a value of `T`, with a
/// warning in `rejected`. Other types stay, so the typed parse reports them as errors.
fn drop_unknown<T: DeserializeOwned>(
    fields: &mut serde_json::Map<String, serde_json::Value>,
    key: &str,
    what: &str,
    rejected: &mut Vec<String>,
) {
    let Some(value) = fields.get(key) else { return };
    if value.is_string() && serde_json::from_value::<T>(value.clone()).is_err() {
        rejected.push(format!(
            "ignoring the {what} {value}: it is not one of the known values"
        ));
        fields.remove(key);
    }
}

/// Reads the preferences at `file`. A missing file means first run and yields the
/// defaults; any other failure is an error the caller reports.
pub fn load(file: &Path) -> Result<Settings, String> {
    match std::fs::read_to_string(file) {
        Ok(text) => parse(&text).map_err(|e| format!("{}: {e}", file.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Settings::default()),
        Err(e) => Err(format!("cannot read {}: {e}", file.display())),
    }
}

/// Writes the preferences to `file` through a temporary file, flushed to the disk, and a
/// rename, so neither a crash nor a power loss leaves a half-written file. Only one
/// thread may save at a time (see [`Writer`]): they would share the temporary file.
pub fn save(file: &Path, settings: &Settings) -> Result<(), String> {
    use std::io::Write;
    let json = serde_json::to_string_pretty(settings)
        .map_err(|e| format!("cannot serialize settings: {e}"))?;
    let temp = file.with_extension("json.tmp");
    let written = std::fs::File::create(&temp).and_then(|mut f| {
        f.write_all(json.as_bytes())?;
        f.sync_all()
    });
    written.map_err(|e| format!("cannot write {}: {e}", temp.display()))?;
    std::fs::rename(&temp, file).map_err(|e| format!("cannot replace {}: {e}", file.display()))?;
    // The rename itself is durable once the directory is flushed too.
    #[cfg(unix)]
    if let Some(dir) = file.parent() {
        std::fs::File::open(dir)
            .and_then(|d| d.sync_all())
            .map_err(|e| format!("cannot flush {}: {e}", dir.display()))?;
    }
    Ok(())
}

/// The thread that writes the preferences: the only writer of the file, so saves land in
/// the order they were made, and one that falls behind writes only the newest snapshot.
pub struct Writer {
    snapshots: std::sync::mpsc::Sender<Settings>,
    thread: std::thread::JoinHandle<()>,
}

impl Writer {
    /// Starts the thread that saves to `file`. Fails when the thread cannot start.
    pub fn start(file: PathBuf) -> Result<Writer, String> {
        let (snapshots, thread) = spawn_latest("settings", move |settings: Settings| {
            if let Err(e) = save(&file, &settings) {
                eprintln!("warning: {e}; interface settings are not kept");
            }
        })
        .map_err(|e| format!("cannot start the settings thread: {e}"))?;
        Ok(Writer { snapshots, thread })
    }

    /// Queues `settings` to be saved. Fails only when the thread has stopped.
    pub fn save(&self, settings: Settings) -> Result<(), String> {
        self.snapshots
            .send(settings)
            .map_err(|_| "the settings thread has stopped".to_string())
    }

    /// Waits until the last queued snapshot is on disk, then ends the thread.
    pub fn finish(self) {
        drop(self.snapshots);
        if self.thread.join().is_err() {
            eprintln!("warning: the settings thread panicked; the last change may be lost");
        }
    }
}

/// Starts a thread named `name` that hands what is sent to it to `write`, one value at a
/// time and in order; values that queued up while `write` ran are skipped for the newest.
/// The thread ends once every sender is dropped and the newest value is written.
pub(crate) fn spawn_latest<T: Send + 'static>(
    name: &str,
    mut write: impl FnMut(T) + Send + 'static,
) -> std::io::Result<(std::sync::mpsc::Sender<T>, std::thread::JoinHandle<()>)> {
    let (sender, receiver) = std::sync::mpsc::channel::<T>();
    let thread = std::thread::Builder::new()
        .name(name.into())
        .spawn(move || {
            while let Ok(first) = receiver.recv() {
                write(newest(first, receiver.try_iter()));
            }
        })?;
    Ok((sender, thread))
}

/// The last of `first` and the values queued after it.
fn newest<T>(first: T, queued: impl Iterator<Item = T>) -> T {
    queued.last().unwrap_or(first)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::navigation::omnibox::SearchEngine;

    #[test]
    fn high_contrast_follows_the_system_by_default() {
        let settings = Settings::default();
        assert!(settings.follow_system_contrast);
        assert!(!settings.system_contrast);
        assert!(parse("{}").unwrap().follow_system_contrast);
        assert!(parse(r#"{"system_contrast":"yes"}"#).is_err());
    }

    #[test]
    fn reduced_motion_is_off_until_saved_on() {
        assert!(!Settings::default().reduced_motion);
        assert!(parse(r#"{"reduced_motion":true}"#).unwrap().reduced_motion);
    }

    #[test]
    fn missing_fields_take_defaults() {
        assert_eq!(parse("{}"), Ok(Settings::default()));
        assert_eq!(
            parse(r#"{"light":true}"#),
            Ok(Settings {
                light: true,
                ..Settings::default()
            })
        );
    }

    #[test]
    fn auto_lock_times_outside_the_bounds_fall_back_to_the_default_with_a_warning() {
        assert_eq!(Settings::default().auto_lock_minutes, 15);
        let (kept, warnings) = parse(r#"{"auto_lock_minutes":5}"#).unwrap().sanitized();
        assert_eq!((kept.auto_lock_minutes, warnings.len()), (5, 0));
        for bad in ["0", "721", "4294967295"] {
            let (s, warnings) = parse(&format!(r#"{{"auto_lock_minutes":{bad}}}"#))
                .unwrap()
                .sanitized();
            assert_eq!(s.auto_lock_minutes, 15, "{bad}");
            assert_eq!(warnings.len(), 1, "{bad}");
        }
        // Not a number of minutes: the file is unreadable, as for every typed field.
        assert!(parse(r#"{"auto_lock_minutes":-1}"#).is_err());
    }

    #[test]
    fn blocking_is_on_by_default() {
        assert!(Settings::default().ad_blocking);
        assert!(parse("{}").unwrap().ad_blocking);
        // Scriptlets download uBlock Origin's code: only after the user turns them on.
        assert!(!Settings::default().scriptlets);
        assert!(!parse("{}").unwrap().scriptlets);
    }

    #[test]
    fn vim_mode_is_off_by_default_and_bad_vim_keys_are_dropped() {
        assert!(!Settings::default().vim_mode);
        assert!(!parse("{}").unwrap().vim_mode);
        let clean = parse(r#"{"vim_mode":true,"vim_keys":{"reload":["r","\t"],"no_such":["q"]}}"#)
            .unwrap()
            .sanitized();
        assert!(clean.0.vim_mode);
        assert_eq!(
            clean.0.vim_keys,
            [("reload".to_string(), vec!["r".to_string()])].into()
        );
        assert_eq!(clean.1.len(), 2, "{:?}", clean.1);
    }

    #[test]
    fn caret_browsing_is_off_and_asked_for_by_default() {
        for settings in [Settings::default(), parse("{}").unwrap()] {
            assert!(!settings.caret_browsing);
            assert!(settings.caret_browsing_ask);
        }
    }

    #[test]
    fn address_colours_are_on_by_default() {
        assert!(Settings::default().address_colours);
        assert!(parse("{}").unwrap().address_colours);
    }

    #[test]
    fn the_update_check_is_on_by_default_and_can_be_turned_off() {
        assert!(Settings::default().update_check);
        assert!(parse("{}").unwrap().update_check);
        assert!(!parse(r#"{"update_check":false}"#).unwrap().update_check);
        assert!(parse(r#"{"update_check":"no"}"#).is_err());
    }

    #[test]
    fn remote_suggestions_are_off_by_default() {
        assert!(!Settings::default().remote_suggestions);
        assert!(!parse("{}").unwrap().remote_suggestions);
    }

    #[test]
    fn filter_lists_come_from_the_catalog_only() {
        assert_eq!(Settings::default().filter_lists, FilterList::DEFAULT);
        let chosen =
            parse(r#"{"filter_lists":["easy_list","ublock_filters","easy_list"]}"#).unwrap();
        let (chosen, warnings) = chosen.sanitized();
        assert_eq!(
            chosen.filter_lists,
            [FilterList::EasyList, FilterList::UblockFilters]
        );
        assert!(warnings.is_empty());
        assert_eq!(parse(r#"{"filter_lists":[]}"#).unwrap().filter_lists, []);
        // A URL would feed the engine rules from anywhere.
        assert!(parse(r#"{"filter_lists":["https://evil.test/list.txt"]}"#).is_err());
        assert!(parse(r#"{"filter_lists":["EasyList"]}"#).is_err());
    }

    #[test]
    fn unusable_values_are_dropped_with_a_warning() {
        let hostile =
            parse(r#"{"download_dir":"relative/dir","memory_budget_mb":64,"search":"bing"}"#)
                .unwrap();
        let (clean, warnings) = hostile.sanitized();
        assert_eq!(clean.download_dir, None);
        assert_eq!(clean.memory_budget_mb, None);
        assert_eq!(clean.search, EngineId::Builtin(SearchEngine::Bing));
        assert_eq!(warnings.len(), 2);
        // A system folder is no download folder either.
        #[cfg(not(windows))]
        {
            let system = parse(r#"{"download_dir":"/etc/cron.d"}"#).unwrap();
            let (clean, warnings) = system.sanitized();
            assert_eq!(clean.download_dir, None);
            assert_eq!(warnings.len(), 1, "{warnings:?}");
        }
        // Absolute as the platform understands it: `/home/u/dl` names no drive on Windows.
        let absolute = if cfg!(windows) {
            r"C:\Users\u\dl"
        } else {
            "/home/u/dl"
        };
        let fine = parse(&format!(
            r#"{{"download_dir":{},"memory_budget_mb":128}}"#,
            serde_json::to_string(absolute).unwrap()
        ))
        .unwrap();
        let (kept, warnings) = fine.sanitized();
        assert_eq!(kept.download_dir, Some(PathBuf::from(absolute)));
        assert_eq!(kept.memory_budget_mb, Some(128));
        assert!(warnings.is_empty());
        // A URL is never an engine id; custom engines are listed and validated apart.
        assert!(parse(r#"{"search":"https://evil.test/?q="}"#).is_err());
    }

    #[test]
    fn deleted_containers_never_include_a_defined_one() {
        let (clean, warnings) = parse(
            r#"{"containers":[{"id":1,"name":"Work","color":"blue"}],
                "deleted_containers":[3,1,3,0,4]}"#,
        )
        .unwrap()
        .sanitized();
        assert_eq!(
            clean.deleted_containers,
            [3, 4],
            "defined, repeated and 0 dropped"
        );
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(warnings[0].contains("container 1"), "{warnings:?}");
        assert!(parse(r#"{"deleted_containers":["3"]}"#).is_err());
        assert!(parse(r#"{"deleted_containers":[-3]}"#).is_err());
        let many: Vec<u32> = (1..=MAX_DELETED_CONTAINERS as u32 + 2).collect();
        let (clean, warnings) = Settings {
            deleted_containers: many,
            ..Settings::default()
        }
        .sanitized();
        assert_eq!(clean.deleted_containers.len(), MAX_DELETED_CONTAINERS);
        assert_eq!(warnings.len(), 2, "the rest keep their data");
    }

    #[test]
    fn workspaces_lose_bindings_to_missing_or_protected_containers() {
        let hostile = parse(
            r#"{"containers":[
                {"id":1,"name":"Work","color":"blue"},
                {"id":2,"name":"Bank","color":"green","keyring":"0123456789abcdef0123456789abcdef"},
                {"id":1,"name":"Twice","color":"red"}],
              "workspaces":[
                {"name":"a","icon":"home","color":"blue","container":1},
                {"name":"b","icon":"home","color":"blue","container":2},
                {"name":"c","icon":"home","color":"blue","container":9}]}"#,
        )
        .unwrap();
        let (clean, warnings) = hostile.sanitized();
        let bindings: Vec<Option<u32>> = clean.workspaces.iter().map(|w| w.container).collect();
        assert_eq!(bindings, vec![Some(1), None, None]);
        let ids: Vec<u32> = clean.containers.iter().map(|c| c.id).collect();
        assert_eq!(
            ids,
            vec![1, 2],
            "the protected one is kept, the duplicate is not"
        );
        assert_eq!(warnings.len(), 3, "{warnings:?}");
    }

    #[test]
    fn invalid_custom_engines_are_dropped_with_a_warning_each() {
        let text = r#"{
            "search": {"custom": 3},
            "custom_engines": [
                {"id": 1, "name": "Wiki", "search_url": "https://wiki.example/wiki/%s",
                 "suggest_url": null, "keyword": "w"},
                {"id": 2, "name": "Plain", "search_url": "http://plain.example/?q=%s",
                 "suggest_url": null, "keyword": null},
                {"id": 3, "name": "Script", "search_url": "https://s.example/?q=%s",
                 "suggest_url": "javascript:%s", "keyword": null},
                {"id": 1, "name": "Twin", "search_url": "https://t.example/?q=%s",
                 "suggest_url": null, "keyword": null},
                {"id": 4, "name": "Shadow", "search_url": "https://x.example/?q=%s",
                 "suggest_url": null, "keyword": "W"}
            ]
        }"#;
        let (clean, warnings) = parse(text).unwrap().sanitized();
        let ids: Vec<u32> = clean.custom_engines.iter().map(|e| e.id).collect();
        assert_eq!(ids, [1]);
        // Four rejected engines, and the default that pointed at one of them.
        assert_eq!(warnings.len(), 5, "{warnings:?}");
        assert!(warnings.iter().any(|w| w.contains("\"Plain\"")));
        assert_eq!(clean.search, EngineId::default());
    }

    #[test]
    fn custom_engines_are_capped() {
        let engines: Vec<CustomEngine> = (0..=search::MAX_CUSTOM_ENGINES as u32)
            .map(|id| CustomEngine {
                id,
                name: format!("E{id}"),
                search_url: "https://s.example/?q=%s".to_string(),
                suggest_url: None,
                keyword: None,
            })
            .collect();
        let (clean, warnings) = Settings {
            custom_engines: engines,
            ..Settings::default()
        }
        .sanitized();
        assert_eq!(clean.custom_engines.len(), search::MAX_CUSTOM_ENGINES);
        assert_eq!(warnings.len(), 1);
    }

    #[test]
    fn custom_engine_fields_are_checked_strictly() {
        // Unknown fields (an engine smuggling extra data) and wrong types fail the file.
        assert!(parse(r#"{"custom_engines":[{"id":1,"name":"a","search_url":"https://a.example/?q=%s","suggest_url":null,"keyword":null,"cookie":"x"}]}"#).is_err());
        assert!(parse(r#"{"custom_engines":[{"id":"1","name":"a","search_url":"https://a.example/?q=%s","suggest_url":null,"keyword":null}]}"#).is_err());
        assert!(parse(r#"{"remote_suggestions":"yes"}"#).is_err());
    }

    #[test]
    fn plugin_list_switches_keep_only_well_formed_entries() {
        let settings = parse(
            r#"{"plugin_lists":{
                "org.example.blocker":{"lists/ads":true,"rules/fix":false,"lists/":true,
                    "lists/Ads":true,"other/ads":true,"rules/a/b":false},
                "Org.Example":{"lists/ads":true},
                "org.example.empty":{"scripts/x":true}
            }}"#,
        )
        .unwrap();
        let (clean, warnings) = settings.sanitized();
        assert_eq!(
            clean.plugin_lists,
            [(
                "org.example.blocker".to_string(),
                [
                    ("lists/ads".to_string(), true),
                    ("rules/fix".to_string(), false)
                ]
                .into()
            )]
            .into()
        );
        assert_eq!(warnings.len(), 6, "{warnings:?}");
        assert!(parse(r#"{"plugin_lists":{"org.example.a":{"lists/ads":"yes"}}}"#).is_err());
    }

    #[test]
    fn paused_sites_keep_only_host_names() {
        let settings =
            parse(r#"{"plugin_paused":{"org.example.a":["Mail.Example.","https://x.example/"]}}"#)
                .unwrap();
        let (clean, warnings) = settings.sanitized();
        assert_eq!(
            clean.plugin_paused,
            [(
                "org.example.a".to_string(),
                vec!["mail.example".to_string()]
            )]
            .into()
        );
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(parse(r#"{"plugin_paused":{"org.example.a":"mail.example"}}"#).is_err());
    }

    #[test]
    fn plugin_shortcuts_keep_only_command_ids_with_chords_plugins_may_bind() {
        let settings = parse(
            r#"{"plugin_hotkeys":{
                "org.example.notes":{"save-note":"Ctrl+Alt+N","Bad":"Ctrl+Alt+B",
                    "typing":"Q","reserved":"Ctrl+Shift+L","nonsense":"Ctrl+Banana"},
                "Org.Example":{"save":"Ctrl+Alt+S"},
                "org.example.empty":{"x/y":"Ctrl+Alt+Y"}
            }}"#,
        )
        .unwrap();
        let (clean, warnings) = settings.sanitized();
        assert_eq!(
            clean.plugin_hotkeys,
            [(
                "org.example.notes".to_string(),
                [("save-note".to_string(), "Ctrl+Alt+N".to_string())].into()
            )]
            .into()
        );
        assert_eq!(warnings.len(), 6, "{warnings:?}");
        assert!(parse(r#"{"plugin_hotkeys":{"org.example.a":{"save":true}}}"#).is_err());
    }

    #[test]
    fn unusable_shortcuts_and_gestures_are_dropped_without_losing_the_rest() {
        let text = r#"{"light":true,
            "shortcuts":{"reload":["Ctrl+R","Q"],"launch_missiles":["Ctrl+M"]},
            "gestures":{"sidebar_empty_middle_click":"navigate","sidebar_empty_double_click":null}}"#;
        let (clean, warnings) = parse(text).unwrap().sanitized();
        assert!(clean.light);
        assert_eq!(warnings.len(), 3, "{warnings:?}");
        assert_eq!(
            clean.shortcuts,
            BTreeMap::from([("reload".to_string(), vec!["Ctrl+R".to_string()])])
        );
        assert_eq!(
            clean.gestures,
            BTreeMap::from([("sidebar_empty_double_click".to_string(), None)])
        );
        // Chords are text, never a command with arguments.
        assert!(parse(r#"{"shortcuts":{"reload":[{"cmd":"navigate"}]}}"#).is_err());
    }

    #[test]
    fn replacements_are_on_with_nothing_accepted_by_default() {
        let defaults = parse("{}").unwrap();
        assert!(defaults.replacements);
        assert!(defaults.replaced_pieces.is_empty());
    }

    #[test]
    fn unknown_replaced_pieces_are_dropped_without_losing_the_rest() {
        let text = r#"{"replacements":false,
            "replaced_pieces":{"org.example.tabs":["tab_list","clipboard","tab_list"],"org.example.x":["Omnibox"]}}"#;
        let (clean, warnings) = parse(text).unwrap().sanitized();
        assert!(!clean.replacements);
        assert_eq!(warnings.len(), 2, "{warnings:?}");
        assert_eq!(
            clean.replaced_pieces,
            BTreeMap::from([("org.example.tabs".to_string(), vec!["tab_list".to_string()])])
        );
        // Pieces are names, never anything else.
        assert!(
            parse(r#"{"replaced_pieces":{"org.example.tabs":[{"piece":"tab_list"}]}}"#).is_err()
        );
        assert!(parse(r#"{"replaced_pieces":["tab_list"]}"#).is_err());
        assert!(parse(r#"{"replacements":"off"}"#).is_err());
    }

    #[test]
    fn rejects_unknown_fields_and_wrong_types() {
        assert!(parse(r#"{"light":true,"history":["https://x.test"]}"#).is_err());
        assert!(parse(r#"{"light":"yes"}"#).is_err());
        assert!(parse(r#"{"reduced_motion":"yes"}"#).is_err());
        assert!(parse(r#"{"reduced_motion":1}"#).is_err());
        // Workspaces keep names, icons and colours only, never tabs.
        assert!(
            parse(r#"{"workspaces":[{"name":"a","icon":"home","color":"blue","urls":[]}]}"#)
                .is_err()
        );
        assert!(parse("not json").is_err());
    }

    #[test]
    fn privacy_choices_default_to_sharing_the_least() {
        let p = parse("{}").unwrap().privacy;
        assert_eq!(p, crate::security::privacy::Choices::default());
        let p = parse(r#"{"privacy":{"do_not_track":true}}"#)
            .unwrap()
            .privacy;
        assert!(p.do_not_track && p.gpc && p.block_third_party_cookies);
    }

    #[test]
    fn sync_choices_saved_before_open_tabs_could_sync_keep_tabs_off() {
        let sync =
            parse(r#"{"sync":{"bookmarks":true,"settings":false,"themes":true,"shortcuts":true}}"#)
                .unwrap()
                .sync;
        assert!(!sync.tabs);
        assert!(sync.bookmarks && !sync.settings);
    }

    #[test]
    fn an_unknown_webrtc_policy_is_dropped_with_a_warning() {
        let s = parse(r#"{"privacy":{"webrtc":"leak_everything","gpc":false}}"#).unwrap();
        assert_eq!(
            s.privacy.webrtc,
            crate::security::privacy::WebRtc::PublicInterfaceOnly
        );
        assert!(!s.privacy.gpc);
        let (_, warnings) = s.sanitized();
        assert!(
            warnings.iter().any(|w| w.contains("WebRTC")),
            "{warnings:?}"
        );
    }

    #[test]
    fn scam_protections_are_on_unless_turned_off_and_strictly_parsed() {
        let s = parse("{}").unwrap().scam;
        assert!(s.password_reuse);
        assert!(s.clipboard_commands);
        let s = parse(r#"{"scam":{"password_reuse":false}}"#).unwrap().scam;
        assert!(!s.password_reuse);
        assert!(s.clipboard_commands);
        let s = parse(r#"{"scam":{"clipboard_commands":false}}"#)
            .unwrap()
            .scam;
        assert!(s.password_reuse);
        assert!(!s.clipboard_commands);
        assert!(s.lookalikes);
        let s = parse(r#"{"scam":{"lookalikes":false}}"#).unwrap().scam;
        assert!(s.password_reuse && s.clipboard_commands && !s.lookalikes);
        assert!(s.dialog_floods);
        let s = parse(r#"{"scam":{"dialog_floods":false}}"#).unwrap().scam;
        assert!(s.password_reuse && s.clipboard_commands && s.lookalikes && !s.dialog_floods);
        assert!(s.disguised_downloads);
        let s = parse(r#"{"scam":{"disguised_downloads":false}}"#)
            .unwrap()
            .scam;
        assert!(s.dialog_floods && !s.disguised_downloads);
        assert!(parse(r#"{"scam":{"password_reuse":"no"}}"#).is_err());
        assert!(parse(r#"{"scam":{"password_reuse":true,"lookups":true}}"#).is_err());
    }

    #[test]
    fn unknown_or_mistyped_privacy_fields_are_refused() {
        assert!(parse(r#"{"privacy":{"gpc":true,"telemetry":true}}"#).is_err());
        assert!(parse(r#"{"privacy":{"gpc":"yes"}}"#).is_err());
        assert!(parse(r#"{"privacy":{"webrtc":7}}"#).is_err());
        assert!(parse(r#"{"privacy":"on"}"#).is_err());
    }

    #[test]
    fn chromium_options_outside_the_catalog_are_dropped_alone() {
        let s = parse(
            r#"{"light":true,"chromium":{"back-forward-cache":true,"no-sandbox":true,"x":false}}"#,
        )
        .unwrap();
        let (s, warnings) = s.sanitized();
        assert!(s.light);
        assert_eq!(
            s.chromium,
            [("back-forward-cache".to_string(), true)].into()
        );
        let chromium: Vec<_> = warnings.iter().filter(|w| w.contains("Chromium")).collect();
        assert_eq!(chromium.len(), 2, "{warnings:?}");
        // A value that is not on or off is not a choice.
        assert!(parse(r#"{"chromium":{"back-forward-cache":"on"}}"#).is_err());
    }

    #[test]
    fn ill_formed_link_policies_are_dropped_alone_and_said() {
        use crate::navigation::external::SchemePolicy;
        let s = parse(
            r#"{"light":true,"external_schemes":{"steam":"ask","zoommtg":"refuse","magnet":"open","C":"ask","http":"refuse"}}"#,
        )
        .unwrap();
        let (s, warnings) = s.sanitized();
        assert!(s.light);
        assert_eq!(
            s.external_schemes,
            [
                ("steam".to_string(), SchemePolicy::Ask),
                ("zoommtg".to_string(), SchemePolicy::Refuse)
            ]
            .into()
        );
        let said: Vec<_> = warnings.iter().filter(|w| w.contains("links to")).collect();
        assert_eq!(said.len(), 3, "{warnings:?}");
        assert!(
            said.iter().any(|w| w.contains("\"magnet\"")),
            "{warnings:?}"
        );
        // A policy that is not text is not a policy: the file is invalid, as for any
        // other typed field.
        assert!(parse(r#"{"external_schemes":{"steam":true}}"#).is_err());
    }

    #[test]
    fn missing_file_means_defaults_and_saved_settings_load_back() {
        let dir = std::env::temp_dir().join(format!("settings-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = path(&dir);
        let _ = std::fs::remove_file(&file);
        assert_eq!(load(&file), Ok(Settings::default()));
        let saved = Settings {
            light: true,
            reduced_motion: true,
            system_contrast: true,
            follow_system_contrast: false,
            compact: true,
            theme: "builtin.fjord".to_string(),
            theme_overrides: Overrides::default()
                .with_appearance(
                    looks::Accent::Pink,
                    looks::Density::Spacious,
                    looks::Corners::Square,
                    false,
                )
                .unwrap(),
            new_tab_position: NewTabPosition::Top,
            link_tabs: LinkTabs::AtEnd,
            file_chooser: FileChooser::System,
            address_colours: false,
            bookmarks: vec![Bookmark {
                url: "https://docs.test/".to_string(),
                title: "Docs".to_string(),
                favicon: Some("data:image/png;base64,iVBORw0KGgo=".to_string()),
                order: "i".to_string(),
                folder: Some("f0123456789abcdef".to_string()),
                colour: Some("green".to_string()),
                icon: Some("book".to_string()),
                tags: vec!["docs".to_string()],
                note: "Read first".to_string(),
                favourite: true,
                workspace: Some("Reading".to_string()),
                added: 1_700_000_000_000,
            }],
            bookmark_folders: vec![
                Folder {
                    id: "f0123456789abcdef".to_string(),
                    name: "Manuals".to_string(),
                    order: "i".to_string(),
                    colour: Some("blue".to_string()),
                    collapsed: true,
                    ..Folder::default()
                },
                Folder {
                    id: "f1123456789abcdef".to_string(),
                    name: "Rust".to_string(),
                    order: "r".to_string(),
                    rule: Some(bookmarks::Rule {
                        tag: Some("rust".to_string()),
                        site: Some("rust-lang.org".to_string()),
                    }),
                    ..Folder::default()
                },
            ],
            read_later: vec![ReadLater {
                id: "0123456789abcdef".to_string(),
                url: "https://news.test/story".to_string(),
                title: "Story".to_string(),
                added: 1_700_000_000_000,
                read: true,
                copy: Some(1234),
            }],
            workspaces: vec![SavedWorkspace {
                name: "Reading".to_string(),
                icon: crate::workspace::spaces::Icon::Book,
                color: crate::workspace::spaces::Color::Green,
                container: Some(2),
                landing: None,
            }],
            containers: vec![Container {
                id: 2,
                name: "Work".to_string(),
                color: crate::workspace::spaces::Color::Blue,
                keyring: None,
                protection: None,
                download_dir: Some("/home/u/work-downloads".to_string()),
            }],
            deleted_containers: vec![5],
            search: EngineId::Custom(CustomRef { custom: 9 }),
            custom_engines: vec![CustomEngine {
                id: 9,
                name: "Wiki".to_string(),
                search_url: "https://wiki.example/wiki/%s".to_string(),
                suggest_url: Some("https://wiki.example/suggest?q=%s".to_string()),
                keyword: Some("w".to_string()),
            }],
            remote_suggestions: true,
            ad_blocking: false,
            filter_lists: vec![FilterList::UblockFilters],
            scriptlets: true,
            download_dir: Some(PathBuf::from("/home/u/dl")),
            memory_budget_mb: Some(2048),
            follow_system: true,
            address_bar: AddressBar::Top,
            sidebar_side: SidebarSide::Right,
            auto_lock_minutes: 30,
            restore_session: RestoreMode::AfterCrash,
            program_links: ProgramLinks::Refuse,
            program_links_per_minute: 3,
            onboarded: false,
            dock_side: DockSide::Bottom,
            dock_width: 612,
            dock_height: 250,
            privacy: crate::security::privacy::Choices {
                gpc: false,
                do_not_track: true,
                block_third_party_cookies: false,
                webrtc: crate::security::privacy::WebRtc::ProxyOnly,
                components: crate::security::components::Components {
                    pki_metadata: true,
                    widevine: true,
                    ..Default::default()
                },
                spellcheck: true,
                strip_tracking: false,
                strip_campaign: false,
            },
            scam: crate::security::scam::Choices {
                password_reuse: false,
                clipboard_commands: false,
                lookalikes: false,
                dialog_floods: false,
                disguised_downloads: false,
            },
            sponsorblock: crate::media::sponsorblock::Choices {
                enabled: true,
                categories: crate::media::sponsorblock::Categories {
                    sponsor: crate::media::sponsorblock::Behaviour::Button,
                    filler: crate::media::sponsorblock::Behaviour::Off,
                    ..Default::default()
                },
                min_duration: 2,
            },
            sponsorblock_stats: crate::media::sponsorblock::Stats {
                skipped: 12,
                saved: 345.5,
            },
            update_check: false,
            blocked_permissions: vec!["camera".to_string()],
            chromium: [("back-forward-cache".to_string(), true)].into(),
            external_schemes: [(
                "steam".to_string(),
                crate::navigation::external::SchemePolicy::Ask,
            )]
            .into(),
            replacements: false,
            replaced_pieces: [("org.example.tabs".to_string(), vec!["tab_list".to_string()])]
                .into(),
            plugin_widgets: vec![
                serde_json::json!({"plugin": "org.example.a", "widget": "counter",
                "instance_key": "k1", "placement": "sidebar.top", "size": "small"}),
            ],
            plugin_lists: [(
                "org.example.blocker".to_string(),
                [("lists/ads".to_string(), true)].into(),
            )]
            .into(),
            plugin_paused: [(
                "org.example.blocker".to_string(),
                vec!["mail.example".to_string()],
            )]
            .into(),
            plugin_hotkeys: [(
                "org.example.notes".to_string(),
                [("save-note".to_string(), "Ctrl+Alt+N".to_string())].into(),
            )]
            .into(),
            landing: crate::landing::Landing {
                board: {
                    let mut ids = 0;
                    crate::landing::Board::preset(
                        crate::landing::Preset::Dashboard,
                        crate::landing::Background::Theme,
                        &mut || {
                            ids += 1;
                            ids
                        },
                    )
                },
                motion: crate::landing::Motion::Never,
                ..crate::landing::Landing::default()
            },
            rejected: Vec::new(),
            shortcuts: [("reload".to_string(), vec!["Ctrl+R".to_string()])].into(),
            gestures: [("sidebar_empty_middle_click".to_string(), None)].into(),
            caret_browsing: true,
            caret_browsing_ask: false,
            vim_mode: true,
            vim_keys: [("reload".to_string(), vec!["r".to_string()])].into(),
            sync: crate::syncing::records::Choices {
                bookmarks: true,
                settings: false,
                themes: true,
                shortcuts: false,
                tabs: true,
            },
        };
        save(&file, &saved).unwrap();
        assert_eq!(load(&file), Ok(saved));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn permissions_blocked_for_every_site_keep_only_known_names() {
        assert!(parse("{}").unwrap().blocked_permissions.is_empty());
        let (settings, warnings) =
            parse(r#"{"blocked_permissions":["microphone","teleport","popups","microphone"]}"#)
                .unwrap()
                .sanitized();
        assert_eq!(settings.blocked_permissions, ["microphone"]);
        assert_eq!(warnings.len(), 2, "{warnings:?}");
    }

    #[test]
    fn sponsorblock_is_off_by_default_and_old_files_still_load() {
        use crate::media::sponsorblock::{Behaviour, Choices};
        let defaults = parse("{}").unwrap();
        assert_eq!(defaults.sponsorblock, Choices::default());
        assert_eq!(defaults.sponsorblock_stats.skipped, 0);
        // A file naming only some categories keeps the defaults for the others.
        let partial =
            parse(r#"{"sponsorblock":{"enabled":true,"categories":{"filler":"skip"}}}"#).unwrap();
        let c = partial.sponsorblock.categories;
        assert!(partial.sponsorblock.enabled);
        assert_eq!((c.filler, c.sponsor), (Behaviour::Skip, Behaviour::Skip));
        // The first version's booleans load (and save in the current shape) instead of
        // making the whole file unreadable.
        let old = parse(
            r#"{"sponsorblock":{"enabled":true,"sponsor":false,"filler":true},"light":true}"#,
        )
        .unwrap();
        assert!(old.light);
        assert_eq!(old.sponsorblock.categories.sponsor, Behaviour::Bar);
        assert_eq!(old.sponsorblock.categories.filler, Behaviour::Skip);
        let json = serde_json::to_value(&old).unwrap();
        assert_eq!(json["sponsorblock"]["categories"]["filler"], "skip");
        assert!(json["sponsorblock"].get("filler").is_none());
        // One unknown behaviour is dropped alone, with a warning.
        let odd =
            parse(r#"{"sponsorblock":{"categories":{"intro":"sometimes"}},"light":true}"#).unwrap();
        assert!(odd.light);
        assert_eq!(odd.sponsorblock.categories.intro, Behaviour::Bar);
        assert_eq!(odd.rejected.len(), 1);
        // A key neither version knew is still an error, as for every other setting.
        assert!(parse(r#"{"sponsorblock":{"enabled":true,"mute":true}}"#).is_err());
        // An unusable minimum duration and totals are reset with a warning.
        let (bad, warnings) = parse(
            r#"{"sponsorblock":{"min_duration":-4},"sponsorblock_stats":{"skipped":3,"saved":-1}}"#,
        )
        .unwrap()
        .sanitized();
        assert_eq!(bad.sponsorblock.min_duration, 0);
        assert_eq!(
            (bad.sponsorblock_stats.skipped, bad.sponsorblock_stats.saved),
            (3, 0.0)
        );
        assert!(
            warnings.iter().any(|w| w.contains("minimum duration")),
            "{warnings:?}"
        );
    }

    #[test]
    fn the_old_component_updates_choice_loads_as_components_and_saves_without_it() {
        use crate::security::components::Components;
        assert_eq!(
            parse("{}").unwrap().privacy.components,
            Components::default()
        );
        let on =
            parse(r#"{"privacy":{"component_updates":true,"gpc":false},"light":true}"#).unwrap();
        assert!(on.light && !on.privacy.gpc);
        let c = on.privacy.components;
        assert!(c.crl_set && c.pki_metadata && c.hyphenation && c.widevine);
        let json = serde_json::to_value(&on).unwrap();
        assert!(json["privacy"].get("component_updates").is_none());
        let off = parse(r#"{"privacy":{"component_updates":false}}"#).unwrap();
        assert_eq!(off.privacy.components, Components::default());
        // A component neither version knew is an error, as for every other setting.
        assert!(parse(r#"{"privacy":{"components":{"safety_tips":true}}}"#).is_err());
    }

    #[test]
    fn layout_defaults_to_the_address_bar_in_a_left_sidebar() {
        let defaults = parse("{}").unwrap();
        assert_eq!(defaults.address_bar, AddressBar::Sidebar);
        assert_eq!(defaults.sidebar_side, SidebarSide::Left);
        assert_eq!(defaults.theme, "builtin.default");
        assert_eq!(defaults.theme_overrides, Overrides::default());
        let chosen = parse(r#"{"address_bar":"top","sidebar_side":"right"}"#).unwrap();
        assert_eq!(chosen.address_bar, AddressBar::Top);
        assert_eq!(chosen.sidebar_side, SidebarSide::Right);
        assert!(chosen.rejected.is_empty());
    }

    #[test]
    fn appearance_settings_from_before_themes_load_as_overrides_and_save_without_them() {
        let old = parse(r#"{"accent":"green","density":"compact","corners":"round","glass":false,"light":true}"#)
            .unwrap();
        assert!(old.light);
        assert_eq!(old.theme, "builtin.default");
        assert!(old.rejected.is_empty(), "{:?}", old.rejected);
        let variant = theme::Variant::Light;
        assert_eq!(
            old.theme_overrides
                .appearance(&theme::builtin::default_look(variant), variant),
            looks::Appearance {
                accent: Some(looks::Accent::Green),
                density: looks::Density::Compact,
                corners: Some(looks::Corners::Round),
                glass: false
            }
        );
        // Golden: green is #3f9b6f in both variants (appearance.css).
        let json = serde_json::to_value(&old).unwrap();
        assert_eq!(json["theme_overrides"]["light"]["accent"], "#3f9b6f");
        assert_eq!(json["theme_overrides"]["dark"]["radius-m"], 14.0);
        for field in ["accent", "density", "corners", "glass"] {
            assert!(json.get(field).is_none(), "{field} written back");
        }
        // Written back and read again, it is the same.
        assert_eq!(parse(&json.to_string()).unwrap(), old);
        // An unknown look is dropped with a warning; the rest of the file is kept.
        let (odd, warnings) = parse(r#"{"accent":"neon","light":true}"#)
            .unwrap()
            .sanitized();
        assert_eq!(
            (odd.theme_overrides, odd.light),
            (Overrides::default(), true)
        );
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        // So is an override that is not a value of its token.
        let (bad, warnings) =
            parse(r##"{"theme_overrides":{"dark":{"accent":"red","shadow":0.5}}}"##)
                .unwrap()
                .sanitized();
        assert_eq!(bad.theme_overrides.dark.iter().count(), 1);
        assert!(warnings[0].contains("accent"), "{warnings:?}");
        // Overrides of an unknown shape are an error, as any mistyped field.
        assert!(parse(r#"{"theme_overrides":{"dusk":{}}}"#).is_err());
        assert!(parse(r#"{"theme_overrides":"dark"}"#).is_err());
    }

    #[test]
    fn unknown_layout_values_are_dropped_with_a_warning_and_the_rest_is_kept() {
        let text = r#"{"light":true,"compact":true,"address_bar":"bottom","sidebar_side":"Right"}"#;
        let (clean, warnings) = parse(text).unwrap().sanitized();
        assert_eq!(clean.address_bar, AddressBar::Sidebar);
        // Values are matched exactly: "Right" is not "right".
        assert_eq!(clean.sidebar_side, SidebarSide::Left);
        assert!(clean.light && clean.compact, "other fields lost: {clean:?}");
        assert!(clean.rejected.is_empty());
        assert_eq!(warnings.len(), 2, "{warnings:?}");
        assert!(warnings[0].contains("\"bottom\""), "{warnings:?}");
        assert!(warnings[1].contains("\"Right\""), "{warnings:?}");
        // One bad choice leaves the other one alone.
        let (one, warnings) = parse(r#"{"address_bar":"top","sidebar_side":"middle"}"#)
            .unwrap()
            .sanitized();
        assert_eq!(one.address_bar, AddressBar::Top);
        assert_eq!(one.sidebar_side, SidebarSide::Left);
        assert_eq!(warnings.len(), 1);
    }

    #[test]
    fn pages_get_the_upload_menu_by_default_and_an_unknown_choice_keeps_it() {
        assert_eq!(parse("{}").unwrap().file_chooser, FileChooser::Menu);
        for (text, want) in [("menu", FileChooser::Menu), ("system", FileChooser::System)] {
            let parsed = parse(&format!(r#"{{"file_chooser":"{text}"}}"#)).unwrap();
            assert_eq!(parsed.file_chooser, want);
        }
        let (clean, warnings) = parse(r#"{"file_chooser":"System","compact":true}"#)
            .unwrap()
            .sanitized();
        assert_eq!(clean.file_chooser, FileChooser::Menu);
        assert!(clean.compact, "other fields lost");
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(warnings[0].contains("\"System\""), "{warnings:?}");
    }

    #[test]
    fn links_open_in_a_group_by_default_and_an_unknown_choice_keeps_the_default() {
        assert_eq!(parse("{}").unwrap().link_tabs, LinkTabs::InGroup);
        for (text, want) in [
            ("in_group", LinkTabs::InGroup),
            ("next_to_opener", LinkTabs::NextToOpener),
            ("at_end", LinkTabs::AtEnd),
        ] {
            let parsed = parse(&format!(r#"{{"link_tabs":"{text}"}}"#)).unwrap();
            assert_eq!(parsed.link_tabs, want);
        }
        let (clean, warnings) = parse(r#"{"link_tabs":"beside","compact":true}"#)
            .unwrap()
            .sanitized();
        assert_eq!(clean.link_tabs, LinkTabs::InGroup);
        assert!(clean.compact, "other fields lost");
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(warnings[0].contains("\"beside\""), "{warnings:?}");
    }

    #[test]
    fn dock_sizes_outside_the_limits_are_held_to_them_with_a_warning() {
        let defaults = parse("{}").unwrap();
        assert_eq!(defaults.dock_side, DockSide::Right);
        assert_eq!(defaults.dock_width, dock::DEFAULT_SHARE_RIGHT);
        assert_eq!(defaults.dock_height, dock::DEFAULT_SHARE_BOTTOM);
        let text = r#"{"dock_side":"bottom","dock_width":0,"dock_height":4000000000}"#;
        let (clean, warnings) = parse(text).unwrap().sanitized();
        assert_eq!(clean.dock_side, DockSide::Bottom);
        assert_eq!(clean.dock_width, dock::MIN_SHARE);
        assert_eq!(clean.dock_height, dock::MAX_SHARE);
        assert_eq!(warnings.len(), 2, "{warnings:?}");
        // Values inside the limits, the limits included, are kept as they are.
        let text = format!(
            r#"{{"dock_width":{},"dock_height":{}}}"#,
            dock::MIN_SHARE,
            dock::MAX_SHARE
        );
        let (kept, warnings) = parse(&text).unwrap().sanitized();
        assert_eq!(
            (kept.dock_width, kept.dock_height),
            (dock::MIN_SHARE, dock::MAX_SHARE)
        );
        assert!(warnings.is_empty(), "{warnings:?}");
    }

    #[test]
    fn tabs_are_restored_at_every_start_unless_the_file_says_otherwise() {
        assert_eq!(
            parse("{}").unwrap().restore_session,
            RestoreMode::EveryStart
        );
        for (text, mode) in [
            ("every_start", RestoreMode::EveryStart),
            ("after_crash", RestoreMode::AfterCrash),
            ("never", RestoreMode::Never),
        ] {
            let parsed = parse(&format!(r#"{{"restore_session":"{text}"}}"#)).unwrap();
            assert_eq!(parsed.restore_session, mode, "{text}");
        }
        // An unknown choice falls back to the default with a warning; the rest is kept.
        let (clean, warnings) = parse(r#"{"restore_session":"Never","light":true}"#)
            .unwrap()
            .sanitized();
        assert_eq!(clean.restore_session, RestoreMode::EveryStart);
        assert!(clean.light);
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(parse(r#"{"restore_session":0}"#).is_err());
    }

    #[test]
    fn links_from_other_programs_ask_first_unless_the_file_says_otherwise() {
        let fresh = parse("{}").unwrap();
        assert_eq!(fresh.program_links, ProgramLinks::Ask);
        assert_eq!(fresh.program_links_per_minute, 10);
        for (text, mode) in [
            ("ask", ProgramLinks::Ask),
            ("open", ProgramLinks::Open),
            ("refuse", ProgramLinks::Refuse),
        ] {
            let parsed = parse(&format!(r#"{{"program_links":"{text}"}}"#)).unwrap();
            assert_eq!(parsed.program_links, mode, "{text}");
        }
        // An unknown choice asks, with a warning; the rest is kept.
        let (clean, warnings) = parse(r#"{"program_links":"Open","light":true}"#)
            .unwrap()
            .sanitized();
        assert_eq!(clean.program_links, ProgramLinks::Ask);
        assert!(clean.light);
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        // A rate outside 1..=60 a minute is the default, with a warning.
        for (stored, kept) in [(1, 1), (60, 60), (0, 10), (61, 10), (4294967295, 10)] {
            let (clean, warnings) = parse(&format!(r#"{{"program_links_per_minute":{stored}}}"#))
                .unwrap()
                .sanitized();
            assert_eq!(clean.program_links_per_minute, kept, "{stored}");
            assert_eq!(warnings.len(), usize::from(stored != kept), "{stored}");
        }
        assert!(parse(r#"{"program_links_per_minute":-1}"#).is_err());
    }

    #[test]
    fn only_a_file_that_says_so_keeps_the_first_run_flow_pending() {
        // Files written before the flow existed lack the field: their profiles are not new.
        assert!(parse("{}").unwrap().onboarded);
        assert!(parse(r#"{"light":true}"#).unwrap().onboarded);
        assert!(parse(r#"{"onboarded":true}"#).unwrap().onboarded);
        // A first run that ended before the flow did saves it as pending.
        assert!(!parse(r#"{"onboarded":false}"#).unwrap().onboarded);
        // Unreadable settings fall back to the defaults, which never show the flow.
        assert!(Settings::default().onboarded);
        for text in [
            r#"{"onboarded":"no"}"#,
            r#"{"onboarded":0}"#,
            r#"{"onboarded":null}"#,
        ] {
            assert!(parse(text).is_err(), "accepted {text}");
        }
    }

    #[test]
    fn a_profile_is_new_only_without_settings_and_without_chromium_s_profile() {
        let dir = std::env::temp_dir().join(format!("settings-new-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        assert!(is_new_profile(&dir));
        // Used before the settings changed: CEF made its profile at the first start.
        std::fs::create_dir(dir.join("Default")).unwrap();
        assert!(!is_new_profile(&dir));
        std::fs::remove_dir(dir.join("Default")).unwrap();
        std::fs::write(path(&dir), "{}").unwrap();
        assert!(!is_new_profile(&dir));
        // Unreadable settings are still settings: the profile is not new.
        std::fs::write(path(&dir), "{").unwrap();
        assert!(!is_new_profile(&dir));
        std::fs::remove_dir_all(&dir).unwrap();
        // A root that does not exist yet has neither.
        assert!(is_new_profile(&dir));
    }

    #[test]
    fn unknown_dock_sides_are_dropped_and_malformed_sizes_are_errors() {
        let (clean, warnings) = parse(r#"{"dock_side":"left","light":true}"#)
            .unwrap()
            .sanitized();
        assert_eq!(clean.dock_side, DockSide::Right);
        assert!(clean.light);
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        for text in [
            r#"{"dock_width":-1}"#,
            r#"{"dock_width":0.5}"#,
            r#"{"dock_height":"400"}"#,
            r#"{"dock_height":null}"#,
            r#"{"dock_side":1}"#,
        ] {
            assert!(parse(text).is_err(), "accepted {text}");
        }
    }

    #[test]
    fn layout_values_of_the_wrong_type_are_errors() {
        for text in [
            r#"{"address_bar":1}"#,
            r#"{"address_bar":null}"#,
            r#"{"address_bar":{"top":true}}"#,
            r#"{"sidebar_side":["left"]}"#,
            r#"{"sidebar_side":true}"#,
        ] {
            assert!(parse(text).is_err(), "accepted {text}");
        }
    }

    #[test]
    fn dropped_layout_values_do_not_hide_other_errors() {
        assert!(parse(r#"{"address_bar":"bottom","light":"yes"}"#).is_err());
        assert!(parse(r#"{"address_bar":"bottom","history":[]}"#).is_err());
    }

    #[test]
    fn rejected_values_are_never_saved() {
        // A value no setting takes ("bottom" is the new tab row's default).
        let settings = parse(r#"{"address_bar":"floating"}"#).unwrap();
        let json = serde_json::to_string(&settings).unwrap();
        assert!(
            !json.contains("rejected") && !json.contains("floating"),
            "{json}"
        );
        assert!(json.contains(r#""address_bar":"sidebar""#), "{json}");
    }

    #[test]
    fn corrupt_file_is_an_error() {
        let dir = std::env::temp_dir().join(format!("settings-corrupt-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = path(&dir);
        std::fs::write(&file, "{").unwrap();
        assert!(load(&file).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn newest_is_the_last_queued_value() {
        assert_eq!(newest(1, std::iter::empty()), 1);
        assert_eq!(newest(1, [2, 3].into_iter()), 3);
    }

    #[test]
    fn writer_writes_in_order_and_ends_with_the_newest_value() {
        let written = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let log = written.clone();
        let (sender, thread) = spawn_latest("test-writer", move |n: u32| {
            // Slow writes, so later values queue up behind one in progress.
            std::thread::sleep(std::time::Duration::from_millis(2));
            log.lock().unwrap().push(n);
        })
        .unwrap();
        for n in 0..200 {
            sender.send(n).unwrap();
        }
        drop(sender);
        thread.join().unwrap();
        let written = written.lock().unwrap();
        assert_eq!(written.last(), Some(&199));
        assert!(written.windows(2).all(|w| w[0] < w[1]), "{written:?}");
        // Values that queued up behind a write were skipped.
        assert!(written.len() < 200, "{}", written.len());
    }

    #[test]
    fn writer_saves_the_last_settings_before_finishing() {
        let dir = std::env::temp_dir().join(format!("settings-writer-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = path(&dir);
        let writer = Writer::start(file.clone()).unwrap();
        for compact in [true, false, true] {
            writer
                .save(Settings {
                    compact,
                    ..Settings::default()
                })
                .unwrap();
        }
        writer.save(Settings::default()).unwrap();
        writer.finish();
        assert_eq!(load(&file), Ok(Settings::default()));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
