//! A plugin's settings: the schema its package declares (`contributes.settings`), the
//! values the user chose, and declarative migrations between schema versions.
//!
//! Values are checked here, in Rust, when they are loaded and on every change; the UI
//! page's controls are a convenience, not the check. A migration that fails keeps the
//! old values and says why: values are never reset silently.
//!
//! The schema is a small typed subset rather than JSON Schema
//! (`docs/plugins/events-and-contributions.md`, section 4):
//!
//! ```json
//! {
//!   "settings": [
//!     { "key": "city", "type": "string", "label": "City", "default": "Oslo",
//!       "max_length": 80 },
//!     { "key": "units", "type": "enum", "label": "Units", "default": "metric",
//!       "options": [{ "value": "metric", "label": "Metric" },
//!                   { "value": "imperial", "label": "Imperial" }],
//!       "persist": "plain" },
//!     { "key": "endpoint", "type": "url", "label": "Server", "grants_host": true }
//!   ],
//!   "migrations": [
//!     { "from": 1, "steps": [{ "op": "rename", "from": "town", "to": "city" }] }
//!   ]
//! }
//! ```
//!
//! A plugin with many settings spreads them over pages, grouped under categories: the
//! settings' sidebar shows the categories as headings under the plugin's entry and the
//! pages under them. With `categories`, every setting names its page and every page has
//! a setting; without, the settings form one page, as before categories existed.
//!
//! ```json
//! {
//!   "categories": [
//!     { "title": "Forecast", "pages": [{ "id": "place", "title": "Place" },
//!                                      { "id": "units", "title": "Units" }] }
//!   ],
//!   "settings": [
//!     { "key": "city", "type": "string", "label": "City", "page": "place" },
//!     { "key": "units", "type": "enum", "label": "Units", "page": "units",
//!       "options": [{ "value": "metric", "label": "Metric" }] }
//!   ]
//! }
//! ```

use ipc::url::parse_web_url;
use serde::Deserialize;
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

/// Not documented: settings in one schema.
pub const MAX_SETTINGS: usize = 64;
/// Characters of a `string` value, and the most a schema may allow.
pub const MAX_STRING: usize = 1_000;
/// Not documented: items of a `list` value.
pub const MAX_LIST_ITEMS: usize = 100;
/// Not documented: options of an `enum`.
pub const MAX_OPTIONS: usize = 32;
/// Characters of a label (as a command title).
pub const MAX_LABEL: usize = 64;
/// Not documented: characters of a note or a section name.
pub const MAX_NOTE: usize = 200;
/// Not documented: bytes of the schema file.
pub const MAX_SCHEMA_BYTES: usize = 64 * 1024;
/// Not documented: migrations, and steps in one.
pub const MAX_MIGRATIONS: usize = 64;
/// Not documented: characters of a hotkey (`Ctrl+Shift+K`).
pub const MAX_HOTKEY: usize = 64;
/// The characters of a URL value, as the protocol's limit.
pub const MAX_URL: usize = ipc::limits::MAX_URL;
/// Not documented: categories in one schema, and pages in one category.
pub const MAX_CATEGORIES: usize = 8;
/// Not documented: pages in one schema, every category together, so that a plugin's
/// entry in the settings' sidebar stays a short list.
pub const MAX_PAGES: usize = 16;

/// Why a schema or a value was refused, or a migration failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal(pub String);

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

fn refuse<T>(text: impl Into<String>) -> Result<T, Refusal> {
    Err(Refusal(text.into()))
}

/// One setting.
#[derive(Debug, Clone, PartialEq)]
pub struct Setting {
    /// `[a-z0-9_]`, 1 to 32 characters, unique in the schema.
    pub key: String,
    pub label: String,
    pub note: Option<String>,
    pub section: Option<String>,
    /// The id of the page it is on; `None` in a schema without categories.
    pub page: Option<String>,
    pub kind: Kind,
    /// Kept in `config.json` in plain text whatever the store mode; only for kinds that
    /// cannot carry browsing data (`bool`, `enum`, `integer`, `hotkey`).
    pub plain: bool,
}

/// What a setting holds, its constraints and its default.
#[derive(Debug, Clone, PartialEq)]
pub enum Kind {
    Bool {
        default: bool,
    },
    Enum {
        /// Value and label, in order.
        options: Vec<(String, String)>,
        default: String,
    },
    Integer {
        min: i64,
        max: i64,
        step: i64,
        default: i64,
        unit: Option<String>,
    },
    String {
        max_length: usize,
        default: String,
    },
    /// An `https` URL, or empty for none. With `grants_host`, the host of a saved value
    /// is confirmed by the user and then granted under `net:user`.
    Url {
        default: String,
        grants_host: bool,
    },
    /// A key combination as the keyboard settings write it, or empty for none.
    Hotkey {
        default: String,
    },
    List {
        item: Item,
        max_items: usize,
        default: Vec<String>,
        grants_host: bool,
    },
}

/// The items of a `list`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Item {
    String,
    Url,
}

/// One declarative migration step.
#[derive(Debug, Clone, PartialEq)]
pub enum Step {
    /// Moves a value to another key; fails if both are present.
    Rename { from: String, to: String },
    /// Drops a value.
    Remove { key: String },
    /// A value still at the old default takes the new one.
    SetDefault { key: String, from: Value, to: Value },
    /// Replaces enum values by the map; other values are kept.
    MapEnum {
        key: String,
        map: BTreeMap<String, String>,
    },
}

/// A heading in the plugin's entry of the settings' sidebar, over its pages.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Category {
    pub title: String,
    pub pages: Vec<Page>,
}

/// A page of a plugin's settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Page {
    /// `[a-z0-9_]`, 1 to 32 characters, unique in the schema; settings name it.
    pub id: String,
    pub title: String,
}

/// A plugin's settings schema.
#[derive(Debug, Clone, PartialEq)]
pub struct Schema {
    /// The manifest's `contributes.settings.version`.
    pub version: u32,
    /// Empty: the settings form one page.
    pub categories: Vec<Category>,
    pub settings: Vec<Setting>,
    /// Steps from each version to the next, by the version they start from.
    migrations: BTreeMap<u32, Vec<Step>>,
}

mod raw {
    use serde::{Deserialize, Deserializer};
    use serde_json::Value;
    use std::collections::BTreeMap;

    /// A present field becomes `Some`; an explicit `null` is refused rather than read
    /// as absent, as in manifests.
    fn present<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
        d: D,
    ) -> Result<Option<T>, D::Error> {
        T::deserialize(d).map(Some)
    }

    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    pub struct Schema {
        #[serde(default, deserialize_with = "present")]
        pub categories: Option<Vec<Category>>,
        pub settings: Vec<Setting>,
        #[serde(default)]
        pub migrations: Vec<Migration>,
    }

    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    pub struct Category {
        pub title: String,
        pub pages: Vec<Page>,
    }

    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    pub struct Page {
        pub id: String,
        pub title: String,
    }

    /// Every field of every kind; which ones a kind may have is checked after.
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    pub struct Setting {
        pub key: String,
        #[serde(rename = "type")]
        pub kind: String,
        pub label: String,
        #[serde(default, deserialize_with = "present")]
        pub note: Option<String>,
        #[serde(default, deserialize_with = "present")]
        pub section: Option<String>,
        #[serde(default, deserialize_with = "present")]
        pub page: Option<String>,
        #[serde(default, deserialize_with = "present")]
        pub default: Option<Value>,
        #[serde(default, deserialize_with = "present")]
        pub persist: Option<String>,
        #[serde(default, deserialize_with = "present")]
        pub options: Option<Vec<Choice>>,
        #[serde(default, deserialize_with = "present")]
        pub min: Option<i64>,
        #[serde(default, deserialize_with = "present")]
        pub max: Option<i64>,
        #[serde(default, deserialize_with = "present")]
        pub step: Option<i64>,
        #[serde(default, deserialize_with = "present")]
        pub unit: Option<String>,
        #[serde(default, deserialize_with = "present")]
        pub max_length: Option<usize>,
        #[serde(default, deserialize_with = "present")]
        pub item: Option<String>,
        #[serde(default, deserialize_with = "present")]
        pub max_items: Option<usize>,
        #[serde(default, deserialize_with = "present")]
        pub grants_host: Option<bool>,
    }

    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    pub struct Choice {
        pub value: String,
        pub label: String,
    }

    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    pub struct Migration {
        pub from: u32,
        pub steps: Vec<Step>,
    }

    #[derive(Deserialize)]
    #[serde(deny_unknown_fields, tag = "op", rename_all = "snake_case")]
    pub enum Step {
        Rename {
            from: String,
            to: String,
        },
        Remove {
            key: String,
        },
        SetDefault {
            key: String,
            from: Value,
            to: Value,
        },
        MapEnum {
            key: String,
            map: BTreeMap<String, String>,
        },
    }
}

/// Whether `id` is 1 to 32 of `a-z`, `0-9` and `_`, as setting keys, option values
/// and page ids are.
fn is_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 32
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

fn check_key(key: &str) -> Result<(), Refusal> {
    if is_id(key) {
        Ok(())
    } else {
        refuse(format!(
            "setting key {key:?} is not 1 to 32 of a-z, 0-9 and _"
        ))
    }
}

/// Checks the categories and their pages: titles, page ids unique in the schema, and
/// how many there are.
fn parse_categories(raw: Vec<raw::Category>) -> Result<Vec<Category>, Refusal> {
    if raw.is_empty() || raw.len() > MAX_CATEGORIES {
        return refuse(format!(
            "a schema with categories has 1 to {MAX_CATEGORIES} of them"
        ));
    }
    let mut titles = BTreeSet::new();
    let mut ids = BTreeSet::new();
    let mut categories = Vec::new();
    for category in raw {
        check_text("a category's title", &category.title, MAX_LABEL)?;
        if !titles.insert(category.title.clone()) {
            return refuse(format!("category {:?} is declared twice", category.title));
        }
        if category.pages.is_empty() || category.pages.len() > MAX_CATEGORIES {
            return refuse(format!(
                "category {:?} has 1 to {MAX_CATEGORIES} pages",
                category.title
            ));
        }
        let mut pages = Vec::new();
        for page in category.pages {
            if !is_id(&page.id) {
                return refuse(format!(
                    "page id {:?} is not 1 to 32 of a-z, 0-9 and _",
                    page.id
                ));
            }
            check_text("a page's title", &page.title, MAX_LABEL)?;
            if !ids.insert(page.id.clone()) {
                return refuse(format!("page {:?} is declared twice", page.id));
            }
            pages.push(Page {
                id: page.id,
                title: page.title,
            });
        }
        categories.push(Category {
            title: category.title,
            pages,
        });
    }
    if ids.len() > MAX_PAGES {
        return refuse(format!("a schema has at most {MAX_PAGES} pages"));
    }
    Ok(categories)
}

/// Checks that with categories every setting is on a declared page and every page has
/// a setting, and that without categories no setting names a page.
fn check_pages(categories: &[Category], settings: &[Setting]) -> Result<(), Refusal> {
    let declared: BTreeSet<&str> = categories
        .iter()
        .flat_map(|c| &c.pages)
        .map(|p| p.id.as_str())
        .collect();
    let mut used = BTreeSet::new();
    for setting in settings {
        let key = &setting.key;
        match &setting.page {
            Some(page) if declared.is_empty() => {
                return refuse(format!(
                    "setting {key:?} is on page {page:?}, but the schema declares no categories"
                ));
            }
            Some(page) if !declared.contains(page.as_str()) => {
                return refuse(format!(
                    "setting {key:?} is on page {page:?}, which no category declares"
                ));
            }
            Some(page) => {
                used.insert(page.as_str());
            }
            None if !declared.is_empty() => {
                return refuse(format!(
                    "setting {key:?} names no page: with categories, every setting is on a page"
                ));
            }
            None => {}
        }
    }
    if let Some(empty) = declared.difference(&used).next() {
        return refuse(format!("page {empty:?} has no setting"));
    }
    Ok(())
}

fn check_text(what: &str, text: &str, max: usize) -> Result<(), Refusal> {
    let chars = text.chars().count();
    if chars == 0 || chars > max {
        return refuse(format!("{what} must have 1 to {max} characters"));
    }
    if text.chars().any(char::is_control) {
        return refuse(format!("{what} contains a control character"));
    }
    Ok(())
}

/// The host of an `https` URL value with a host name on the default port, the only
/// kind the plugin network client reaches; `None` for anything else.
fn https_host(value: &str) -> Option<String> {
    let url = parse_web_url(value).ok()?;
    let reachable = url.scheme == "https" && !url.host_is_ip() && url.port.is_none_or(|p| p == 443);
    reachable.then(|| url.host.to_ascii_lowercase())
}

fn check_hotkey(value: &str) -> bool {
    value.len() <= MAX_HOTKEY
        && value
            .chars()
            .all(|c| c.is_ascii_graphic() && c != '"' && c != '\\')
}

impl Kind {
    /// Whether `value` is one this kind holds.
    fn check(&self, value: &Value) -> Result<(), String> {
        match (self, value) {
            (Kind::Bool { .. }, Value::Bool(_)) => Ok(()),
            (Kind::Enum { options, .. }, Value::String(s)) => {
                if options.iter().any(|(v, _)| v == s) {
                    Ok(())
                } else {
                    Err(format!("{s:?} is not one of the options"))
                }
            }
            (Kind::Integer { min, max, step, .. }, Value::Number(n)) => {
                let Some(n) = n.as_i64() else {
                    return Err("is not an integer".to_string());
                };
                if n < *min || n > *max {
                    Err(format!("{n} is not between {min} and {max}"))
                } else if (n - min) % step != 0 {
                    Err(format!("{n} is not a step of {step} from {min}"))
                } else {
                    Ok(())
                }
            }
            (Kind::String { max_length, .. }, Value::String(s)) => {
                if s.chars().count() > *max_length {
                    Err(format!("is longer than {max_length} characters"))
                } else if s.chars().any(char::is_control) {
                    Err("contains a control character".to_string())
                } else {
                    Ok(())
                }
            }
            (Kind::Url { .. }, Value::String(s)) => check_url(s),
            (Kind::Hotkey { .. }, Value::String(s)) => {
                if check_hotkey(s) {
                    Ok(())
                } else {
                    Err(format!("{s:?} is not a key combination"))
                }
            }
            (
                Kind::List {
                    item, max_items, ..
                },
                Value::Array(items),
            ) => {
                if items.len() > *max_items {
                    return Err(format!("has more than {max_items} items"));
                }
                for value in items {
                    let Value::String(s) = value else {
                        return Err("has an item that is not text".to_string());
                    };
                    match item {
                        Item::Url => check_url(s)?,
                        Item::String => {
                            if s.is_empty() || s.chars().count() > MAX_STRING {
                                return Err(format!(
                                    "has an item that is empty or longer than {MAX_STRING} characters"
                                ));
                            }
                            if s.chars().any(char::is_control) {
                                return Err("has an item with a control character".to_string());
                            }
                        }
                    }
                }
                Ok(())
            }
            _ => Err(format!("is not a {}", self.name())),
        }
    }

    fn name(&self) -> &'static str {
        match self {
            Kind::Bool { .. } => "bool",
            Kind::Enum { .. } => "enum",
            Kind::Integer { .. } => "integer",
            Kind::String { .. } => "string",
            Kind::Url { .. } => "url",
            Kind::Hotkey { .. } => "hotkey",
            Kind::List { .. } => "list",
        }
    }

    /// The default as a JSON value.
    pub fn default_value(&self) -> Value {
        match self {
            Kind::Bool { default } => Value::Bool(*default),
            Kind::Integer { default, .. } => Value::from(*default),
            Kind::Enum { default, .. }
            | Kind::String { default, .. }
            | Kind::Url { default, .. }
            | Kind::Hotkey { default } => Value::String(default.clone()),
            Kind::List { default, .. } => {
                Value::Array(default.iter().cloned().map(Value::String).collect())
            }
        }
    }
}

fn check_url(s: &str) -> Result<(), String> {
    if s.is_empty() {
        return Ok(());
    }
    if s.len() > MAX_URL {
        return Err(format!("is longer than {MAX_URL} bytes"));
    }
    if https_host(s).is_none() {
        return Err(format!(
            "{s:?} is not an https address with a host name on the default port"
        ));
    }
    Ok(())
}

impl Schema {
    /// Parses and checks the schema file of a package whose manifest declares
    /// `version`. Refused: anything not in the vocabulary above, a field that does not
    /// belong to the setting's type, a default that does not fit its own constraints,
    /// duplicate keys, and migrations for versions at or past `version`.
    pub fn parse(bytes: &[u8], version: u32) -> Result<Schema, Refusal> {
        if bytes.len() > MAX_SCHEMA_BYTES {
            return refuse(format!(
                "the settings schema has more than {MAX_SCHEMA_BYTES} bytes"
            ));
        }
        if version == 0 {
            return refuse("the settings version starts at 1");
        }
        let raw: raw::Schema = serde_json::from_slice(bytes)
            .map_err(|e| Refusal(format!("the settings schema is not valid: {e}")))?;
        if raw.settings.is_empty() || raw.settings.len() > MAX_SETTINGS {
            return refuse(format!(
                "a settings schema has 1 to {MAX_SETTINGS} settings"
            ));
        }
        let mut keys = BTreeSet::new();
        let mut settings = Vec::new();
        for setting in raw.settings {
            let key = setting.key.clone();
            let parsed =
                parse_setting(setting).map_err(|e| Refusal(format!("setting {key:?}: {e}")))?;
            if !keys.insert(parsed.key.clone()) {
                return refuse(format!("setting {key:?} is declared twice"));
            }
            settings.push(parsed);
        }
        let categories = match raw.categories {
            None => Vec::new(),
            Some(categories) => parse_categories(categories)?,
        };
        check_pages(&categories, &settings)?;
        if raw.migrations.len() > MAX_MIGRATIONS {
            return refuse(format!("a schema has at most {MAX_MIGRATIONS} migrations"));
        }
        let mut migrations = BTreeMap::new();
        for migration in raw.migrations {
            if migration.from == 0 || migration.from >= version {
                return refuse(format!(
                    "a migration from version {} does not lead to a version up to {version}",
                    migration.from
                ));
            }
            if migration.steps.len() > MAX_MIGRATIONS {
                return refuse(format!("a migration has at most {MAX_MIGRATIONS} steps"));
            }
            let steps = migration
                .steps
                .into_iter()
                .map(parse_step)
                .collect::<Result<Vec<_>, _>>()?;
            if migrations.insert(migration.from, steps).is_some() {
                return refuse(format!(
                    "two migrations start from version {}",
                    migration.from
                ));
            }
        }
        Ok(Schema {
            version,
            categories,
            settings,
            migrations,
        })
    }

    /// Every setting at its default.
    pub fn defaults(&self) -> Map<String, Value> {
        self.settings
            .iter()
            .map(|s| (s.key.clone(), s.kind.default_value()))
            .collect()
    }

    /// The setting `key`.
    pub fn setting(&self, key: &str) -> Option<&Setting> {
        self.settings.iter().find(|s| s.key == key)
    }

    /// Checks stored values: every key known and every value valid. Settings missing
    /// from `values` take their default (a setting added without a version change).
    pub fn validate(&self, values: &Map<String, Value>) -> Result<Map<String, Value>, Refusal> {
        for key in values.keys() {
            if self.setting(key).is_none() {
                return refuse(format!("{key:?} is not a setting"));
            }
        }
        let mut checked = Map::new();
        for setting in &self.settings {
            match values.get(&setting.key) {
                Some(value) => {
                    setting
                        .kind
                        .check(value)
                        .map_err(|e| Refusal(format!("{}: the value {e}", setting.key)))?;
                    checked.insert(setting.key.clone(), value.clone());
                }
                None => {
                    checked.insert(setting.key.clone(), setting.kind.default_value());
                }
            }
        }
        Ok(checked)
    }

    /// `values` with `key` set to `value`, if it is a valid value of that setting.
    pub fn change(
        &self,
        values: &Map<String, Value>,
        key: &str,
        value: Value,
    ) -> Result<Map<String, Value>, Refusal> {
        let setting = self
            .setting(key)
            .ok_or_else(|| Refusal(format!("{key:?} is not a setting")))?;
        setting
            .kind
            .check(&value)
            .map_err(|e| Refusal(format!("{}: the value {e}", setting.key)))?;
        let mut changed = values.clone();
        changed.insert(key.to_string(), value);
        Ok(changed)
    }

    /// Brings values kept under schema version `from` to this version: the migrations
    /// from `from` up, in order, then [`Schema::validate`]. A version without a
    /// migration changes nothing. On failure nothing is changed and the reason says
    /// which step failed.
    pub fn migrate(
        &self,
        from: u32,
        values: &Map<String, Value>,
    ) -> Result<Map<String, Value>, Refusal> {
        if from > self.version {
            return refuse(format!(
                "the values are of settings version {from}, newer than the plugin's {}",
                self.version
            ));
        }
        let mut values = values.clone();
        for (start, steps) in self.migrations.range(from..self.version) {
            for (n, step) in steps.iter().enumerate() {
                apply(step, &mut values).map_err(|e| {
                    Refusal(format!(
                        "migration from version {start}, step {}: {e}",
                        n + 1
                    ))
                })?;
            }
        }
        self.validate(&values)
    }

    /// The hosts that `grants_host` settings name in `values`, lower-case.
    pub fn hosts(&self, values: &Map<String, Value>) -> BTreeSet<String> {
        let mut hosts = BTreeSet::new();
        for setting in &self.settings {
            let urls: Vec<&str> = match (&setting.kind, values.get(&setting.key)) {
                (
                    Kind::Url {
                        grants_host: true, ..
                    },
                    Some(Value::String(s)),
                ) => vec![s.as_str()],
                (
                    Kind::List {
                        grants_host: true, ..
                    },
                    Some(Value::Array(items)),
                ) => items.iter().filter_map(Value::as_str).collect(),
                _ => Vec::new(),
            };
            hosts.extend(urls.into_iter().filter_map(https_host));
        }
        hosts
    }

    /// Whether any setting grants hosts (the plugin then needs `net:user`).
    pub fn grants_hosts(&self) -> bool {
        self.settings.iter().any(|s| {
            matches!(
                s.kind,
                Kind::Url {
                    grants_host: true,
                    ..
                } | Kind::List {
                    grants_host: true,
                    ..
                }
            )
        })
    }
}

fn apply(step: &Step, values: &mut Map<String, Value>) -> Result<(), String> {
    match step {
        Step::Rename { from, to } => {
            if let Some(value) = values.remove(from) {
                if values.contains_key(to) {
                    return Err(format!("{to:?} has a value already"));
                }
                values.insert(to.clone(), value);
            }
        }
        Step::Remove { key } => {
            values.remove(key);
        }
        Step::SetDefault { key, from, to } => {
            if values.get(key) == Some(from) {
                values.insert(key.clone(), to.clone());
            }
        }
        Step::MapEnum { key, map } => {
            if let Some(Value::String(s)) = values.get(key)
                && let Some(new) = map.get(s)
            {
                values.insert(key.clone(), Value::String(new.clone()));
            }
        }
    }
    Ok(())
}

fn parse_step(step: raw::Step) -> Result<Step, Refusal> {
    Ok(match step {
        raw::Step::Rename { from, to } => {
            check_key(&from)?;
            check_key(&to)?;
            Step::Rename { from, to }
        }
        raw::Step::Remove { key } => {
            check_key(&key)?;
            Step::Remove { key }
        }
        raw::Step::SetDefault { key, from, to } => {
            check_key(&key)?;
            Step::SetDefault { key, from, to }
        }
        raw::Step::MapEnum { key, map } => {
            check_key(&key)?;
            if map.len() > MAX_OPTIONS {
                return refuse(format!("a map_enum step maps at most {MAX_OPTIONS} values"));
            }
            Step::MapEnum { key, map }
        }
    })
}

fn parse_setting(raw: raw::Setting) -> Result<Setting, Refusal> {
    check_key(&raw.key)?;
    check_text("the label", &raw.label, MAX_LABEL)?;
    if let Some(note) = &raw.note {
        check_text("the note", note, MAX_NOTE)?;
    }
    if let Some(section) = &raw.section {
        check_text("the section", section, MAX_NOTE)?;
    }
    // Fields each type may have besides key, type, label, note, section, page, default
    // and persist. The page is checked with the categories (`check_pages`).
    let fields: [(&str, bool); 9] = [
        ("options", raw.options.is_some()),
        ("min", raw.min.is_some()),
        ("max", raw.max.is_some()),
        ("step", raw.step.is_some()),
        ("unit", raw.unit.is_some()),
        ("max_length", raw.max_length.is_some()),
        ("item", raw.item.is_some()),
        ("max_items", raw.max_items.is_some()),
        ("grants_host", raw.grants_host.is_some()),
    ];
    let allowed: &[&str] = match raw.kind.as_str() {
        "bool" | "hotkey" => &[],
        "enum" => &["options"],
        "integer" => &["min", "max", "step", "unit"],
        "string" => &["max_length"],
        "url" => &["grants_host"],
        "list" => &["item", "max_items", "grants_host"],
        other => return refuse(format!("{other:?} is not a setting type")),
    };
    for (field, present) in fields {
        if present && !allowed.contains(&field) {
            return refuse(format!("a {} setting has no {field}", raw.kind));
        }
    }
    let plain = match raw.persist.as_deref() {
        None => false,
        Some("plain") => {
            if !matches!(raw.kind.as_str(), "bool" | "enum" | "integer" | "hotkey") {
                return refuse(format!(
                    "a {} setting cannot be kept in plain text: it could carry browsing data",
                    raw.kind
                ));
            }
            true
        }
        Some(other) => return refuse(format!("persist {other:?} is not \"plain\"")),
    };
    let default = raw.default;
    let text_default = |what: &str| -> Result<String, Refusal> {
        match &default {
            None => Ok(String::new()),
            Some(Value::String(s)) => Ok(s.clone()),
            Some(_) => refuse(format!("the default of a {what} setting is text")),
        }
    };
    let kind = match raw.kind.as_str() {
        "bool" => Kind::Bool {
            default: match default {
                None => false,
                Some(Value::Bool(b)) => b,
                Some(_) => return refuse("the default of a bool setting is true or false"),
            },
        },
        "enum" => {
            let options = raw.options.unwrap_or_default();
            if options.is_empty() || options.len() > MAX_OPTIONS {
                return refuse(format!("an enum setting has 1 to {MAX_OPTIONS} options"));
            }
            let mut values = BTreeSet::new();
            let mut parsed = Vec::new();
            for option in options {
                check_key(&option.value)?;
                check_text("an option's label", &option.label, MAX_LABEL)?;
                if !values.insert(option.value.clone()) {
                    return refuse(format!("option {:?} is listed twice", option.value));
                }
                parsed.push((option.value, option.label));
            }
            let default = match default {
                None => parsed[0].0.clone(),
                Some(_) => text_default("enum")?,
            };
            Kind::Enum {
                options: parsed,
                default,
            }
        }
        "integer" => {
            let (Some(min), Some(max)) = (raw.min, raw.max) else {
                return refuse("an integer setting has a min and a max");
            };
            let step = raw.step.unwrap_or(1);
            if min > max || step < 1 {
                return refuse("an integer setting needs min <= max and a step of 1 or more");
            }
            // Values travel as JSON numbers, exact up to 2^53.
            const SAFE: i64 = (1 << 53) - 1;
            if min < -SAFE || max > SAFE {
                return refuse("an integer setting stays within +-(2^53 - 1)");
            }
            if let Some(unit) = &raw.unit {
                check_text("the unit", unit, 16)?;
            }
            let default = match default {
                None => min,
                Some(Value::Number(n)) => n
                    .as_i64()
                    .ok_or_else(|| Refusal("the default is not an integer".to_string()))?,
                Some(_) => return refuse("the default of an integer setting is a number"),
            };
            Kind::Integer {
                min,
                max,
                step,
                default,
                unit: raw.unit,
            }
        }
        "string" => {
            let max_length = raw.max_length.unwrap_or(MAX_STRING);
            if max_length == 0 || max_length > MAX_STRING {
                return refuse(format!("max_length is 1 to {MAX_STRING}"));
            }
            Kind::String {
                max_length,
                default: text_default("string")?,
            }
        }
        "url" => Kind::Url {
            default: text_default("url")?,
            grants_host: raw.grants_host.unwrap_or(false),
        },
        "hotkey" => Kind::Hotkey {
            default: text_default("hotkey")?,
        },
        "list" => {
            let item = match raw.item.as_deref() {
                Some("string") => Item::String,
                Some("url") => Item::Url,
                _ => return refuse("a list setting has item \"string\" or \"url\""),
            };
            let max_items = raw.max_items.unwrap_or(MAX_LIST_ITEMS);
            if max_items == 0 || max_items > MAX_LIST_ITEMS {
                return refuse(format!("max_items is 1 to {MAX_LIST_ITEMS}"));
            }
            let grants_host = raw.grants_host.unwrap_or(false);
            if grants_host && item != Item::Url {
                return refuse("only a list of urls can grant hosts");
            }
            let default = match default {
                None => Vec::new(),
                Some(Value::Array(items)) => items
                    .into_iter()
                    .map(|v| match v {
                        Value::String(s) => Ok(s),
                        _ => refuse("the default of a list setting is a list of text"),
                    })
                    .collect::<Result<Vec<_>, _>>()?,
                Some(_) => return refuse("the default of a list setting is a list"),
            };
            Kind::List {
                item,
                max_items,
                default,
                grants_host,
            }
        }
        other => return refuse(format!("{other:?} is not a setting type")),
    };
    kind.check(&kind.default_value())
        .map_err(|e| Refusal(format!("the default {e}")))?;
    // A default host would be granted without the user typing it.
    if matches!(
        kind,
        Kind::Url {
            grants_host: true,
            ..
        } | Kind::List {
            grants_host: true,
            ..
        }
    ) && kind.default_value() != Value::String(String::new())
        && kind.default_value() != Value::Array(Vec::new())
    {
        return refuse("a setting that grants hosts has no default: the user enters them");
    }
    Ok(Setting {
        key: raw.key,
        label: raw.label,
        note: raw.note,
        section: raw.section,
        page: raw.page,
        kind,
        plain,
    })
}

/// The values kept for a plugin (`config.json`): the schema version they were written
/// under and the values.
#[derive(Debug, Clone, PartialEq, Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct Kept {
    pub version: u32,
    pub values: Map<String, Value>,
}

impl Kept {
    /// The values to write to `config.json`: plain ones always, the others only when
    /// `all` (a `local` store, which may keep anything on disk).
    pub fn of(schema: &Schema, values: &Map<String, Value>, all: bool) -> Kept {
        let values = values
            .iter()
            .filter(|(key, _)| all || schema.setting(key).is_some_and(|s| s.plain))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        Kept {
            version: schema.version,
            values,
        }
    }

    /// Reads `config.json`; strict, like every file read from the profile.
    pub fn parse(bytes: &[u8]) -> Result<Kept, Refusal> {
        if bytes.len() > MAX_SCHEMA_BYTES * 4 {
            return refuse("the kept settings are too large");
        }
        serde_json::from_slice(bytes)
            .map_err(|e| Refusal(format!("the kept settings are not valid: {e}")))
    }
}

#[cfg(test)]
mod tests;
