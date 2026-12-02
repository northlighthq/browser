//! Turns a validated widget layout into the literal tree the UI page draws: bindings
//! replaced by values of the widget's data, configuration or `each` item, `each`
//! repeated, `when` decided, and numbers and times written as text
//! (`docs/plugins/components.md`, sections 1 and 1.1).
//!
//! The UI page never sees a pointer, a test or a template, and runs nothing of the
//! plugin's: it gets texts, numbers and booleans. Values come from a data source or a
//! plugin, so they are untrusted: text taken from them has control, bidi and zero-width
//! characters replaced and is cut to the text limit, and a value that is missing or not
//! of the field's type is drawn as an em dash (texts), zero (bars) or off (switches),
//! never as the pointer. Repeated items stop once the drawn tree reaches the node limit.
//!
//! Everything the result depends on is passed in, the time and the time zone included,
//! so resolution is a pure function.

use crate::components::{Direction, Gap, MAX_NODES, MAX_TEXT, TextSize, Tone, safe_text};
use crate::layout::{
    Bindable, Binding, ChartSeries, Condition, Format, TestOp, TestValue, TextPart, TextValue,
    WidgetNode,
};
use serde_json::Value;

/// What a missing value is drawn as in text.
pub const MISSING: &str = "\u{2014}";

/// What bindings are resolved against.
pub struct Context<'a> {
    /// The last response of the widget's data source, if it has one.
    pub data: Option<&'a Value>,
    /// The placed copy's configuration.
    pub config: &'a Value,
    /// Now, in milliseconds since the Unix epoch (for `relative`).
    pub now_ms: f64,
    /// The local time zone's offset from UTC, in minutes (for `clock` and `date`).
    pub utc_offset_minutes: i32,
}

/// The literal tree for `layout`. A `when` at the root whose test chooses nothing draws
/// an empty column.
pub fn resolve(layout: &WidgetNode, context: &Context) -> WidgetNode {
    let mut walk = Walk {
        context,
        items: Vec::new(),
        nodes: 0,
        suffix: String::new(),
    };
    walk.single(layout).unwrap_or(WidgetNode::Stack {
        direction: Direction::Column,
        gap: Gap::None,
        children: Vec::new(),
    })
}

struct Walk<'a> {
    context: &'a Context<'a>,
    /// The items of the enclosing `each` nodes, innermost last.
    items: Vec<&'a Value>,
    nodes: usize,
    /// Appended to `list_item` keys: `.<index>` per enclosing `each`.
    suffix: String,
}

impl<'a> Walk<'a> {
    /// The node itself, or what a `when` chose; `None` when nothing is drawn.
    fn single(&mut self, node: &'a WidgetNode) -> Option<WidgetNode> {
        if let WidgetNode::When {
            test,
            then,
            otherwise,
        } = node
        {
            let branch = if self.holds(test) {
                Some(then)
            } else {
                otherwise.as_ref()
            };
            return branch.and_then(|b| self.single(b));
        }
        if self.nodes >= MAX_NODES {
            return None;
        }
        self.nodes += 1;
        Some(self.node(node))
    }

    /// Children, with `each` repeated and `when` decided.
    fn children(&mut self, children: &'a [WidgetNode]) -> Vec<WidgetNode> {
        let mut out = Vec::new();
        for child in children {
            if let WidgetNode::Each { each, max, item } = child {
                let list = self.lookup(each).and_then(Value::as_array);
                let limit = max.unwrap_or(crate::layout::MAX_EACH) as usize;
                for (i, element) in list.into_iter().flatten().take(limit).enumerate() {
                    if self.nodes >= MAX_NODES {
                        break;
                    }
                    self.items.push(element);
                    let outer = self.suffix.len();
                    self.suffix.push_str(&format!(".{i}"));
                    if let Some(node) = self.single(item) {
                        out.push(node);
                    }
                    self.suffix.truncate(outer);
                    self.items.pop();
                }
            } else if let Some(node) = self.single(child) {
                out.push(node);
            }
        }
        out
    }

    fn node(&mut self, node: &'a WidgetNode) -> WidgetNode {
        use WidgetNode as N;
        match node {
            N::Stack {
                direction,
                gap,
                children,
            } => N::Stack {
                direction: *direction,
                gap: *gap,
                children: self.children(children),
            },
            N::Grid { columns, children } => N::Grid {
                columns: *columns,
                children: self.children(children),
            },
            N::Divider => N::Divider,
            N::Spacer { size } => N::Spacer { size: *size },
            N::Text { text, tone, size } => N::Text {
                text: self.text(text),
                tone: *tone,
                size: *size,
            },
            N::Icon { name, asset, tone } => N::Icon {
                name: *name,
                asset: asset.clone(),
                tone: *tone,
            },
            // Images are drawn by the UI page as a placeholder until the browser can
            // re-encode them; the source stays as it was.
            N::Image {
                asset,
                data,
                fit,
                max_px,
            } => N::Image {
                asset: asset.clone(),
                data: data.clone(),
                fit: *fit,
                max_px: *max_px,
            },
            N::Badge { text, tone } => N::Badge {
                text: self.text(text),
                tone: *tone,
            },
            N::Progress {
                value,
                max,
                label,
                tone,
            } => {
                let (value, max) = self.bar(value, max);
                N::Progress {
                    value,
                    max,
                    label: label.as_ref().map(|l| self.text(l)),
                    tone: *tone,
                }
            }
            N::Meter {
                label,
                value,
                max,
                tone,
                tags,
            } => {
                let (value, max) = self.bar(value, max);
                N::Meter {
                    label: self.text(label),
                    value,
                    max,
                    tone: *tone,
                    tags: tags.clone(),
                }
            }
            N::Sparkline { values, tone } => N::Sparkline {
                values: Bindable::Literal(self.numbers(values)),
                tone: *tone,
            },
            N::Chart {
                chart,
                series,
                labels,
            } => N::Chart {
                chart: *chart,
                series: series
                    .iter()
                    .map(|s| ChartSeries {
                        label: self.text(&s.label),
                        tone: s.tone,
                        values: Bindable::Literal(self.numbers(&s.values)),
                    })
                    .collect(),
                labels: Bindable::Literal(self.labels(labels)),
            },
            N::Number { value, format } | N::Time { value, format } => {
                let text = match self.number(value) {
                    Some(n) => write(&Value::from(n), Some(*format), self.context),
                    None => MISSING.to_string(),
                };
                N::Text {
                    text: TextValue::Literal(text),
                    tone: Tone::Neutral,
                    size: TextSize::Body,
                }
            }
            N::Link { url, label } => N::Link {
                url: url.clone(),
                label: self.text(label),
            },
            N::List { items } => N::List {
                items: self.children(items),
            },
            N::ListItem { key, children } => N::ListItem {
                key: format!("{key}{}", self.suffix),
                children: self.children(children),
            },
            N::Toggle {
                key,
                label,
                note,
                on,
                enabled,
            } => N::Toggle {
                key: key.clone(),
                label: self.text(label),
                note: self.text(note),
                on: Bindable::Literal(self.boolean(on)),
                enabled: Bindable::Literal(self.boolean(enabled)),
            },
            N::Button {
                key,
                label,
                tone,
                action,
            } => N::Button {
                key: key.clone(),
                label: self.text(label),
                tone: *tone,
                action: action.clone(),
            },
            N::Select {
                key,
                options,
                value,
            } => {
                let chosen = match value {
                    Bindable::Literal(v) => v.clone(),
                    Bindable::Bound(b) => self
                        .lookup(&b.bind)
                        .and_then(Value::as_str)
                        .filter(|v| options.iter().any(|o| o.key == *v))
                        .unwrap_or_default()
                        .to_string(),
                };
                N::Select {
                    key: key.clone(),
                    options: options.clone(),
                    value: Bindable::Literal(chosen),
                }
            }
            N::TextInput {
                key,
                placeholder,
                max,
            } => N::TextInput {
                key: key.clone(),
                placeholder: placeholder.clone(),
                max: *max,
            },
            // Decided by `single` and `children`; validation keeps them nowhere else.
            N::When { .. } | N::Each { .. } => N::Divider,
        }
    }

    /// The value a pointer names: `/data/...`, `/config/...` or `/item/...`.
    fn lookup(&self, pointer: &str) -> Option<&'a Value> {
        let mut tokens = pointer.strip_prefix('/')?.split('/');
        let mut at: &'a Value = match tokens.next()? {
            "data" => self.context.data?,
            "config" => self.context.config,
            "item" => *self.items.last()?,
            _ => return None,
        };
        for raw in tokens {
            let token = raw.replace("~1", "/").replace("~0", "~");
            at = match at {
                Value::Object(fields) => fields.get(&token)?,
                Value::Array(items) => {
                    let leading_zero = token.len() > 1 && token.starts_with('0');
                    if leading_zero || !token.bytes().all(|b| b.is_ascii_digit()) {
                        return None;
                    }
                    items.get(token.parse::<usize>().ok()?)?
                }
                _ => return None,
            };
        }
        Some(at)
    }

    fn holds(&self, test: &Condition) -> bool {
        let value = self.lookup(&test.bind).filter(|v| !v.is_null());
        match test.op {
            TestOp::Exists => value.is_some(),
            TestOp::Eq => value.is_some_and(|v| equals(v, test.value.as_ref())),
            TestOp::Ne => !value.is_some_and(|v| equals(v, test.value.as_ref())),
            TestOp::Lt | TestOp::Gt => {
                let (Some(n), Some(TestValue::Number(limit))) =
                    (value.and_then(Value::as_f64), test.value.as_ref())
                else {
                    return false;
                };
                if test.op == TestOp::Lt {
                    n < *limit
                } else {
                    n > *limit
                }
            }
        }
    }

    fn text(&self, text: &TextValue) -> TextValue {
        let written = match text {
            TextValue::Literal(t) => return TextValue::Literal(t.clone()),
            TextValue::Bound(b) => self.bound_text(b),
            TextValue::Parts(parts) => parts
                .iter()
                .map(|p| match p {
                    TextPart::Literal(t) => t.clone(),
                    TextPart::Bound(b) => self.bound_text(b),
                })
                .collect(),
        };
        TextValue::Literal(written.chars().take(MAX_TEXT).collect())
    }

    fn bound_text(&self, binding: &Binding) -> String {
        match self.lookup(&binding.bind) {
            Some(value) => clean(&write(value, binding.format, self.context)),
            None => MISSING.to_string(),
        }
    }

    fn number(&self, value: &Bindable<f64>) -> Option<f64> {
        match value {
            Bindable::Literal(n) => Some(*n),
            Bindable::Bound(b) => self
                .lookup(&b.bind)
                .and_then(Value::as_f64)
                .filter(|n| n.is_finite()),
        }
    }

    /// A bar's value and maximum: a missing value is zero, a missing or non-positive
    /// maximum is one, and the value is kept within `0..=max`.
    fn bar(&self, value: &Bindable<f64>, max: &Bindable<f64>) -> (Bindable<f64>, Bindable<f64>) {
        let max = self.number(max).filter(|m| *m > 0.0).unwrap_or(1.0);
        let value = self.number(value).unwrap_or(0.0).clamp(0.0, max);
        (Bindable::Literal(value), Bindable::Literal(max))
    }

    fn numbers(&self, values: &Bindable<Vec<f64>>) -> Vec<f64> {
        match values {
            Bindable::Literal(v) => v.clone(),
            Bindable::Bound(b) => self
                .lookup(&b.bind)
                .and_then(Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .filter_map(Value::as_f64)
                        .filter(|n| n.is_finite())
                        .take(crate::layout::MAX_POINTS)
                        .collect()
                })
                .unwrap_or_default(),
        }
    }

    fn labels(&self, labels: &Bindable<Vec<String>>) -> Vec<String> {
        match labels {
            Bindable::Literal(l) => l.clone(),
            Bindable::Bound(b) => self
                .lookup(&b.bind)
                .and_then(Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .take(crate::layout::MAX_POINTS)
                        .map(|v| {
                            clean(&write(v, None, self.context))
                                .chars()
                                .take(64)
                                .collect()
                        })
                        .collect()
                })
                .unwrap_or_default(),
        }
    }

    fn boolean(&self, value: &Bindable<bool>) -> bool {
        match value {
            Bindable::Literal(b) => *b,
            Bindable::Bound(b) => self
                .lookup(&b.bind)
                .and_then(Value::as_bool)
                .unwrap_or(false),
        }
    }
}

fn equals(value: &Value, test: Option<&TestValue>) -> bool {
    match test {
        Some(TestValue::Bool(b)) => value.as_bool() == Some(*b),
        Some(TestValue::Number(n)) => value.as_f64() == Some(*n),
        Some(TestValue::Text(t)) => value.as_str() == Some(t.as_str()),
        None => false,
    }
}

/// Untrusted text as the UI page may show it: control, bidi and zero-width characters
/// become U+FFFD, and it is cut to the text limit.
fn clean(text: &str) -> String {
    text.chars()
        .take(MAX_TEXT)
        .map(|c| {
            if safe_text(c.encode_utf8(&mut [0; 4])) {
                c
            } else {
                '\u{FFFD}'
            }
        })
        .collect()
}

/// A value written as text, with `format` when it has one. A value of the wrong type
/// for its format, or one that has no text form (`null`, a list, an object), is
/// missing.
fn write(value: &Value, format: Option<Format>, context: &Context) -> String {
    let missing = || MISSING.to_string();
    let Some(format) = format else {
        return match value {
            Value::String(s) => s.clone(),
            Value::Bool(b) => b.to_string(),
            Value::Number(n) => match n.as_f64() {
                Some(f) if f.is_finite() && f.fract() == 0.0 && f.abs() < 1e15 => {
                    format!("{f:.0}")
                }
                Some(f) if f.is_finite() => f.to_string(),
                _ => missing(),
            },
            _ => missing(),
        };
    };
    let Some(n) = value.as_f64().filter(|n| n.is_finite()) else {
        return missing();
    };
    match format {
        Format::Integer => grouped(n, 0),
        Format::Decimal(d) => grouped(n, d),
        Format::Percent => format!("{}%", grouped(n * 100.0, 0)),
        Format::Bytes => bytes(n),
        Format::Relative => relative(n, context.now_ms),
        Format::Clock | Format::Date => {
            let local = n + f64::from(context.utc_offset_minutes) * 60_000.0;
            // Outside about ±270,000 years the calendar arithmetic below would overflow.
            if local.abs() > 8.64e18 {
                return missing();
            }
            let ms = local.floor() as i64;
            let days = ms.div_euclid(86_400_000);
            let of_day = ms.rem_euclid(86_400_000) / 1000;
            if format == Format::Clock {
                format!("{:02}:{:02}", of_day / 3600, of_day % 3600 / 60)
            } else {
                let (y, m, d) = civil(days);
                format!("{y:04}-{m:02}-{d:02}")
            }
        }
    }
}

/// `n` with `decimals` decimals and commas between thousands (the interface is in
/// English).
fn grouped(n: f64, decimals: u8) -> String {
    let fixed = format!("{:.*}", usize::from(decimals), n.abs());
    let (whole, fraction) = fixed.split_once('.').unwrap_or((&fixed, ""));
    let mut out = String::new();
    for (i, digit) in whole.chars().enumerate() {
        if i > 0 && (whole.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(digit);
    }
    if !fraction.is_empty() {
        out.push('.');
        out.push_str(fraction);
    }
    let zero = out.chars().all(|c| matches!(c, '0' | ',' | '.'));
    if n < 0.0 && !zero {
        out.insert(0, '-');
    }
    out
}

fn bytes(n: f64) -> String {
    const UNITS: [&str; 6] = ["KiB", "MiB", "GiB", "TiB", "PiB", "EiB"];
    if n.abs() < 1024.0 {
        return format!("{} B", grouped(n, 0));
    }
    let mut value = n / 1024.0;
    let mut unit = 0;
    while value.abs() >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    format!("{} {}", grouped(value, 1), UNITS[unit])
}

fn relative(then_ms: f64, now_ms: f64) -> String {
    let seconds = (now_ms - then_ms) / 1000.0;
    let past = seconds >= 0.0;
    let s = seconds.abs();
    if s < 45.0 {
        return "just now".to_string();
    }
    let (count, unit) = if s < 3600.0 {
        ((s / 60.0).round().max(1.0), "minute")
    } else if s < 86_400.0 {
        ((s / 3600.0).round(), "hour")
    } else {
        ((s / 86_400.0).round(), "day")
    };
    let plural = if count == 1.0 { "" } else { "s" };
    let amount = grouped(count, 0);
    if past {
        format!("{amount} {unit}{plural} ago")
    } else {
        format!("in {amount} {unit}{plural}")
    }
}

/// Year, month and day of the day `days` after 1970-01-01 (Howard Hinnant's
/// `civil_from_days`).
fn civil(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y, m, d)
}

#[cfg(test)]
mod tests;
