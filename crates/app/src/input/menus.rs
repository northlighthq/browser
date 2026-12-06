//! Context menus as data: every menu, in the sidebar or over a page, is assembled from
//! one table of entries, each bound to a built-in action and shown when its `when`
//! predicate holds for the facts of what was right-clicked.
//!
//! The design constraint is that opening a menu never waits for anything: the entries
//! are in memory, the predicates are parsed once and evaluated over facts the browser
//! already has, and the result is a plain [`MenuItem`] tree that either the UI page
//! draws or CEF shows as a native menu. Plugin entries (see `docs/plugins.md`, section
//! 13) are meant to use the same [`Context`] names and predicate language, so the
//! parser treats its input as hostile: bounded length, depth and size, and only known
//! fact names.
//!
//! Item ids are positions in the assembled menu, valid for that menu only; the browser
//! maps a chosen id back to its action and parameter (see [`Built::actions`]).

use crate::input::keymap::Keymap;
use crate::input::menu_actions::{self, Chord, MenuAction as Action};
use crate::workspace::session::ContainerId;
use crate::workspace::spaces::{self, Color, GroupId, Icon, WorkspaceId};
use crate::workspace::tabs::TabId;
use ipc::delivery::CommandContext;
use ipc::text::Text;
use serde::{Deserialize, Serialize};
use std::sync::OnceLock;

/// Where a menu entry can appear: the contribution points of the menu system. The
/// names are part of the plugin manifest format.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Context {
    /// A web page with nothing more specific under the pointer.
    Page,
    Link,
    Image,
    /// Video or audio.
    Media,
    Selection,
    Editable,
    /// Developer entries, added to page menus on throwaway profiles only.
    Developer,
    /// The divider between split pages.
    Divider,
    Tab,
    Group,
    Workspace,
    /// The workspace switcher's own controls.
    Switcher,
    NewTabRow,
    /// Sidebar space that is not one of the elements below.
    Sidebar,
    /// The profile button in the sidebar's footer, opened with a click.
    Profile,
    /// The container button of the new tab row, opened with a click.
    ContainerPicker,
    AddressBar,
    /// Any other text field of the browser's interface.
    Field,
    Settings,
    Setting,
    Download,
    Downloads,
}

impl Context {
    /// Every context, in declaration order.
    #[cfg_attr(not(test), allow(dead_code))]
    pub const ALL: [Context; 22] = [
        Context::Page,
        Context::Link,
        Context::Image,
        Context::Media,
        Context::Selection,
        Context::Editable,
        Context::Developer,
        Context::Divider,
        Context::Tab,
        Context::Group,
        Context::Workspace,
        Context::Switcher,
        Context::NewTabRow,
        Context::Sidebar,
        Context::Profile,
        Context::ContainerPicker,
        Context::AddressBar,
        Context::Field,
        Context::Settings,
        Context::Setting,
        Context::Download,
        Context::Downloads,
    ];

    /// The name plugin manifests use.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn name(self) -> &'static str {
        match self {
            Context::Page => "page",
            Context::Link => "link",
            Context::Image => "image",
            Context::Media => "media",
            Context::Selection => "selection",
            Context::Editable => "editable",
            Context::Developer => "developer",
            Context::Divider => "divider",
            Context::Tab => "tab",
            Context::Group => "group",
            Context::Workspace => "workspace",
            Context::Switcher => "switcher",
            Context::NewTabRow => "new_tab_row",
            Context::Sidebar => "sidebar_empty",
            Context::Profile => "profile",
            Context::ContainerPicker => "container_picker",
            Context::AddressBar => "address_bar",
            Context::Field => "field",
            Context::Settings => "settings",
            Context::Setting => "setting",
            Context::Download => "download",
            Context::Downloads => "downloads",
        }
    }
}

/// Fact names a predicate may use. A predicate naming anything else is refused when
/// it is parsed, so a typo cannot silently hide an entry forever. Facts a menu does
/// not set read as false (or as empty text).
pub const FACT_KEYS: &[&str] = &[
    // Pages, from CEF's context menu parameters.
    "link",
    "link.web",
    "image",
    "image.web",
    "image.has_address",
    "image.copyable",
    "media",
    "media.web",
    "media.has_address",
    // "video" or "audio", for labels.
    "media.noun",
    "selection",
    // The selection, shortened for labels; never logged.
    "selection.text",
    "editable",
    "misspelled",
    "can_undo",
    "can_redo",
    "can_cut",
    "can_copy",
    "can_paste",
    "can_delete",
    "can_select_all",
    "can_go_back",
    "can_go_forward",
    "loading",
    "page.has_address",
    // The page has a source Chromium shows (`omnibox::view_source`).
    "page.has_source",
    // The page is the active tab's (in a split view, the other page is not).
    "page.active",
    // The search engine's name, for labels.
    "search.engine",
    // Tabs, groups and workspaces, from the browser's state.
    "tab.active",
    "tab.pinned",
    "tab.muted",
    "tab.keep_active",
    "tab.audible",
    "tab.grouped",
    "tab.web",
    "tabs.others",
    // The window holds tabs besides the ones the menu acts on (moving them all to a
    // new window would only replace this one).
    "window.more_tabs",
    // The menu was opened on a tab of a selection of several tabs and acts on them
    // all: how many (for labels), exactly two of them, and whether some can make a new
    // group (`spaces::new_group_members`).
    "tabs.selection",
    "tabs.count",
    "tabs.pair",
    "tabs.groupable",
    "workspaces.others",
    "closed_tabs",
    "group.collapsed",
    "workspace.active",
    "workspace.last",
    // Sessions (see `session`): the tab or group is private; containers are defined.
    "tab.private",
    "group.private",
    "containers",
    // A loaded plugin offers widgets to place.
    "widgets",
    // Interface state.
    "compact",
    "theme.light",
    "theme.system",
    // Text fields of the interface, as the UI page reports them.
    "field.selection",
    "field.empty",
    // Settings items, as the UI page reports them.
    "setting.kind",
    "setting.label",
    "setting.on",
    "setting.resettable",
    // Downloads.
    "download.running",
];

/// A fact's value.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Bool(bool),
    Text(String),
}

impl From<bool> for Value {
    fn from(b: bool) -> Self {
        Value::Bool(b)
    }
}

impl From<&str> for Value {
    fn from(s: &str) -> Self {
        Value::Text(s.to_string())
    }
}

impl From<String> for Value {
    fn from(s: String) -> Self {
        Value::Text(s)
    }
}

/// What is known about the thing a menu is opened for.
#[derive(Debug, Clone, Default)]
pub struct Facts(Vec<(&'static str, Value)>);

impl Facts {
    /// Sets `key` (one of [`FACT_KEYS`]); a later value replaces an earlier one.
    pub fn set(&mut self, key: &'static str, value: impl Into<Value>) -> &mut Self {
        debug_assert!(FACT_KEYS.contains(&key), "unknown fact {key}");
        let value = value.into();
        match self.0.iter_mut().find(|(k, _)| *k == key) {
            Some(slot) => slot.1 = value,
            None => self.0.push((key, value)),
        }
        self
    }

    fn get(&self, key: &str) -> Option<&Value> {
        self.0.iter().find(|(k, _)| *k == key).map(|(_, v)| v)
    }

    fn truthy(&self, key: &str) -> bool {
        match self.get(key) {
            Some(Value::Bool(b)) => *b,
            Some(Value::Text(t)) => !t.is_empty(),
            None => false,
        }
    }

    fn text(&self, key: &str) -> String {
        match self.get(key) {
            Some(Value::Bool(b)) => b.to_string(),
            Some(Value::Text(t)) => t.clone(),
            None => String::new(),
        }
    }
}

// ------------------------------------------------------------------ predicates

/// Longest predicate accepted, in bytes.
const MAX_PREDICATE_LEN: usize = 512;
/// Deepest nesting of `!` and parentheses.
const MAX_DEPTH: usize = 16;
/// Most facts and constants in one predicate.
const MAX_TERMS: usize = 64;

/// A parsed `when` predicate.
///
/// Grammar: `expr := and ("||" and)*`, `and := unary ("&&" unary)*`,
/// `unary := "!" unary | "(" expr ")" | term`, `term := true | false | always |
/// fact [("==" | "!=") literal | "in" "[" literal ("," literal)* "]"]`, where a literal
/// is a bare word or a quoted string. A bare fact is true when it is true or non-empty.
#[derive(Debug, Clone, PartialEq)]
pub enum Expr {
    Const(bool),
    Fact(&'static str),
    Eq(&'static str, String),
    Ne(&'static str, String),
    In(&'static str, Vec<String>),
    Not(Box<Expr>),
    And(Box<Expr>, Box<Expr>),
    Or(Box<Expr>, Box<Expr>),
}

impl Expr {
    pub fn eval(&self, facts: &Facts) -> bool {
        match self {
            Expr::Const(b) => *b,
            Expr::Fact(key) => facts.truthy(key),
            Expr::Eq(key, lit) => facts.text(key) == *lit,
            Expr::Ne(key, lit) => facts.text(key) != *lit,
            Expr::In(key, lits) => lits.contains(&facts.text(key)),
            Expr::Not(e) => !e.eval(facts),
            Expr::And(a, b) => a.eval(facts) && b.eval(facts),
            Expr::Or(a, b) => a.eval(facts) || b.eval(facts),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Token {
    Word(String),
    Quoted(String),
    Not,
    And,
    Or,
    Eq,
    Ne,
    Open,
    Close,
    OpenList,
    CloseList,
    Comma,
}

fn tokenize(src: &str) -> Result<Vec<Token>, String> {
    let mut tokens = Vec::new();
    let mut chars = src.char_indices().peekable();
    while let Some((at, c)) = chars.next() {
        let two = |chars: &mut std::iter::Peekable<std::str::CharIndices>, next: char| {
            chars.next_if(|&(_, n)| n == next).is_some()
        };
        tokens.push(match c {
            ' ' | '\t' => continue,
            '(' => Token::Open,
            ')' => Token::Close,
            '[' => Token::OpenList,
            ']' => Token::CloseList,
            ',' => Token::Comma,
            '!' if two(&mut chars, '=') => Token::Ne,
            '!' => Token::Not,
            '=' if two(&mut chars, '=') => Token::Eq,
            '&' if two(&mut chars, '&') => Token::And,
            '|' if two(&mut chars, '|') => Token::Or,
            '\'' | '"' => {
                let mut text = String::new();
                loop {
                    match chars.next() {
                        Some((_, q)) if q == c => break,
                        Some((_, ch)) => text.push(ch),
                        None => return Err(format!("unterminated string at {at}")),
                    }
                }
                Token::Quoted(text)
            }
            c if c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' => {
                let mut word = c.to_string();
                while let Some((_, n)) = chars.next_if(|&(_, n)| {
                    n.is_ascii_lowercase() || n.is_ascii_digit() || n == '_' || n == '.' || n == '-'
                }) {
                    word.push(n);
                }
                Token::Word(word)
            }
            other => return Err(format!("unexpected {other:?} at {at}")),
        });
    }
    Ok(tokens)
}

struct Parser {
    tokens: Vec<Token>,
    at: usize,
    depth: usize,
    terms: usize,
}

impl Parser {
    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.at)
    }

    fn next(&mut self) -> Option<Token> {
        let token = self.tokens.get(self.at).cloned();
        self.at += 1;
        token
    }

    fn expect(&mut self, token: Token) -> Result<(), String> {
        match self.next() {
            Some(t) if t == token => Ok(()),
            other => Err(format!("expected {token:?}, found {other:?}")),
        }
    }

    fn expr(&mut self) -> Result<Expr, String> {
        let mut left = self.and()?;
        while self.peek() == Some(&Token::Or) {
            self.at += 1;
            left = Expr::Or(Box::new(left), Box::new(self.and()?));
        }
        Ok(left)
    }

    fn and(&mut self) -> Result<Expr, String> {
        let mut left = self.unary()?;
        while self.peek() == Some(&Token::And) {
            self.at += 1;
            left = Expr::And(Box::new(left), Box::new(self.unary()?));
        }
        Ok(left)
    }

    fn unary(&mut self) -> Result<Expr, String> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return Err(format!("nested deeper than {MAX_DEPTH}"));
        }
        let expr = match self.peek() {
            Some(Token::Not) => {
                self.at += 1;
                Expr::Not(Box::new(self.unary()?))
            }
            Some(Token::Open) => {
                self.at += 1;
                let inner = self.expr()?;
                self.expect(Token::Close)?;
                inner
            }
            _ => self.term()?,
        };
        self.depth -= 1;
        Ok(expr)
    }

    fn literal(&mut self) -> Result<String, String> {
        match self.next() {
            Some(Token::Word(w) | Token::Quoted(w)) => Ok(w),
            other => Err(format!("expected a value, found {other:?}")),
        }
    }

    fn term(&mut self) -> Result<Expr, String> {
        self.terms += 1;
        if self.terms > MAX_TERMS {
            return Err(format!("more than {MAX_TERMS} terms"));
        }
        let word = match self.next() {
            Some(Token::Word(w)) => w,
            other => return Err(format!("expected a fact, found {other:?}")),
        };
        match word.as_str() {
            "true" | "always" => return Ok(Expr::Const(true)),
            "false" => return Ok(Expr::Const(false)),
            _ => {}
        }
        let key = FACT_KEYS
            .iter()
            .find(|k| **k == word)
            .copied()
            .ok_or_else(|| format!("unknown fact {word:?}"))?;
        match self.peek() {
            Some(Token::Eq) => {
                self.at += 1;
                Ok(Expr::Eq(key, self.literal()?))
            }
            Some(Token::Ne) => {
                self.at += 1;
                Ok(Expr::Ne(key, self.literal()?))
            }
            Some(Token::Word(w)) if w == "in" => {
                self.at += 1;
                self.expect(Token::OpenList)?;
                let mut values = vec![self.literal()?];
                while self.peek() == Some(&Token::Comma) {
                    self.at += 1;
                    values.push(self.literal()?);
                    self.terms += 1;
                    if self.terms > MAX_TERMS {
                        return Err(format!("more than {MAX_TERMS} terms"));
                    }
                }
                self.expect(Token::CloseList)?;
                Ok(Expr::In(key, values))
            }
            _ => Ok(Expr::Fact(key)),
        }
    }
}

/// Parses a `when` predicate (see [`Expr`] for the grammar). Errors name the problem
/// and never echo more than the offending token.
pub fn parse(src: &str) -> Result<Expr, String> {
    if src.len() > MAX_PREDICATE_LEN {
        return Err(format!("predicate longer than {MAX_PREDICATE_LEN} bytes"));
    }
    let tokens = tokenize(src)?;
    if tokens.is_empty() {
        return Err("empty predicate".to_string());
    }
    let mut parser = Parser {
        tokens,
        at: 0,
        depth: 0,
        terms: 0,
    };
    let expr = parser.expr()?;
    match parser.peek() {
        None => Ok(expr),
        Some(t) => Err(format!("unexpected {t:?} after the predicate")),
    }
}

// ------------------------------------------------------------------ menu items

/// Icons a menu item can show in the UI page's menus; native menus show none.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "snake_case")]
pub enum MenuIcon {
    Plus,
    Pin,
    Speaker,
    Muted,
    Split,
    Group,
    Copy,
    Link,
    Close,
    Folder,
    Gear,
    Sidebar,
    Sun,
    Back,
    Workspace,
    Home,
    Briefcase,
    Book,
    Code,
    Star,
    Heart,
    Private,
    Container,
    Lock,
    Forward,
    Reload,
    Search,
    Download,
    Edit,
    Trash,
    Collapse,
    Expand,
    Bolt,
    Print,
    Window,
    History,
}

impl From<Icon> for MenuIcon {
    fn from(icon: Icon) -> Self {
        match icon {
            Icon::Home => MenuIcon::Home,
            Icon::Briefcase => MenuIcon::Briefcase,
            Icon::Book => MenuIcon::Book,
            Icon::Code => MenuIcon::Code,
            Icon::Star => MenuIcon::Star,
            Icon::Heart => MenuIcon::Heart,
        }
    }
}

/// One row of a menu.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MenuItem {
    Action {
        /// Position in [`Built::actions`]; valid for this menu only.
        id: u32,
        label: String,
        /// The chord that runs the same action, as text (`Ctrl+T`).
        shortcut: Option<String>,
        #[serde(skip)]
        chord: Option<Chord>,
        icon: Option<MenuIcon>,
        /// A colour dot, for colour choices.
        color: Option<Color>,
        /// `Some` for checkable items.
        checked: Option<bool>,
        /// One of a set of exclusive choices (drawn as a dot rather than a check).
        radio: bool,
        enabled: bool,
    },
    Separator,
    Submenu {
        label: String,
        icon: Option<MenuIcon>,
        /// A colour dot: the current colour, for a submenu of colours.
        color: Option<Color>,
        items: Vec<MenuItem>,
    },
    /// The active page's zoom, with buttons to zoom out, back to 100 % and in. The UI
    /// page runs the zoom commands itself and leaves the menu open, so the row shows
    /// each step; a native menu leaves the row out (the shortcuts still work). The
    /// shortcuts are the user's, as text, for the buttons' tooltips.
    Zoom {
        zoom_out: Option<String>,
        reset: Option<String>,
        zoom_in: Option<String>,
    },
}

/// The parameter an action is applied with, for actions that take one.
#[derive(Debug, Clone, PartialEq)]
pub enum Param {
    None,
    Workspace(WorkspaceId),
    Container(ContainerId),
    Color(Color),
    Icon(Icon),
    Text(String),
    /// A plugin's entry: whose command it runs and which context fields it receives.
    Plugin(PluginChoice),
}

/// What choosing a plugin's menu entry runs: one of the plugin's commands, given only
/// the context fields its manifest entry declared in `receives`.
#[derive(Debug, Clone, PartialEq)]
pub struct PluginChoice {
    pub plugin: String,
    pub command: String,
    pub receives: Vec<String>,
}

/// A plugin's menu entries, from its manifest's `contributes.menus`.
#[derive(Debug, Clone)]
pub struct PluginMenu {
    pub plugin: String,
    /// Its name, which titles the submenu its entries move into when there are more
    /// than [`PLUGIN_TOP_LEVEL`].
    pub name: String,
    pub entries: Vec<PluginEntry>,
}

/// One of a plugin's menu entries, its predicate parsed.
#[derive(Debug, Clone)]
pub struct PluginEntry {
    pub context: Context,
    pub command: String,
    /// Plain text checked by the manifest parser; shown as it is, never filled in
    /// with facts.
    pub title: String,
    pub when: Expr,
    pub receives: Vec<String>,
}

/// What a menu's subject offers a plugin's entry, before the entry's `receives` picks
/// from it: only what that subject implies (a link's address only when a link was
/// right-clicked).
#[derive(Debug, Clone, Copy, Default)]
pub struct Offered<'a> {
    pub link_url: Option<&'a str>,
    pub selection_text: Option<&'a str>,
    pub page_url: Option<&'a str>,
    pub tab_id: Option<TabId>,
    pub image_url: Option<&'a str>,
}

/// The fields a plugin's entry gets when chosen: those it declared in `receives` that
/// the subject offers. Addresses are given only when they are `http` or `https` and
/// within the protocol's limit (never cut, which would change them); the selection is
/// cut to the protocol's limit.
pub fn command_context(receives: &[String], offered: &Offered) -> CommandContext {
    let wants = |field: &str| receives.iter().any(|r| r == field);
    let web = |url: Option<&str>| {
        url.filter(|u| u.starts_with("https://") || u.starts_with("http://"))
            .and_then(|u| Text::new(u).ok())
    };
    CommandContext {
        link_url: if wants("link.url") {
            web(offered.link_url)
        } else {
            None
        },
        selection_text: offered
            .selection_text
            .filter(|t| wants("selection.text") && !t.trim().is_empty())
            .map(Text::truncated),
        page_url: if wants("page.url") {
            web(offered.page_url)
        } else {
            None
        },
        tab_id: offered.tab_id.filter(|_| wants("tab.id")),
        image_url: if wants("image.url") {
            web(offered.image_url)
        } else {
            None
        },
    }
}

/// Most entries of one plugin shown at the top level of a menu; with more, all of
/// them move into a submenu named after the plugin
/// (`docs/plugins/events-and-contributions.md`, section 2.2).
pub const PLUGIN_TOP_LEVEL: usize = 2;

/// A workspace offered as a destination.
#[derive(Debug, Clone, PartialEq)]
pub struct WorkspaceChoice {
    pub id: WorkspaceId,
    pub name: String,
    pub color: Color,
}

/// A container offered for a new tab. A locked one is offered too: choosing it says
/// why it cannot be opened (`session::Containers::unlock`).
#[derive(Debug, Clone, PartialEq)]
pub struct ContainerChoice {
    pub id: ContainerId,
    pub name: String,
    pub color: Color,
    pub locked: bool,
}

/// Lists a menu shows that are not facts: destinations and choices.
#[derive(Debug, Clone, Default)]
pub struct MenuData {
    /// Workspaces a tab can move to.
    pub workspaces: Vec<WorkspaceChoice>,
    /// Containers a new tab or a link can open in.
    pub containers: Vec<ContainerChoice>,
    /// The user's shortcuts, shown next to the entries they run.
    pub keymap: Keymap,
    /// Current colour and icon of the group or workspace.
    pub color: Option<Color>,
    pub icon: Option<Icon>,
    /// Spelling suggestions for the misspelled word.
    pub suggestions: Vec<String>,
    /// A choice setting's options (value, label) and its current value.
    pub options: Vec<(String, String)>,
    pub choice: String,
    /// Plugins' entries, shown after the built-in ones in a section per plugin. Empty
    /// where plugins must not see the menu's subject (a private tab).
    pub plugins: Vec<PluginMenu>,
}

/// What a menu in the browser's interface is opened for, as the UI page reports it.
/// Pages and the split view divider are reported by CEF instead.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum MenuTarget {
    Tab {
        id: TabId,
    },
    Group {
        id: GroupId,
    },
    Workspace {
        id: WorkspaceId,
    },
    Switcher,
    NewTabRow,
    Sidebar,
    Profile,
    ContainerPicker,
    /// A text field: the address bar or another one.
    Field {
        address: bool,
        selection: bool,
        empty: bool,
    },
    Settings,
    /// A settings item, described by the UI page, which registers them.
    Setting {
        key: String,
        label: String,
        setting: SettingKind,
        on: bool,
        choice: String,
        options: Vec<SettingOption>,
        resettable: bool,
    },
    Download {
        id: u32,
    },
    Downloads,
}

/// The kinds of settings items (`SettingItem` in `ui/src/settings/registry.ts`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "snake_case")]
pub enum SettingKind {
    Toggle,
    Choice,
    Range,
    Folder,
    String,
    List,
    Custom,
}

impl SettingKind {
    fn name(self) -> &'static str {
        match self {
            SettingKind::Toggle => "toggle",
            SettingKind::Choice => "choice",
            SettingKind::Range => "range",
            SettingKind::Folder => "folder",
            SettingKind::String => "string",
            SettingKind::List => "list",
            SettingKind::Custom => "custom",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(deny_unknown_fields)]
pub struct SettingOption {
    pub value: String,
    pub label: String,
}

/// Longest setting key, label or option text accepted from the UI page.
const MAX_SETTING_TEXT: usize = 120;
/// Most options of a choice setting accepted from the UI page.
const MAX_SETTING_OPTIONS: usize = 32;

impl MenuTarget {
    /// Checks the sizes of what the UI page sent, so a menu stays a menu.
    pub fn validate(&self) -> Result<(), String> {
        let MenuTarget::Setting {
            key,
            label,
            choice,
            options,
            ..
        } = self
        else {
            return Ok(());
        };
        if options.len() > MAX_SETTING_OPTIONS {
            return Err(format!(
                "setting {key:?} has more than {MAX_SETTING_OPTIONS} options"
            ));
        }
        let texts = [key, label, choice]
            .into_iter()
            .chain(options.iter().flat_map(|o| [&o.value, &o.label]));
        for text in texts {
            if text.chars().count() > MAX_SETTING_TEXT {
                return Err(format!(
                    "setting text longer than {MAX_SETTING_TEXT} characters"
                ));
            }
        }
        Ok(())
    }

    /// The menu contexts, facts and lists the UI page provides for this target; the
    /// browser adds what it knows about tabs and workspaces.
    pub fn describe(&self, facts: &mut Facts, data: &mut MenuData) -> Vec<Context> {
        match self {
            MenuTarget::Tab { .. } => vec![C::Tab],
            MenuTarget::Group { .. } => vec![C::Group],
            MenuTarget::Workspace { .. } => vec![C::Workspace],
            MenuTarget::Switcher => vec![C::Switcher],
            MenuTarget::NewTabRow => vec![C::NewTabRow],
            MenuTarget::Sidebar => vec![C::Sidebar],
            MenuTarget::Profile => vec![C::Profile],
            MenuTarget::ContainerPicker => vec![C::ContainerPicker],
            MenuTarget::Field {
                address,
                selection,
                empty,
            } => {
                facts
                    .set("field.selection", *selection)
                    .set("field.empty", *empty);
                vec![if *address { C::AddressBar } else { C::Field }]
            }
            MenuTarget::Settings => vec![C::Settings],
            MenuTarget::Setting {
                label,
                setting,
                on,
                choice,
                options,
                resettable,
                ..
            } => {
                facts
                    .set("setting.kind", setting.name())
                    .set("setting.label", label.as_str())
                    .set("setting.on", *on)
                    .set("setting.resettable", *resettable);
                data.options = options
                    .iter()
                    .map(|o| (o.value.clone(), o.label.clone()))
                    .collect();
                data.choice = choice.clone();
                vec![C::Setting]
            }
            MenuTarget::Download { .. } => vec![C::Download],
            MenuTarget::Downloads => vec![C::Downloads],
        }
    }
}

/// An assembled menu: the items to show and, by item id, what each one does.
#[derive(Debug, Clone, Default)]
pub struct Built {
    pub items: Vec<MenuItem>,
    pub actions: Vec<(Action, Param)>,
}

/// Most items one menu holds. CEF reserves 2,000 command ids for applications
/// (`MENU_ID_USER_FIRST` to `MENU_ID_USER_LAST`) and a native menu needs one per item
/// and one per submenu: items take the first 1,900, submenus the rest.
pub const MAX_ITEMS: usize = 1900;
/// Most submenus one native menu holds (see [`MAX_ITEMS`]).
pub const MAX_SUBMENUS: usize = 100;
/// CEF's `MENU_ID_USER_FIRST`, the native command id of item 0.
pub const NATIVE_ID_FIRST: i32 = 26500;

/// The native command id for item `id`.
pub fn native_id(id: u32) -> i32 {
    // `id` is below `MAX_ITEMS` (see `Assembler::push`), so this cannot overflow.
    NATIVE_ID_FIRST + id as i32
}

/// The native command id of the `index`th submenu, or `None` past [`MAX_SUBMENUS`].
pub fn native_submenu_id(index: usize) -> Option<i32> {
    // Both bounds are small constants, so the sum fits in `i32`.
    (index < MAX_SUBMENUS).then(|| NATIVE_ID_FIRST + (MAX_ITEMS + index) as i32)
}

/// Whether item `id` of `items` exists and can be chosen.
pub fn is_enabled(items: &[MenuItem], id: u32) -> bool {
    items.iter().any(|item| match item {
        MenuItem::Action { id: i, enabled, .. } => *i == id && *enabled,
        MenuItem::Submenu { items, .. } => is_enabled(items, id),
        MenuItem::Separator | MenuItem::Zoom { .. } => false,
    })
}

/// The item a native command id stands for, if it is one of ours.
pub fn item_of_native(command_id: i32) -> Option<u32> {
    let id = command_id.checked_sub(NATIVE_ID_FIRST)?;
    u32::try_from(id)
        .ok()
        .filter(|&id| (id as usize) < MAX_ITEMS)
}

// ------------------------------------------------------------------ entries

/// Item lists computed from [`MenuData`] rather than declared one by one.
#[derive(Debug, Clone, Copy)]
enum Generator {
    MoveToWorkspace,
    /// The group's workspace for each other workspace (`GroupMoveToWorkspace`).
    MoveGroupToWorkspace,
    /// A new tab in each container (`TabNewInContainer`).
    NewTabInContainer,
    /// The link in each container (`LinkOpenInContainerTab`).
    LinkInContainer,
    /// A workspace for each container that can be opened (`WorkspaceNewForContainer`).
    WorkspaceForContainer,
    GroupColors,
    WorkspaceColors,
    WorkspaceIcons,
    Theme,
    Spelling,
    SettingOptions,
    /// The zoom row (`MenuItem::Zoom`).
    Zoom,
}

#[derive(Debug, Clone, Copy)]
enum Def {
    Item {
        action: Action,
        label: &'static str,
        icon: Option<MenuIcon>,
        enabled: &'static str,
        checked: Option<&'static str>,
    },
    Submenu {
        label: &'static str,
        icon: Option<MenuIcon>,
        items: Generator,
    },
    Inline(Generator),
}

/// One declared menu entry. Entries of a context are shown in table order, with a
/// separator wherever `section` changes.
#[derive(Debug, Clone, Copy)]
struct Entry {
    context: Context,
    section: u8,
    when: &'static str,
    def: Def,
}

const fn item(context: Context, section: u8, action: Action, label: &'static str) -> Entry {
    Entry {
        context,
        section,
        when: "true",
        def: Def::Item {
            action,
            label,
            icon: None,
            enabled: "true",
            checked: None,
        },
    }
}

const fn submenu(context: Context, section: u8, label: &'static str, items: Generator) -> Entry {
    Entry {
        context,
        section,
        when: "true",
        def: Def::Submenu {
            label,
            icon: None,
            items,
        },
    }
}

const fn inline(context: Context, section: u8, items: Generator) -> Entry {
    Entry {
        context,
        section,
        when: "true",
        def: Def::Inline(items),
    }
}

impl Entry {
    const fn when(mut self, when: &'static str) -> Self {
        self.when = when;
        self
    }

    const fn enabled(mut self, predicate: &'static str) -> Self {
        if let Def::Item {
            action,
            label,
            icon,
            checked,
            ..
        } = self.def
        {
            self.def = Def::Item {
                action,
                label,
                icon,
                enabled: predicate,
                checked,
            };
        }
        self
    }

    const fn checked(mut self, predicate: &'static str) -> Self {
        if let Def::Item {
            action,
            label,
            icon,
            enabled,
            ..
        } = self.def
        {
            self.def = Def::Item {
                action,
                label,
                icon,
                enabled,
                checked: Some(predicate),
            };
        }
        self
    }

    const fn icon(mut self, new: MenuIcon) -> Self {
        match self.def {
            Def::Item {
                action,
                label,
                enabled,
                checked,
                ..
            } => {
                self.def = Def::Item {
                    action,
                    label,
                    icon: Some(new),
                    enabled,
                    checked,
                };
            }
            Def::Submenu { label, items, .. } => {
                self.def = Def::Submenu {
                    label,
                    icon: Some(new),
                    items,
                };
            }
            Def::Inline(_) => {}
        }
        self
    }
}

use Action as A;
use Context as C;
use MenuIcon as I;

/// Every built-in entry. Labels may name text facts in braces (`{search.engine}`).
// One entry per line, so the table reads as a table.
#[rustfmt::skip]
const ENTRIES: &[Entry] = &[
    // Links.
    item(C::Link, 0, A::LinkOpenInNewTab, "Open link in new tab").when("link.web").icon(I::Plus),
    item(C::Link, 0, A::LinkOpenInPrivateTab, "Open link in private tab").when("link.web").icon(I::Private),
    submenu(C::Link, 0, "Open link in container tab", Generator::LinkInContainer).when("link.web && containers").icon(I::Container),
    item(C::Link, 1, A::LinkDownload, "Download link").when("link.web").icon(I::Download),
    item(C::Link, 1, A::LinkCopy, "Copy link address").icon(I::Link),
    // Images.
    item(C::Image, 0, A::ImageOpenInNewTab, "Open image in new tab").when("image.web").icon(I::Plus),
    item(C::Image, 0, A::ImageDownload, "Download image").when("image.web").icon(I::Download),
    item(C::Image, 0, A::ImageCopy, "Copy image").when("image.copyable").icon(I::Copy),
    item(C::Image, 0, A::ImageCopyAddress, "Copy image address").when("image.has_address").icon(I::Link),
    // Video and audio.
    item(C::Media, 0, A::MediaOpenInNewTab, "Open {media.noun} in new tab").when("media.web").icon(I::Plus),
    item(C::Media, 0, A::MediaDownload, "Download {media.noun}").when("media.web").icon(I::Download),
    item(C::Media, 0, A::MediaCopyAddress, "Copy {media.noun} address").when("media.has_address").icon(I::Link),
    // Selected text outside text fields.
    item(C::Selection, 0, A::EditCopy, "Copy").enabled("can_copy").icon(I::Copy),
    item(C::Selection, 0, A::SelectionSearch, "Search {search.engine} for “{selection.text}”").icon(I::Search),
    // Text fields in pages: edit entries, like the system's, have no icons.
    inline(C::Editable, 0, Generator::Spelling).when("misspelled"),
    item(C::Editable, 0, A::SpellingAddWord, "Add to dictionary").when("misspelled"),
    item(C::Editable, 1, A::EditUndo, "Undo").enabled("can_undo"),
    item(C::Editable, 1, A::EditRedo, "Redo").enabled("can_redo"),
    item(C::Editable, 2, A::EditCut, "Cut").enabled("can_cut"),
    item(C::Editable, 2, A::EditCopy, "Copy").enabled("can_copy"),
    item(C::Editable, 2, A::EditPaste, "Paste").enabled("can_paste"),
    item(C::Editable, 2, A::EditPastePlain, "Paste as plain text").enabled("can_paste"),
    item(C::Editable, 2, A::EditDelete, "Delete").enabled("can_delete"),
    item(C::Editable, 2, A::EditSelectAll, "Select all").enabled("can_select_all"),
    item(C::Editable, 3, A::SelectionSearch, "Search {search.engine} for “{selection.text}”").when("selection"),
    // Pages.
    item(C::Page, 0, A::NavBack, "Back").enabled("can_go_back").icon(I::Back),
    item(C::Page, 0, A::NavForward, "Forward").enabled("can_go_forward").icon(I::Forward),
    item(C::Page, 0, A::NavReload, "Reload").when("!loading").icon(I::Reload),
    item(C::Page, 0, A::NavStop, "Stop").when("loading").icon(I::Close),
    item(C::Page, 1, A::PageCopyAddress, "Copy page address").when("page.has_address").icon(I::Link),
    item(C::Page, 1, A::PageViewSource, "View page source").when("page.has_source").icon(I::Code),
    item(C::Page, 1, A::PageSave, "Save page").when("page.has_source").icon(I::Download),
    item(C::Page, 1, A::PagePrint, "Print…").icon(I::Print),
    // Zoom acts on the active page, which a split view's other page is not.
    inline(C::Page, 2, Generator::Zoom).when("page.active"),
    item(C::Developer, 0, A::PageInspect, "Inspect").icon(I::Code),
    // The split view divider.
    item(C::Divider, 0, A::SplitCenter, "Center the divider").icon(I::Split),
    item(C::Divider, 0, A::SplitClose, "Close split view").icon(I::Close),
    // Tabs: the tab itself, where it belongs, closing. A menu opened on a tab of the
    // selection acts on every selected tab (`tabs.selection`); its `tab.` facts then
    // describe them together (see `shell::menu`).
    item(C::Tab, 0, A::TabSplit, "Open side by side").when("!tabs.selection && !tab.active").icon(I::Split),
    item(C::Tab, 0, A::TabSplit, "Show side by side").when("tabs.pair").icon(I::Split),
    item(C::Tab, 0, A::TabDuplicate, "Duplicate tab").when("!tabs.selection && tab.web").icon(I::Plus),
    item(C::Tab, 0, A::TabCopyAddress, "Copy address").when("!tabs.selection && tab.web").icon(I::Link),
    item(C::Tab, 1, A::TabPin, "Pin tab").when("!tabs.selection && !tab.pinned").icon(I::Pin),
    item(C::Tab, 1, A::TabPin, "Pin {tabs.count} tabs").when("tabs.selection && !tab.pinned").icon(I::Pin),
    item(C::Tab, 1, A::TabUnpin, "Unpin tab").when("!tabs.selection && tab.pinned").icon(I::Pin),
    item(C::Tab, 1, A::TabUnpin, "Unpin {tabs.count} tabs").when("tabs.selection && tab.pinned").icon(I::Pin),
    item(C::Tab, 1, A::TabMute, "Mute tab").when("!tabs.selection && tab.audible && !tab.muted").icon(I::Muted),
    item(C::Tab, 1, A::TabMute, "Mute {tabs.count} tabs").when("tabs.selection && tab.audible && !tab.muted").icon(I::Muted),
    item(C::Tab, 1, A::TabUnmute, "Unmute tab").when("!tabs.selection && tab.muted").icon(I::Speaker),
    item(C::Tab, 1, A::TabUnmute, "Unmute {tabs.count} tabs").when("tabs.selection && tab.muted").icon(I::Speaker),
    item(C::Tab, 1, A::TabKeepActive, "Keep tab active").when("!tabs.selection && tab.web && !tab.keep_active").icon(I::Bolt),
    item(C::Tab, 1, A::TabKeepActive, "Keep {tabs.count} tabs active").when("tabs.selection && tab.web && !tab.keep_active").icon(I::Bolt),
    item(C::Tab, 1, A::TabAllowSleep, "Let tab sleep").when("!tabs.selection && tab.keep_active").icon(I::Bolt),
    item(C::Tab, 1, A::TabAllowSleep, "Let {tabs.count} tabs sleep").when("tabs.selection && tab.keep_active").icon(I::Bolt),
    item(C::Tab, 1, A::TabNewGroup, "Add to new group").when("!tabs.selection && !tab.pinned && !tab.grouped && !tab.private").icon(I::Group),
    item(C::Tab, 1, A::TabNewGroup, "Add to new private group").when("!tabs.selection && !tab.pinned && !tab.grouped && tab.private").icon(I::Private),
    item(C::Tab, 1, A::TabNewGroup, "New group with these tabs").when("tabs.groupable && !tab.private").icon(I::Group),
    item(C::Tab, 1, A::TabNewGroup, "New private group with these tabs").when("tabs.groupable && tab.private").icon(I::Private),
    item(C::Tab, 1, A::TabUngroup, "Remove from group").when("tab.grouped").icon(I::Group),
    submenu(C::Tab, 1, "Move to workspace", Generator::MoveToWorkspace).when("workspaces.others").icon(I::Workspace),
    item(C::Tab, 1, A::TabMoveToNewWindow, "Move to new window").when("!tabs.selection && window.more_tabs").icon(I::Window),
    item(C::Tab, 1, A::TabMoveToNewWindow, "Move {tabs.count} tabs to new window").when("tabs.selection && window.more_tabs").icon(I::Window),
    item(C::Tab, 2, A::TabCloseOthers, "Close other tabs").when("tabs.others").icon(I::Close),
    item(C::Tab, 2, A::TabClose, "Close tab").when("!tabs.selection").icon(I::Close),
    item(C::Tab, 2, A::TabClose, "Close {tabs.count} tabs").when("tabs.selection").icon(I::Close),
    // Tab groups.
    item(C::Group, 0, A::GroupCollapse, "Collapse group").when("!group.collapsed").icon(I::Collapse),
    item(C::Group, 0, A::GroupExpand, "Expand group").when("group.collapsed").icon(I::Expand),
    item(C::Group, 0, A::GroupNewTab, "New tab in group").when("!group.private").icon(I::Plus),
    item(C::Group, 0, A::GroupNewTab, "New private tab in group").when("group.private").icon(I::Private),
    item(C::Group, 0, A::GroupRename, "Rename group…").icon(I::Edit),
    submenu(C::Group, 0, "Color", Generator::GroupColors),
    submenu(C::Group, 1, "Move to workspace", Generator::MoveGroupToWorkspace).when("workspaces.others").icon(I::Workspace),
    item(C::Group, 1, A::GroupMoveToNewWindow, "Move to new window").when("window.more_tabs").icon(I::Window),
    item(C::Group, 1, A::GroupUngroup, "Ungroup").icon(I::Group),
    item(C::Group, 2, A::GroupClose, "Close group").icon(I::Close),
    // Workspaces.
    item(C::Workspace, 0, A::WorkspaceSwitch, "Switch to workspace").when("!workspace.active").icon(I::Workspace),
    item(C::Workspace, 0, A::WorkspaceRename, "Rename workspace…").icon(I::Edit),
    submenu(C::Workspace, 0, "Icon", Generator::WorkspaceIcons).icon(I::Star),
    submenu(C::Workspace, 0, "Color", Generator::WorkspaceColors),
    item(C::Workspace, 1, A::WorkspaceNew, "New workspace").icon(I::Plus),
    item(C::Workspace, 1, A::WorkspaceManage, "Manage workspaces…").icon(I::Gear),
    item(C::Workspace, 2, A::WorkspaceDelete, "Delete workspace…").enabled("!workspace.last").icon(I::Trash),
    item(C::Switcher, 0, A::WorkspaceNew, "New workspace").icon(I::Plus),
    item(C::Switcher, 0, A::WorkspaceManage, "Manage workspaces…").icon(I::Gear),
    // The new-tab row.
    item(C::NewTabRow, 0, A::TabNew, "New tab").icon(I::Plus),
    item(C::NewTabRow, 0, A::TabNewPrivate, "New private tab").icon(I::Private),
    item(C::NewTabRow, 0, A::TabNewPrivateGroup, "New private group").icon(I::Group),
    item(C::NewTabRow, 0, A::WindowNew, "New window").icon(I::Window),
    submenu(C::NewTabRow, 0, "New tab in container", Generator::NewTabInContainer).when("containers").icon(I::Container),
    item(C::NewTabRow, 1, A::TabReopen, "Reopen closed tab").enabled("closed_tabs").icon(I::Reload),
    item(C::NewTabRow, 1, A::WorkspaceNew, "New workspace").icon(I::Workspace),
    // Empty sidebar space: new tabs, then the interface.
    item(C::Sidebar, 0, A::TabNew, "New tab").icon(I::Plus),
    item(C::Sidebar, 0, A::TabNewPrivate, "New private tab").icon(I::Private),
    item(C::Sidebar, 0, A::WindowNew, "New window").icon(I::Window),
    item(C::Sidebar, 0, A::TabReopen, "Reopen closed tab").enabled("closed_tabs").icon(I::Reload),
    item(C::Sidebar, 0, A::TabsSearch, "Search tabs").icon(I::Search),
    item(C::Sidebar, 1, A::SidebarToggleCompact, "Compact sidebar").checked("compact").icon(I::Sidebar),
    submenu(C::Sidebar, 1, "Theme", Generator::Theme).icon(I::Sun),
    item(C::Sidebar, 1, A::SettingsOpen, "Settings").icon(I::Gear),
    item(C::Profile, 0, A::SettingsOpen, "Settings").icon(I::Gear),
    item(C::Profile, 0, A::HistoryShow, "History").icon(I::History),
    submenu(C::Profile, 0, "New tab in container", Generator::NewTabInContainer).when("containers").icon(I::Container),
    // Here too: the footer shows no workspace switcher while there is one workspace.
    item(C::Profile, 0, A::WorkspaceNew, "New workspace").icon(I::Workspace),
    inline(C::ContainerPicker, 0, Generator::NewTabInContainer).when("containers"),
    inline(C::ContainerPicker, 1, Generator::WorkspaceForContainer).when("containers"),
    item(C::ContainerPicker, 2, A::ContainerNew, "New container").icon(I::Plus),
    item(C::ContainerPicker, 2, A::ContainersManage, "Manage containers…").icon(I::Gear),
    submenu(C::Profile, 0, "Theme", Generator::Theme).icon(I::Sun),
    item(C::Profile, 0, A::SidebarToggleCompact, "Compact sidebar").icon(I::Sidebar),
    item(C::Profile, 0, A::WidgetsArrange, "Arrange widgets").when("widgets").icon(I::Sidebar),
    item(C::Profile, 1, A::KeyringsLockAll, "Lock everything").icon(I::Lock),
    item(C::Profile, 1, A::AppQuit, "Quit").icon(I::Close),
    // The address bar: edit entries, like the system's, have no icons.
    item(C::AddressBar, 0, A::EditUndo, "Undo"),
    item(C::AddressBar, 0, A::EditRedo, "Redo"),
    item(C::AddressBar, 1, A::EditCut, "Cut").enabled("field.selection"),
    item(C::AddressBar, 1, A::EditCopy, "Copy").enabled("field.selection"),
    item(C::AddressBar, 1, A::EditPaste, "Paste"),
    item(C::AddressBar, 1, A::AddressPasteAndGo, "Paste and go"),
    item(C::AddressBar, 1, A::EditDelete, "Delete").enabled("field.selection"),
    item(C::AddressBar, 1, A::EditSelectAll, "Select all").enabled("!field.empty"),
    item(C::AddressBar, 2, A::PageCopyAddress, "Copy page address").when("page.has_address"),
    // Other text fields of the interface.
    item(C::Field, 0, A::EditUndo, "Undo"),
    item(C::Field, 0, A::EditRedo, "Redo"),
    item(C::Field, 1, A::EditCut, "Cut").enabled("field.selection"),
    item(C::Field, 1, A::EditCopy, "Copy").enabled("field.selection"),
    item(C::Field, 1, A::EditPaste, "Paste"),
    item(C::Field, 1, A::EditDelete, "Delete").enabled("field.selection"),
    item(C::Field, 1, A::EditSelectAll, "Select all").enabled("!field.empty"),
    // Settings: the setting's own choices have marks, so no row has an icon.
    item(C::Setting, 0, A::SettingToggle, "{setting.label}").when("setting.kind == toggle").checked("setting.on"),
    inline(C::Setting, 0, Generator::SettingOptions).when("setting.kind == choice"),
    item(C::Setting, 1, A::SettingReset, "Reset to default").when("setting.resettable"),
    item(C::Setting, 1, A::SettingsClose, "Close settings"),
    item(C::Settings, 0, A::SettingsClose, "Close settings").icon(I::Back),
    // Downloads.
    item(C::Download, 0, A::DownloadCancel, "Cancel download").when("download.running").icon(I::Close),
    item(C::Download, 0, A::DownloadCopyName, "Copy file name").icon(I::Copy),
    item(C::Download, 0, A::DownloadsShowFolder, "Show in folder").icon(I::Folder),
    item(C::Downloads, 0, A::DownloadsShowFolder, "Open downloads folder").icon(I::Folder),
];

/// An entry's predicates, parsed once.
struct Parsed {
    when: Expr,
    enabled: Expr,
    checked: Option<Expr>,
}

/// The parsed predicates of [`ENTRIES`], by index; `None` for an entry whose predicate
/// does not parse, which is then never shown (a test keeps the table free of those).
fn parsed() -> &'static [Option<Parsed>] {
    static PARSED: OnceLock<Vec<Option<Parsed>>> = OnceLock::new();
    PARSED.get_or_init(|| {
        ENTRIES
            .iter()
            .map(|entry| {
                let (enabled, checked) = match entry.def {
                    Def::Item {
                        enabled, checked, ..
                    } => (enabled, checked),
                    _ => ("true", None),
                };
                let result = (|| {
                    Ok::<_, String>(Parsed {
                        when: parse(entry.when)?,
                        enabled: parse(enabled)?,
                        checked: checked.map(parse).transpose()?,
                    })
                })();
                result
                    .map_err(|e| eprintln!("error: menu entry in {}: {e}", entry.context.name()))
                    .ok()
            })
            .collect()
    })
}

fn color_label(color: Color) -> &'static str {
    match color {
        Color::Blue => "Blue",
        Color::Green => "Green",
        Color::Yellow => "Yellow",
        Color::Orange => "Orange",
        Color::Red => "Red",
        Color::Pink => "Pink",
        Color::Purple => "Purple",
        Color::Gray => "Gray",
    }
}

fn icon_label(icon: Icon) -> &'static str {
    match icon {
        Icon::Home => "Home",
        Icon::Briefcase => "Work",
        Icon::Book => "Reading",
        Icon::Code => "Code",
        Icon::Star => "Favourites",
        Icon::Heart => "Personal",
    }
}

/// Replaces `{fact}` in a label with the fact's text.
fn fill(label: &str, facts: &Facts) -> String {
    let mut out = String::new();
    let mut rest = label;
    while let Some(start) = rest.find('{') {
        let Some(len) = rest[start..].find('}') else {
            break;
        };
        out.push_str(&rest[..start]);
        out.push_str(&facts.text(&rest[start + 1..start + len]));
        rest = &rest[start + len + 1..];
    }
    out.push_str(rest);
    out
}

/// Shortens text for a label: whitespace collapsed, at most `max` characters, with an
/// ellipsis when cut.
pub fn shorten(text: &str, max: usize) -> String {
    let collapsed = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.chars().count() <= max {
        return collapsed;
    }
    let mut cut: String = collapsed.chars().take(max.saturating_sub(1)).collect();
    cut.truncate(cut.trim_end().len());
    cut.push('…');
    cut
}

struct Assembler<'a> {
    facts: &'a Facts,
    data: &'a MenuData,
    actions: Vec<(Action, Param)>,
}

impl Assembler<'_> {
    #[allow(clippy::too_many_arguments)]
    fn push(
        &mut self,
        out: &mut Vec<MenuItem>,
        action: Action,
        param: Param,
        label: String,
        icon: Option<MenuIcon>,
        color: Option<Color>,
        checked: Option<bool>,
        radio: bool,
        enabled: bool,
    ) {
        if self.actions.len() >= MAX_ITEMS {
            eprintln!("error: menu has more than {MAX_ITEMS} items; the rest are left out");
            return;
        }
        // Below `MAX_ITEMS`, which fits in `u32`.
        let id = self.actions.len() as u32;
        self.actions.push((action, param));
        let chord = action.chord(&self.data.keymap);
        out.push(MenuItem::Action {
            id,
            label,
            shortcut: chord.map(Chord::label),
            chord,
            icon,
            color,
            checked,
            radio,
            enabled,
        });
    }

    /// The plugins' entries for `contexts` whose predicate holds: one section per
    /// plugin after the built-in entries, each plugin's entries at the top level when
    /// there are at most [`PLUGIN_TOP_LEVEL`], otherwise in a submenu named after it.
    fn plugin_sections(&mut self, out: &mut Vec<MenuItem>, contexts: &[Context]) {
        let data = self.data;
        for menu in &data.plugins {
            let shown: Vec<&PluginEntry> = contexts
                .iter()
                .flat_map(|c| menu.entries.iter().filter(move |e| e.context == *c))
                .filter(|e| e.when.eval(self.facts))
                .collect();
            if shown.is_empty() {
                continue;
            }
            let mut section = Vec::new();
            for entry in shown {
                let param = Param::Plugin(PluginChoice {
                    plugin: menu.plugin.clone(),
                    command: entry.command.clone(),
                    receives: entry.receives.clone(),
                });
                self.push(
                    &mut section,
                    Action::PluginCommand,
                    param,
                    entry.title.clone(),
                    None,
                    None,
                    None,
                    false,
                    true,
                );
            }
            if section.is_empty() {
                continue;
            }
            out.push(MenuItem::Separator);
            if section.len() > PLUGIN_TOP_LEVEL {
                out.push(MenuItem::Submenu {
                    label: menu.name.clone(),
                    icon: None,
                    color: None,
                    items: section,
                });
            } else {
                out.extend(section);
            }
        }
    }

    fn generate(&mut self, out: &mut Vec<MenuItem>, generator: Generator) {
        let data = self.data;
        match generator {
            Generator::Zoom => {
                use crate::input::actions::Action as Bound;
                let shown =
                    |action| menu_actions::shown_chord(&data.keymap, action).map(Chord::label);
                out.push(MenuItem::Zoom {
                    zoom_out: shown(Bound::ZoomOut),
                    reset: shown(Bound::ZoomReset),
                    zoom_in: shown(Bound::ZoomIn),
                });
            }
            Generator::MoveToWorkspace | Generator::MoveGroupToWorkspace => {
                let action = match generator {
                    Generator::MoveGroupToWorkspace => A::GroupMoveToWorkspace,
                    _ => A::TabMoveToWorkspace,
                };
                for w in &data.workspaces {
                    let label = w.name.clone();
                    let param = Param::Workspace(w.id);
                    self.push(
                        out,
                        action,
                        param,
                        label,
                        None,
                        Some(w.color),
                        None,
                        false,
                        true,
                    );
                }
            }
            Generator::NewTabInContainer | Generator::LinkInContainer => {
                let action = match generator {
                    Generator::NewTabInContainer => A::TabNewInContainer,
                    _ => A::LinkOpenInContainerTab,
                };
                for c in &data.containers {
                    let icon = c.locked.then_some(MenuIcon::Lock);
                    self.push(
                        out,
                        action,
                        Param::Container(c.id),
                        c.name.clone(),
                        icon,
                        Some(c.color),
                        None,
                        false,
                        true,
                    );
                }
            }
            Generator::WorkspaceForContainer => {
                // A protected container cannot be opened yet, so it gets no workspace.
                for c in data.containers.iter().filter(|c| !c.locked) {
                    self.push(
                        out,
                        A::WorkspaceNewForContainer,
                        Param::Container(c.id),
                        format!("Workspace for {}", c.name),
                        Some(MenuIcon::Workspace),
                        None,
                        None,
                        false,
                        true,
                    );
                }
            }
            Generator::GroupColors | Generator::WorkspaceColors => {
                let action = match generator {
                    Generator::GroupColors => A::GroupSetColor,
                    _ => A::WorkspaceSetColor,
                };
                for color in spaces::COLORS {
                    let checked = Some(data.color == Some(color));
                    let label = color_label(color).to_string();
                    self.push(
                        out,
                        action,
                        Param::Color(color),
                        label,
                        None,
                        Some(color),
                        checked,
                        true,
                        true,
                    );
                }
            }
            Generator::WorkspaceIcons => {
                for icon in spaces::ICONS {
                    let checked = Some(data.icon == Some(icon));
                    let label = icon_label(icon).to_string();
                    let shown = Some(icon.into());
                    self.push(
                        out,
                        A::WorkspaceSetIcon,
                        Param::Icon(icon),
                        label,
                        shown,
                        None,
                        checked,
                        true,
                        true,
                    );
                }
            }
            Generator::Theme => {
                let system = self.facts.truthy("theme.system");
                let light = self.facts.truthy("theme.light");
                for (action, label, on) in [
                    (A::ThemeSystem, "Follow the system", system),
                    (A::ThemeLight, "Light", !system && light),
                    (A::ThemeDark, "Dark", !system && !light),
                ] {
                    self.push(
                        out,
                        action,
                        Param::None,
                        label.into(),
                        None,
                        None,
                        Some(on),
                        true,
                        true,
                    );
                }
            }
            Generator::Spelling => {
                if data.suggestions.is_empty() {
                    let label = "No spelling suggestions".to_string();
                    self.push(
                        out,
                        A::SpellingReplace,
                        Param::None,
                        label,
                        None,
                        None,
                        None,
                        false,
                        false,
                    );
                }
                for word in &data.suggestions {
                    let param = Param::Text(word.clone());
                    self.push(
                        out,
                        A::SpellingReplace,
                        param,
                        word.clone(),
                        None,
                        None,
                        None,
                        false,
                        true,
                    );
                }
            }
            Generator::SettingOptions => {
                for (value, label) in &data.options {
                    let checked = Some(*value == data.choice);
                    let param = Param::Text(value.clone());
                    self.push(
                        out,
                        A::SettingChoose,
                        param,
                        label.clone(),
                        None,
                        None,
                        checked,
                        true,
                        true,
                    );
                }
            }
        }
    }
}

/// Assembles the menu for `contexts`, in that order, from the built-in entries.
pub fn build(contexts: &[Context], facts: &Facts, data: &MenuData) -> Built {
    let mut asm = Assembler {
        facts,
        data,
        actions: Vec::new(),
    };
    let mut items = Vec::new();
    for &context in contexts {
        let mut section = None;
        for (entry, parsed) in ENTRIES.iter().zip(parsed()) {
            let Some(parsed) = parsed.as_ref().filter(|_| entry.context == context) else {
                continue;
            };
            if !parsed.when.eval(facts) {
                continue;
            }
            if section.is_some_and(|s| s != entry.section)
                || (section.is_none() && !items.is_empty())
            {
                items.push(MenuItem::Separator);
            }
            section = Some(entry.section);
            match entry.def {
                Def::Item {
                    action,
                    label,
                    icon,
                    ..
                } => {
                    let checked = parsed.checked.as_ref().map(|c| c.eval(facts));
                    let enabled = parsed.enabled.eval(facts);
                    asm.push(
                        &mut items,
                        action,
                        Param::None,
                        fill(label, facts),
                        icon,
                        None,
                        checked,
                        false,
                        enabled,
                    );
                }
                Def::Submenu {
                    label,
                    icon,
                    items: generator,
                } => {
                    let mut children = Vec::new();
                    asm.generate(&mut children, generator);
                    // Colour and icon choices show the current one on their row.
                    let (icon, color) = match generator {
                        Generator::GroupColors | Generator::WorkspaceColors => (None, data.color),
                        Generator::WorkspaceIcons => (data.icon.map(MenuIcon::from).or(icon), None),
                        _ => (icon, None),
                    };
                    if !children.is_empty() {
                        items.push(MenuItem::Submenu {
                            label: fill(label, facts),
                            icon,
                            color,
                            items: children,
                        });
                    }
                }
                Def::Inline(generator) => asm.generate(&mut items, generator),
            }
        }
    }
    asm.plugin_sections(&mut items, contexts);
    // Entries that produced nothing (an empty submenu) can leave separators at the ends
    // or next to each other.
    items.dedup_by(|a, b| *a == MenuItem::Separator && *b == MenuItem::Separator);
    while items.first() == Some(&MenuItem::Separator) {
        items.remove(0);
    }
    while items.last() == Some(&MenuItem::Separator) {
        items.pop();
    }
    even_icons(&mut items);
    Built {
        items,
        actions: asm.actions,
    }
}

/// Makes every panel show an icon or colour dot on each of its rows, or on none: a
/// panel where only some rows have one (a page menu that takes in a text field's edit
/// entries, which have none) loses its icons. Colour dots stay; they are the choice.
fn even_icons(items: &mut [MenuItem]) {
    let glyphs: Vec<bool> = items
        .iter()
        .filter_map(|item| match item {
            MenuItem::Action { icon, color, .. } => Some(icon.is_some() || color.is_some()),
            MenuItem::Submenu { icon, color, .. } => Some(icon.is_some() || color.is_some()),
            MenuItem::Separator | MenuItem::Zoom { .. } => None,
        })
        .collect();
    let mixed = glyphs.contains(&true) && glyphs.contains(&false);
    for item in items.iter_mut() {
        match item {
            MenuItem::Action { icon, .. } if mixed => *icon = None,
            MenuItem::Submenu { icon, items, .. } => {
                if mixed {
                    *icon = None;
                }
                even_icons(items);
            }
            _ => {}
        }
    }
}

/// The contexts of a page menu, from the facts of what is under the pointer: the most
/// specific first, the page itself only when nothing more specific is there.
pub fn page_contexts(facts: &Facts, developer: bool) -> Vec<Context> {
    let mut contexts = Vec::new();
    for (key, context) in [("link", C::Link), ("image", C::Image), ("media", C::Media)] {
        if facts.truthy(key) {
            contexts.push(context);
        }
    }
    if facts.truthy("editable") {
        contexts.push(C::Editable);
    } else if facts.truthy("selection") {
        contexts.push(C::Selection);
    }
    if contexts.is_empty() {
        contexts.push(C::Page);
    }
    if developer {
        contexts.push(C::Developer);
    }
    contexts
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts(pairs: &[(&'static str, bool)]) -> Facts {
        let mut f = Facts::default();
        for (k, v) in pairs {
            f.set(k, *v);
        }
        f
    }

    /// The labels of a menu, `-` for separators, `>label` for submenus and `[zoom]` for
    /// the zoom row.
    fn labels(items: &[MenuItem]) -> Vec<String> {
        items
            .iter()
            .map(|i| match i {
                MenuItem::Action { label, .. } => label.clone(),
                MenuItem::Separator => "-".into(),
                MenuItem::Submenu { label, .. } => format!(">{label}"),
                MenuItem::Zoom { .. } => "[zoom]".into(),
            })
            .collect()
    }

    /// Whether each row of a panel shows an icon or a colour dot.
    fn glyphs(items: &[MenuItem]) -> Vec<bool> {
        items
            .iter()
            .filter_map(|i| match i {
                MenuItem::Action { icon, color, .. } | MenuItem::Submenu { icon, color, .. } => {
                    Some(icon.is_some() || color.is_some())
                }
                MenuItem::Separator | MenuItem::Zoom { .. } => None,
            })
            .collect()
    }

    #[test]
    fn entries_of_menus_with_icons_all_have_one() {
        // Edit entries, like the system's, have none; so do settings, whose choices
        // have marks. Colour submenus show the current colour instead.
        let plain = [C::Editable, C::AddressBar, C::Field, C::Setting];
        for entry in ENTRIES {
            let has = match entry.def {
                Def::Item { icon, .. } => icon.is_some(),
                Def::Submenu { icon, items, .. } => {
                    icon.is_some()
                        || matches!(items, Generator::GroupColors | Generator::WorkspaceColors)
                }
                Def::Inline(_) => continue,
            };
            assert_eq!(has, !plain.contains(&entry.context), "{entry:?}");
        }
    }

    #[test]
    fn labels_that_ask_for_more_end_with_an_ellipsis_character() {
        for entry in ENTRIES {
            if let Def::Item { label, .. } | Def::Submenu { label, .. } = entry.def {
                assert!(!label.contains("..."), "{label}");
            }
        }
        for (context, label) in [
            (C::Group, "Rename group…"),
            (C::Workspace, "Rename workspace…"),
            (C::Workspace, "Manage workspaces…"),
            (C::Workspace, "Delete workspace…"),
        ] {
            let built = build(&[context], &Facts::default(), &MenuData::default());
            assert!(labels(&built.items).contains(&label.to_string()), "{label}");
        }
    }

    #[test]
    fn a_menu_mixing_rows_with_and_without_icons_shows_none() {
        // A text field in a page, on a throwaway profile: edit entries and "Inspect".
        let built = build(
            &[C::Editable, C::Developer],
            &facts(&[("can_copy", true)]),
            &MenuData::default(),
        );
        assert!(glyphs(&built.items).iter().all(|g| !g), "{:?}", built.items);
        // A selection on a page keeps its icons, "Inspect" included.
        let built = build(
            &[C::Selection, C::Developer],
            &Facts::default(),
            &MenuData::default(),
        );
        assert!(glyphs(&built.items).iter().all(|g| *g), "{:?}", built.items);
    }

    #[test]
    fn colour_submenus_show_the_current_colour() {
        let data = MenuData {
            color: Some(Color::Green),
            ..MenuData::default()
        };
        let built = build(&[C::Group], &Facts::default(), &data);
        let color = built.items.iter().find_map(|i| match i {
            MenuItem::Submenu { label, color, .. } if label == "Color" => Some(*color),
            _ => None,
        });
        assert_eq!(color, Some(Some(Color::Green)));
        assert!(glyphs(&built.items).iter().all(|g| *g), "{:?}", built.items);
    }

    #[test]
    fn a_tab_menu_has_three_sections() {
        let built = build(
            &[C::Tab],
            &facts(&[("tab.web", true)]),
            &MenuData::default(),
        );
        assert_eq!(
            labels(&built.items),
            [
                "Open side by side",
                "Duplicate tab",
                "Copy address",
                "-",
                "Pin tab",
                "Keep tab active",
                "Add to new group",
                "-",
                "Close tab"
            ]
        );
    }

    #[test]
    fn every_built_in_predicate_parses() {
        for (entry, parsed) in ENTRIES.iter().zip(parsed()) {
            assert!(parsed.is_some(), "{entry:?}");
        }
    }

    #[test]
    fn every_label_placeholder_names_a_text_fact() {
        for entry in ENTRIES {
            let label = match entry.def {
                Def::Item { label, .. } | Def::Submenu { label, .. } => label,
                Def::Inline(_) => continue,
            };
            let mut rest = label;
            while let Some(start) = rest.find('{') {
                let end = rest[start..].find('}').expect("closed placeholder") + start;
                assert!(FACT_KEYS.contains(&&rest[start + 1..end]), "{label}");
                rest = &rest[end + 1..];
            }
        }
    }

    #[test]
    fn evaluates_predicates_over_facts() {
        let mut f = facts(&[("tab.pinned", true), ("tab.muted", false)]);
        f.set("setting.kind", "choice");
        let yes = |src: &str| parse(src).unwrap().eval(&f);
        assert!(yes("tab.pinned"));
        assert!(!yes("tab.muted"));
        assert!(!yes("tab.audible"), "unset facts are false");
        assert!(yes("tab.pinned && !tab.muted"));
        assert!(yes("tab.muted || tab.pinned"));
        assert!(!yes("!(tab.pinned || tab.muted)"));
        assert!(yes("setting.kind == choice"));
        assert!(yes("setting.kind != toggle"));
        assert!(yes("setting.kind in [toggle, 'choice']"));
        assert!(!yes("setting.kind in [toggle, range]"));
        assert!(yes("tab.pinned == true"));
        assert!(yes("always"));
        assert!(!yes("false"));
        // `&&` binds tighter than `||`.
        assert!(yes("tab.pinned || tab.muted && false"));
    }

    #[test]
    fn refuses_hostile_predicates() {
        let deep = format!(
            "{}tab.pinned{}",
            "(".repeat(MAX_DEPTH + 1),
            ")".repeat(MAX_DEPTH + 1)
        );
        let nots = format!("{}tab.pinned", "!".repeat(MAX_DEPTH + 1));
        let long = format!("tab.pinned{}", " ".repeat(MAX_PREDICATE_LEN));
        let many = vec!["tab.pinned"; MAX_TERMS + 1].join(" || ");
        let list = format!("setting.kind in [{}]", vec!["a"; MAX_TERMS + 1].join(","));
        for src in [
            "",
            "   ",
            "cookies",
            "Tab.Pinned",
            "tab.pinned &&",
            "tab.pinned & tab.muted",
            "tab.pinned tab.muted",
            "(tab.pinned",
            "tab.pinned)",
            "setting.kind ==",
            "setting.kind in toggle",
            "setting.kind in [toggle",
            "setting.kind in []",
            "setting.kind == 'open",
            "tab.pinned; rm -rf",
            "tab.pinned\u{202e}",
            "tab.pinned\n",
            "== toggle",
            &deep,
            &nots,
            &long,
            &many,
            &list,
        ] {
            assert!(parse(src).is_err(), "accepted {src:?}");
        }
    }

    #[test]
    fn nesting_up_to_the_limit_is_accepted() {
        let depth = MAX_DEPTH - 1;
        let src = format!("{}tab.pinned{}", "(".repeat(depth), ")".repeat(depth));
        assert_eq!(parse(&src), Ok(Expr::Fact("tab.pinned")));
    }

    #[test]
    fn tab_menu_follows_the_tab_state() {
        let mut f = facts(&[
            ("tab.web", true),
            ("tabs.others", true),
            ("workspaces.others", true),
            ("window.more_tabs", true),
        ]);
        let data = MenuData {
            workspaces: vec![WorkspaceChoice {
                id: 2,
                name: "Work".into(),
                color: Color::Green,
            }],
            ..Default::default()
        };
        let menu = build(&[C::Tab], &f, &data);
        assert_eq!(
            labels(&menu.items),
            [
                "Open side by side",
                "Duplicate tab",
                "Copy address",
                "-",
                "Pin tab",
                "Keep tab active",
                "Add to new group",
                ">Move to workspace",
                "Move to new window",
                "-",
                "Close other tabs",
                "Close tab"
            ]
        );
        f.set("tab.active", true)
            .set("tab.pinned", true)
            .set("tab.muted", true)
            .set("tab.keep_active", true);
        f.set("tabs.others", false)
            .set("workspaces.others", false)
            .set("window.more_tabs", false)
            .set("tab.web", false);
        let menu = build(&[C::Tab], &f, &data);
        assert_eq!(
            labels(&menu.items),
            ["Unpin tab", "Unmute tab", "Let tab sleep", "-", "Close tab"]
        );
    }

    #[test]
    fn a_menu_on_a_selection_names_how_many_tabs_it_acts_on() {
        let mut f = facts(&[
            ("tabs.selection", true),
            ("tabs.groupable", true),
            ("tab.web", true),
            ("tab.audible", true),
            ("tab.grouped", true),
            ("tabs.others", true),
            ("window.more_tabs", true),
        ]);
        f.set("tabs.count", "3");
        let menu = build(&[C::Tab], &f, &MenuData::default());
        assert_eq!(
            labels(&menu.items),
            [
                "Pin 3 tabs",
                "Mute 3 tabs",
                "Keep 3 tabs active",
                "New group with these tabs",
                "Remove from group",
                "Move 3 tabs to new window",
                "-",
                "Close other tabs",
                "Close 3 tabs"
            ]
        );
        // Two tabs can be shown side by side; all pinned, muted and kept, they offer
        // the way back; a private leader makes a private group.
        f.set("tabs.count", "2")
            .set("tabs.pair", true)
            .set("tab.pinned", true)
            .set("tab.muted", true)
            .set("tab.keep_active", true)
            .set("tab.private", true)
            .set("tab.grouped", false)
            .set("tabs.others", false);
        let menu = build(&[C::Tab], &f, &MenuData::default());
        assert_eq!(
            labels(&menu.items),
            [
                "Show side by side",
                "-",
                "Unpin 2 tabs",
                "Unmute 2 tabs",
                "Let 2 tabs sleep",
                "New private group with these tabs",
                "Move 2 tabs to new window",
                "-",
                "Close 2 tabs"
            ]
        );
    }

    #[test]
    fn session_entries_follow_private_tabs_groups_and_containers() {
        let private = facts(&[("tab.private", true)]);
        let menu = build(&[C::Tab], &private, &MenuData::default());
        let labels_of = |m: &Built| labels(&m.items);
        assert!(labels_of(&menu).contains(&"Add to new private group".to_string()));
        assert!(!labels_of(&menu).contains(&"Add to new group".to_string()));
        let menu = build(
            &[C::Group],
            &facts(&[("group.private", true)]),
            &MenuData::default(),
        );
        assert!(labels_of(&menu).contains(&"New private tab in group".to_string()));
        let menu = build(&[C::Group], &Facts::default(), &MenuData::default());
        assert!(labels_of(&menu).contains(&"New tab in group".to_string()));
        let row = build(&[C::NewTabRow], &Facts::default(), &MenuData::default());
        assert_eq!(
            labels_of(&row),
            [
                "New tab",
                "New private tab",
                "New private group",
                "New window",
                "-",
                "Reopen closed tab",
                "New workspace"
            ]
        );
        let data = MenuData {
            containers: vec![ContainerChoice {
                id: 2,
                name: "Work".into(),
                color: Color::Blue,
                locked: false,
            }],
            ..Default::default()
        };
        let row = build(&[C::NewTabRow], &facts(&[("containers", true)]), &data);
        assert!(labels_of(&row).contains(&">New tab in container".to_string()));
        assert!(
            row.actions
                .contains(&(A::TabNewInContainer, Param::Container(2)))
        );
    }

    #[test]
    fn item_ids_map_to_actions_and_parameters() {
        let f = facts(&[("workspaces.others", true), ("tab.active", true)]);
        let data = MenuData {
            workspaces: vec![
                WorkspaceChoice {
                    id: 7,
                    name: "Work".into(),
                    color: Color::Green,
                },
                WorkspaceChoice {
                    id: 9,
                    name: "Home".into(),
                    color: Color::Blue,
                },
            ],
            ..Default::default()
        };
        let menu = build(&[C::Tab], &f, &data);
        let Some(MenuItem::Submenu { items, .. }) = menu
            .items
            .iter()
            .find(|i| matches!(i, MenuItem::Submenu { .. }))
        else {
            panic!("no submenu");
        };
        let MenuItem::Action {
            id, label, color, ..
        } = &items[1]
        else {
            panic!()
        };
        assert_eq!((label.as_str(), *color), ("Home", Some(Color::Blue)));
        assert_eq!(
            menu.actions[*id as usize],
            (A::TabMoveToWorkspace, Param::Workspace(9))
        );
        // Ids are the positions in `actions`, in display order.
        let mut ids = Vec::new();
        fn collect(items: &[MenuItem], ids: &mut Vec<u32>) {
            for i in items {
                match i {
                    MenuItem::Action { id, .. } => ids.push(*id),
                    MenuItem::Submenu { items, .. } => collect(items, ids),
                    MenuItem::Separator | MenuItem::Zoom { .. } => {}
                }
            }
        }
        collect(&menu.items, &mut ids);
        assert_eq!(ids, (0..menu.actions.len() as u32).collect::<Vec<_>>());
    }

    #[test]
    fn page_menu_contexts_put_the_most_specific_first() {
        assert_eq!(page_contexts(&Facts::default(), false), [C::Page]);
        assert_eq!(
            page_contexts(&facts(&[("link", true), ("image", true)]), false),
            [C::Link, C::Image]
        );
        assert_eq!(
            page_contexts(&facts(&[("selection", true)]), true),
            [C::Selection, C::Developer]
        );
        // A text field has its own Copy: the selection context is not added again.
        assert_eq!(
            page_contexts(&facts(&[("selection", true), ("editable", true)]), false),
            [C::Editable]
        );
    }

    #[test]
    fn link_menu_opens_links_in_private_and_container_tabs() {
        let f = facts(&[("link", true), ("link.web", true)]);
        let menu = build(&page_contexts(&f, false), &f, &MenuData::default());
        let enabled: Vec<(String, bool)> = menu
            .items
            .iter()
            .filter_map(|i| match i {
                MenuItem::Action { label, enabled, .. } => Some((label.clone(), *enabled)),
                _ => None,
            })
            .collect();
        assert_eq!(
            enabled,
            [
                ("Open link in new tab".to_string(), true),
                ("Open link in private tab".to_string(), true),
                ("Download link".to_string(), true),
                ("Copy link address".to_string(), true),
            ]
        );
        // With containers, a submenu lists each one, locked ones marked.
        let f = facts(&[("link", true), ("link.web", true), ("containers", true)]);
        let data = MenuData {
            containers: vec![
                ContainerChoice {
                    id: 3,
                    name: "Work".into(),
                    color: Color::Blue,
                    locked: false,
                },
                ContainerChoice {
                    id: 5,
                    name: "Bank".into(),
                    color: Color::Green,
                    locked: true,
                },
            ],
            ..Default::default()
        };
        let menu = build(&page_contexts(&f, false), &f, &data);
        let Some(MenuItem::Submenu { label, items, .. }) = menu
            .items
            .iter()
            .find(|i| matches!(i, MenuItem::Submenu { .. }))
        else {
            panic!("no container submenu");
        };
        assert_eq!(label, "Open link in container tab");
        let MenuItem::Action {
            id, icon, color, ..
        } = &items[1]
        else {
            panic!()
        };
        assert_eq!((*icon, *color), (Some(MenuIcon::Lock), Some(Color::Green)));
        assert_eq!(
            menu.actions[*id as usize],
            (A::LinkOpenInContainerTab, Param::Container(5))
        );
        // A `javascript:` link can only be copied.
        let f = facts(&[("link", true)]);
        let menu = build(&page_contexts(&f, false), &f, &MenuData::default());
        assert_eq!(labels(&menu.items), ["Copy link address"]);
    }

    #[test]
    fn spelling_suggestions_come_first_in_text_fields() {
        let mut f = facts(&[
            ("editable", true),
            ("misspelled", true),
            ("can_paste", true),
        ]);
        f.set("search.engine", "DuckDuckGo");
        let data = MenuData {
            suggestions: vec!["their".into(), "there".into()],
            ..Default::default()
        };
        let menu = build(&page_contexts(&f, false), &f, &data);
        assert_eq!(
            &labels(&menu.items)[..4],
            ["their", "there", "Add to dictionary", "-"]
        );
        assert_eq!(
            menu.actions[1],
            (A::SpellingReplace, Param::Text("there".into()))
        );
        let none = build(&page_contexts(&f, false), &f, &MenuData::default());
        assert!(
            matches!(&none.items[0], MenuItem::Action { label, enabled: false, .. } if label == "No spelling suggestions")
        );
    }

    #[test]
    fn labels_take_text_facts() {
        let mut f = facts(&[("selection", true)]);
        f.set("search.engine", "Brave")
            .set("selection.text", shorten("  rust\n  menus ", 32));
        let menu = build(&[C::Selection], &f, &MenuData::default());
        assert_eq!(
            labels(&menu.items),
            ["Copy", "Search Brave for “rust menus”"]
        );
    }

    #[test]
    fn shortens_long_text_with_an_ellipsis() {
        assert_eq!(shorten("abc", 5), "abc");
        assert_eq!(shorten("abcdef", 5), "abcd…");
        assert_eq!(shorten("ab   cdef", 5), "ab c…");
        assert_eq!(shorten("ab cdef", 4), "ab…");
        assert_eq!(shorten("ééééé", 3), "éé…");
    }

    #[test]
    fn checks_and_radios_reflect_the_state() {
        let f = facts(&[("compact", true), ("theme.light", true)]);
        let menu = build(&[C::Sidebar], &f, &MenuData::default());
        let compact = menu.items.iter().find_map(|i| match i {
            MenuItem::Action { label, checked, .. } if label == "Compact sidebar" => Some(*checked),
            _ => None,
        });
        assert_eq!(compact, Some(Some(true)));
        let Some(MenuItem::Submenu { items, .. }) = menu
            .items
            .iter()
            .find(|i| matches!(i, MenuItem::Submenu { .. }))
        else {
            panic!()
        };
        let checked: Vec<_> = items
            .iter()
            .filter_map(|i| match i {
                MenuItem::Action {
                    label,
                    checked: Some(true),
                    radio: true,
                    ..
                } => Some(label.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(checked, ["Light"]);
    }

    #[test]
    fn empty_submenus_leave_no_stray_separators() {
        // A choice setting without options: its section is empty.
        let mut f = Facts::default();
        f.set("setting.kind", "choice");
        let menu = build(&[C::Setting], &f, &MenuData::default());
        assert_eq!(labels(&menu.items), ["Close settings"]);
    }

    #[test]
    fn profile_menu_offers_settings_history_a_workspace_theme_compact_sidebar_lock_everything_and_quit()
     {
        let menu = build(&[C::Profile], &Facts::default(), &MenuData::default());
        assert_eq!(
            labels(&menu.items),
            [
                "Settings",
                "History",
                "New workspace",
                ">Theme",
                "Compact sidebar",
                "-",
                "Lock everything",
                "Quit"
            ]
        );
    }

    #[test]
    fn container_picker_lists_containers_then_offers_a_new_one_and_their_settings() {
        let data = MenuData {
            containers: vec![ContainerChoice {
                id: 1,
                name: "Work".into(),
                color: Color::Blue,
                locked: false,
            }],
            ..MenuData::default()
        };
        let menu = build(
            &[C::ContainerPicker],
            &facts(&[("containers", true)]),
            &data,
        );
        assert_eq!(
            labels(&menu.items),
            [
                "Work",
                "-",
                "Workspace for Work",
                "-",
                "New container",
                "Manage containers…"
            ]
        );
        let empty = build(
            &[C::ContainerPicker],
            &Facts::default(),
            &MenuData::default(),
        );
        assert_eq!(
            labels(&empty.items),
            ["New container", "Manage containers…"]
        );
    }

    #[test]
    fn shows_shortcuts_from_the_keymap() {
        let menu = build(&[C::Sidebar], &Facts::default(), &MenuData::default());
        let shortcut = menu.items.iter().find_map(|i| match i {
            MenuItem::Action {
                label, shortcut, ..
            } if label == "New tab" => shortcut.clone(),
            _ => None,
        });
        assert_eq!(shortcut.as_deref(), Some("Ctrl+T"));
    }

    #[test]
    fn page_menu_offers_zoom_only_for_the_active_page() {
        let mut f = Facts::default();
        f.set("page.has_address", true).set("page.active", true);
        let active = build(&[C::Page], &f, &MenuData::default());
        assert_eq!(
            labels(&active.items).last().map(String::as_str),
            Some("[zoom]")
        );
        // The other page of a split view: the zoom commands would act on the active one.
        f.set("page.active", false);
        let other = build(&[C::Page], &f, &MenuData::default());
        assert!(!labels(&other.items).contains(&"[zoom]".to_string()));
    }

    #[test]
    fn zoom_row_shows_the_users_zoom_shortcuts() {
        let mut f = Facts::default();
        f.set("page.active", true);
        let menu = build(&[C::Page], &f, &MenuData::default());
        let Some(MenuItem::Zoom {
            zoom_out,
            reset,
            zoom_in,
        }) = menu
            .items
            .iter()
            .find(|i| matches!(i, MenuItem::Zoom { .. }))
        else {
            panic!("no zoom row: {:?}", labels(&menu.items));
        };
        // The default keymap's chords; the main keyboard's before the keypad's.
        assert_eq!(zoom_out.as_deref(), Some("Ctrl+-"));
        assert_eq!(reset.as_deref(), Some("Ctrl+0"));
        assert_eq!(zoom_in.as_deref(), Some("Ctrl++"));
        // The row takes no menu action: every action belongs to a row of its own.
        fn rows(items: &[MenuItem]) -> usize {
            items
                .iter()
                .map(|i| match i {
                    MenuItem::Action { .. } => 1,
                    MenuItem::Submenu { items, .. } => rows(items),
                    MenuItem::Separator | MenuItem::Zoom { .. } => 0,
                })
                .sum()
        }
        assert_eq!(menu.actions.len(), rows(&menu.items));
    }

    #[test]
    fn caps_the_number_of_items_at_the_native_id_range() {
        let data = MenuData {
            options: (0..MAX_ITEMS + 50)
                .map(|i| (i.to_string(), i.to_string()))
                .collect(),
            ..Default::default()
        };
        let mut f = Facts::default();
        f.set("setting.kind", "choice");
        let menu = build(&[C::Setting], &f, &data);
        assert_eq!(menu.actions.len(), MAX_ITEMS);
        let last = native_id(MAX_ITEMS as u32 - 1);
        assert_eq!(item_of_native(last), Some(MAX_ITEMS as u32 - 1));
        // Submenus take the ids after the items, up to MENU_ID_USER_LAST (28500).
        assert_eq!(native_submenu_id(0), Some(last + 1));
        assert_eq!(native_submenu_id(MAX_SUBMENUS - 1), Some(28499));
        assert_eq!(native_submenu_id(MAX_SUBMENUS), None);
        assert_eq!(item_of_native(28499), None);
    }

    #[test]
    fn only_enabled_existing_items_can_be_chosen() {
        let f = facts(&[("workspaces.others", true)]);
        let data = MenuData {
            workspaces: vec![WorkspaceChoice {
                id: 7,
                name: "Work".into(),
                color: Color::Green,
            }],
            ..Default::default()
        };
        let menu = build(&[C::Tab, C::NewTabRow], &f, &data);
        let position =
            |action: Action| menu.actions.iter().position(|(a, _)| *a == action).unwrap() as u32;
        assert!(is_enabled(&menu.items, position(A::TabPin)));
        assert!(
            is_enabled(&menu.items, position(A::TabMoveToWorkspace)),
            "inside a submenu"
        );
        assert!(
            !is_enabled(&menu.items, position(A::TabReopen)),
            "nothing to reopen"
        );
        assert!(!is_enabled(&menu.items, menu.actions.len() as u32));
    }

    #[test]
    fn maps_native_ids_back_only_inside_the_range() {
        assert_eq!(item_of_native(NATIVE_ID_FIRST), Some(0));
        assert_eq!(item_of_native(NATIVE_ID_FIRST - 1), None);
        assert_eq!(item_of_native(NATIVE_ID_FIRST + MAX_ITEMS as i32), None);
        assert_eq!(item_of_native(i32::MIN), None);
        assert_eq!(item_of_native(110), None, "CEF's own copy command");
    }

    #[test]
    fn targets_from_the_ui_page_are_strict() {
        let parse = |json: &str| serde_json::from_str::<MenuTarget>(json);
        assert_eq!(
            parse(r#"{"kind":"tab","id":3}"#).unwrap(),
            MenuTarget::Tab { id: 3 }
        );
        assert!(parse(r#"{"kind":"tab"}"#).is_err());
        assert!(
            parse(r#"{"kind":"tab","id":3,"url":"x"}"#).is_err(),
            "unknown fields"
        );
        assert!(
            parse(r#"{"kind":"page"}"#).is_err(),
            "pages are reported by CEF only"
        );
        assert!(parse(r#"{"kind":"TAB","id":3}"#).is_err());
        let setting = |options: usize, text: usize| MenuTarget::Setting {
            key: "search".into(),
            label: "x".repeat(text),
            setting: SettingKind::Choice,
            on: false,
            choice: String::new(),
            options: (0..options)
                .map(|i| SettingOption {
                    value: i.to_string(),
                    label: "o".into(),
                })
                .collect(),
            resettable: false,
        };
        assert!(
            setting(MAX_SETTING_OPTIONS, MAX_SETTING_TEXT)
                .validate()
                .is_ok()
        );
        assert!(setting(MAX_SETTING_OPTIONS + 1, 1).validate().is_err());
        assert!(setting(1, MAX_SETTING_TEXT + 1).validate().is_err());
    }

    #[test]
    fn setting_targets_describe_their_menu() {
        let target = MenuTarget::Setting {
            key: "search".into(),
            label: "Search engine".into(),
            setting: SettingKind::Choice,
            on: false,
            choice: "brave".into(),
            options: vec![
                SettingOption {
                    value: "duck_duck_go".into(),
                    label: "DuckDuckGo".into(),
                },
                SettingOption {
                    value: "brave".into(),
                    label: "Brave".into(),
                },
            ],
            resettable: false,
        };
        let (mut f, mut data) = (Facts::default(), MenuData::default());
        let contexts = target.describe(&mut f, &mut data);
        let menu = build(&contexts, &f, &data);
        assert_eq!(
            labels(&menu.items),
            ["DuckDuckGo", "Brave", "-", "Close settings"]
        );
        assert!(matches!(
            &menu.items[1],
            MenuItem::Action {
                checked: Some(true),
                radio: true,
                ..
            }
        ));
        assert_eq!(
            menu.actions[1],
            (A::SettingChoose, Param::Text("brave".into()))
        );
    }

    #[test]
    fn all_lists_every_context_in_declaration_order() {
        // No catch-all arm: a new context does not compile here until it has a
        // position, which reminds whoever adds it to put it in `Context::ALL` too.
        for (i, context) in Context::ALL.into_iter().enumerate() {
            let position = match context {
                C::Page => 0,
                C::Link => 1,
                C::Image => 2,
                C::Media => 3,
                C::Selection => 4,
                C::Editable => 5,
                C::Developer => 6,
                C::Divider => 7,
                C::Tab => 8,
                C::Group => 9,
                C::Workspace => 10,
                C::Switcher => 11,
                C::NewTabRow => 12,
                C::Sidebar => 13,
                C::Profile => 14,
                C::ContainerPicker => 15,
                C::AddressBar => 16,
                C::Field => 17,
                C::Settings => 18,
                C::Setting => 19,
                C::Download => 20,
                C::Downloads => 21,
            };
            assert_eq!(position, i, "{context:?}");
        }
    }

    #[test]
    fn context_names_are_unique() {
        let all = [
            C::Page,
            C::Link,
            C::Image,
            C::Media,
            C::Selection,
            C::Editable,
            C::Developer,
            C::Divider,
            C::Tab,
            C::Group,
            C::Workspace,
            C::Switcher,
            C::NewTabRow,
            C::Sidebar,
            C::Profile,
            C::ContainerPicker,
            C::AddressBar,
            C::Field,
            C::Settings,
            C::Setting,
            C::Download,
            C::Downloads,
        ];
        let names: std::collections::HashSet<_> = all.iter().map(|c| c.name()).collect();
        assert_eq!(names.len(), all.len());
    }

    fn plugin_entry(context: Context, command: &str, when: &str, receives: &[&str]) -> PluginEntry {
        PluginEntry {
            context,
            command: command.to_string(),
            title: format!("Title {{search.engine}} {command}"),
            when: parse(when).unwrap(),
            receives: receives.iter().map(|r| r.to_string()).collect(),
        }
    }

    fn plugin_menu(id: &str, entries: Vec<PluginEntry>) -> PluginMenu {
        PluginMenu {
            plugin: id.to_string(),
            name: format!("Plugin {id}"),
            entries,
        }
    }

    fn link_facts() -> Facts {
        let mut f = facts(&[("link", true), ("link.web", true)]);
        f.set("search.engine", "Engine");
        f
    }

    #[test]
    fn plugin_entries_follow_the_built_in_ones_in_a_section_per_plugin() {
        let data = MenuData {
            plugins: vec![
                plugin_menu(
                    "a",
                    vec![plugin_entry(C::Link, "save", "link.web", &["link.url"])],
                ),
                plugin_menu("b", vec![plugin_entry(C::Link, "share", "true", &[])]),
            ],
            ..MenuData::default()
        };
        let built = build(&[C::Link], &link_facts(), &data);
        let shown = labels(&built.items);
        let first_plugin = shown.iter().position(|l| l.starts_with("Title")).unwrap();
        // Every built-in entry comes first; each plugin opens a section of its own.
        assert!(
            shown[..first_plugin]
                .iter()
                .all(|l| !l.starts_with("Title"))
        );
        assert_eq!(
            &shown[first_plugin - 1..],
            [
                "-",
                "Title {search.engine} save",
                "-",
                "Title {search.engine} share"
            ]
        );
        // The title is shown as written, never filled in with facts.
        let (action, param) = &built.actions[built.actions.len() - 2];
        assert_eq!(*action, Action::PluginCommand);
        assert_eq!(
            *param,
            Param::Plugin(PluginChoice {
                plugin: "a".into(),
                command: "save".into(),
                receives: vec!["link.url".into()],
            })
        );
    }

    #[test]
    fn plugin_entries_show_only_in_their_context_and_when_their_predicate_holds() {
        let data = MenuData {
            plugins: vec![plugin_menu(
                "a",
                vec![
                    plugin_entry(C::Image, "image", "true", &[]),
                    plugin_entry(C::Link, "never", "false", &[]),
                    plugin_entry(C::Link, "pinned", "tab.pinned", &[]),
                    plugin_entry(C::Tab, "tab", "true", &[]),
                ],
            )],
            ..MenuData::default()
        };
        let built = build(&[C::Link], &link_facts(), &data);
        assert!(
            built
                .actions
                .iter()
                .all(|(a, _)| *a != Action::PluginCommand),
            "{:?}",
            labels(&built.items)
        );
        let built = build(&[C::Tab], &Facts::default(), &data);
        assert_eq!(
            built
                .actions
                .iter()
                .filter(|(a, _)| *a == Action::PluginCommand)
                .count(),
            1
        );
    }

    #[test]
    fn more_than_two_entries_of_a_plugin_move_into_a_submenu_named_after_it() {
        let entries = |n: usize| {
            (0..n)
                .map(|i| plugin_entry(C::Page, &format!("c{i}"), "true", &[]))
                .collect::<Vec<_>>()
        };
        for n in 1..=PLUGIN_TOP_LEVEL {
            let data = MenuData {
                plugins: vec![plugin_menu("a", entries(n))],
                ..MenuData::default()
            };
            let built = build(&[C::Page], &Facts::default(), &data);
            let shown = labels(&built.items);
            assert_eq!(shown.iter().filter(|l| l.starts_with("Title")).count(), n);
        }
        let data = MenuData {
            plugins: vec![plugin_menu("a", entries(PLUGIN_TOP_LEVEL + 1))],
            ..MenuData::default()
        };
        let built = build(&[C::Page], &Facts::default(), &data);
        let shown = labels(&built.items);
        assert_eq!(shown.last().unwrap(), ">Plugin a");
        assert!(!shown.iter().any(|l| l.starts_with("Title")));
        let Some(MenuItem::Submenu { items, .. }) = built.items.last() else {
            panic!("no submenu");
        };
        assert_eq!(items.len(), PLUGIN_TOP_LEVEL + 1);
    }

    #[test]
    fn a_menu_without_plugin_data_shows_no_plugin_entry() {
        // A private tab's menu gets `MenuData::plugins` empty.
        let built = build(
            &[C::Link, C::Page, C::Tab],
            &link_facts(),
            &MenuData::default(),
        );
        assert!(
            built
                .actions
                .iter()
                .all(|(a, _)| *a != Action::PluginCommand)
        );
    }

    fn all_fields() -> Vec<String> {
        [
            "link.url",
            "selection.text",
            "page.url",
            "tab.id",
            "image.url",
        ]
        .map(String::from)
        .to_vec()
    }

    #[test]
    fn a_command_gets_only_the_fields_it_receives() {
        let offered = Offered {
            link_url: Some("https://example.org/link"),
            selection_text: Some("some words"),
            page_url: Some("https://example.org/page"),
            tab_id: Some(7),
            image_url: Some("https://example.org/a.png"),
        };
        assert_eq!(command_context(&[], &offered), CommandContext::default());
        let link = command_context(&["link.url".to_string()], &offered);
        assert_eq!(link.link_url.unwrap().as_str(), "https://example.org/link");
        assert!(link.selection_text.is_none() && link.page_url.is_none());
        assert!(link.tab_id.is_none() && link.image_url.is_none());
        let all = command_context(&all_fields(), &offered);
        assert_eq!(all.selection_text.unwrap().as_str(), "some words");
        assert_eq!(all.page_url.unwrap().as_str(), "https://example.org/page");
        assert_eq!(all.tab_id, Some(7));
        assert_eq!(all.image_url.unwrap().as_str(), "https://example.org/a.png");
        // Fields the subject does not offer stay absent, whatever the entry declares.
        assert_eq!(
            command_context(&all_fields(), &Offered::default()),
            CommandContext::default()
        );
        // Names are matched exactly.
        let odd = ["LINK.URL", "link.url ", "link", "*"].map(String::from);
        assert_eq!(command_context(&odd, &offered), CommandContext::default());
    }

    #[test]
    fn a_command_gets_only_web_addresses_never_cut() {
        let long = format!("https://example.org/{}", "a".repeat(ipc::limits::MAX_URL));
        for url in [
            "javascript:alert(1)",
            "data:image/png;base64,AAAA",
            "blob:https://example.org/1",
            "file:///etc/passwd",
            "chrome://settings",
            "HTTPS://EXAMPLE.ORG/",
            "",
            long.as_str(),
        ] {
            let offered = Offered {
                link_url: Some(url),
                page_url: Some(url),
                image_url: Some(url),
                ..Offered::default()
            };
            assert_eq!(
                command_context(&all_fields(), &offered),
                CommandContext::default(),
                "{url:.40}"
            );
        }
    }

    #[test]
    fn a_long_selection_is_cut_and_a_blank_one_is_left_out() {
        let long = "x".repeat(ipc::limits::MAX_SELECTION_TEXT + 10);
        let offered = Offered {
            selection_text: Some(&long),
            ..Offered::default()
        };
        let cut = command_context(&all_fields(), &offered)
            .selection_text
            .unwrap();
        assert!(cut.as_str().len() <= ipc::limits::MAX_SELECTION_TEXT);
        let blank = Offered {
            selection_text: Some(" \n\t "),
            ..Offered::default()
        };
        assert!(
            command_context(&all_fields(), &blank)
                .selection_text
                .is_none()
        );
    }
}
