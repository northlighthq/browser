//! The install card: everything a package asks for, in the words the user reads before
//! choosing Install (`docs/plugins/packages.md`, section 5; `permissions.md`,
//! sections 2 and 5).
//!
//! The card is built from the verified manifest only, with fixed text per capability,
//! piece and grade: nothing a plugin wrote reaches it except its name, version,
//! description, publisher name, the hosts, sites and event kinds its manifest lists and
//! the ids of what it contributes, all of which the manifest parser checked. The same
//! card is what `devkit check` prints, so authors see the user's card.

use crate::capabilities::{Capability, Grade};
use crate::events::{EventKind, KindRules, Requirement};
use crate::pieces::{self, Piece};
use package::manifest::{Capability as Listed, DEFAULT_MEMORY_MIB, Manifest, Site, Sites};
use serde::Serialize;

/// What the install card shows for a package.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
pub struct InstallCard {
    pub kind: InstallCardKind,
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    /// As stated by the publisher; the card says so.
    pub publisher: String,
    /// The publisher key's short fingerprint (`EH7D-DX5B-...`).
    pub fingerprint: String,
    /// The key's full fingerprint, shown on request.
    pub fingerprint_full: String,
    /// Names of installed plugins the same key signs; empty: a new publisher key.
    pub also_signs: Vec<String>,
    /// Every capability the manifest lists, grouped by grade, lowest first.
    pub grades: Vec<CardGrade>,
    /// "<Name> can read ... and send it to ...", when a reading capability of grade High
    /// or above meets a network capability.
    pub sentences: Vec<String>,
    /// Ordinary pieces of the interface it draws instead of the browser, by label.
    pub pieces: Vec<String>,
    /// Trust pieces, each with its own sentence and a hold-to-confirm after Install.
    pub trust_pieces: Vec<CardTrustPiece>,
    /// The event kinds it subscribes to.
    pub events: Vec<CardEvent>,
    /// Its memory limit, when above the default.
    pub memory_mib: Option<u32>,
    /// What it adds to the browser, one kind each.
    pub adds: Vec<CardAdd>,
    /// What needs a hold-to-confirm sheet after Install, in order: required sensitive
    /// capabilities, then trust pieces.
    pub holds: Vec<HoldItem>,
}

/// A theme package changes how the browser looks and does nothing else.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "snake_case")]
pub enum InstallCardKind {
    Plugin,
    Theme,
}

/// The fixed sentence of a theme package's card.
pub const THEME_SENTENCE: &str = "Changes how the browser looks; cannot run code or read anything.";

/// The capabilities of one grade.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
pub struct CardGrade {
    /// `low`, `medium`, `high`, `critical` or `sensitive`.
    pub grade: &'static str,
    /// High and above are emphasised.
    pub emphasised: bool,
    pub lines: Vec<CardLine>,
}

/// One capability on the card.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
pub struct CardLine {
    /// The capability's name as the manifest lists it (`tabs.urls`, `net:api.example.org`).
    pub capability: String,
    /// What it allows, in plain words.
    pub text: String,
    /// Required (accepted with Install) or optional (asked for later).
    pub required: bool,
    /// Hosts, sites or other scope values, one by one.
    pub details: Vec<String>,
    /// Sensitive capabilities ask separately, with hold-to-confirm.
    pub asks_separately: bool,
}

/// A trust piece and its sentence.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
pub struct CardTrustPiece {
    pub piece: String,
    pub sentence: String,
}

/// One kind of thing a plugin adds to the browser, with each one it adds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
pub struct CardAdd {
    /// What they are, plural (`Commands`), or the one thing added (`Settings of its
    /// own`).
    pub what: String,
    /// Each one, in the manifest's order; empty when `what` is the one thing.
    pub items: Vec<String>,
    /// Whether the card shows every item however many there are: each menu entry says
    /// which page data it gets when chosen, which the card asks consent for. A long
    /// list of other items may be shown as a count the user opens.
    pub listed_in_full: bool,
}

impl CardAdd {
    /// The kind as one line of text: `Commands: Copy, Paste`.
    pub fn text(&self) -> String {
        if self.items.is_empty() {
            self.what.clone()
        } else {
            format!("{}: {}", self.what, self.items.join(", "))
        }
    }
}

/// An event kind the plugin subscribes to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
pub struct CardEvent {
    pub kind: String,
    /// The capability the event needs; `None` for events about its own contributions.
    pub needs: Option<String>,
    /// Off until the user switches it on (events of grade High and above).
    pub off_by_default: bool,
}

/// Something confirmed on its own hold-to-confirm sheet after Install.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum HoldItem {
    Capability { capability: String },
    Piece { piece: String },
}

impl HoldItem {
    /// The sheet's text: title, what it allows, what can go wrong, and the scope.
    /// `hosts` are where the plugin may send what it reads (`sending_hosts`).
    pub fn sheet(&self, plugin: &str, sites: Option<&Sites>, hosts: &[String]) -> HoldSheet {
        match self {
            HoldItem::Capability { capability } => {
                sheet_for_capability(plugin, capability, sites, hosts)
            }
            HoldItem::Piece { piece } => {
                let piece = Piece::from_name(piece);
                HoldSheet {
                    title: format!(
                        "Let {plugin} draw {}?",
                        piece.map_or("this part", piece_label)
                    ),
                    allows: piece.map_or_else(String::new, |p| trust_sentence(plugin, p)),
                    risk: "A plugin that draws this part of the browser decides how it looks. \
                           The facts in it (the page's address, the lock, the answers to \
                           questions) stay the browser's."
                        .to_string(),
                    scope: Vec::new(),
                    responsibility: RESPONSIBILITY.to_string(),
                }
            }
        }
    }
}

/// The text of a hold-to-confirm sheet (permissions.md, section 4.2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
pub struct HoldSheet {
    pub title: String,
    pub allows: String,
    pub risk: String,
    /// The sites or other scope values, one by one.
    pub scope: Vec<String>,
    pub responsibility: String,
}

/// The responsibility sentence of every sheet.
pub const RESPONSIBILITY: &str = "You are responsible for what you allow this plugin to do. \
     You can stop it at any time and remove this permission in Settings.";

fn sheet_for_capability(
    plugin: &str,
    capability: &str,
    sites: Option<&Sites>,
    hosts: &[String],
) -> HoldSheet {
    // `page.scripts` is held only when its scripts reach every site.
    let sites = match Capability::from_name(capability) {
        Some(Capability::PageScripts) => Some(&Sites::All),
        _ => sites,
    };
    let scope = match sites {
        Some(Sites::All) => vec![ALL_SITES.to_string()],
        Some(Sites::Listed(list)) => list.iter().map(site_text).collect(),
        None => Vec::new(),
    };
    let (title, allows, risk) = match Capability::from_name(capability) {
        Some(Capability::Automation) => (
            format!("Let {plugin} control your browser on these sites?"),
            "Read the pages, click, type, open and close tabs, take screenshots, and \
             download files on the sites below."
                .to_string(),
            "An agent can make purchases, send messages and change settings on these \
             sites as you."
                .to_string(),
        ),
        Some(Capability::PageScripts) => (
            format!("Let {plugin} run its scripts on every site?"),
            format!(
                "{plugin} will be able to read and change everything you see on every \
                 site, including what you type"
            ),
            "Its scripts can send what they read anywhere the pages themselves could.".to_string(),
        ),
        Some(Capability::PageScriptsMain) => (
            format!("Let {plugin} run scripts inside the pages' own code?"),
            format!(
                "{plugin}'s scripts marked for the page's own world will run as part of the \
                 pages its install card lists, and can do anything those pages can"
            ),
            "Those pages can see these scripts and change what they do, and the scripts \
             can act as the pages, including with what you type there."
                .to_string(),
        ),
        Some(Capability::TabsPrivate) => (
            format!("Let {plugin} see and change your private tabs?"),
            format!(
                "{plugin} will treat your private tabs as it treats your other tabs, with the \
                 other permissions you give it: it learns when they open, load and close, \
                 and its scripts, styles and rules work in their pages."
            ),
            "What it learns in private tabs can outlast them: it can keep it in its own \
             storage or send it to the hosts it may reach, after the private tabs are \
             closed."
                .to_string(),
        ),
        Some(Capability::ContainersProtected) => (
            format!("Let {plugin} ask to see your protected containers?"),
            format!(
                "{plugin} sees no protected container until you turn it on for one, in the \
                 container's settings or in {plugin}'s. In a container you turn on, it \
                 treats the tabs as it treats your other tabs, with the other permissions \
                 you give it: it learns when they open, load and close, its scripts, styles \
                 and rules work in their pages, and it sees their downloads if it may see \
                 downloads."
            ),
            "What it learns in a protected container can outlast the container's lock: it \
             can keep it in its own storage or send it to the hosts it may reach, after the \
             container is locked."
                .to_string(),
        ),
        Some(Capability::OmniboxSuggest) => (
            format!("Let {plugin} see everything you type in the address bar?"),
            {
                // ADR 0075: "Calculator sees everything you type in the address bar",
                // and with a network capability "...and can send it to <hosts>".
                let hosts: Vec<&str> = hosts.iter().map(String::as_str).collect();
                let sends = if hosts.is_empty() {
                    String::new()
                } else {
                    format!(" and can send it to {}", join(&hosts))
                };
                format!(
                    "{plugin} sees everything you type in the address bar{sends}. It sees \
                     it as you type it: your searches, the addresses you type and anything \
                     you paste there."
                )
            },
            "It can keep what you type in its own storage or send it to the hosts it may \
             reach, including a password or a private note pasted there by mistake."
                .to_string(),
        ),
        Some(Capability::CredentialsFill) => (
            format!("Let {plugin} sign you in with your saved passwords?"),
            "Ask the browser to sign you in with your saved passwords. It never sees the \
             passwords."
                .to_string(),
            "It can sign you in to sites where you saved a password, as you.".to_string(),
        ),
        _ => (
            format!("Let {plugin} use {capability}?"),
            Capability::from_name(capability).map_or_else(String::new, |c| text(c).to_string()),
            "This permission gives the plugin power over your browsing.".to_string(),
        ),
    };
    HoldSheet {
        title,
        allows,
        risk,
        scope,
        responsibility: RESPONSIBILITY.to_string(),
    }
}

/// What the browser knows about the package's key, for the card.
#[derive(Debug, Clone, Default)]
pub struct KeyFacts {
    pub fingerprint: String,
    pub fingerprint_full: String,
    /// Names of installed plugins signed by the same key.
    pub also_signs: Vec<String>,
}

/// What `capability` allows, in plain words, as the card and the settings show it.
pub fn text(capability: Capability) -> &'static str {
    match capability {
        Capability::BrowserEvents => {
            "Know when the window gains focus, the theme changes or the settings open"
        }
        Capability::Notify => "Show notices in the status area",
        Capability::ClipboardWrite => "Copy text to the clipboard when you use its controls",
        Capability::ThemeApply => "Switch to its own themes",
        Capability::TabsRead => "See your tabs' order and state, without addresses or titles",
        Capability::TabsWrite => "Open, close, move, pin and mute tabs",
        Capability::WorkspacesRead => "See the names of your workspaces and groups",
        Capability::WorkspacesWrite => "Create, rename and restyle workspaces and groups",
        Capability::NetUser => "Connect to hosts you enter in its settings",
        Capability::OmniboxKeyword => {
            "Read what you type in the address bar after its keyword or prefix"
        }
        Capability::OmniboxSuggest => {
            "See everything you type in the address bar, as you type it: searches, addresses \
             and anything pasted there"
        }
        Capability::ShieldLists => {
            "Offer filter lists that block requests and hide parts of pages on every site, \
             each off until you turn it on; reads nothing"
        }
        Capability::PageRules => {
            "Block, upgrade or redirect requests and change some request headers by fixed \
             rules on the sites listed; never sees your traffic"
        }
        Capability::PageStyles => {
            "Change how the pages listed look and hide parts of them; reads nothing and runs \
             no code"
        }
        Capability::TabsOrigins => "See which sites your tabs show",
        Capability::TabsUrls => "See the full addresses and titles of your tabs",
        Capability::HistoryRead => "See the pages you visited in this session",
        Capability::DownloadsRead => "See your downloads: names, sizes and where they came from",
        Capability::ShieldRead => "See what was blocked on your pages",
        Capability::UiHtml => "Draw parts of the browser it replaces with its own web page",
        Capability::PageRedirect => {
            "Redirect requests from the sites listed to its own server, which then learns \
             that you visited them"
        }
        Capability::PageRead => "Read the page you use it on, once each time you use it",
        Capability::PageScripts => {
            "Run its scripts on the pages listed; they can read and change what you see \
             there, including what you type"
        }
        Capability::PageScriptsMain => {
            "Run some of its scripts inside the pages' own code on the pages listed, where \
             the pages can see and change them"
        }
        Capability::ClipboardRead => "Read the clipboard when you click its controls",
        Capability::TabsPrivate => {
            "See and change your private tabs as it does your other tabs, with its other \
             permissions"
        }
        Capability::ContainersProtected => {
            "See and change the tabs of the protected containers you turn on for it, as it \
             does your other tabs, with its other permissions"
        }
        Capability::Automation => "Control your browser as an agent on the sites it lists",
        Capability::CredentialsFill => "Sign you in with your saved passwords, without seeing them",
    }
}

/// What a reading capability lets the plugin read, for the read-plus-network sentence;
/// `None` for capabilities that read no browsing data.
pub fn reads(capability: Capability) -> Option<&'static str> {
    match capability {
        Capability::TabsOrigins => Some("which sites your tabs show"),
        Capability::TabsUrls => Some("the addresses of your tabs"),
        Capability::HistoryRead => Some("the pages you visited"),
        Capability::DownloadsRead => Some("your downloads"),
        Capability::ShieldRead => Some("what was blocked on your pages"),
        Capability::PageRead => Some("the pages you use it on"),
        Capability::PageScripts | Capability::PageScriptsMain => {
            Some("what you see on the pages its scripts run on")
        }
        Capability::ClipboardRead => Some("your clipboard"),
        Capability::OmniboxSuggest => Some("everything you type in the address bar"),
        Capability::TabsPrivate => Some("your private tabs"),
        Capability::ContainersProtected => Some("the protected containers you turn on for it"),
        Capability::Automation => Some("the pages it acts on"),
        Capability::BrowserEvents
        | Capability::Notify
        | Capability::ClipboardWrite
        | Capability::ThemeApply
        | Capability::TabsRead
        | Capability::TabsWrite
        | Capability::WorkspacesRead
        | Capability::WorkspacesWrite
        | Capability::NetUser
        | Capability::OmniboxKeyword
        | Capability::ShieldLists
        | Capability::PageRules
        | Capability::PageStyles
        | Capability::PageRedirect
        | Capability::UiHtml
        | Capability::CredentialsFill => None,
    }
}

/// What a context field a menu entry receives is, in plain words.
pub fn field_text(field: &str) -> &'static str {
    match field {
        "link.url" => "the link's address",
        "selection.text" => "the selected text",
        "page.url" => "the page's address",
        "tab.id" => "which tab it is",
        "image.url" => "the image's address",
        // The manifest parser accepts only the fields above.
        _ => "data from the page",
    }
}

/// A menu entry on the card: its title, and what it gets when chosen.
fn menu_entry_text(entry: &package::manifest::MenuContribution) -> String {
    if entry.receives.is_empty() {
        return entry.title.clone();
    }
    let fields: Vec<&str> = entry.receives.iter().map(|f| field_text(f)).collect();
    format!(
        "{} (gets {} when you choose it)",
        entry.title,
        join(&fields)
    )
}

/// A grade as the card and the settings name it.
pub fn grade_name(grade: Grade) -> &'static str {
    match grade {
        Grade::Low => "low",
        Grade::Medium => "medium",
        Grade::High => "high",
        Grade::Critical => "critical",
        Grade::Sensitive => "sensitive",
    }
}

/// A piece's label on the card.
pub fn piece_label(piece: Piece) -> &'static str {
    match piece {
        Piece::TabList => "the tab list",
        Piece::Groups => "tab groups",
        Piece::Workspaces => "the workspace switcher",
        Piece::SidebarPanels => "panels in the sidebar",
        Piece::Footer => "the sidebar's footer",
        Piece::NewTabPage => "the new tab page",
        Piece::Downloads => "the downloads sheet",
        Piece::Menus => "context menus",
        Piece::FindBar => "the find bar",
        Piece::SettingsSections => "its own settings sections",
        Piece::WindowControls => "the window's controls",
        Piece::ErrorPages => "error pages",
        Piece::Omnibox => "the address bar",
        Piece::SiteCards => "the lock and site cards",
        Piece::Prompts => "permission requests and page dialogs",
        Piece::Passwords => "saved passwords' cards and prompts",
        Piece::HoldToConfirm => "the hold-to-confirm sheet",
        Piece::AgentIndicator => "the indicator shown while an agent acts",
    }
}

/// The sentence of a trust piece: what drawing it means for what the user can rely on.
pub fn trust_sentence(plugin: &str, piece: Piece) -> String {
    let what = match piece {
        Piece::Omnibox => "The page's real address is still drawn by the browser inside it.",
        Piece::SiteCards => "Whether a connection is secure is still drawn by the browser.",
        Piece::Prompts => "Your answers count only from the browser's own Allow and Deny.",
        Piece::Passwords => "It never sees your passwords; filling is the browser's.",
        Piece::HoldToConfirm => "The hold control itself stays the browser's.",
        Piece::AgentIndicator => "The browser still shows that an agent acts, and Stop works.",
        _ => "",
    };
    format!("{plugin} draws {}. {what}", piece_label(piece))
        .trim_end()
        .to_string()
}

/// The pages content scripts apply to, for a card line: "all sites" when a pattern
/// reaches every site, otherwise each pattern once, as written.
/// How the card names a scope that reaches every site.
const ALL_SITES: &str = "all sites";

fn patterns_text<'a>(
    scripts: impl Iterator<Item = &'a package::manifest::ContentScript>,
) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for pattern in scripts.flat_map(|c| &c.matches) {
        if pattern.is_all_sites() {
            return vec![ALL_SITES.to_string()];
        }
        if !out.iter().any(|p| p == pattern.as_str()) {
            out.push(pattern.as_str().to_string());
        }
    }
    out
}

fn site_text(site: &Site) -> String {
    match site {
        Site::Host(host) => host.clone(),
        Site::Under(host) => format!("*.{host}"),
    }
}

/// Joins `items` as a list in a sentence: "a", "a and b", "a, b and c".
fn join(items: &[&str]) -> String {
    match items {
        [] => String::new(),
        [one] => (*one).to_string(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// Whether granting `capability` to the plugin of `manifest` is asked on a
/// hold-to-confirm sheet, on the install card and when it is granted later: every
/// sensitive capability; `page.scripts.main`, `tabs.private`, `containers.protected`
/// and `omnibox.suggest` (ADR 0075) always; and `page.scripts` when its scripts reach
/// every site (ADR 0035, "Sites").
pub fn asks_with_hold(capability: Capability, manifest: &Manifest) -> bool {
    match capability {
        Capability::PageScriptsMain
        | Capability::TabsPrivate
        | Capability::ContainersProtected
        | Capability::OmniboxSuggest => true,
        Capability::PageScripts => patterns_text(
            manifest
                .contributes
                .content_scripts
                .iter()
                .filter(|c| !c.js.is_empty()),
        )
        .iter()
        .any(|p| p == ALL_SITES),
        _ => capability.grade() == Grade::Sensitive,
    }
}

/// Where the plugin of `manifest` may send what it reads: each `net:<host>` it lists,
/// required or optional, and "hosts you enter in its settings" for `net:user`, in the
/// manifest's order. Used by the read-plus-network sentence and the sheets.
pub fn sending_hosts(manifest: &Manifest) -> Vec<String> {
    manifest
        .required
        .iter()
        .chain(&manifest.optional)
        .filter_map(|listed| match listed {
            Listed::Net(host) => Some(host.clone()),
            Listed::Named(name) if name == Capability::NetUser.name() => {
                Some("hosts you enter in its settings".to_string())
            }
            Listed::Named(_) => None,
        })
        .collect()
}

/// Builds the install card of `manifest`, with the facts about its key.
pub fn card(manifest: &Manifest, key: &KeyFacts) -> InstallCard {
    let theme_only = manifest.is_theme_only();
    let listed = manifest
        .required
        .iter()
        .map(|c| (c, true))
        .chain(manifest.optional.iter().map(|c| (c, false)));
    let mut by_grade: Vec<(Grade, Vec<CardLine>)> = Vec::new();
    let mut readers: Vec<&'static str> = Vec::new();
    let hosts = sending_hosts(manifest);
    let mut holds = Vec::new();
    let script_patterns = patterns_text(
        manifest
            .contributes
            .content_scripts
            .iter()
            .filter(|c| !c.js.is_empty()),
    );
    let lists_scripts = manifest
        .required
        .iter()
        .chain(&manifest.optional)
        .any(|c| matches!(c, Listed::Named(n) if n == Capability::PageScripts.name()));
    for (listed, required) in listed {
        let (grade, line) = match listed {
            Listed::Net(host) => (
                Grade::Medium,
                CardLine {
                    capability: listed.to_string(),
                    text: format!("Connect to {host}"),
                    required,
                    details: vec![host.clone()],
                    asks_separately: false,
                },
            ),
            Listed::Named(name) => {
                // The manifest parser accepted only names of the catalog.
                let Some(capability) = Capability::from_name(name) else {
                    continue;
                };
                // `page.scripts` has a sentence of its own, below.
                if capability.grade() >= Grade::High
                    && !matches!(
                        capability,
                        Capability::PageScripts | Capability::PageScriptsMain
                    )
                    && let Some(what) = reads(capability)
                {
                    readers.push(what);
                }
                let sensitive = asks_with_hold(capability, manifest);
                if sensitive && required {
                    holds.push(HoldItem::Capability {
                        capability: name.clone(),
                    });
                }
                let scope = match capability {
                    Capability::Automation => manifest.automation_sites.as_ref(),
                    Capability::PageRules => manifest.rules_sites.as_ref(),
                    Capability::PageRedirect => manifest.redirect_sites.as_ref(),
                    _ => None,
                };
                let details = match (capability, scope) {
                    (_, Some(Sites::All)) => vec!["all sites".to_string()],
                    (_, Some(Sites::Listed(sites))) => sites.iter().map(site_text).collect(),
                    (Capability::ShieldLists, None) => manifest
                        .contributes
                        .filter_lists
                        .iter()
                        .map(|list| list.title.clone())
                        .collect(),
                    (Capability::PageStyles, None) => patterns_text(
                        manifest
                            .contributes
                            .content_scripts
                            .iter()
                            .filter(|c| !c.css.is_empty()),
                    ),
                    (Capability::PageScripts, None) => script_patterns.clone(),
                    (Capability::OmniboxKeyword, None) => manifest
                        .contributes
                        .omnibox
                        .iter()
                        .flat_map(|o| {
                            o.keyword
                                .clone()
                                .into_iter()
                                .chain(o.prefix.map(String::from))
                        })
                        .collect(),
                    (Capability::PageScriptsMain, None) => patterns_text(
                        manifest
                            .contributes
                            .content_scripts
                            .iter()
                            .filter(|c| c.world == package::manifest::World::Main),
                    ),
                    _ => Vec::new(),
                };
                (
                    capability.grade(),
                    CardLine {
                        capability: name.clone(),
                        text: text(capability).to_string(),
                        required,
                        details,
                        asks_separately: sensitive,
                    },
                )
            }
        };
        match by_grade.iter_mut().find(|(g, _)| *g == grade) {
            Some((_, lines)) => lines.push(line),
            None => by_grade.push((grade, vec![line])),
        }
    }
    by_grade.sort_by_key(|(grade, _)| *grade);
    let grades = by_grade
        .into_iter()
        .map(|(grade, lines)| CardGrade {
            grade: grade_name(grade),
            emphasised: grade >= Grade::High,
            lines,
        })
        .collect();

    let mut sentences = Vec::new();
    if lists_scripts {
        // Always shown: a content script can send what it reads anywhere the page could,
        // whatever hosts the plugin lists (ADR 0035, "The honest limit").
        let sites: Vec<&str> = script_patterns.iter().map(String::as_str).collect();
        sentences.push(format!(
            "{} can read and change what you see on {} and can send it anywhere.",
            manifest.name,
            join(&sites)
        ));
    }
    if !readers.is_empty() && !hosts.is_empty() {
        let hosts: Vec<&str> = hosts.iter().map(String::as_str).collect();
        sentences.push(format!(
            "{} can read {} and send {} to {}.",
            manifest.name,
            join(&readers),
            if readers.len() == 1 { "it" } else { "them" },
            join(&hosts)
        ));
    }

    let mut ordinary = Vec::new();
    let mut trust_pieces = Vec::new();
    for name in &manifest.replaces {
        let Some(piece) = Piece::from_name(name) else {
            continue;
        };
        match piece.grade() {
            pieces::Grade::Ordinary => ordinary.push(piece_label(piece).to_string()),
            pieces::Grade::Trust => {
                trust_pieces.push(CardTrustPiece {
                    piece: name.clone(),
                    sentence: trust_sentence(&manifest.name, piece),
                });
                holds.push(HoldItem::Piece {
                    piece: name.clone(),
                });
            }
        }
    }

    let events = manifest
        .events
        .iter()
        .map(|event| {
            let kind = EventKind::ALL.iter().find(|k| k.name() == event.kind);
            let needs = kind.and_then(|k| match k.requirement() {
                Requirement::Capability(c) => Some(c.name().to_string()),
                Requirement::Own | Requirement::Internal => None,
            });
            CardEvent {
                kind: event.kind.clone(),
                needs,
                off_by_default: kind.is_some_and(|k| !k.on_by_default()),
            }
        })
        .collect();

    let c = &manifest.contributes;
    let mut adds = Vec::new();
    let mut add = |what: &str, items: Vec<&str>, listed_in_full: bool| {
        if !items.is_empty() {
            adds.push(CardAdd {
                what: what.to_string(),
                items: items.into_iter().map(str::to_string).collect(),
                listed_in_full,
            });
        }
    };
    add(
        "Widgets",
        c.widgets.iter().map(|w| w.id.as_str()).collect(),
        false,
    );
    add(
        "Commands",
        c.commands.iter().map(|x| x.title.as_str()).collect(),
        false,
    );
    // Each menu entry with the page data it gets when chosen, which is consented to
    // here: nothing else of a menu's subject ever reaches the plugin.
    let entries: Vec<String> = c.menus.iter().map(menu_entry_text).collect();
    add(
        "Menu entries",
        entries.iter().map(String::as_str).collect(),
        true,
    );
    add(
        "Suggested shortcuts",
        c.hotkeys.iter().map(|h| h.suggested.as_str()).collect(),
        false,
    );
    add(
        "Data sources",
        c.data_sources.iter().map(|d| d.id.as_str()).collect(),
        false,
    );
    add(
        "Themes",
        c.themes.iter().map(|t| t.id.as_str()).collect(),
        false,
    );
    if c.settings.is_some() {
        adds.push(CardAdd {
            what: "Settings of its own".to_string(),
            items: Vec::new(),
            listed_in_full: true,
        });
    }

    let memory_mib = manifest
        .logic
        .as_ref()
        .map(|logic| logic.memory_mib)
        .filter(|mib| *mib > DEFAULT_MEMORY_MIB);

    InstallCard {
        kind: if theme_only {
            InstallCardKind::Theme
        } else {
            InstallCardKind::Plugin
        },
        id: manifest.id.clone(),
        name: manifest.name.clone(),
        version: manifest.version.to_string(),
        description: manifest.description.clone(),
        publisher: manifest.publisher.name.clone(),
        fingerprint: key.fingerprint.clone(),
        fingerprint_full: key.fingerprint_full.clone(),
        also_signs: key.also_signs.clone(),
        grades,
        sentences,
        pieces: ordinary,
        trust_pieces,
        events,
        memory_mib,
        adds,
        holds,
    }
}

/// The card as plain text, as `devkit check` prints it.
pub fn plain_text(card: &InstallCard) -> String {
    let mut out = String::new();
    let mut line = |text: String| {
        out.push_str(&text);
        out.push('\n');
    };
    line(format!("{} {} ({})", card.name, card.version, card.id));
    line(card.description.clone());
    line(format!(
        "Publisher (as stated by the publisher): {}, key {}",
        card.publisher, card.fingerprint
    ));
    if card.kind == InstallCardKind::Theme {
        line(THEME_SENTENCE.to_string());
    }
    for group in &card.grades {
        let emphasis = if group.emphasised {
            " (emphasised)"
        } else {
            ""
        };
        line(format!("{} grade{emphasis}:", group.grade));
        for l in &group.lines {
            let mut text = format!("  {}: {}", l.capability, l.text);
            if !l.required {
                text.push_str(" [optional, asked later]");
            }
            if l.asks_separately {
                text.push_str(" [asks separately, hold to confirm]");
            }
            line(text);
            for detail in &l.details {
                line(format!("    {detail}"));
            }
        }
    }
    for sentence in &card.sentences {
        line(sentence.clone());
    }
    if !card.pieces.is_empty() {
        line(format!(
            "Draws instead of the browser: {}",
            card.pieces.join(", ")
        ));
    }
    for piece in &card.trust_pieces {
        line(format!("{} [hold to confirm]", piece.sentence));
    }
    for event in &card.events {
        let off = if event.off_by_default {
            " [off until switched on]"
        } else {
            ""
        };
        line(format!("Event {}{off}", event.kind));
    }
    if let Some(mib) = card.memory_mib {
        line(format!("Memory limit: {mib} MiB"));
    }
    for add in &card.adds {
        line(add.text());
    }
    out
}

#[cfg(test)]
mod tests;
