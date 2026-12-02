//! Widget layouts: the full component vocabulary (`docs/plugins/components.md`,
//! section 1) with data bindings, `each` and `when`, validated before the browser keeps
//! a layout.
//!
//! A layout is what a widget file holds for each of its sizes (`docs/plugins/widgets.md`,
//! section 1.1), written by hand or compiled from JSX by the JavaScript SDK. It is a
//! template: fields may name a value of the widget's data, configuration or the current
//! `each` item instead of holding a literal, `each` repeats a subtree for the items of a
//! list, and `when` picks one of two subtrees. The browser resolves it against the last
//! data it holds; resolution belongs to the renderer, not to this module.
//!
//! The shield card keeps its own literal vocabulary (`components::Node`), which the UI
//! page renders today; this one is separate so that the card's types and bindings do not
//! change until the UI page can render widgets. Both share the tones, gaps, text rules
//! and limits of `components`.
//!
//! Every field is checked as hostile input: unknown fields are refused (so a
//! `"type": "password"` on a text input, a `style` or an `html` field never passes),
//! text is plain and free of control, bidi and zero-width characters, numbers are
//! finite, links are `https`, icons come from an allowlist without the browser's
//! security icons, and bindings are short JSON pointers into one of three roots.

use crate::components::{
    Direction, Gap, MAX_DEPTH, MAX_KEY, MAX_NODES, MAX_TEXT, TextSize, Tone, safe_text, valid_key,
};
use package::manifest::MAX_CONTRIBUTION_ID;
use package::path::{FileKind, PackagePath};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fmt;

/// Most parts of a text made of literals and bindings.
pub const MAX_PARTS: usize = 32;
/// Longest binding pointer, in bytes.
pub const MAX_POINTER: usize = 256;
/// Most reference tokens in a binding pointer, the root included.
pub const MAX_POINTER_DEPTH: usize = 16;
/// Most items one `each` repeats its subtree for.
pub const MAX_EACH: u32 = 100;
/// Characters reserved in a key for each enclosing `each`: the browser suffixes the
/// keys of repeated list items with a dot and the item's index (`row.7`, at most two
/// digits since an `each` has at most 100 items), so keys stay unique and within
/// [`MAX_KEY`].
pub const EACH_KEY_SUFFIX: usize = 3;
/// Most numbers in a sparkline or a chart series.
pub const MAX_POINTS: usize = 200;
/// Most series in a chart.
pub const MAX_SERIES: usize = 4;
/// Most columns in a grid.
pub const MAX_COLUMNS: u8 = 4;
/// Most options in a select.
pub const MAX_OPTIONS: usize = 50;
/// Longest text a text input accepts, in characters.
pub const MAX_INPUT: u16 = 1000;
/// Largest side of an image, in pixels.
pub const MAX_IMAGE_PX: u16 = 512;
/// Most decimals of the `decimal:<n>` format.
pub const MAX_DECIMALS: u8 = 6;

/// The roots a binding pointer may start with: the widget's data (the last response of
/// its data source), its configuration (the values of the placed copy), and the item of
/// the innermost `each`.
pub const BINDING_ROOTS: &[&str] = &["data", "config", "item"];

/// Icons of the browser's set that plugins may show. The browser's security and
/// identity icons are not among them (components, section 2); see [`RESERVED_ICONS`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS), ts(export, export_to = crate::SDK_BINDINGS))]
#[serde(rename_all = "snake_case")]
pub enum IconName {
    Book,
    Box,
    Briefcase,
    Check,
    ChevronDown,
    ChevronRight,
    ChevronUp,
    Close,
    Code,
    Copy,
    Download,
    Edit,
    Eye,
    File,
    Folder,
    FolderOpen,
    Gear,
    Globe,
    Heart,
    Home,
    Keyboard,
    Layers,
    Link,
    Moon,
    More,
    Muted,
    Pin,
    Plus,
    Search,
    Sparkle,
    Speaker,
    Star,
    Sun,
    Trash,
    User,
}

/// Names of the browser's icons that plugins can never show, because the browser uses
/// them to say something about security or identity that a plugin must not imitate.
/// None of them is an [`IconName`], so a layout naming one is refused when it is read.
pub const RESERVED_ICONS: &[&str] = &[
    // The connection is secure: the site button and the lock card.
    "lock",
    // The connection is not secure.
    "insecure",
    // The ad and tracker shield and its card.
    "shield",
    "shield_fill",
    // The site button.
    "site",
    // Passwords and the vault.
    "key",
    // The vault's unlock methods: security key and TPM.
    "token",
    "chip",
    // Private tabs.
    "incognito",
];

/// How a bound or formatted value is written, in the interface's locale.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS), ts(export, export_to = crate::SDK_BINDINGS))]
#[cfg_attr(
    any(test, feature = "ts"),
    ts(
        type = "\"integer\" | `decimal:${number}` | \"percent\" | \"bytes\" | \"relative\" | \"clock\" | \"date\""
    )
)]
#[serde(try_from = "String", into = "String")]
pub enum Format {
    /// A whole number.
    Integer,
    /// A number with this many decimals, at most [`MAX_DECIMALS`].
    Decimal(u8),
    /// A fraction shown as a percentage (0.5 is 50 %).
    Percent,
    /// A size in bytes, shown in the largest fitting unit.
    Bytes,
    /// A time relative to now ("5 minutes ago").
    Relative,
    /// A time of day.
    Clock,
    /// A date.
    Date,
}

impl Format {
    /// Whether the format writes a number (as opposed to a time).
    pub fn is_number(self) -> bool {
        matches!(
            self,
            Self::Integer | Self::Decimal(_) | Self::Percent | Self::Bytes
        )
    }
}

impl TryFrom<String> for Format {
    type Error = String;

    fn try_from(text: String) -> Result<Self, String> {
        Ok(match text.as_str() {
            "integer" => Self::Integer,
            "percent" => Self::Percent,
            "bytes" => Self::Bytes,
            "relative" => Self::Relative,
            "clock" => Self::Clock,
            "date" => Self::Date,
            other => match other.strip_prefix("decimal:") {
                // Digits only: no sign, no space, no leading `+`.
                Some(n)
                    if !n.is_empty() && n.len() <= 2 && n.bytes().all(|b| b.is_ascii_digit()) =>
                {
                    match n.parse::<u8>() {
                        Ok(d) if d <= MAX_DECIMALS => Self::Decimal(d),
                        _ => return Err(format!("unknown format {other:?}")),
                    }
                }
                _ => return Err(format!("unknown format {other:?}")),
            },
        })
    }
}

impl From<Format> for String {
    fn from(format: Format) -> String {
        match format {
            Format::Integer => "integer".into(),
            Format::Decimal(d) => format!("decimal:{d}"),
            Format::Percent => "percent".into(),
            Format::Bytes => "bytes".into(),
            Format::Relative => "relative".into(),
            Format::Clock => "clock".into(),
            Format::Date => "date".into(),
        }
    }
}

/// A value taken from the widget's data, configuration or current `each` item when the
/// browser renders the layout. A value that is missing, or not of the field's type,
/// renders as an em dash, never as the pointer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS), ts(export, export_to = crate::SDK_BINDINGS))]
#[serde(deny_unknown_fields)]
pub struct Binding {
    /// A JSON pointer whose first token is one of [`BINDING_ROOTS`]: `/data/temp`,
    /// `/config/city`, `/item/title`.
    pub bind: String,
    /// How the value is written; only where the value is shown as text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub format: Option<Format>,
}

/// A literal value or a binding.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS), ts(export, export_to = crate::SDK_BINDINGS))]
#[serde(untagged)]
pub enum Bindable<T> {
    Literal(T),
    Bound(Binding),
}

/// One part of a text made of literals and bindings.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS), ts(export, export_to = crate::SDK_BINDINGS))]
#[serde(untagged)]
pub enum TextPart {
    Literal(String),
    Bound(Binding),
}

/// A text: a literal, one binding, or literals and bindings joined in order
/// (`["Max ", {"bind": "/item/max"}, " °C"]`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS), ts(export, export_to = crate::SDK_BINDINGS))]
#[serde(untagged)]
pub enum TextValue {
    Literal(String),
    Bound(Binding),
    Parts(Vec<TextPart>),
}

/// A literal a `when` test compares with.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS), ts(export, export_to = crate::SDK_BINDINGS))]
#[serde(untagged)]
pub enum TestValue {
    Bool(bool),
    Number(f64),
    Text(String),
}

/// How a `when` test compares the bound value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS), ts(export, export_to = crate::SDK_BINDINGS))]
#[serde(rename_all = "snake_case")]
pub enum TestOp {
    /// The value is present and not `null`. Takes no `value`.
    Exists,
    /// The value equals `value` (a string, number or boolean).
    Eq,
    /// The value is missing or differs from `value`.
    Ne,
    /// The value is a number below `value`, a finite number.
    Lt,
    /// The value is a number above `value`, a finite number.
    Gt,
}

/// The test of a `when` node.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS), ts(export, export_to = crate::SDK_BINDINGS))]
#[serde(deny_unknown_fields)]
pub struct Condition {
    /// A binding pointer, as in [`Binding::bind`].
    pub bind: String,
    pub op: TestOp,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub value: Option<TestValue>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS), ts(export, export_to = crate::SDK_BINDINGS))]
#[serde(rename_all = "snake_case")]
pub enum ImageFit {
    Contain,
    Cover,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS), ts(export, export_to = crate::SDK_BINDINGS))]
#[serde(rename_all = "snake_case")]
pub enum ChartKind {
    Bar,
    Line,
}

/// One series of a chart.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS), ts(export, export_to = crate::SDK_BINDINGS))]
#[serde(deny_unknown_fields)]
pub struct ChartSeries {
    pub label: TextValue,
    pub tone: Tone,
    /// At most [`MAX_POINTS`] finite numbers.
    pub values: Bindable<Vec<f64>>,
}

/// One choice of a select.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS), ts(export, export_to = crate::SDK_BINDINGS))]
#[serde(deny_unknown_fields)]
pub struct SelectOption {
    /// What the select sends when the option is chosen; a key, unique in the select.
    pub key: String,
    pub label: String,
}

/// One node of a widget layout.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS), ts(export, export_to = crate::SDK_BINDINGS))]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum WidgetNode {
    Stack {
        direction: Direction,
        gap: Gap,
        children: Vec<WidgetNode>,
    },
    /// Children in 1 to [`MAX_COLUMNS`] equal columns, filled row by row.
    Grid {
        columns: u8,
        children: Vec<WidgetNode>,
    },
    Divider,
    /// Empty space from the gap scale.
    Spacer {
        size: Gap,
    },
    Text {
        text: TextValue,
        tone: Tone,
        size: TextSize,
    },
    /// An icon from the browser's set (`name`) or a PNG of the package (`asset`),
    /// exactly one of them.
    Icon {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(any(test, feature = "ts"), ts(optional))]
        name: Option<IconName>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(any(test, feature = "ts"), ts(optional))]
        asset: Option<String>,
        tone: Tone,
    },
    /// A PNG of the package (`asset`) or an image from the data (`data`), exactly one of
    /// them, decoded and re-encoded by the browser process.
    Image {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(any(test, feature = "ts"), ts(optional))]
        asset: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(any(test, feature = "ts"), ts(optional))]
        data: Option<Binding>,
        fit: ImageFit,
        /// Largest side, 1 to [`MAX_IMAGE_PX`].
        max_px: u16,
    },
    Badge {
        text: TextValue,
        tone: Tone,
    },
    /// A bar: `value` out of `max`.
    Progress {
        value: Bindable<f64>,
        max: Bindable<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(any(test, feature = "ts"), ts(optional))]
        label: Option<TextValue>,
        tone: Tone,
    },
    /// A labelled bar with short tags after the label, as in the shield card.
    Meter {
        label: TextValue,
        value: Bindable<f64>,
        max: Bindable<f64>,
        tone: Tone,
        tags: Vec<String>,
    },
    /// A small line of numbers, drawn by the browser.
    Sparkline {
        values: Bindable<Vec<f64>>,
        tone: Tone,
    },
    /// A bar or line chart, drawn by the browser.
    Chart {
        chart: ChartKind,
        series: Vec<ChartSeries>,
        /// Labels of the points, at most [`MAX_POINTS`].
        labels: Bindable<Vec<String>>,
    },
    /// A number written in the interface's locale.
    Number {
        value: Bindable<f64>,
        format: Format,
    },
    /// A time, in milliseconds since the Unix epoch, written in the interface's locale.
    Time {
        value: Bindable<f64>,
        format: Format,
    },
    /// An `https` address opened in a new tab after a click; the browser shows its host
    /// beside the label.
    Link {
        url: String,
        label: TextValue,
    },
    /// A list of keyed rows: `list_item` nodes, or `each` nodes repeating one.
    List {
        items: Vec<WidgetNode>,
    },
    /// A row of a list; only directly in a list or as the item of an `each` in a list.
    ListItem {
        key: String,
        children: Vec<WidgetNode>,
    },
    /// A switch; using it sends its key and new state.
    Toggle {
        key: String,
        label: TextValue,
        note: TextValue,
        on: Bindable<bool>,
        enabled: Bindable<bool>,
    },
    /// A button; using it sends its key, or runs the plugin command named by `action`
    /// when the widget has no logic.
    Button {
        key: String,
        label: TextValue,
        tone: Tone,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(any(test, feature = "ts"), ts(optional))]
        action: Option<String>,
    },
    /// A choice among 1 to [`MAX_OPTIONS`] options; choosing one sends its key.
    Select {
        key: String,
        options: Vec<SelectOption>,
        value: Bindable<String>,
    },
    /// A single-line text field: never a password field, never autofilled.
    TextInput {
        key: String,
        placeholder: String,
        /// Most characters, 1 to [`MAX_INPUT`].
        max: u16,
    },
    /// `then` when the test holds, otherwise `else` (or nothing). Both branches count
    /// toward the node limit.
    When {
        test: Condition,
        then: Box<WidgetNode>,
        #[serde(rename = "else", default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(any(test, feature = "ts"), ts(optional))]
        otherwise: Option<Box<WidgetNode>>,
    },
    /// `item` once for each element of the list at `each` (at most `max`, and at most
    /// [`MAX_EACH`]), in place of this node among its parent's children. Inside `item`,
    /// `/item/...` points into the element.
    Each {
        each: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(any(test, feature = "ts"), ts(optional))]
        max: Option<u32>,
        item: Box<WidgetNode>,
    },
}

/// What is wrong with a layout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Problem {
    TooManyNodes,
    TooDeep,
    TooLarge,
    TextTooLong,
    UnsafeText,
    TooManyParts,
    BadKey(String),
    DuplicateKey(String),
    /// A number that is not finite, negative, or above its maximum.
    BadNumber,
    BadPointer(String),
    /// `/item/...` outside an `each`.
    ItemOutsideEach,
    /// A format where the value is not shown as text, or of the wrong kind for the node.
    BadFormat,
    BadUrl(String),
    BadAsset(String),
    /// An icon or image with neither or both of its sources.
    OneSource,
    BadImageSize,
    BadColumns,
    TooManyPoints,
    BadSeries,
    BadOptions,
    UnknownOption(String),
    BadInputMax,
    BadAction(String),
    /// A `when` value missing, present for `exists`, or of the wrong type.
    BadTest,
    /// An `each` outside a container's children, or with a bad `max`.
    BadEach,
    /// A `list_item` outside a list, or a list row that is not one.
    BadListItem,
    /// A control inside an `each`: its key would repeat once per item.
    ControlInEach,
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooManyNodes => write!(f, "more than {MAX_NODES} nodes"),
            Self::TooDeep => write!(f, "nested deeper than {MAX_DEPTH} levels"),
            Self::TooLarge => write!(
                f,
                "larger than {} KiB serialized",
                ipc::limits::MAX_TREE_BYTES / 1024
            ),
            Self::TextTooLong => write!(f, "a text longer than {MAX_TEXT} characters"),
            Self::UnsafeText => write!(f, "a text with control, bidi or zero-width characters"),
            Self::TooManyParts => write!(f, "a text of no part or more than {MAX_PARTS} parts"),
            Self::BadKey(k) => write!(f, "invalid key {k:?}"),
            Self::DuplicateKey(k) => write!(f, "key {k:?} used twice"),
            Self::BadNumber => write!(f, "a number that is not finite or out of range"),
            Self::BadPointer(p) => write!(f, "invalid binding pointer {p:?}"),
            Self::ItemOutsideEach => write!(f, "a binding to /item outside an each"),
            Self::BadFormat => write!(f, "a format the value cannot take"),
            Self::BadUrl(why) => write!(f, "a link that is not a plain https address: {why}"),
            Self::BadAsset(why) => write!(f, "an asset path that {why}"),
            Self::OneSource => write!(f, "neither or both of name/asset (or asset/data)"),
            Self::BadImageSize => write!(f, "an image size not from 1 to {MAX_IMAGE_PX} px"),
            Self::BadColumns => write!(f, "a grid not of 1 to {MAX_COLUMNS} columns"),
            Self::TooManyPoints => write!(f, "more than {MAX_POINTS} points or labels"),
            Self::BadSeries => write!(f, "a chart not of 1 to {MAX_SERIES} series"),
            Self::BadOptions => write!(f, "a select not of 1 to {MAX_OPTIONS} options"),
            Self::UnknownOption(k) => write!(f, "a selected value {k:?} that is no option"),
            Self::BadInputMax => write!(f, "a text input max not from 1 to {MAX_INPUT}"),
            Self::BadAction(a) => write!(f, "invalid action {a:?}"),
            Self::BadTest => write!(f, "a when test whose value does not fit its operator"),
            Self::BadEach => write!(
                f,
                "an each outside a container's children or with max not from 1 to {MAX_EACH}"
            ),
            Self::BadListItem => write!(
                f,
                "a list row that is not a list_item, or one outside a list"
            ),
            Self::ControlInEach => write!(f, "a control inside an each"),
        }
    }
}

/// A refused layout: what is wrong, and where, as a JSON pointer into the layout
/// (`/children/2/then`; empty for the root).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LayoutError {
    pub at: String,
    pub problem: Problem,
}

impl fmt::Display for LayoutError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.at.is_empty() {
            write!(f, "{} at the root", self.problem)
        } else {
            write!(f, "{} at {}", self.problem, self.at)
        }
    }
}

impl std::error::Error for LayoutError {}

/// Where a node sits, which decides what it may be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place {
    /// The root, or a branch of a `when`.
    Single,
    /// Among the children of a stack, grid or list item.
    Child,
    /// Among the rows of a list.
    Row,
    /// The item of an `each` among the rows of a list.
    EachRow,
}

struct Walk {
    nodes: usize,
    keys: HashSet<String>,
    interactive: HashSet<String>,
}

/// Checks a layout against the limits and rules of components, sections 1 and 2, and
/// returns the keys of its controls, which are the only keys that can come back from
/// it. Both branches of a `when` and one copy of each `each` item count toward the node
/// limit; the browser keeps a rendered tree within the limit when it repeats items.
pub fn validate(root: &WidgetNode) -> Result<HashSet<String>, LayoutError> {
    let mut walk = Walk {
        nodes: 0,
        keys: HashSet::new(),
        interactive: HashSet::new(),
    };
    walk.node(root, "", 1, 0, Place::Single)?;
    let size = serde_json::to_vec(root).map_or(usize::MAX, |bytes| bytes.len());
    if size > ipc::limits::MAX_TREE_BYTES {
        return Err(LayoutError {
            at: String::new(),
            problem: Problem::TooLarge,
        });
    }
    Ok(walk.interactive)
}

fn fail<T>(at: &str, problem: Problem) -> Result<T, LayoutError> {
    Err(LayoutError {
        at: at.to_string(),
        problem,
    })
}

fn check_text(at: &str, text: &str) -> Result<(), LayoutError> {
    if text.chars().count() > MAX_TEXT {
        return fail(at, Problem::TextTooLong);
    }
    if !safe_text(text) {
        return fail(at, Problem::UnsafeText);
    }
    Ok(())
}

/// Checks a binding pointer: a JSON pointer (RFC 6901) of at most [`MAX_POINTER`] bytes
/// and [`MAX_POINTER_DEPTH`] tokens, whose first token is one of [`BINDING_ROOTS`];
/// `/item` only inside an `each`.
fn check_pointer(at: &str, pointer: &str, each: usize) -> Result<(), LayoutError> {
    let bad = || {
        fail(
            at,
            Problem::BadPointer(pointer.chars().take(MAX_POINTER).collect()),
        )
    };
    if pointer.len() > MAX_POINTER || !safe_text(pointer) {
        return bad();
    }
    let Some(rest) = pointer.strip_prefix('/') else {
        return bad();
    };
    let tokens: Vec<&str> = rest.split('/').collect();
    if tokens.len() > MAX_POINTER_DEPTH {
        return bad();
    }
    for token in &tokens {
        // `~` only as the escapes `~0` (for `~`) and `~1` (for `/`).
        let mut chars = token.chars();
        while let Some(c) = chars.next() {
            if c == '~' && !matches!(chars.next(), Some('0' | '1')) {
                return bad();
            }
        }
    }
    match tokens[0] {
        "data" | "config" => Ok(()),
        "item" if each > 0 => Ok(()),
        "item" => fail(at, Problem::ItemOutsideEach),
        _ => bad(),
    }
}

/// A binding where the value is not shown as text: no format.
fn check_plain_binding(at: &str, binding: &Binding, each: usize) -> Result<(), LayoutError> {
    if binding.format.is_some() {
        return fail(at, Problem::BadFormat);
    }
    check_pointer(at, &binding.bind, each)
}

fn check_text_value(at: &str, value: &TextValue, each: usize) -> Result<(), LayoutError> {
    match value {
        TextValue::Literal(text) => check_text(at, text),
        TextValue::Bound(binding) => check_pointer(at, &binding.bind, each),
        TextValue::Parts(parts) => {
            if parts.is_empty() || parts.len() > MAX_PARTS {
                return fail(at, Problem::TooManyParts);
            }
            let mut literal = 0;
            for (i, part) in parts.iter().enumerate() {
                let at = format!("{at}/{i}");
                match part {
                    TextPart::Literal(text) => {
                        check_text(&at, text)?;
                        literal += text.chars().count();
                    }
                    TextPart::Bound(binding) => check_pointer(&at, &binding.bind, each)?,
                }
            }
            if literal > MAX_TEXT {
                return fail(at, Problem::TextTooLong);
            }
            Ok(())
        }
    }
}

/// A number field: finite and not negative when literal.
fn check_number(at: &str, value: &Bindable<f64>, each: usize) -> Result<Option<f64>, LayoutError> {
    match value {
        Bindable::Literal(n) if n.is_finite() && *n >= 0.0 => Ok(Some(*n)),
        Bindable::Literal(_) => fail(at, Problem::BadNumber),
        Bindable::Bound(binding) => check_plain_binding(at, binding, each).map(|()| None),
    }
}

/// A bar's value and maximum: when literal, a positive maximum and a value within it.
fn check_bar(
    at: &str,
    value: &Bindable<f64>,
    max: &Bindable<f64>,
    each: usize,
) -> Result<(), LayoutError> {
    let value = check_number(&format!("{at}/value"), value, each)?;
    let max = check_number(&format!("{at}/max"), max, each)?;
    if max.is_some_and(|m| m <= 0.0) || matches!((value, max), (Some(v), Some(m)) if v > m) {
        return fail(at, Problem::BadNumber);
    }
    Ok(())
}

fn check_points(at: &str, values: &Bindable<Vec<f64>>, each: usize) -> Result<(), LayoutError> {
    match values {
        Bindable::Literal(values) => {
            if values.len() > MAX_POINTS {
                return fail(at, Problem::TooManyPoints);
            }
            if values.iter().any(|v| !v.is_finite()) {
                return fail(at, Problem::BadNumber);
            }
            Ok(())
        }
        Bindable::Bound(binding) => check_plain_binding(at, binding, each),
    }
}

fn check_asset(at: &str, asset: &str) -> Result<(), LayoutError> {
    PackagePath::parse(asset, FileKind::Png)
        .map(|_| ())
        .or_else(|why| fail(at, Problem::BadAsset(why)))
}

/// A plugin command id, as the manifest's `contributes.commands` spells them: 1 to
/// [`MAX_CONTRIBUTION_ID`] bytes of `[a-z0-9_-]`.
fn valid_action(action: &str) -> bool {
    !action.is_empty()
        && action.len() <= MAX_CONTRIBUTION_ID
        && action
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-'))
}

impl Walk {
    /// Records the key of a list item or control: valid, unique, short enough for the
    /// suffixes of `each` enclosing copies, and among the keys that can come back when
    /// `active`.
    fn claim(&mut self, at: &str, key: &str, each: usize, active: bool) -> Result<(), LayoutError> {
        if active && each > 0 {
            return fail(at, Problem::ControlInEach);
        }
        if !valid_key(key) || key.len() + each * EACH_KEY_SUFFIX > MAX_KEY {
            return fail(at, Problem::BadKey(key.chars().take(MAX_KEY).collect()));
        }
        if !self.keys.insert(key.to_string()) {
            return fail(at, Problem::DuplicateKey(key.to_string()));
        }
        if active {
            self.interactive.insert(key.to_string());
        }
        Ok(())
    }

    fn children(
        &mut self,
        at: &str,
        children: &[WidgetNode],
        depth: usize,
        each: usize,
        place: Place,
    ) -> Result<(), LayoutError> {
        for (i, child) in children.iter().enumerate() {
            self.node(child, &format!("{at}/{i}"), depth + 1, each, place)?;
        }
        Ok(())
    }

    /// Checks `node` at depth `depth` inside `each` enclosing `each` nodes.
    fn node(
        &mut self,
        node: &WidgetNode,
        at: &str,
        depth: usize,
        each: usize,
        place: Place,
    ) -> Result<(), LayoutError> {
        self.nodes += 1;
        if self.nodes > MAX_NODES {
            return fail(at, Problem::TooManyNodes);
        }
        if depth > MAX_DEPTH {
            return fail(at, Problem::TooDeep);
        }
        let is_row = matches!(node, WidgetNode::ListItem { .. });
        match place {
            Place::Row if !is_row && !matches!(node, WidgetNode::Each { .. }) => {
                return fail(at, Problem::BadListItem);
            }
            Place::EachRow if !is_row => return fail(at, Problem::BadListItem),
            Place::Single | Place::Child if is_row => return fail(at, Problem::BadListItem),
            _ => {}
        }
        match node {
            WidgetNode::Stack { children, .. } | WidgetNode::Grid { children, .. } => {
                if let WidgetNode::Grid { columns, .. } = node
                    && !(1..=MAX_COLUMNS).contains(columns)
                {
                    return fail(at, Problem::BadColumns);
                }
                self.children(
                    &format!("{at}/children"),
                    children,
                    depth,
                    each,
                    Place::Child,
                )?;
            }
            WidgetNode::Divider | WidgetNode::Spacer { .. } => {}
            WidgetNode::Text { text, .. } | WidgetNode::Badge { text, .. } => {
                check_text_value(&format!("{at}/text"), text, each)?;
            }
            WidgetNode::Icon { name, asset, .. } => match (name, asset) {
                (Some(_), None) => {}
                (None, Some(asset)) => check_asset(&format!("{at}/asset"), asset)?,
                _ => return fail(at, Problem::OneSource),
            },
            WidgetNode::Image {
                asset,
                data,
                max_px,
                ..
            } => {
                match (asset, data) {
                    (Some(asset), None) => check_asset(&format!("{at}/asset"), asset)?,
                    (None, Some(data)) => check_plain_binding(&format!("{at}/data"), data, each)?,
                    _ => return fail(at, Problem::OneSource),
                }
                if !(1..=MAX_IMAGE_PX).contains(max_px) {
                    return fail(&format!("{at}/max_px"), Problem::BadImageSize);
                }
            }
            WidgetNode::Progress {
                value, max, label, ..
            } => {
                check_bar(at, value, max, each)?;
                if let Some(label) = label {
                    check_text_value(&format!("{at}/label"), label, each)?;
                }
            }
            WidgetNode::Meter {
                label,
                value,
                max,
                tags,
                ..
            } => {
                check_text_value(&format!("{at}/label"), label, each)?;
                check_bar(at, value, max, each)?;
                for (i, tag) in tags.iter().enumerate() {
                    check_text(&format!("{at}/tags/{i}"), tag)?;
                }
            }
            WidgetNode::Sparkline { values, .. } => {
                check_points(&format!("{at}/values"), values, each)?;
            }
            WidgetNode::Chart { series, labels, .. } => {
                if series.is_empty() || series.len() > MAX_SERIES {
                    return fail(&format!("{at}/series"), Problem::BadSeries);
                }
                for (i, s) in series.iter().enumerate() {
                    let at = format!("{at}/series/{i}");
                    check_text_value(&format!("{at}/label"), &s.label, each)?;
                    check_points(&format!("{at}/values"), &s.values, each)?;
                }
                let at = format!("{at}/labels");
                match labels {
                    Bindable::Literal(labels) => {
                        if labels.len() > MAX_POINTS {
                            return fail(&at, Problem::TooManyPoints);
                        }
                        for (i, label) in labels.iter().enumerate() {
                            check_text(&format!("{at}/{i}"), label)?;
                        }
                    }
                    Bindable::Bound(binding) => check_plain_binding(&at, binding, each)?,
                }
            }
            WidgetNode::Number { value, format } | WidgetNode::Time { value, format } => {
                let wants_number = matches!(node, WidgetNode::Number { .. });
                if format.is_number() != wants_number
                    || matches!(format, Format::Decimal(d) if *d > MAX_DECIMALS)
                {
                    return fail(&format!("{at}/format"), Problem::BadFormat);
                }
                match value {
                    Bindable::Literal(n) if !n.is_finite() => {
                        return fail(&format!("{at}/value"), Problem::BadNumber);
                    }
                    Bindable::Literal(_) => {}
                    Bindable::Bound(binding) => {
                        check_plain_binding(&format!("{at}/value"), binding, each)?;
                    }
                }
            }
            WidgetNode::Link { url, label } => {
                match ipc::url::parse_web_url(url) {
                    Ok(parsed) if parsed.scheme == "https" => {}
                    Ok(_) => {
                        return fail(&format!("{at}/url"), Problem::BadUrl("not https".into()));
                    }
                    Err(why) => {
                        return fail(&format!("{at}/url"), Problem::BadUrl(why.to_string()));
                    }
                }
                check_text_value(&format!("{at}/label"), label, each)?;
            }
            WidgetNode::List { items } => {
                self.children(&format!("{at}/items"), items, depth, each, Place::Row)?;
            }
            WidgetNode::ListItem { key, children } => {
                self.claim(&format!("{at}/key"), key, each, false)?;
                self.children(
                    &format!("{at}/children"),
                    children,
                    depth,
                    each,
                    Place::Child,
                )?;
            }
            WidgetNode::Toggle {
                key,
                label,
                note,
                on,
                enabled,
            } => {
                self.claim(at, key, each, true)?;
                check_text_value(&format!("{at}/label"), label, each)?;
                check_text_value(&format!("{at}/note"), note, each)?;
                for (field, value) in [("on", on), ("enabled", enabled)] {
                    if let Bindable::Bound(binding) = value {
                        check_plain_binding(&format!("{at}/{field}"), binding, each)?;
                    }
                }
            }
            WidgetNode::Button {
                key, label, action, ..
            } => {
                self.claim(at, key, each, true)?;
                check_text_value(&format!("{at}/label"), label, each)?;
                if let Some(action) = action
                    && !valid_action(action)
                {
                    return fail(
                        &format!("{at}/action"),
                        Problem::BadAction(action.chars().take(MAX_KEY).collect()),
                    );
                }
            }
            WidgetNode::Select {
                key,
                options,
                value,
            } => {
                self.claim(at, key, each, true)?;
                if options.is_empty() || options.len() > MAX_OPTIONS {
                    return fail(&format!("{at}/options"), Problem::BadOptions);
                }
                let mut seen = HashSet::new();
                for (i, option) in options.iter().enumerate() {
                    let at = format!("{at}/options/{i}");
                    if !valid_key(&option.key) {
                        return fail(
                            &at,
                            Problem::BadKey(option.key.chars().take(MAX_KEY).collect()),
                        );
                    }
                    if !seen.insert(option.key.as_str()) {
                        return fail(&at, Problem::DuplicateKey(option.key.clone()));
                    }
                    check_text(&format!("{at}/label"), &option.label)?;
                }
                match value {
                    Bindable::Literal(chosen) if !seen.contains(chosen.as_str()) => {
                        return fail(
                            &format!("{at}/value"),
                            Problem::UnknownOption(chosen.chars().take(MAX_KEY).collect()),
                        );
                    }
                    Bindable::Literal(_) => {}
                    Bindable::Bound(binding) => {
                        check_plain_binding(&format!("{at}/value"), binding, each)?;
                    }
                }
            }
            WidgetNode::TextInput {
                key,
                placeholder,
                max,
            } => {
                self.claim(at, key, each, true)?;
                check_text(&format!("{at}/placeholder"), placeholder)?;
                if !(1..=MAX_INPUT).contains(max) {
                    return fail(&format!("{at}/max"), Problem::BadInputMax);
                }
            }
            WidgetNode::When {
                test,
                then,
                otherwise,
            } => {
                let test_at = format!("{at}/test");
                check_pointer(&test_at, &test.bind, each)?;
                let fits = match (test.op, &test.value) {
                    (TestOp::Exists, None) => true,
                    (TestOp::Eq | TestOp::Ne, Some(TestValue::Number(n))) => n.is_finite(),
                    (TestOp::Eq | TestOp::Ne, Some(TestValue::Text(text))) => {
                        check_text(&test_at, text)?;
                        true
                    }
                    (TestOp::Eq | TestOp::Ne, Some(TestValue::Bool(_))) => true,
                    (TestOp::Lt | TestOp::Gt, Some(TestValue::Number(n))) => n.is_finite(),
                    _ => false,
                };
                if !fits {
                    return fail(&test_at, Problem::BadTest);
                }
                self.node(then, &format!("{at}/then"), depth + 1, each, Place::Single)?;
                if let Some(otherwise) = otherwise {
                    self.node(
                        otherwise,
                        &format!("{at}/else"),
                        depth + 1,
                        each,
                        Place::Single,
                    )?;
                }
            }
            WidgetNode::Each {
                each: pointer,
                max,
                item,
            } => {
                if place == Place::Single || max.is_some_and(|m| !(1..=MAX_EACH).contains(&m)) {
                    return fail(at, Problem::BadEach);
                }
                // The list is found where the `each` itself sits, so an inner `each` can
                // repeat a list of the outer one's item.
                check_pointer(&format!("{at}/each"), pointer, each)?;
                let item_place = if place == Place::Row {
                    Place::EachRow
                } else {
                    Place::Single
                };
                self.node(item, &format!("{at}/item"), depth + 1, each + 1, item_place)?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn parse(value: serde_json::Value) -> Result<WidgetNode, serde_json::Error> {
        serde_json::from_value(value)
    }

    fn checked(value: serde_json::Value) -> Result<HashSet<String>, LayoutError> {
        validate(&parse(value).expect("the layout parses"))
    }

    fn problem(value: serde_json::Value) -> Problem {
        checked(value).expect_err("the layout is refused").problem
    }

    fn text(t: &str) -> serde_json::Value {
        json!({"kind": "text", "text": t, "tone": "neutral", "size": "body"})
    }

    fn bound_text(pointer: &str) -> serde_json::Value {
        json!({"kind": "text", "text": {"bind": pointer}, "tone": "neutral", "size": "body"})
    }

    fn column(children: Vec<serde_json::Value>) -> serde_json::Value {
        json!({"kind": "stack", "direction": "column", "gap": "small", "children": children})
    }

    fn each(pointer: &str, item: serde_json::Value) -> serde_json::Value {
        json!({"kind": "each", "each": pointer, "item": item})
    }

    fn button(key: &str) -> serde_json::Value {
        json!({"kind": "button", "key": key, "label": "Go", "tone": "accent"})
    }

    fn row(key: &str) -> serde_json::Value {
        json!({"kind": "list_item", "key": key, "children": [text("x")]})
    }

    #[test]
    fn a_layout_using_every_node_is_accepted_and_returns_its_control_keys() {
        let layout = column(vec![
            json!({"kind": "grid", "columns": 2, "children": [json!({"kind": "divider"})]}),
            json!({"kind": "spacer", "size": "large"}),
            json!({"kind": "text", "tone": "accent", "size": "small",
                   "text": [{"bind": "/data/temp", "format": "decimal:0"}, " °C"]}),
            json!({"kind": "icon", "name": "star", "tone": "neutral"}),
            json!({"kind": "icon", "asset": "icons/sun.png", "tone": "warning"}),
            json!({"kind": "image", "asset": "img/logo.png", "fit": "contain", "max_px": 64}),
            json!({"kind": "image", "data": {"bind": "/data/thumb"}, "fit": "cover", "max_px": 512}),
            json!({"kind": "badge", "text": {"bind": "/data/alert"}, "tone": "warning"}),
            json!({"kind": "progress", "value": {"bind": "/data/done"}, "max": 10, "tone": "positive"}),
            json!({"kind": "meter", "label": "host", "value": 3, "max": 4, "tone": "accent", "tags": ["a"]}),
            json!({"kind": "sparkline", "values": [1, 2.5, 3], "tone": "accent"}),
            json!({"kind": "chart", "chart": "bar", "labels": ["Mon", "Tue"],
                   "series": [{"label": "Rain", "tone": "accent", "values": {"bind": "/data/rain"}}]}),
            json!({"kind": "number", "value": {"bind": "/data/size"}, "format": "bytes"}),
            json!({"kind": "time", "value": 1_700_000_000_000.0_f64, "format": "relative"}),
            json!({"kind": "link", "url": "https://example.org/a?b=c", "label": "Example"}),
            json!({"kind": "list", "items": [row("first"), each("/data/items", row("item"))]}),
            json!({"kind": "toggle", "key": "on", "label": "On", "note": "",
                   "on": {"bind": "/config/enabled"}, "enabled": true}),
            json!({"kind": "button", "key": "refresh", "label": "Refresh", "tone": "neutral",
                   "action": "refresh"}),
            json!({"kind": "select", "key": "units", "value": "c",
                   "options": [{"key": "c", "label": "Celsius"}, {"key": "f", "label": "Fahrenheit"}]}),
            json!({"kind": "text_input", "key": "note", "placeholder": "Note", "max": 200}),
            json!({"kind": "when", "test": {"bind": "/data/alert", "op": "exists"},
                   "then": text("Alert"), "else": text("Calm")}),
            each("/data/forecast", bound_text("/item/day")),
        ]);
        let keys = checked(layout).unwrap();
        let expected = ["on", "refresh", "units", "note"].map(String::from);
        assert_eq!(keys, HashSet::from(expected));
    }

    #[test]
    fn layouts_beyond_the_node_and_depth_limits_are_refused() {
        let wide = column(vec![json!({"kind": "divider"}); MAX_NODES]);
        assert_eq!(problem(wide), Problem::TooManyNodes);
        let fits = column(vec![json!({"kind": "divider"}); MAX_NODES - 1]);
        assert!(checked(fits).is_ok());
        let mut deep = json!({"kind": "divider"});
        for _ in 0..MAX_DEPTH {
            deep = column(vec![deep]);
        }
        assert_eq!(problem(deep), Problem::TooDeep);
    }

    #[test]
    fn both_branches_of_when_and_each_count_as_nodes_and_levels() {
        // A stack and a when, each branch a stack of 249 dividers: 502 nodes, of which
        // only 252 would ever be shown.
        let half = column(vec![json!({"kind": "divider"}); MAX_NODES / 2 - 1]);
        let when = json!({"kind": "when", "test": {"bind": "/data/a", "op": "exists"},
                          "then": half, "else": half});
        assert_eq!(problem(column(vec![when])), Problem::TooManyNodes);
        // An each and its item are two levels: 10 stacks, an each and a text make 12.
        let mut deep = column(vec![each("/data/x", bound_text("/item"))]);
        for _ in 0..MAX_DEPTH - 3 {
            deep = column(vec![deep]);
        }
        assert!(checked(deep.clone()).is_ok());
        assert_eq!(problem(column(vec![deep])), Problem::TooDeep);
    }

    #[test]
    fn trees_too_large_to_send_are_refused() {
        // 400 texts of 2,000 characters each pass every other limit.
        let big = column(vec![text(&"x".repeat(MAX_TEXT)); 400]);
        assert_eq!(problem(big), Problem::TooLarge);
    }

    #[test]
    fn hostile_text_is_refused_in_every_text_position() {
        for bad in [
            "a\u{202e}b",
            "line\nbreak",
            "zero\u{200b}width",
            "nul\0",
            "bom\u{feff}",
        ] {
            assert_eq!(problem(text(bad)), Problem::UnsafeText, "{bad:?}");
            let parts = json!({"kind": "badge", "text": ["ok ", bad], "tone": "neutral"});
            assert_eq!(problem(parts), Problem::UnsafeText, "{bad:?}");
            let tag = json!({"kind": "meter", "label": "l", "value": 1, "max": 2,
                             "tone": "accent", "tags": [bad]});
            assert_eq!(problem(tag), Problem::UnsafeText, "{bad:?}");
            let option = json!({"kind": "select", "key": "s", "value": "a",
                                "options": [{"key": "a", "label": bad}]});
            assert_eq!(problem(option), Problem::UnsafeText, "{bad:?}");
            let input = json!({"kind": "text_input", "key": "t", "placeholder": bad, "max": 5});
            assert_eq!(problem(input), Problem::UnsafeText, "{bad:?}");
        }
        // Markup is only text.
        assert!(checked(text("<img src=x onerror=alert(1)>")).is_ok());
        assert_eq!(
            problem(text(&"x".repeat(MAX_TEXT + 1))),
            Problem::TextTooLong
        );
        // The literal parts of one text share the limit.
        let half = "x".repeat(MAX_TEXT / 2 + 1);
        let parts = json!({"kind": "text", "text": [half, {"bind": "/data/a"}, half],
                           "tone": "neutral", "size": "body"});
        assert_eq!(problem(parts), Problem::TextTooLong);
        let many = vec![json!("x"); MAX_PARTS + 1];
        let parts = json!({"kind": "text", "text": many, "tone": "neutral", "size": "body"});
        assert_eq!(problem(parts), Problem::TooManyParts);
        let none = json!({"kind": "text", "text": [], "tone": "neutral", "size": "body"});
        assert_eq!(problem(none), Problem::TooManyParts);
    }

    #[test]
    fn unknown_kinds_and_fields_are_refused_when_read() {
        for bad in [
            json!({"kind": "html", "html": "<b>x</b>"}),
            json!({"kind": "Text", "text": "x", "tone": "neutral", "size": "body"}),
            json!({"kind": "text", "text": "x", "tone": "neutral", "size": "body", "style": "color:red"}),
            json!({"kind": "text", "text": "x", "tone": "neutral", "size": "body", "class": "big"}),
            json!({"kind": "text", "text": "x", "tone": "#ff0000", "size": "body"}),
            json!({"kind": "text", "text": "x"}),
            json!({"kind": "button", "key": "b", "label": "x", "tone": "accent", "onclick": "f()"}),
            json!({"kind": "text", "text": {"bind": "/data/a", "html": true}, "tone": "neutral", "size": "body"}),
            json!({"kind": "text", "text": {"bind": "/data/a", "format": "currency"}, "tone": "neutral", "size": "body"}),
            json!({"kind": "text", "text": {"bind": "/data/a", "format": "decimal:7"}, "tone": "neutral", "size": "body"}),
            json!({"kind": "text", "text": {"bind": "/data/a", "format": "decimal:-1"}, "tone": "neutral", "size": "body"}),
            json!({"kind": "number", "value": 1, "format": "Integer"}),
            json!({"kind": "when", "test": {"bind": "/data/a", "op": "matches", "value": ".*"}, "then": text("x")}),
        ] {
            assert!(parse(bad.clone()).is_err(), "{bad}");
        }
    }

    #[test]
    fn text_inputs_can_never_be_password_fields() {
        let input = |extra: (&str, serde_json::Value)| {
            let mut node = json!({"kind": "text_input", "key": "q", "placeholder": "", "max": 10});
            node[extra.0] = extra.1;
            node
        };
        for field in [
            ("type", json!("password")),
            ("password", json!(true)),
            ("input_type", json!("password")),
            ("autocomplete", json!("current-password")),
            ("secret", json!(true)),
        ] {
            assert!(parse(input(field.clone())).is_err(), "{field:?}");
        }
        for (max, ok) in [
            (0, false),
            (1, true),
            (MAX_INPUT, true),
            (MAX_INPUT + 1, false),
        ] {
            let node = json!({"kind": "text_input", "key": "q", "placeholder": "", "max": max});
            assert_eq!(checked(node).is_ok(), ok, "{max}");
        }
    }

    #[test]
    fn reserved_icons_are_refused_and_never_in_the_plugin_set() {
        for name in RESERVED_ICONS {
            let icon = json!({"kind": "icon", "name": name, "tone": "neutral"});
            assert!(parse(icon).is_err(), "{name}");
            assert!(
                serde_json::from_value::<IconName>(json!(name)).is_err(),
                "{name}"
            );
        }
        // Odd spellings of reserved names are unknown names, refused too.
        for name in ["Lock", "LOCK", "lock ", "shield-fill", "shieldFill"] {
            assert!(
                serde_json::from_value::<IconName>(json!(name)).is_err(),
                "{name}"
            );
        }
        let neither = json!({"kind": "icon", "tone": "neutral"});
        assert_eq!(problem(neither), Problem::OneSource);
        let both = json!({"kind": "icon", "name": "star", "asset": "a.png", "tone": "neutral"});
        assert_eq!(problem(both), Problem::OneSource);
    }

    #[test]
    fn assets_are_png_paths_inside_the_package() {
        for bad in [
            "../secret.png",
            "/etc/x.png",
            "a/./b.png",
            "icon.svg",
            "Icon.png",
            "a//b.png",
            "",
        ] {
            let icon = json!({"kind": "icon", "asset": bad, "tone": "neutral"});
            assert!(matches!(problem(icon), Problem::BadAsset(_)), "{bad:?}");
            let image = json!({"kind": "image", "asset": bad, "fit": "contain", "max_px": 32});
            assert!(matches!(problem(image), Problem::BadAsset(_)), "{bad:?}");
        }
        for (px, ok) in [
            (0, false),
            (1, true),
            (MAX_IMAGE_PX, true),
            (MAX_IMAGE_PX + 1, false),
        ] {
            let image = json!({"kind": "image", "asset": "a.png", "fit": "cover", "max_px": px});
            assert_eq!(checked(image).is_ok(), ok, "{px}");
        }
        let both = json!({"kind": "image", "asset": "a.png", "data": {"bind": "/data/i"},
                          "fit": "cover", "max_px": 8});
        assert_eq!(problem(both), Problem::OneSource);
    }

    #[test]
    fn links_are_plain_https_addresses() {
        let link = |url: &str| json!({"kind": "link", "url": url, "label": "x"});
        for good in [
            "https://example.org",
            "https://example.org/a?b=c#d",
            "https://[::1]:8443/",
        ] {
            assert!(checked(link(good)).is_ok(), "{good}");
        }
        for bad in [
            "http://example.org",
            "javascript:alert(1)",
            "data:text/html,<b>x</b>",
            "file:///etc/passwd",
            "HTTPS://example.org",
            "https://user:pw@example.org",
            "https://exa mple.org",
            "https://example.org\\@evil.test",
            " https://example.org",
            "https://",
            "//example.org",
            "northlight://plugins",
        ] {
            assert!(matches!(problem(link(bad)), Problem::BadUrl(_)), "{bad}");
        }
        // The address is never a binding: a bound one could only be checked later.
        assert!(parse(json!({"kind": "link", "url": {"bind": "/data/u"}, "label": "x"})).is_err());
    }

    #[test]
    fn binding_pointers_are_short_rooted_json_pointers() {
        for good in [
            "/data",
            "/data/temp",
            "/data/forecast/0/max",
            "/data/a~1b/c~0d",
            "/data/",
            "/data/ünïcode key",
            "/config/city",
        ] {
            assert!(checked(bound_text(good)).is_ok(), "{good}");
        }
        for bad in [
            "",
            "data/temp",
            "/",
            "/temp",
            "/Data/temp",
            "/data/a~2",
            "/data/a~",
            "#/data/a",
            "/data/a\u{202e}b",
            "/data/new\nline",
        ] {
            assert!(
                matches!(problem(bound_text(bad)), Problem::BadPointer(_)),
                "{bad:?}"
            );
        }
        let deepest = format!("/data{}", "/a".repeat(MAX_POINTER_DEPTH - 1));
        assert!(checked(bound_text(&deepest)).is_ok());
        let deeper = format!("{deepest}/a");
        assert!(matches!(
            problem(bound_text(&deeper)),
            Problem::BadPointer(_)
        ));
        let longest = format!("/data/{}", "a".repeat(MAX_POINTER - 6));
        assert!(checked(bound_text(&longest)).is_ok());
        let longer = format!("{longest}a");
        assert!(matches!(
            problem(bound_text(&longer)),
            Problem::BadPointer(_)
        ));
    }

    #[test]
    fn item_bindings_need_an_each() {
        assert_eq!(problem(bound_text("/item/day")), Problem::ItemOutsideEach);
        let when =
            json!({"kind": "when", "test": {"bind": "/item/x", "op": "exists"}, "then": text("x")});
        assert_eq!(problem(column(vec![when])), Problem::ItemOutsideEach);
        assert_eq!(
            problem(column(vec![each("/item/days", text("x"))])),
            Problem::ItemOutsideEach
        );
        // Inside an each, `/item` is the element, and an inner each may repeat its lists.
        let nested = column(vec![each(
            "/data/days",
            column(vec![each("/item/hours", bound_text("/item/temp"))]),
        )]);
        assert!(checked(nested).is_ok());
    }

    #[test]
    fn formats_only_where_a_value_is_written_as_text() {
        let number_format = json!({"kind": "progress", "value": {"bind": "/data/a", "format": "percent"},
                                   "max": 1, "tone": "accent"});
        assert_eq!(problem(number_format), Problem::BadFormat);
        let in_test = json!({"kind": "image", "data": {"bind": "/data/a", "format": "date"},
                             "fit": "cover", "max_px": 8});
        assert_eq!(problem(in_test), Problem::BadFormat);
        let time_as_number = json!({"kind": "number", "value": 1, "format": "clock"});
        assert_eq!(problem(time_as_number), Problem::BadFormat);
        let number_as_time = json!({"kind": "time", "value": 1, "format": "decimal:2"});
        assert_eq!(problem(number_as_time), Problem::BadFormat);
        let twice = json!({"kind": "number", "value": {"bind": "/data/a", "format": "integer"},
                           "format": "integer"});
        assert_eq!(problem(twice), Problem::BadFormat);
        for format in [
            "integer",
            "decimal:0",
            "decimal:6",
            "percent",
            "bytes",
            "relative",
            "clock",
            "date",
        ] {
            let part = json!({"kind": "text", "text": ["at ", {"bind": "/data/t", "format": format}],
                              "tone": "neutral", "size": "body"});
            assert!(checked(part).is_ok(), "{format}");
            let round: Format = serde_json::from_value(json!(format)).unwrap();
            assert_eq!(serde_json::to_value(round).unwrap(), json!(format));
        }
    }

    #[test]
    fn numbers_are_finite_and_bars_stay_within_their_maximum() {
        let progress = |value: serde_json::Value, max: serde_json::Value| json!({"kind": "progress", "value": value, "max": max, "tone": "accent"});
        assert!(checked(progress(json!(3), json!(4))).is_ok());
        assert!(checked(progress(json!(4), json!(4))).is_ok());
        assert!(checked(progress(json!({"bind": "/data/v"}), json!(4))).is_ok());
        for (v, m) in [
            (json!(5), json!(4)),
            (json!(-1), json!(4)),
            (json!(0), json!(0)),
            (json!(1), json!(-2)),
        ] {
            assert_eq!(
                problem(progress(v.clone(), m.clone())),
                Problem::BadNumber,
                "{v} {m}"
            );
        }
        // JSON has no NaN or infinity; layouts built in Rust are checked all the same.
        for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            let node = WidgetNode::Progress {
                value: Bindable::Literal(bad),
                max: Bindable::Literal(1.0),
                label: None,
                tone: Tone::Accent,
            };
            assert_eq!(validate(&node).unwrap_err().problem, Problem::BadNumber);
            let node = WidgetNode::Sparkline {
                values: Bindable::Literal(vec![1.0, bad]),
                tone: Tone::Accent,
            };
            assert_eq!(validate(&node).unwrap_err().problem, Problem::BadNumber);
            let node = WidgetNode::Time {
                value: Bindable::Literal(bad),
                format: Format::Date,
            };
            assert_eq!(validate(&node).unwrap_err().problem, Problem::BadNumber);
            let node = WidgetNode::When {
                test: Condition {
                    bind: "/data/a".into(),
                    op: TestOp::Gt,
                    value: Some(TestValue::Number(bad)),
                },
                then: Box::new(WidgetNode::Divider),
                otherwise: None,
            };
            assert_eq!(validate(&node).unwrap_err().problem, Problem::BadTest);
        }
    }

    #[test]
    fn sparklines_and_charts_have_bounded_points_and_series() {
        let points = |n: usize| json!(vec![1.0; n]);
        let spark = |n: usize| json!({"kind": "sparkline", "values": points(n), "tone": "accent"});
        assert!(checked(spark(MAX_POINTS)).is_ok());
        assert_eq!(problem(spark(MAX_POINTS + 1)), Problem::TooManyPoints);
        let series = |n: usize, points_each: usize| {
            json!(
                (0..n)
                    .map(|_| json!({"label": "s", "tone": "accent", "values": points(points_each)}))
                    .collect::<Vec<_>>()
            )
        };
        let chart = |series: serde_json::Value, labels: serde_json::Value| json!({"kind": "chart", "chart": "line", "series": series, "labels": labels});
        assert!(checked(chart(series(MAX_SERIES, MAX_POINTS), json!([]))).is_ok());
        assert_eq!(problem(chart(series(0, 1), json!([]))), Problem::BadSeries);
        assert_eq!(
            problem(chart(series(MAX_SERIES + 1, 1), json!([]))),
            Problem::BadSeries
        );
        assert_eq!(
            problem(chart(series(1, MAX_POINTS + 1), json!([]))),
            Problem::TooManyPoints
        );
        let labels = json!(vec!["x"; MAX_POINTS + 1]);
        assert_eq!(problem(chart(series(1, 1), labels)), Problem::TooManyPoints);
    }

    #[test]
    fn grids_have_one_to_four_columns() {
        for (columns, ok) in [(0, false), (1, true), (4, true), (5, false)] {
            let grid = json!({"kind": "grid", "columns": columns, "children": []});
            assert_eq!(checked(grid).is_ok(), ok, "{columns}");
        }
    }

    #[test]
    fn selects_choose_among_their_own_options() {
        let select = |options: serde_json::Value, value: serde_json::Value| json!({"kind": "select", "key": "s", "options": options, "value": value});
        let opts = |keys: &[&str]| {
            json!(
                keys.iter()
                    .map(|k| json!({"key": k, "label": k}))
                    .collect::<Vec<_>>()
            )
        };
        assert!(checked(select(opts(&["a", "b"]), json!("b"))).is_ok());
        assert!(checked(select(opts(&["a"]), json!({"bind": "/config/unit"}))).is_ok());
        assert_eq!(
            problem(select(opts(&["a"]), json!("z"))),
            Problem::UnknownOption("z".into())
        );
        assert_eq!(problem(select(opts(&[]), json!("a"))), Problem::BadOptions);
        let many: Vec<String> = (0..=MAX_OPTIONS).map(|i| format!("o{i}")).collect();
        let many: Vec<&str> = many.iter().map(String::as_str).collect();
        assert_eq!(
            problem(select(opts(&many), json!("o0"))),
            Problem::BadOptions
        );
        assert_eq!(
            problem(select(opts(&["a", "a"]), json!("a"))),
            Problem::DuplicateKey("a".into())
        );
        assert!(matches!(
            problem(select(opts(&["A"]), json!("A"))),
            Problem::BadKey(_)
        ));
    }

    #[test]
    fn keys_are_plain_unique_and_leave_room_for_each_suffixes() {
        for bad in ["", "UPPER", "with space", "../x", "é"] {
            assert!(
                matches!(problem(button(bad)), Problem::BadKey(_)),
                "{bad:?}"
            );
        }
        assert!(checked(button(&"k".repeat(MAX_KEY))).is_ok());
        assert!(matches!(
            problem(button(&"k".repeat(MAX_KEY + 1))),
            Problem::BadKey(_)
        ));
        assert_eq!(
            problem(column(vec![button("a"), row_list(vec![row("a")])])),
            Problem::DuplicateKey("a".into())
        );
        // Keys of repeated rows get `.<index>` once per enclosing each.
        let longest = "k".repeat(MAX_KEY - EACH_KEY_SUFFIX);
        assert!(checked(row_list(vec![each("/data/a", row(&longest))])).is_ok());
        let longer = "k".repeat(MAX_KEY - EACH_KEY_SUFFIX + 1);
        assert!(matches!(
            problem(row_list(vec![each("/data/a", row(&longer))])),
            Problem::BadKey(_)
        ));
    }

    fn row_list(items: Vec<serde_json::Value>) -> serde_json::Value {
        json!({"kind": "list", "items": items})
    }

    #[test]
    fn each_sits_among_children_with_a_bounded_max() {
        let item = bound_text("/item");
        assert!(checked(column(vec![each("/data/a", item.clone())])).is_ok());
        let grid =
            json!({"kind": "grid", "columns": 2, "children": [each("/data/a", item.clone())]});
        assert!(checked(grid).is_ok());
        // Not as the root or as a branch: it would stand for several nodes.
        assert_eq!(problem(each("/data/a", item.clone())), Problem::BadEach);
        let branch = json!({"kind": "when", "test": {"bind": "/data/a", "op": "exists"},
                            "then": each("/data/a", item.clone())});
        assert_eq!(problem(column(vec![branch])), Problem::BadEach);
        for (max, ok) in [
            (0, false),
            (1, true),
            (MAX_EACH, true),
            (MAX_EACH + 1, false),
        ] {
            let node = json!({"kind": "each", "each": "/data/a", "max": max, "item": item});
            assert_eq!(checked(column(vec![node])).is_ok(), ok, "{max}");
        }
        assert!(matches!(
            problem(column(vec![each("data/a", item)])),
            Problem::BadPointer(_)
        ));
    }

    #[test]
    fn lists_hold_only_rows_and_rows_only_sit_in_lists() {
        assert_eq!(problem(row_list(vec![text("x")])), Problem::BadListItem);
        assert_eq!(
            problem(row_list(vec![each("/data/a", text("x"))])),
            Problem::BadListItem
        );
        assert_eq!(problem(column(vec![row("r")])), Problem::BadListItem);
        assert_eq!(problem(row("r")), Problem::BadListItem);
        assert_eq!(
            problem(column(vec![each("/data/a", row("r"))])),
            Problem::BadListItem
        );
    }

    #[test]
    fn controls_are_refused_inside_each() {
        let controls = [
            button("b"),
            json!({"kind": "toggle", "key": "t", "label": "x", "note": "", "on": true, "enabled": true}),
            json!({"kind": "select", "key": "s", "value": "a", "options": [{"key": "a", "label": "A"}]}),
            json!({"kind": "text_input", "key": "i", "placeholder": "", "max": 4}),
        ];
        for control in controls {
            let inside = column(vec![each("/data/a", column(vec![control.clone()]))]);
            assert_eq!(problem(inside), Problem::ControlInEach, "{control}");
            assert!(checked(column(vec![control])).is_ok());
        }
    }

    #[test]
    fn when_operators_take_the_values_they_compare() {
        let when =
            |test: serde_json::Value| json!({"kind": "when", "test": test, "then": text("yes")});
        for good in [
            json!({"bind": "/data/a", "op": "exists"}),
            json!({"bind": "/data/a", "op": "eq", "value": "ok"}),
            json!({"bind": "/data/a", "op": "eq", "value": 3}),
            json!({"bind": "/data/a", "op": "eq", "value": true}),
            json!({"bind": "/data/a", "op": "ne", "value": "ok"}),
            json!({"bind": "/data/a", "op": "lt", "value": 0.5}),
            json!({"bind": "/data/a", "op": "gt", "value": -3}),
        ] {
            assert!(checked(when(good.clone())).is_ok(), "{good}");
        }
        for bad in [
            json!({"bind": "/data/a", "op": "exists", "value": 1}),
            json!({"bind": "/data/a", "op": "eq"}),
            json!({"bind": "/data/a", "op": "ne"}),
            json!({"bind": "/data/a", "op": "lt", "value": "3"}),
            json!({"bind": "/data/a", "op": "gt", "value": true}),
            json!({"bind": "/data/a", "op": "gt"}),
        ] {
            assert_eq!(problem(when(bad.clone())), Problem::BadTest, "{bad}");
        }
        let hostile = when(json!({"bind": "/data/a", "op": "eq", "value": "a\u{202e}"}));
        assert_eq!(problem(hostile), Problem::UnsafeText);
        // `null` reads as no value, which `eq` refuses; a list is no literal at all.
        let null = when(json!({"bind": "/data/a", "op": "eq", "value": null}));
        assert_eq!(problem(null), Problem::BadTest);
        let list = when(json!({"bind": "/data/a", "op": "eq", "value": [1]}));
        assert!(parse(list).is_err());
    }

    #[test]
    fn button_actions_are_command_ids() {
        let with = |action: &str| json!({"kind": "button", "key": "b", "label": "x", "tone": "neutral", "action": action});
        assert!(checked(with("refresh")).is_ok());
        assert!(checked(with(&"a".repeat(MAX_CONTRIBUTION_ID))).is_ok());
        for bad in [
            "",
            "Refresh",
            "a.b",
            "browser:close",
            "../x",
            &"a".repeat(MAX_CONTRIBUTION_ID + 1),
        ] {
            assert!(
                matches!(problem(with(bad)), Problem::BadAction(_)),
                "{bad:?}"
            );
        }
    }

    #[test]
    fn errors_say_where_the_problem_is() {
        let layout = column(vec![text("ok"), column(vec![bound_text("/item/x")])]);
        let err = checked(layout).unwrap_err();
        assert_eq!(err.at, "/children/1/children/0/text");
        assert_eq!(
            err.to_string(),
            "a binding to /item outside an each at /children/1/children/0/text"
        );
    }
}
