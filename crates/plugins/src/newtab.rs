//! Plugins on the new tab page (ADR 0032, `docs/plugins/widgets.md`, section 3.5): a
//! resolved widget tree written as static HTML, and whether a plugin's page can be
//! shown at all.
//!
//! The new tab page is HTML the browser generates, without a bridge to the browser
//! or to any plugin, and it runs no script of the plugin's. A plugin that draws it, or
//! a widget placed in its grid, therefore never writes markup: the browser writes the
//! tree's nodes as elements it chose, every text escaped, every class from the node's
//! kind and from enums (tones, sizes, gaps), never from the plugin's text, since that
//! page's policy allows inline styles. Links are written only when they are plain
//! `https` addresses, checked again here, with their host shown beside the label.
//! Controls cannot work in a page without script, so a tree with one is refused whole
//! and the browser says so instead of drawing part of it.

use crate::components::{Direction, Gap, TextSize, Tone};
use crate::layout::{Bindable, MAX_COLUMNS, TextValue, WidgetNode};
use crate::resolve::MISSING;
use std::fmt::Write as _;
use std::time::Duration;

/// Most bytes of HTML one plugin piece of the new tab page may take. The page travels
/// as a `data:` URL in base64, and Chromium refuses addresses longer than 2 MiB
/// (`url::kMaxURLChars`): the browser's own page and a page or every grid copy at this
/// size stay well under it.
pub const MAX_HTML: usize = 384 * 1024;

/// How long a plugin has to draw its new tab page once asked, before the browser's
/// page says that it did not. Until then a new tab shows the browser's page and says
/// that the plugin's is not drawn yet; the page is never held back waiting for it.
pub const DEADLINE: Duration = Duration::from_secs(5);

/// `tree` as HTML for the new tab page, or why it cannot be shown there. `tree` is a
/// resolved tree (`resolve::resolve`): a binding left in it is drawn as missing.
pub fn render(tree: &WidgetNode) -> Result<String, String> {
    let mut out = String::new();
    node(&mut out, tree)?;
    if out.len() > MAX_HTML {
        return Err(format!(
            "it is larger than the {} KiB the new tab page holds",
            MAX_HTML / 1024
        ));
    }
    Ok(out)
}

/// What the new tab page shows of the plugin chosen to draw it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Page {
    /// Its page, as HTML.
    Drawn(String),
    /// The browser's own page, with the reason in words that follow "<plugin>'s new
    /// tab page is not shown: ".
    Instead(String),
}

/// Whether the chosen plugin's page can be shown: `disabled` says why the plugin
/// stopped, if it did; `tree` is its last resolved page tree; `waited` is how long ago
/// the browser asked it for one (for a logic page that has none yet).
pub fn page(tree: Option<&WidgetNode>, disabled: Option<&str>, waited: Duration) -> Page {
    if let Some(reason) = disabled {
        return Page::Instead(format!("the plugin stopped ({reason})"));
    }
    let Some(tree) = tree else {
        return Page::Instead(if waited < DEADLINE {
            "it has not drawn it yet".to_string()
        } else {
            format!("it did not draw it within {} seconds", DEADLINE.as_secs())
        });
    };
    match render(tree) {
        Ok(html) => Page::Drawn(html),
        Err(e) => Page::Instead(format!("it cannot be shown: {e}")),
    }
}

fn tone(tone: Tone) -> &'static str {
    match tone {
        Tone::Neutral => "neutral",
        Tone::Accent => "accent",
        Tone::Positive => "positive",
        Tone::Warning => "warning",
        Tone::Danger => "danger",
    }
}

fn gap(gap: Gap) -> &'static str {
    match gap {
        Gap::None => "none",
        Gap::Small => "small",
        Gap::Medium => "medium",
        Gap::Large => "large",
    }
}

/// A literal text, escaped; anything else was not resolved and is drawn as missing.
fn text(value: &TextValue) -> String {
    match value {
        TextValue::Literal(text) => escape(text),
        _ => MISSING.to_string(),
    }
}

/// A finite literal number, or `None`.
fn number(value: &Bindable<f64>) -> Option<f64> {
    match value {
        Bindable::Literal(n) if n.is_finite() => Some(*n),
        _ => None,
    }
}

/// A bar: `value` of `max`, clamped, as the UI page draws it; a bar it cannot read is
/// empty.
fn bar(out: &mut String, value: &Bindable<f64>, max: &Bindable<f64>, tone_: Tone) {
    let (value, max) = match (number(value), number(max)) {
        (Some(v), Some(m)) if m > 0.0 => (v.clamp(0.0, m), m),
        _ => (0.0, 1.0),
    };
    let _ = write!(
        out,
        "<progress class=\"pw-bar pw-tone-{}\" value=\"{value}\" max=\"{max}\"></progress>",
        tone(tone_)
    );
}

/// A line through `values`, as inline SVG built only from numbers.
fn spark(out: &mut String, values: &[f64], tone_: Tone) {
    let finite: Vec<f64> = values
        .iter()
        .copied()
        .filter(|v| v.is_finite())
        .take(crate::layout::MAX_POINTS)
        .collect();
    let top = finite.iter().fold(1e-9_f64, |m, v| m.max(v.abs()));
    let mut points = String::new();
    for (i, v) in finite.iter().enumerate() {
        let x = if finite.len() > 1 {
            i as f64 / (finite.len() - 1) as f64 * 100.0
        } else {
            50.0
        };
        let y = 30.0 - v / top * 28.0;
        if !points.is_empty() {
            points.push(' ');
        }
        let _ = write!(points, "{x:.2},{y:.2}");
    }
    let _ = write!(
        out,
        "<svg class=\"pw-spark pw-tone-{}\" viewBox=\"0 0 100 32\" preserveAspectRatio=\"none\" \
         aria-hidden=\"true\"><polyline points=\"{points}\"/></svg>",
        tone(tone_)
    );
}

fn children(out: &mut String, nodes: &[WidgetNode]) -> Result<(), String> {
    nodes.iter().try_for_each(|n| node(out, n))
}

fn node(out: &mut String, n: &WidgetNode) -> Result<(), String> {
    match n {
        WidgetNode::Stack {
            direction,
            gap: g,
            children: c,
        } => {
            let direction = match direction {
                Direction::Row => "row",
                Direction::Column => "column",
            };
            let _ = write!(
                out,
                "<div class=\"pw-stack pw-{direction} pw-gap-{}\">",
                gap(*g)
            );
            children(out, c)?;
            out.push_str("</div>");
        }
        WidgetNode::Grid {
            columns,
            children: c,
        } => {
            if !(1..=MAX_COLUMNS).contains(columns) {
                return Err(format!("a grid has {columns} columns"));
            }
            let _ = write!(out, "<div class=\"pw-grid pw-columns-{columns}\">");
            children(out, c)?;
            out.push_str("</div>");
        }
        WidgetNode::Divider => out.push_str("<hr class=\"pw-divider\">"),
        WidgetNode::Spacer { size } => {
            let _ = write!(
                out,
                "<span class=\"pw-spacer pw-gap-{}\" aria-hidden=\"true\"></span>",
                gap(*size)
            );
        }
        WidgetNode::Text {
            text: t,
            tone: tone_,
            size,
        } => {
            let size = match size {
                TextSize::Small => "small",
                TextSize::Body => "body",
            };
            let _ = write!(
                out,
                "<p class=\"pw-text pw-tone-{} pw-size-{size}\">{}</p>",
                tone(*tone_),
                text(t)
            );
        }
        WidgetNode::Badge {
            text: t,
            tone: tone_,
        } => {
            let _ = write!(
                out,
                "<span class=\"pw-badge pw-tone-{}\">{}</span>",
                tone(*tone_),
                text(t)
            );
        }
        // As in the interface: icons are a dot of their tone, and images are not drawn
        // yet (the browser does not re-encode package images).
        WidgetNode::Icon { tone: tone_, .. } => {
            let _ = write!(
                out,
                "<span class=\"pw-icon pw-tone-{}\" aria-hidden=\"true\"></span>",
                tone(*tone_)
            );
        }
        WidgetNode::Image { .. } => {
            out.push_str(
                "<span class=\"pw-image\" role=\"img\" aria-label=\"Image (not shown)\"></span>",
            );
        }
        WidgetNode::Progress {
            value,
            max,
            label,
            tone: tone_,
        } => {
            out.push_str("<div class=\"pw-meter\">");
            if let Some(label) = label {
                let _ = write!(out, "<span class=\"pw-label\">{}</span>", text(label));
            }
            bar(out, value, max, *tone_);
            out.push_str("</div>");
        }
        WidgetNode::Meter {
            label,
            value,
            max,
            tone: tone_,
            tags,
        } => {
            let _ = write!(
                out,
                "<div class=\"pw-meter\"><span class=\"pw-label\">{}",
                text(label)
            );
            for tag in tags {
                let _ = write!(out, " <span class=\"pw-tag\">{}</span>", escape(tag));
            }
            out.push_str("</span>");
            bar(out, value, max, *tone_);
            out.push_str("</div>");
        }
        WidgetNode::Sparkline {
            values,
            tone: tone_,
        } => match values {
            Bindable::Literal(values) => spark(out, values, *tone_),
            Bindable::Bound(_) => spark(out, &[], *tone_),
        },
        // Drawn as the interface draws it: the first series as a line.
        WidgetNode::Chart { series, .. } => match series.first() {
            Some(first) => match &first.values {
                Bindable::Literal(values) => spark(out, values, first.tone),
                Bindable::Bound(_) => spark(out, &[], first.tone),
            },
            None => spark(out, &[], Tone::Neutral),
        },
        // Resolution writes numbers and times as text; one left here was not resolved.
        WidgetNode::Number { .. } | WidgetNode::Time { .. } => {
            let _ = write!(out, "<span class=\"pw-text\">{MISSING}</span>");
        }
        WidgetNode::Link { url, label } => {
            let host = match ipc::url::parse_web_url(url) {
                Ok(parsed) if parsed.scheme == "https" => parsed.host,
                _ => return Err("a link is not a plain https address".to_string()),
            };
            let _ = write!(
                out,
                "<a class=\"pw-link\" href=\"{}\">{}<span class=\"pw-host\">{}</span></a>",
                escape(url),
                text(label),
                escape(host)
            );
        }
        WidgetNode::List { items } => {
            out.push_str("<ul class=\"pw-list\">");
            children(out, items)?;
            out.push_str("</ul>");
        }
        WidgetNode::ListItem { children: c, .. } => {
            out.push_str("<li class=\"pw-item\">");
            children(out, c)?;
            out.push_str("</li>");
        }
        WidgetNode::Toggle { .. }
        | WidgetNode::Button { .. }
        | WidgetNode::Select { .. }
        | WidgetNode::TextInput { .. } => {
            return Err(format!(
                "it has a {}, and the new tab page has no controls",
                control_name(n)
            ));
        }
        WidgetNode::When { .. } | WidgetNode::Each { .. } => {
            return Err("it was not resolved".to_string());
        }
    }
    Ok(())
}

fn control_name(n: &WidgetNode) -> &'static str {
    match n {
        WidgetNode::Toggle { .. } => "switch",
        WidgetNode::Button { .. } => "button",
        WidgetNode::Select { .. } => "choice",
        _ => "text field",
    }
}

/// Escapes text for element content and quoted attribute values.
pub fn escape(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for c in input.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests;
