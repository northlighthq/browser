//! A small, tolerant HTML reader for search result pages.
//!
//! Result pages are generated markup from a server; the adapters only need elements,
//! their attributes and their text. A full HTML5 parser would be a large dependency
//! with `unsafe` code of its own; this one is safe code, linear in the input, and
//! bounded: input over [`MAX_INPUT`] bytes or with more than [`MAX_NODES`] nodes is
//! refused, nesting deeper than [`MAX_DEPTH`] is flattened, and malformed markup
//! never fails, it only parses differently. Scripts and styles are skipped, never
//! kept as text. Character references are decoded once, in text and attributes.

use std::fmt;

/// Largest document read, in bytes. Result pages measured up to 365 KB.
pub const MAX_INPUT: usize = 4 * 1024 * 1024;
/// Most nodes (elements and text) a document may hold.
pub const MAX_NODES: usize = 200_000;
/// Deepest nesting kept; deeper elements become children of the element at this depth.
pub const MAX_DEPTH: usize = 256;
/// Most attributes kept per element; the rest are dropped.
const MAX_ATTRS: usize = 64;

/// Elements that never have content (`<br>`, `<img>`...).
const VOID: &[&str] = &[
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "source", "track",
    "wbr",
];
/// Elements whose content is not markup and is not kept.
const SKIPPED: &[&str] = &["script", "style", "noscript", "template", "svg", "iframe"];
/// Elements whose content is text, not markup.
const RAW_TEXT: &[&str] = &["title", "textarea"];
/// Elements that a start tag of the same group closes when one is open (`<li>` in a
/// `<li>`), as HTML's optional end tags do.
const SELF_CLOSING_GROUPS: &[&[&str]] = &[
    &["p"],
    &["li"],
    &["tr"],
    &["td", "th"],
    &["option"],
    &["dt", "dd"],
];

/// Why a document was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HtmlError {
    TooLarge,
    TooManyNodes,
}

impl fmt::Display for HtmlError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            HtmlError::TooLarge => write!(f, "the page is larger than {MAX_INPUT} bytes"),
            HtmlError::TooManyNodes => write!(f, "the page has more than {MAX_NODES} nodes"),
        }
    }
}

/// A node's index in its [`Document`].
pub type NodeId = usize;

#[derive(Debug)]
enum Kind {
    Element {
        name: String,
        attrs: Vec<(String, String)>,
    },
    Text(String),
}

#[derive(Debug)]
struct Node {
    kind: Kind,
    children: Vec<NodeId>,
}

/// A parsed document. Node 0 is the root, which holds the top-level nodes.
#[derive(Debug)]
pub struct Document {
    nodes: Vec<Node>,
}

impl Document {
    /// Every element, in document order.
    pub fn elements(&self) -> impl Iterator<Item = NodeId> + '_ {
        self.nodes
            .iter()
            .enumerate()
            .skip(1)
            .filter(|(_, node)| matches!(node.kind, Kind::Element { .. }))
            .map(|(i, _)| i)
    }

    /// The element's lowercase name; empty for text and the root.
    pub fn name(&self, id: NodeId) -> &str {
        match self.nodes.get(id).map(|n| &n.kind) {
            Some(Kind::Element { name, .. }) => name,
            _ => "",
        }
    }

    /// The value of attribute `name` (lowercase), decoded; the first one if repeated.
    pub fn attr(&self, id: NodeId, name: &str) -> Option<&str> {
        match self.nodes.get(id).map(|n| &n.kind) {
            Some(Kind::Element { attrs, .. }) => attrs
                .iter()
                .find(|(n, _)| n == name)
                .map(|(_, v)| v.as_str()),
            _ => None,
        }
    }

    /// Whether the element's `class` attribute lists `class`.
    pub fn has_class(&self, id: NodeId, class: &str) -> bool {
        self.attr(id, "class")
            .is_some_and(|c| c.split_ascii_whitespace().any(|c| c == class))
    }

    /// The node's descendants, in document order (iterative: deep trees cannot
    /// overflow the stack).
    pub fn descendants(&self, id: NodeId) -> Vec<NodeId> {
        let mut out = Vec::new();
        let mut stack: Vec<NodeId> = match self.nodes.get(id) {
            Some(n) => n.children.iter().rev().copied().collect(),
            None => return out,
        };
        while let Some(n) = stack.pop() {
            out.push(n);
            if let Some(node) = self.nodes.get(n) {
                stack.extend(node.children.iter().rev());
            }
        }
        out
    }

    /// The first descendant element that `matches`.
    pub fn find(&self, id: NodeId, matches: impl Fn(NodeId) -> bool) -> Option<NodeId> {
        self.descendants(id)
            .into_iter()
            .find(|&n| !self.name(n).is_empty() && matches(n))
    }

    /// The text of the node and its descendants, joined as it appears.
    pub fn text(&self, id: NodeId) -> String {
        let mut out = String::new();
        if let Some(Node {
            kind: Kind::Text(t),
            ..
        }) = self.nodes.get(id)
        {
            out.push_str(t);
        }
        for n in self.descendants(id) {
            if let Some(Node {
                kind: Kind::Text(t),
                ..
            }) = self.nodes.get(n)
            {
                out.push_str(t);
            }
        }
        out
    }
}

/// Parses `input`; refuses only input that is too large or has too many nodes.
pub fn parse(input: &str) -> Result<Document, HtmlError> {
    if input.len() > MAX_INPUT {
        return Err(HtmlError::TooLarge);
    }
    let mut doc = Document {
        nodes: vec![Node {
            kind: Kind::Text(String::new()),
            children: Vec::new(),
        }],
    };
    // Open elements, root first.
    let mut open: Vec<NodeId> = vec![0];
    let bytes = input.as_bytes();
    let mut i = 0;
    while let Some(&byte) = bytes.get(i) {
        if byte != b'<' {
            let end = after(input, i).find('<').map_or(input.len(), |e| i + e);
            add(&mut doc, &open, Kind::Text(decode(between(input, i, end))))?;
            i = end;
            continue;
        }
        let rest = after(input, i);
        if let Some(comment) = rest.strip_prefix("<!--") {
            i = comment.find("-->").map_or(input.len(), |e| i + 4 + e + 3);
            continue;
        }
        let next = bytes.get(i + 1).copied().unwrap_or(0);
        if next == b'!' || next == b'?' {
            i = rest.find('>').map_or(input.len(), |e| i + e + 1);
            continue;
        }
        if next == b'/' {
            let (name, end) = tag_name(input, i + 2);
            i = after(input, end)
                .find('>')
                .map_or(input.len(), |e| end + e + 1);
            if let Some(at) = open.iter().rposition(|&n| doc.name(n) == name)
                && at > 0
            {
                open.truncate(at);
            }
            continue;
        }
        if !next.is_ascii_alphabetic() {
            add(&mut doc, &open, Kind::Text("<".to_string()))?;
            i += 1;
            continue;
        }
        let (name, after_name) = tag_name(input, i + 1);
        let (attrs, end, self_closed) = attributes(input, after_name);
        i = end;
        if SKIPPED.contains(&name.as_str()) {
            i = skip_to_end_tag(input, i, &name);
            continue;
        }
        for group in SELF_CLOSING_GROUPS {
            if group.contains(&name.as_str())
                && let Some(&top) = open.last()
                && group.contains(&doc.name(top))
            {
                open.pop();
            }
        }
        let id = add(
            &mut doc,
            &open,
            Kind::Element {
                name: name.clone(),
                attrs,
            },
        )?;
        if RAW_TEXT.contains(&name.as_str()) {
            let end = find_end_tag(input, i, &name);
            add(&mut doc, &[id], Kind::Text(decode(between(input, i, end))))?;
            i = skip_to_end_tag(input, i, &name);
            continue;
        }
        if !self_closed && !VOID.contains(&name.as_str()) && open.len() < MAX_DEPTH {
            open.push(id);
        }
    }
    Ok(doc)
}

/// Adds a node under the innermost open element.
fn add(doc: &mut Document, open: &[NodeId], kind: Kind) -> Result<NodeId, HtmlError> {
    if doc.nodes.len() >= MAX_NODES {
        return Err(HtmlError::TooManyNodes);
    }
    let id = doc.nodes.len();
    doc.nodes.push(Node {
        kind,
        children: Vec::new(),
    });
    let parent = open.last().copied().unwrap_or(0);
    if let Some(p) = doc.nodes.get_mut(parent) {
        p.children.push(id);
    }
    Ok(id)
}

/// The lowercase tag name starting at `at`, and where it ends.
fn tag_name(input: &str, at: usize) -> (String, usize) {
    let bytes = input.as_bytes();
    let mut end = at;
    while bytes
        .get(end)
        .is_some_and(|&b| b.is_ascii_alphanumeric() || b == b'-')
    {
        end += 1;
    }
    (between(input, at, end).to_ascii_lowercase(), end)
}

/// The attributes from `at` to the tag's `>`, where the tag ends, and whether it
/// ends with `/>`.
fn attributes(input: &str, mut at: usize) -> (Vec<(String, String)>, usize, bool) {
    let bytes = input.as_bytes();
    let mut attrs = Vec::new();
    loop {
        while let Some(&b) = bytes.get(at)
            && (b.is_ascii_whitespace() || b == b'/')
        {
            if b == b'/' && bytes.get(at + 1) == Some(&b'>') {
                return (attrs, at + 2, true);
            }
            at += 1;
        }
        let Some(&b) = bytes.get(at) else {
            return (attrs, at, false);
        };
        if b == b'>' {
            return (attrs, at + 1, false);
        }
        let start = at;
        while let Some(&b) = bytes.get(at)
            && !matches!(b, b'=' | b'>' | b'/')
            && !b.is_ascii_whitespace()
        {
            at += 1;
        }
        let name = between(input, start, at).to_ascii_lowercase();
        while bytes.get(at).is_some_and(u8::is_ascii_whitespace) {
            at += 1;
        }
        let mut value = String::new();
        if bytes.get(at) == Some(&b'=') {
            at += 1;
            while bytes.get(at).is_some_and(u8::is_ascii_whitespace) {
                at += 1;
            }
            match bytes.get(at) {
                Some(&q @ (b'"' | b'\'')) => {
                    let end = after(input, at + 1)
                        .find(q as char)
                        .map_or(input.len(), |e| at + 1 + e);
                    value = decode(between(input, at + 1, end));
                    at = (end + 1).min(input.len());
                }
                _ => {
                    let start = at;
                    while let Some(&b) = bytes.get(at)
                        && b != b'>'
                        && !b.is_ascii_whitespace()
                    {
                        at += 1;
                    }
                    value = decode(between(input, start, at));
                }
            }
        }
        if !name.is_empty() && attrs.len() < MAX_ATTRS {
            attrs.push((name, value));
        }
    }
}

/// Where the end tag `</name` after `at` starts (case ignored), or the input's end.
fn find_end_tag(input: &str, at: usize, name: &str) -> usize {
    let bytes = input.as_bytes();
    let mut i = at;
    while let Some(e) = after(input, i).find("</") {
        let start = i + e;
        let tag_end = start + 2 + name.len();
        // Compared as bytes: `tag_end` may fall inside a multibyte character.
        if bytes
            .get(start + 2..tag_end)
            .is_some_and(|tag| tag.eq_ignore_ascii_case(name.as_bytes()))
        {
            return start;
        }
        i = start + 2;
    }
    input.len()
}

/// Just after the end tag `</name ...>` that follows `at`, or the input's end.
fn skip_to_end_tag(input: &str, at: usize, name: &str) -> usize {
    let start = find_end_tag(input, at, name);
    after(input, start)
        .find('>')
        .map_or(input.len(), |e| start + e + 1)
}

// Positions in this reader are those of ASCII bytes it found, or the input's end, so
// they always fall on character boundaries. Markup never fails to parse: a position
// outside the input reads as empty text.

/// `input` from byte `at` on; empty if `at` is past its end.
fn after(input: &str, at: usize) -> &str {
    input.get(at..).unwrap_or("")
}

/// `input` from byte `from` to byte `to`; empty for a range outside it.
fn between(input: &str, from: usize, to: usize) -> &str {
    input.get(from..to).unwrap_or("")
}

/// Named character references result pages use; the rest stay as written.
const NAMED: &[(&str, char)] = &[
    ("amp", '&'),
    ("lt", '<'),
    ("gt", '>'),
    ("quot", '"'),
    ("apos", '\''),
    ("nbsp", '\u{a0}'),
    ("hellip", '…'),
    ("mdash", '—'),
    ("ndash", '–'),
    ("lsquo", '‘'),
    ("rsquo", '’'),
    ("ldquo", '“'),
    ("rdquo", '”'),
    ("middot", '·'),
    ("copy", '©'),
    ("reg", '®'),
    ("trade", '™'),
    ("laquo", '«'),
    ("raquo", '»'),
    ("bull", '•'),
    ("rsaquo", '›'),
    ("lsaquo", '‹'),
    ("times", '×'),
];

/// Decodes character references in `text`. A numeric reference to nothing a
/// document may contain (zero, a surrogate, past U+10FFFF) becomes U+FFFD.
pub fn decode(text: &str) -> String {
    if !text.contains('&') {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some((before, from_amp)) = rest.split_once('&') {
        out.push_str(before);
        // A reference is at most 11 bytes between `&` and `;`.
        let Some((name, after_semi)) = from_amp.split_once(';').filter(|(n, _)| n.len() <= 11)
        else {
            out.push('&');
            rest = from_amp;
            continue;
        };
        let decoded = if let Some(num) = name.strip_prefix('#') {
            let value = match num.strip_prefix(['x', 'X']) {
                Some(hex) => u32::from_str_radix(hex, 16).ok(),
                None => num.parse::<u32>().ok(),
            };
            value.map(|v| {
                char::from_u32(v)
                    .filter(|&c| c != '\0')
                    .unwrap_or('\u{fffd}')
            })
        } else {
            NAMED.iter().find(|(n, _)| *n == name).map(|(_, c)| *c)
        };
        match decoded {
            Some(c) => {
                out.push(c);
                rest = after_semi;
            }
            None => {
                out.push('&');
                rest = from_amp;
            }
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn first(doc: &Document, name: &str) -> NodeId {
        doc.elements().find(|&e| doc.name(e) == name).unwrap()
    }

    #[test]
    fn reads_elements_attributes_and_text() {
        let doc = parse(
            r#"<div class="a b" data-x='1'><a href="/x?a=1&amp;b=2">Hi <b>there</b></a></div>"#,
        )
        .unwrap();
        let div = first(&doc, "div");
        assert!(doc.has_class(div, "b") && !doc.has_class(div, "c"));
        assert_eq!(doc.attr(div, "data-x"), Some("1"));
        let a = first(&doc, "a");
        assert_eq!(doc.attr(a, "href"), Some("/x?a=1&b=2"));
        assert_eq!(doc.text(div), "Hi there");
    }

    #[test]
    fn scripts_and_styles_are_never_text() {
        let doc = parse("<p>a<script>var x = '</p><b>';</script>b<style>p{}</style>c</p>").unwrap();
        assert_eq!(doc.text(first(&doc, "p")), "abc");
        assert!(doc.elements().all(|e| doc.name(e) != "b"));
    }

    #[test]
    fn unclosed_and_stray_tags_do_not_fail() {
        let doc = parse("<ul><li>one<li>two</ul></span><p>x<p>y 3 < 4 <").unwrap();
        let items: Vec<String> = doc
            .elements()
            .filter(|&e| doc.name(e) == "li")
            .map(|e| doc.text(e))
            .collect();
        assert_eq!(items, ["one", "two"]);
        let paragraphs: Vec<String> = doc
            .elements()
            .filter(|&e| doc.name(e) == "p")
            .map(|e| doc.text(e))
            .collect();
        assert_eq!(paragraphs, ["x", "y 3 < 4 <"]);
    }

    #[test]
    fn character_references_decode_once_and_bad_ones_are_replaced() {
        assert_eq!(
            decode("&amp;lt; &#60; &#x3C; &#0; &#xD800; &#1114112; &bogus; & x"),
            "&lt; < < \u{fffd} \u{fffd} \u{fffd} &bogus; & x"
        );
    }

    #[test]
    fn deep_nesting_is_flattened_not_recursed() {
        let input = "<div>".repeat(100_000) + "deep";
        let doc = parse(&input).unwrap();
        assert_eq!(doc.text(0), "deep");
    }

    #[test]
    fn too_large_or_too_many_nodes_is_refused() {
        assert_eq!(
            parse(&"a".repeat(MAX_INPUT + 1)).unwrap_err(),
            HtmlError::TooLarge
        );
        assert_eq!(
            parse(&"<br>".repeat(MAX_NODES + 1)).unwrap_err(),
            HtmlError::TooManyNodes
        );
    }

    #[test]
    fn unterminated_comments_quotes_and_tags_end_the_document() {
        for input in [
            "<!-- never closed",
            "<a href=\"never closed",
            "<a href",
            "<div",
            "</",
            "<!",
            "<title>x",
        ] {
            let doc = parse(input).unwrap();
            assert!(doc.nodes.len() <= 3, "{input}");
        }
    }

    #[test]
    fn multibyte_text_around_tags_is_kept() {
        let doc = parse("<p>tortilla de patatas — ñ 日本<b>語</b></p>").unwrap();
        assert_eq!(doc.text(first(&doc, "p")), "tortilla de patatas — ñ 日本語");
    }

    #[test]
    fn random_markup_never_panics() {
        // Pieces that start, end and nest tags, comments, quotes and references, with
        // multibyte letters, in a fixed pseudo-random order (xorshift).
        let pieces = [
            "<", ">", "</", "<!--", "-->", "\"", "'", "=", "&", "&#", ";", "a", "div", "script",
            "title", " ", "é", "/", "<!", "x=", "&amp", "<p", "<li", "日本",
        ];
        let mut seed: u64 = 0x2545_f491_4f6c_dd1d;
        for _ in 0..3000 {
            let mut input = String::new();
            for _ in 0..48 {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                input.push_str(pieces[(seed % pieces.len() as u64) as usize]);
            }
            let doc = parse(&input).unwrap();
            let _ = doc.text(0);
            for e in doc.elements() {
                let _ = (
                    doc.attr(e, "x"),
                    doc.has_class(e, "a"),
                    doc.find(e, |_| true),
                );
            }
        }
    }
}
