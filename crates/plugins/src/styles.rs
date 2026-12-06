//! Content scripts' style sheets (`page.styles`, ADR 0035, tier 1): checked when the
//! plugin is loaded, and rewritten into rules the browser adds to matching pages.
//!
//! A style sheet is hostile input that ends up in every page its patterns match, so
//! only a narrow subset of CSS passes: rules of the form `selector { declarations }`,
//! ASCII only, no at-rule, no escape, no custom property, declarations from an
//! allowlist of properties (colours, fonts and text, spacing, sizes, borders, radius,
//! `display`, `visibility`, `opacity`, `filter`) and values whose functions are on an
//! allowlist (colours and arithmetic, and `filter`'s own). Everything that loads a
//! resource (`url(`, `image-set(`, `image(`, ...), inserts text (`content`), reads a
//! value into a style (`attr(`, `var(`, `env(`) or moves the page's elements over
//! others (`position`, `z-index`, `transform`) is refused; so are selectors that match
//! on the `value` attribute, which with a resource load are a known way to read what
//! is typed into a field, and the procedural selectors of filter lists. A sheet with
//! anything refused is refused whole, with the line and the reason, so the author
//! fixes it rather than have parts dropped without notice.
//!
//! The rules the browser adds are written from the parsed form, one per line, never
//! copied from the author's text.

/// Largest style sheet, in bytes.
pub const MAX_SHEET_BYTES: usize = 256 * 1024;
/// Most rules in one style sheet.
pub const MAX_RULES: usize = 4096;
/// Longest selector, and longest declaration value, in bytes.
const MAX_PART: usize = 1024;

/// Properties a rule may set, by exact name.
const PROPERTIES: &[&str] = &[
    // Colours.
    "color",
    "background-color",
    "accent-color",
    "caret-color",
    "color-scheme",
    "text-decoration-color",
    // Fonts and text.
    "font",
    "font-family",
    "font-size",
    "font-style",
    "font-weight",
    "font-variant",
    "font-stretch",
    "line-height",
    "letter-spacing",
    "word-spacing",
    "text-align",
    "text-decoration",
    "text-decoration-line",
    "text-decoration-style",
    "text-transform",
    "text-indent",
    "text-shadow",
    "white-space",
    "word-break",
    "overflow-wrap",
    "hyphens",
    // Spacing between items.
    "gap",
    "row-gap",
    "column-gap",
    // Sizes.
    "width",
    "height",
    "min-width",
    "min-height",
    "max-width",
    "max-height",
    "inline-size",
    "block-size",
    "min-inline-size",
    "min-block-size",
    "max-inline-size",
    "max-block-size",
    // Outlines and shadows, which draw no image.
    "outline",
    "outline-color",
    "outline-style",
    "outline-width",
    "outline-offset",
    "box-shadow",
    // Showing and hiding.
    "display",
    "visibility",
    "opacity",
    "filter",
];

/// Property families a rule may set by prefix (`margin-top`, `border-left-color`).
const PROPERTY_FAMILIES: &[&str] = &["margin", "padding", "border"];

/// Members of the families above that are refused: `border-image` draws an image.
const REFUSED_PROPERTIES: &[&str] = &["border-image"];

/// Functions a value may call: colours, arithmetic, and `filter`'s functions (which
/// take numbers, lengths and colours; `url(` is not among them).
const FUNCTIONS: &[&str] = &[
    "rgb",
    "rgba",
    "hsl",
    "hsla",
    "hwb",
    "lab",
    "lch",
    "oklab",
    "oklch",
    "color",
    "color-mix",
    "calc",
    "min",
    "max",
    "clamp",
    "blur",
    "brightness",
    "contrast",
    "grayscale",
    "hue-rotate",
    "invert",
    "saturate",
    "sepia",
    "drop-shadow",
    "opacity",
];

/// Selector pieces that are not plain CSS: filter-list procedural operators, which
/// Chromium does not know (a rule with one would be dropped by the page anyway), kept
/// out so a plugin's style sheet reads as what it does.
const REFUSED_SELECTOR_PARTS: &[&str] = &[
    ":style(",
    ":remove(",
    ":-abp-",
    ":has-text(",
    ":matches-css",
    ":matches-attr(",
    ":matches-media(",
    ":matches-path(",
    ":matches-prop(",
    ":min-text-length(",
    ":others(",
    ":upward(",
    ":watch-attr(",
    ":xpath(",
];

/// Checks a style sheet and returns its rules, each written on one line as
/// `selector { property: value; ... }`. Fails with the line (counted from 1) where the
/// refused part starts, and why.
pub fn check_sheet(bytes: &[u8]) -> Result<Vec<String>, String> {
    if bytes.len() > MAX_SHEET_BYTES {
        return Err(format!("is larger than {MAX_SHEET_BYTES} bytes"));
    }
    let text = std::str::from_utf8(bytes).map_err(|_| "is not UTF-8".to_string())?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut rules = Vec::new();
    let mut reader = Reader {
        text: text.as_bytes(),
        at: 0,
        line: 1,
    };
    loop {
        reader.skip_space()?;
        if reader.at == reader.text.len() {
            break;
        }
        let line = reader.line;
        let at = |e: String| format!("line {line}: {e}");
        let selector = reader.until(b'{').map_err(at)?;
        let block = reader.until(b'}').map_err(at)?;
        if rules.len() == MAX_RULES {
            return Err(at(format!("is past the limit of {MAX_RULES} rules")));
        }
        rules.push(rule(&selector, &block).map_err(at)?);
    }
    Ok(rules)
}

/// Reads a style sheet: strings kept whole, comments dropped, lines counted.
struct Reader<'a> {
    text: &'a [u8],
    at: usize,
    line: usize,
}

impl Reader<'_> {
    /// Skips whitespace and comments.
    fn skip_space(&mut self) -> Result<(), String> {
        while self.at < self.text.len() {
            match self.text[self.at] {
                b'\n' => {
                    self.line += 1;
                    self.at += 1;
                }
                b' ' | b'\t' | b'\r' => self.at += 1,
                b'/' if self.text.get(self.at + 1) == Some(&b'*') => self.comment()?,
                _ => break,
            }
        }
        Ok(())
    }

    fn comment(&mut self) -> Result<(), String> {
        let start = self.line;
        self.at += 2;
        while self.at < self.text.len() {
            if self.text[self.at] == b'*' && self.text.get(self.at + 1) == Some(&b'/') {
                self.at += 2;
                return Ok(());
            }
            if self.text[self.at] == b'\n' {
                self.line += 1;
            }
            self.at += 1;
        }
        Err(format!("line {start}: has a comment that is not closed"))
    }

    /// The text up to `end` (not included; read past), comments replaced by a space
    /// and every run of whitespace by one, with strings kept as written.
    fn until(&mut self, end: u8) -> Result<String, String> {
        let mut out = String::new();
        let mut space = false;
        while self.at < self.text.len() {
            let byte = self.text[self.at];
            match byte {
                b if b == end => {
                    self.at += 1;
                    return Ok(out.trim().to_string());
                }
                b'/' if self.text.get(self.at + 1) == Some(&b'*') => {
                    self.comment()?;
                    space = true;
                }
                b' ' | b'\t' | b'\r' | b'\n' => {
                    if byte == b'\n' {
                        self.line += 1;
                    }
                    self.at += 1;
                    space = true;
                }
                b'"' | b'\'' => {
                    if space && !out.is_empty() {
                        out.push(' ');
                    }
                    space = false;
                    out.push_str(&self.string(byte)?);
                }
                _ => {
                    check_byte(byte)?;
                    if space && !out.is_empty() {
                        out.push(' ');
                    }
                    space = false;
                    out.push(char::from(byte));
                    self.at += 1;
                }
            }
        }
        Err(format!("ends before a {}", char::from(end)))
    }

    /// A quoted string, quotes included. Its text is printable ASCII without the
    /// characters that would let it be read as more than one string or as CSS.
    fn string(&mut self, quote: u8) -> Result<String, String> {
        let start = self.at;
        self.at += 1;
        while self.at < self.text.len() {
            let byte = self.text[self.at];
            self.at += 1;
            if byte == quote {
                return Ok(String::from_utf8_lossy(&self.text[start..self.at]).into_owned());
            }
            if !(0x20..0x7f).contains(&byte) || b"\"'\\{};<>()@".contains(&byte) {
                return Err(format!(
                    "has a string with {}: strings are plain printable ASCII",
                    describe(byte)
                ));
            }
        }
        Err("has a string that is not closed".to_string())
    }
}

/// Refuses a byte outside strings: anything but printable ASCII, escapes, at-rules,
/// and the characters that would end a rule early.
fn check_byte(byte: u8) -> Result<(), String> {
    if !(0x20..0x7f).contains(&byte) {
        return Err(format!(
            "has {}: style sheets are ASCII outside strings",
            describe(byte)
        ));
    }
    match byte {
        b'\\' => Err("has a backslash: escapes are not allowed".to_string()),
        b'@' => Err("has an at-rule or @: only plain rules are allowed".to_string()),
        b'<' => Err("has a <".to_string()),
        b'{' | b'}' => Err("has a rule inside a rule, or a brace out of place".to_string()),
        _ => Ok(()),
    }
}

fn describe(byte: u8) -> String {
    if byte.is_ascii_graphic() {
        format!("the character {:?}", char::from(byte))
    } else {
        format!("the byte 0x{byte:02x}")
    }
}

/// One rule, checked and written on one line.
fn rule(selector: &str, block: &str) -> Result<String, String> {
    check_selector(selector)?;
    let mut declarations = Vec::new();
    for declaration in split_outside_strings(block, b';') {
        let declaration = declaration.trim();
        if declaration.is_empty() {
            continue;
        }
        declarations.push(check_declaration(declaration)?);
    }
    if declarations.is_empty() {
        return Err(format!("{selector} has no declaration"));
    }
    Ok(format!("{selector} {{ {} }}", declarations.join("; ")))
}

fn check_selector(selector: &str) -> Result<(), String> {
    if selector.is_empty() {
        return Err("has a rule without a selector".to_string());
    }
    if selector.len() > MAX_PART {
        return Err(format!("has a selector longer than {MAX_PART} bytes"));
    }
    if selector.contains(';') {
        return Err(format!("{selector} has a ; in its selector"));
    }
    let lower = selector.to_ascii_lowercase();
    if let Some(part) = REFUSED_SELECTOR_PARTS.iter().find(|p| lower.contains(*p)) {
        return Err(format!(
            "{selector} uses {part}: only plain CSS selectors are allowed"
        ));
    }
    for attribute in attributes(&lower) {
        if attribute_name(attribute) == "value" {
            return Err(format!(
                "{selector} matches on the value attribute, which can reveal what is typed"
            ));
        }
    }
    Ok(())
}

/// The insides of every `[...]` of a selector (outside strings), wherever they are,
/// inside `:is()`, `:not()` and `:has()` included.
fn attributes(selector: &str) -> Vec<&str> {
    let bytes = selector.as_bytes();
    let mut out = Vec::new();
    let mut quote = None;
    let mut open = None;
    for (i, &b) in bytes.iter().enumerate() {
        match (quote, b) {
            (Some(q), _) if b == q => quote = None,
            (Some(_), _) => {}
            (None, b'"' | b'\'') => quote = Some(b),
            (None, b'[') => open = Some(i + 1),
            (None, b']') => {
                if let Some(start) = open.take() {
                    out.push(&selector[start..i]);
                }
            }
            _ => {}
        }
    }
    // An unclosed `[` is not a valid selector; it is read to the end so its name is
    // checked too.
    if let Some(start) = open {
        out.push(&selector[start..]);
    }
    out
}

/// The attribute's local name in the inside of `[...]`: before any operator
/// (`=`, `~=`, `|=`, `^=`, `$=`, `*=`), without whitespace or a namespace (`ns|`,
/// `*|`).
fn attribute_name(inside: &str) -> String {
    let name: String = inside
        .split('=')
        .next()
        .unwrap_or_default()
        .chars()
        .filter(|c| !c.is_ascii_whitespace())
        .collect();
    let name = name.trim_end_matches(['~', '|', '^', '$', '*']);
    name.rsplit('|').next().unwrap_or_default().to_string()
}

/// `text` split at `separator` where it is not inside a string.
fn split_outside_strings(text: &str, separator: u8) -> Vec<&str> {
    let mut out = Vec::new();
    let mut quote = None;
    let mut start = 0;
    for (i, b) in text.bytes().enumerate() {
        match (quote, b) {
            (Some(q), _) if b == q => quote = None,
            (Some(_), _) => {}
            (None, b'"' | b'\'') => quote = Some(b),
            (None, b) if b == separator => {
                out.push(&text[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    out.push(&text[start..]);
    out
}

/// One declaration, checked and written as `property: value` with `!important` kept.
fn check_declaration(declaration: &str) -> Result<String, String> {
    let (property, value) = declaration
        .split_once(':')
        .ok_or_else(|| format!("{declaration} is not property: value"))?;
    let property = property.trim();
    if !property
        .bytes()
        .all(|b| b.is_ascii_lowercase() || b == b'-')
        || property.starts_with("--")
    {
        return Err(format!(
            "sets {property}: properties are lowercase names, and custom properties are not allowed"
        ));
    }
    let allowed = PROPERTIES.contains(&property)
        || PROPERTY_FAMILIES
            .iter()
            .any(|f| property == *f || property.starts_with(&format!("{f}-")));
    if !allowed || REFUSED_PROPERTIES.iter().any(|r| property.starts_with(r)) {
        return Err(format!(
            "sets {property}, which is not among the allowed properties"
        ));
    }
    let mut value = value.trim();
    let mut important = false;
    if let Some(bang) = value.rfind('!') {
        let flag: String = value[bang + 1..]
            .chars()
            .filter(|c| !c.is_ascii_whitespace())
            .collect();
        if !flag.eq_ignore_ascii_case("important") {
            return Err(format!("{property} has a ! that is not !important"));
        }
        important = true;
        value = value[..bang].trim();
    }
    if value.is_empty() {
        return Err(format!("{property} has no value"));
    }
    if value.len() > MAX_PART {
        return Err(format!(
            "{property} has a value longer than {MAX_PART} bytes"
        ));
    }
    if value.contains('!') {
        return Err(format!("{property} has more than one !"));
    }
    check_functions(property, value)?;
    Ok(if important {
        format!("{property}: {value} !important")
    } else {
        format!("{property}: {value}")
    })
}

/// Refuses a value with a function outside [`FUNCTIONS`], or a parenthesis that does
/// not follow a function's name (outside strings).
fn check_functions(property: &str, value: &str) -> Result<(), String> {
    let bytes = value.as_bytes();
    let mut quote = None;
    let mut name_start = None;
    for (i, &b) in bytes.iter().enumerate() {
        match (quote, b) {
            (Some(q), _) if b == q => quote = None,
            (Some(_), _) => {}
            (None, b'"' | b'\'') => {
                quote = Some(b);
                name_start = None;
            }
            (None, b'(') => {
                let name = name_start.map(|s| &value[s..i]).unwrap_or_default();
                let name = name.to_ascii_lowercase();
                if name.is_empty() {
                    return Err(format!(
                        "{property} has a ( that does not follow a function"
                    ));
                }
                if !FUNCTIONS.contains(&name.as_str()) {
                    return Err(format!(
                        "{property} calls {name}(), which is not among the allowed functions"
                    ));
                }
                name_start = None;
            }
            (None, b) if b.is_ascii_alphanumeric() || b == b'-' || b == b'_' => {
                name_start.get_or_insert(i);
            }
            _ => name_start = None,
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
