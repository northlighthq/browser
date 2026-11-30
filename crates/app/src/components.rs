//! The declarative component model (`docs/plugins.md`, section 10.2) and the first
//! contribution point that uses it: the sections of the shield card.
//!
//! A section is a tree of nodes from a fixed vocabulary (stacks, text, badges, meters,
//! lists, toggles, buttons), validated here before the UI page renders it with its own
//! components. Nothing in a tree is HTML, script, a style or a URL: text is plain text,
//! colours are semantic tones, and every interactive node only names a key that comes
//! back to the browser when it is used. The browser's own sections are registered and
//! validated exactly as a plugin's will be, so the model is exercised before any plugin
//! exists (there is no plugin runtime yet, ADR 0005). What a section may receive about
//! the site is listed in its contribution and gated by capabilities (section 7.1).
//!
//! The lock card has no contribution point: the connection and the site's data are a
//! security indicator, which plugins never contribute to (section 10.1).

use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fmt;

/// Most nodes in one tree.
pub const MAX_NODES: usize = 500;
/// Deepest nesting of a tree (the root is depth 1).
pub const MAX_DEPTH: usize = 12;
/// Longest text of one node, in characters.
pub const MAX_TEXT: usize = 2000;
/// Longest key or section id, in characters.
pub const MAX_KEY: usize = 64;
/// Longest section title, in characters.
pub const MAX_TITLE: usize = 64;
/// Most sections one plugin contributes to one point.
pub const MAX_PLUGIN_SECTIONS: usize = 2;

/// A semantic colour, mapped by the UI page to its theme tokens.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "snake_case")]
pub enum Tone {
    Neutral,
    Accent,
    Positive,
    Warning,
    Danger,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    Row,
    Column,
}

/// Spacing from the interface's fixed scale.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "snake_case")]
pub enum Gap {
    None,
    Small,
    Medium,
    Large,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "snake_case")]
pub enum TextSize {
    Small,
    Body,
}

/// One node of a component tree.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Node {
    Stack {
        direction: Direction,
        gap: Gap,
        children: Vec<Node>,
    },
    Divider,
    Text {
        text: String,
        tone: Tone,
        size: TextSize,
    },
    Badge {
        text: String,
        tone: Tone,
    },
    /// A labelled bar: `value` out of `max`, with short tags after the label.
    Meter {
        label: String,
        value: f64,
        max: f64,
        tone: Tone,
        tags: Vec<String>,
    },
    List {
        items: Vec<ListItem>,
    },
    /// A switch; using it sends its key and new state.
    Toggle {
        key: String,
        label: String,
        note: String,
        on: bool,
        enabled: bool,
    },
    /// A button; using it sends its key.
    Button {
        key: String,
        label: String,
        tone: Tone,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
pub struct ListItem {
    pub key: String,
    pub children: Vec<Node>,
}

/// Why a tree or a contribution is refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ComponentError {
    TooManyNodes,
    TooDeep,
    TextTooLong,
    UnsafeText,
    BadKey(String),
    DuplicateKey(String),
    BadNumber,
    BadId(String),
    DuplicateId(String),
    BadTitle,
    MissingCapability(Capability),
    TooManySections,
    NoPluginRuntime,
    NotInteractive(String),
}

impl fmt::Display for ComponentError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooManyNodes => write!(f, "more than {MAX_NODES} nodes"),
            Self::TooDeep => write!(f, "nested deeper than {MAX_DEPTH} levels"),
            Self::TextTooLong => write!(f, "a text longer than {MAX_TEXT} characters"),
            Self::UnsafeText => write!(f, "a text with control or bidi characters"),
            Self::BadKey(k) => write!(f, "invalid key {k:?}"),
            Self::DuplicateKey(k) => write!(f, "key {k:?} used twice"),
            Self::BadNumber => write!(f, "a meter value that is not finite or out of range"),
            Self::BadId(id) => write!(f, "invalid section id {id:?}"),
            Self::DuplicateId(id) => write!(f, "section {id:?} registered twice"),
            Self::BadTitle => write!(f, "a section title that is empty, too long or unsafe"),
            Self::MissingCapability(c) => write!(f, "the {} capability is not granted", c.name()),
            Self::TooManySections => {
                write!(
                    f,
                    "more than {MAX_PLUGIN_SECTIONS} sections from one plugin"
                )
            }
            Self::NoPluginRuntime => write!(f, "plugin sections cannot be used yet"),
            Self::NotInteractive(k) => write!(f, "no toggle or button {k:?} in the section"),
        }
    }
}

/// Whether `text` may be shown as is: no control, bidi or zero-width characters, which
/// could hide or reorder what the user reads.
fn safe_text(text: &str) -> bool {
    !text.chars().any(|c| {
        c.is_control()
            || matches!(c,
                '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{2069}'
                | '\u{FEFF}' | '\u{061C}')
    })
}

fn check_text(text: &str) -> Result<(), ComponentError> {
    if text.chars().count() > MAX_TEXT {
        return Err(ComponentError::TextTooLong);
    }
    if !safe_text(text) {
        return Err(ComponentError::UnsafeText);
    }
    Ok(())
}

/// Keys and ids: 1 to 64 of `a-z`, `0-9`, `_`, `-` and `.`.
fn valid_key(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= MAX_KEY
        && key.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-' | b'.')
        })
}

/// Checks a tree against the limits of section 10.2 and returns the keys of its toggles
/// and buttons, which are the only keys that can come back from it.
pub fn validate(root: &Node) -> Result<HashSet<String>, ComponentError> {
    let mut nodes = 0;
    let mut keys = HashSet::new();
    let mut interactive = HashSet::new();
    walk(root, 1, &mut nodes, &mut keys, &mut interactive)?;
    Ok(interactive)
}

/// Records key `k` of a tree: valid, unique, and among the keys that can come back when
/// `active`.
fn claim(
    k: &str,
    active: bool,
    keys: &mut HashSet<String>,
    interactive: &mut HashSet<String>,
) -> Result<(), ComponentError> {
    if !valid_key(k) {
        return Err(ComponentError::BadKey(k.chars().take(MAX_KEY).collect()));
    }
    if !keys.insert(k.to_string()) {
        return Err(ComponentError::DuplicateKey(k.to_string()));
    }
    if active {
        interactive.insert(k.to_string());
    }
    Ok(())
}

fn walk(
    node: &Node,
    depth: usize,
    nodes: &mut usize,
    keys: &mut HashSet<String>,
    interactive: &mut HashSet<String>,
) -> Result<(), ComponentError> {
    *nodes += 1;
    if *nodes > MAX_NODES {
        return Err(ComponentError::TooManyNodes);
    }
    if depth > MAX_DEPTH {
        return Err(ComponentError::TooDeep);
    }
    match node {
        Node::Stack { children, .. } => {
            for child in children {
                walk(child, depth + 1, nodes, keys, interactive)?;
            }
        }
        Node::Divider => {}
        Node::Text { text, .. } | Node::Badge { text, .. } => check_text(text)?,
        Node::Meter {
            label,
            value,
            max,
            tags,
            ..
        } => {
            check_text(label)?;
            for tag in tags {
                check_text(tag)?;
            }
            if !value.is_finite() || !max.is_finite() || *max <= 0.0 || *value < 0.0 || value > max
            {
                return Err(ComponentError::BadNumber);
            }
        }
        Node::List { items } => {
            for item in items {
                claim(&item.key, false, keys, interactive)?;
                for child in &item.children {
                    walk(child, depth + 1, nodes, keys, interactive)?;
                }
            }
        }
        Node::Toggle {
            key: k,
            label,
            note,
            ..
        } => {
            claim(k, true, keys, interactive)?;
            check_text(label)?;
            check_text(note)?;
        }
        Node::Button { key: k, label, .. } => {
            claim(k, true, keys, interactive)?;
            check_text(label)?;
        }
    }
    Ok(())
}

/// Capabilities a section contribution can ask for (`docs/plugins.md`, section 7.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Capability {
    /// The origin (scheme, host, port) of the active tab. Graded High.
    TabsOrigins,
    /// What blocking did on the active page: counts per request type and the blocked
    /// hosts. Graded High: blocked hosts are browsing data.
    ShieldRead,
}

impl Capability {
    pub fn name(self) -> &'static str {
        match self {
            Self::TabsOrigins => "tabs.origins",
            Self::ShieldRead => "shield.read",
        }
    }
}

/// What a section is given about the site, each behind a capability.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SiteField {
    /// The page's host, never its path or query.
    Host,
    /// Requests blocked on the page, in total and per request type.
    BlockedCounts,
    /// The blocked hosts with their request counts.
    BlockedHosts,
}

impl SiteField {
    /// The capabilities the field needs.
    pub fn requires(self) -> &'static [Capability] {
        match self {
            Self::Host => &[Capability::TabsOrigins],
            Self::BlockedCounts => &[Capability::ShieldRead],
            Self::BlockedHosts => &[Capability::ShieldRead, Capability::TabsOrigins],
        }
    }
}

/// Who contributes a section.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Owner {
    Browser,
    /// A plugin, by its id and the name its frame shows.
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "registered by the plugin host, which does not exist yet (ADR 0005); the tests register plugin sections"
        )
    )]
    Plugin {
        id: String,
        name: String,
    },
}

/// A section of the shield card.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Section {
    /// `browser.<name>` for the browser's own, `<plugin id>.<name>` for a plugin's.
    pub id: String,
    pub owner: Owner,
    pub title: String,
    /// Position among the sections of the same owner; the browser's come first.
    pub order: i32,
    /// What it receives about the site; each field needs its capabilities granted.
    pub receives: Vec<SiteField>,
    /// Shown folded until the user opens it.
    pub folded: bool,
}

/// The sections registered for the shield card.
#[derive(Debug, Default)]
pub struct Sections {
    sections: Vec<Section>,
}

impl Sections {
    /// Registers `section`, whose owner holds `granted`. Refuses bad ids and titles, an id
    /// already taken, an id outside the owner's namespace, fields whose capabilities are
    /// not granted and more than [`MAX_PLUGIN_SECTIONS`] sections from one plugin.
    pub fn register(
        &mut self,
        section: Section,
        granted: &[Capability],
    ) -> Result<(), ComponentError> {
        let bad_id = || ComponentError::BadId(section.id.chars().take(MAX_KEY).collect());
        if !valid_key(&section.id) {
            return Err(bad_id());
        }
        match &section.owner {
            Owner::Browser => {
                if !section.id.starts_with("browser.") {
                    return Err(bad_id());
                }
            }
            Owner::Plugin { id, name } => {
                let prefix = format!("{id}.");
                if !valid_key(id)
                    || id.starts_with("browser")
                    || !section.id.starts_with(&prefix)
                    || section.id.len() == prefix.len()
                {
                    return Err(bad_id());
                }
                if name.trim().is_empty() || name.chars().count() > MAX_TITLE || !safe_text(name) {
                    return Err(ComponentError::BadTitle);
                }
                for field in &section.receives {
                    if let Some(missing) = field.requires().iter().find(|c| !granted.contains(c)) {
                        return Err(ComponentError::MissingCapability(*missing));
                    }
                }
                let own = self
                    .sections
                    .iter()
                    .filter(|s| matches!(&s.owner, Owner::Plugin { id: other, .. } if other == id))
                    .count();
                if own >= MAX_PLUGIN_SECTIONS {
                    return Err(ComponentError::TooManySections);
                }
            }
        }
        if section.title.trim().is_empty()
            || section.title.chars().count() > MAX_TITLE
            || !safe_text(&section.title)
        {
            return Err(ComponentError::BadTitle);
        }
        if self.sections.iter().any(|s| s.id == section.id) {
            return Err(ComponentError::DuplicateId(section.id));
        }
        self.sections.push(section);
        Ok(())
    }

    /// The sections in the order the card shows them: the browser's first, then each
    /// plugin's, by `order` and then id.
    pub fn ordered(&self) -> Vec<&Section> {
        let mut all: Vec<&Section> = self.sections.iter().collect();
        all.sort_by(|a, b| {
            let rank = |s: &Section| matches!(s.owner, Owner::Plugin { .. });
            (rank(a), a.order, &a.id).cmp(&(rank(b), b.order, &b.id))
        });
        all
    }
}

/// What a page offers sections; each section gets only the fields it receives.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SiteFacts {
    pub host: String,
    pub blocked: u32,
    /// Request type and count.
    pub kinds: Vec<(String, u32)>,
    /// Host and count.
    pub hosts: Vec<(String, u32)>,
}

/// The facts a section receives: everything it does not list is left empty.
pub fn facts_for(section: &Section, facts: &SiteFacts) -> SiteFacts {
    let has = |f: SiteField| section.receives.contains(&f);
    SiteFacts {
        host: if has(SiteField::Host) {
            facts.host.clone()
        } else {
            String::new()
        },
        blocked: if has(SiteField::BlockedCounts) {
            facts.blocked
        } else {
            0
        },
        kinds: if has(SiteField::BlockedCounts) {
            facts.kinds.clone()
        } else {
            Vec::new()
        },
        hosts: if has(SiteField::BlockedHosts) {
            facts.hosts.clone()
        } else {
            Vec::new()
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(t: &str) -> Node {
        Node::Text {
            text: t.to_string(),
            tone: Tone::Neutral,
            size: TextSize::Body,
        }
    }

    fn toggle(key: &str) -> Node {
        Node::Toggle {
            key: key.to_string(),
            label: "Label".into(),
            note: String::new(),
            on: true,
            enabled: true,
        }
    }

    fn column(children: Vec<Node>) -> Node {
        Node::Stack {
            direction: Direction::Column,
            gap: Gap::Small,
            children,
        }
    }

    fn plugin_section(plugin: &str, name: &str, receives: Vec<SiteField>) -> Section {
        Section {
            id: format!("{plugin}.{name}"),
            owner: Owner::Plugin {
                id: plugin.into(),
                name: "Example".into(),
            },
            title: "Example".into(),
            order: 0,
            receives,
            folded: false,
        }
    }

    #[test]
    fn a_valid_tree_returns_the_keys_that_can_come_back() {
        let tree = column(vec![
            text("Hello"),
            toggle("block"),
            Node::Button {
                key: "reset".into(),
                label: "Reset".into(),
                tone: Tone::Danger,
            },
            Node::List {
                items: vec![ListItem {
                    key: "row-1".into(),
                    children: vec![text("x")],
                }],
            },
        ]);
        let keys = validate(&tree).unwrap();
        assert_eq!(
            keys,
            HashSet::from(["block".to_string(), "reset".to_string()])
        );
    }

    #[test]
    fn trees_beyond_the_limits_are_refused() {
        let wide = column((0..MAX_NODES).map(|_| Node::Divider).collect());
        assert_eq!(validate(&wide), Err(ComponentError::TooManyNodes));
        let mut deep = Node::Divider;
        for _ in 0..MAX_DEPTH {
            deep = column(vec![deep]);
        }
        assert_eq!(validate(&deep), Err(ComponentError::TooDeep));
        assert_eq!(
            validate(&text(&"x".repeat(MAX_TEXT + 1))),
            Err(ComponentError::TextTooLong)
        );
        assert!(validate(&text(&"x".repeat(MAX_TEXT))).is_ok());
    }

    #[test]
    fn hostile_text_is_refused() {
        for t in [
            "a\u{202e}b",
            "line\nbreak",
            "zero\u{200b}width",
            "nul\0",
            "bom\u{feff}",
        ] {
            assert_eq!(validate(&text(t)), Err(ComponentError::UnsafeText), "{t:?}");
        }
        // Markup is only text: it is shown as typed, never parsed.
        assert!(validate(&text("<img src=x onerror=alert(1)>")).is_ok());
    }

    #[test]
    fn keys_must_be_plain_and_unique() {
        for bad in ["", "UPPER", "with space", "../x", &"k".repeat(65), "é"] {
            assert!(
                matches!(validate(&toggle(bad)), Err(ComponentError::BadKey(_))),
                "{bad:?}"
            );
        }
        let twice = column(vec![toggle("a"), toggle("a")]);
        assert_eq!(
            validate(&twice),
            Err(ComponentError::DuplicateKey("a".into()))
        );
    }

    #[test]
    fn meters_need_finite_values_within_their_maximum() {
        let meter = |value: f64, max: f64| Node::Meter {
            label: "host".into(),
            value,
            max,
            tone: Tone::Accent,
            tags: Vec::new(),
        };
        assert!(validate(&meter(3.0, 4.0)).is_ok());
        for (v, m) in [
            (f64::NAN, 1.0),
            (1.0, f64::INFINITY),
            (-1.0, 1.0),
            (2.0, 1.0),
            (0.0, 0.0),
        ] {
            assert_eq!(
                validate(&meter(v, m)),
                Err(ComponentError::BadNumber),
                "{v} {m}"
            );
        }
    }

    #[test]
    fn trees_from_json_reject_unknown_kinds() {
        assert!(serde_json::from_str::<Node>(r#"{"kind":"html","html":"<b>x</b>"}"#).is_err());
        assert!(serde_json::from_str::<Node>(r#"{"kind":"text","text":"x"}"#).is_err());
        let ok: Node =
            serde_json::from_str(r#"{"kind":"badge","text":"3","tone":"warning"}"#).unwrap();
        assert!(validate(&ok).is_ok());
    }

    #[test]
    fn the_browser_registers_only_browser_ids() {
        let mut sections = Sections::default();
        let section = |id: &str| Section {
            id: id.into(),
            owner: Owner::Browser,
            title: "Title".into(),
            order: 0,
            receives: vec![SiteField::BlockedHosts],
            folded: false,
        };
        assert!(sections.register(section("browser.hosts"), &[]).is_ok());
        assert_eq!(
            sections.register(section("browser.hosts"), &[]),
            Err(ComponentError::DuplicateId("browser.hosts".into()))
        );
        assert!(matches!(
            sections.register(section("hosts"), &[]),
            Err(ComponentError::BadId(_))
        ));
    }

    #[test]
    fn plugins_stay_in_their_namespace_and_after_the_browser() {
        let mut sections = Sections::default();
        // Impersonating the browser or another plugin.
        let mut fake = plugin_section("evil", "x", Vec::new());
        fake.id = "browser.hosts".into();
        assert!(matches!(
            sections.register(fake, &[]),
            Err(ComponentError::BadId(_))
        ));
        let mut other = plugin_section("evil", "x", Vec::new());
        other.id = "notes.x".into();
        assert!(matches!(
            sections.register(other, &[]),
            Err(ComponentError::BadId(_))
        ));
        let browserish = plugin_section("browser2", "x", Vec::new());
        assert!(matches!(
            sections.register(browserish, &[]),
            Err(ComponentError::BadId(_))
        ));
        // A plugin section sorts after the browser's, whatever its order.
        let mut first = plugin_section("notes", "a", Vec::new());
        first.order = i32::MIN;
        sections.register(first, &[]).unwrap();
        sections
            .register(
                Section {
                    id: "browser.hosts".into(),
                    owner: Owner::Browser,
                    title: "Blocked hosts".into(),
                    order: 10,
                    receives: Vec::new(),
                    folded: false,
                },
                &[],
            )
            .unwrap();
        let ids: Vec<&str> = sections.ordered().iter().map(|s| s.id.as_str()).collect();
        assert_eq!(ids, ["browser.hosts", "notes.a"]);
    }

    #[test]
    fn plugin_fields_need_their_capabilities() {
        let mut sections = Sections::default();
        assert_eq!(
            sections.register(
                plugin_section("notes", "a", vec![SiteField::BlockedHosts]),
                &[Capability::ShieldRead]
            ),
            Err(ComponentError::MissingCapability(Capability::TabsOrigins))
        );
        assert_eq!(
            sections.register(plugin_section("notes", "a", vec![SiteField::Host]), &[]),
            Err(ComponentError::MissingCapability(Capability::TabsOrigins))
        );
        assert!(
            sections
                .register(
                    plugin_section("notes", "a", vec![SiteField::BlockedHosts]),
                    &[Capability::ShieldRead, Capability::TabsOrigins]
                )
                .is_ok()
        );
    }

    #[test]
    fn a_plugin_contributes_at_most_two_sections() {
        let mut sections = Sections::default();
        sections
            .register(plugin_section("notes", "a", Vec::new()), &[])
            .unwrap();
        sections
            .register(plugin_section("notes", "b", Vec::new()), &[])
            .unwrap();
        assert_eq!(
            sections.register(plugin_section("notes", "c", Vec::new()), &[]),
            Err(ComponentError::TooManySections)
        );
        // Another plugin is counted separately.
        assert!(
            sections
                .register(plugin_section("other", "a", Vec::new()), &[])
                .is_ok()
        );
    }

    #[test]
    fn hostile_titles_and_frame_names_are_refused() {
        let mut sections = Sections::default();
        let mut bidi = plugin_section("notes", "a", Vec::new());
        bidi.title = "Safe\u{202e}".into();
        assert_eq!(sections.register(bidi, &[]), Err(ComponentError::BadTitle));
        let mut blank = plugin_section("notes", "a", Vec::new());
        blank.owner = Owner::Plugin {
            id: "notes".into(),
            name: "   ".into(),
        };
        assert_eq!(sections.register(blank, &[]), Err(ComponentError::BadTitle));
        let mut long = plugin_section("notes", "a", Vec::new());
        long.title = "t".repeat(MAX_TITLE + 1);
        assert_eq!(sections.register(long, &[]), Err(ComponentError::BadTitle));
    }

    #[test]
    fn a_section_receives_only_the_fields_it_lists() {
        let facts = SiteFacts {
            host: "site.test".into(),
            blocked: 4,
            kinds: vec![("script".into(), 4)],
            hosts: vec![("ads.test".into(), 4)],
        };
        let counts_only = plugin_section("notes", "a", vec![SiteField::BlockedCounts]);
        let given = facts_for(&counts_only, &facts);
        assert_eq!(given.blocked, 4);
        assert!(given.host.is_empty() && given.hosts.is_empty());
        let nothing = plugin_section("notes", "b", Vec::new());
        assert_eq!(facts_for(&nothing, &facts), SiteFacts::default());
    }
}
