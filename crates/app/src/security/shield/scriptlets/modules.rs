//! Reads uBlock Origin's scriptlet resources, which are ES modules, into the engine's
//! resources without running them.
//!
//! uBlock Origin keeps each scriptlet as a function declared at the top level of a module
//! under `src/js/resources/` and registers it with a call such as
//! `registerScriptlet(setConstant, { name: 'set-constant.js', dependencies: [...] })`;
//! `scriptlets.js` still registers some (31 in 1.77.4, `abort-on-property-read.js` and
//! `trusted-replace-xhr-response.js` among them) the older way,
//! `builtinScriptlets.push({ name: 'remove-class.js', fn: removeClass, dependencies:
//! ['run-at.fn', ...] })`, with dependencies named by their resource names. It injects a
//! scriptlet as the source text of its function and of its dependencies. This module
//! does the same from the files' text: a small JavaScript scanner (strings, template
//! literals, comments and regular expression literals, so that braces inside them are
//! not counted) finds the top-level `function` and `class` declarations, the
//! `registerScriptlet` calls, whose second argument must be a plain object literal of
//! strings, booleans and names, and the `builtinScriptlets.push` calls, whose one
//! argument must be such a literal naming its function with `fn`. Nothing in the files
//! is executed, imports are not followed (every declaration of every file is looked up
//! by name), and anything the scanner does not understand refuses the whole set, so a
//! misread file can never turn into a partly loaded one.
//!
//! The engine treats a scriptlet whose text does not start with `function NAME(` as an
//! old template with `{{1}}` placeholders, which it fills without escaping quotes. Every
//! scriptlet (`*.js` name) therefore has to be a plain function declaration; anything
//! else is refused here, so the template path is never taken.

use adblock::resources::{MimeType, PermissionMask, Resource, ResourceType};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use std::collections::{HashMap, HashSet};

/// The permission bit of scriptlets that only uBlock Origin's own lists may use
/// (`requiresTrust` in uBlock Origin, and every `trusted-` name).
pub const TRUSTED: PermissionMask = PermissionMask::from_bits(0b0000_0001);

/// Longest resource name or alias accepted.
const MAX_NAME_LEN: usize = 100;

/// What [`read`] made of a set of files.
pub struct Loaded {
    pub resources: Vec<Resource>,
    /// Scriptlets uBlock Origin runs in an isolated world, which CEF does not offer to
    /// the render-process handler; they are left out (their names).
    pub isolated: Vec<String>,
}

/// Reads the scriptlet resources registered in `files` (name and text of each module).
/// Fails, saying where, if any file cannot be scanned, a registration is not of the
/// expected shape, a name is declared twice, a dependency is unknown, or a scriptlet is
/// not a plain function declaration.
pub fn read(files: &[(&str, &str)]) -> Result<Loaded, String> {
    let mut declarations: HashMap<String, String> = HashMap::new();
    let mut registrations = Vec::new();
    for (file, text) in files {
        let scanned = scan(text).map_err(|e| format!("{file}: {e}"))?;
        for (name, source) in scanned.declarations {
            if declarations.insert(name.clone(), source).is_some() {
                return Err(format!("{file}: {name} is declared in more than one file"));
            }
        }
        for registration in scanned.registrations {
            registrations.push((*file, registration));
        }
    }
    // Dependencies name the function (or class) a registration was made with.
    let mut registered: HashMap<&str, &str> = HashMap::new();
    for (file, r) in &registrations {
        if registered.insert(&r.function, &r.name).is_some() {
            return Err(format!("{file}: {} is registered twice", r.function));
        }
    }
    // `builtinScriptlets.push` names dependencies by their registrations' names.
    let primary: HashSet<&str> = registrations.iter().map(|(_, r)| r.name.as_str()).collect();
    let mut names = HashSet::new();
    let mut resources = Vec::new();
    let mut isolated = Vec::new();
    for (file, r) in &registrations {
        for name in std::iter::once(&r.name).chain(&r.aliases) {
            check_name(name).map_err(|e| format!("{file}: {e}"))?;
            if !names.insert(name.clone()) {
                return Err(format!("{file}: the name {name} is registered twice"));
            }
        }
        let source = declarations
            .get(&r.function)
            .ok_or_else(|| format!("{file}: {} is registered but not declared", r.function))?;
        let kind = if r.name.ends_with(".fn") {
            if !(source.starts_with("function ")
                || source.starts_with("async function ")
                || source.starts_with("class "))
            {
                return Err(format!("{file}: {} is not a function or class", r.name));
            }
            MimeType::FnJavascript
        } else {
            // The engine passes arguments as quoted strings only to a text that starts
            // with `function NAME(` (see the module documentation).
            if !source.starts_with("function ") {
                return Err(format!("{file}: {} is not a plain function", r.name));
            }
            MimeType::ApplicationJavascript
        };
        let dependencies = r
            .dependencies
            .iter()
            .map(|d| {
                registered
                    .get(d.as_str())
                    .map(|n| n.to_string())
                    .ok_or_else(|| format!("{file}: {} depends on unknown {d}", r.name))
            })
            .chain(r.dependency_names.iter().map(|d| {
                primary
                    .get(d.as_str())
                    .map(|n| n.to_string())
                    .ok_or_else(|| format!("{file}: {} depends on unknown {d}", r.name))
            }))
            .collect::<Result<Vec<_>, _>>()?;
        if r.isolated {
            isolated.push(r.name.clone());
            continue;
        }
        let trusted = r.requires_trust
            || std::iter::once(&r.name)
                .chain(&r.aliases)
                .any(|n| n.starts_with("trusted-"));
        resources.push(Resource {
            name: r.name.clone(),
            aliases: r.aliases.clone(),
            kind: ResourceType::Mime(kind),
            content: BASE64.encode(source),
            dependencies,
            permission: if trusted {
                TRUSTED
            } else {
                PermissionMask::default()
            },
        });
    }
    if !resources
        .iter()
        .any(|r| r.kind == ResourceType::Mime(MimeType::ApplicationJavascript))
    {
        return Err("the files register no scriptlet".to_string());
    }
    Ok(Loaded {
        resources,
        isolated,
    })
}

/// Resource names are file names: `set-constant.js`, `prevent-setTimeout.js`,
/// `safe-self.fn`.
fn check_name(name: &str) -> Result<(), String> {
    let well_formed = !name.is_empty()
        && name.len() <= MAX_NAME_LEN
        && (name.ends_with(".js") || name.ends_with(".fn"))
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.' || b == b'_');
    if well_formed {
        Ok(())
    } else {
        Err(format!("{name:?} is not a resource name"))
    }
}

/// A `registerScriptlet(function, { ... })` or `builtinScriptlets.push({ fn: function,
/// ... })` call.
#[derive(Debug, Default, PartialEq)]
struct Registration {
    function: String,
    name: String,
    aliases: Vec<String>,
    /// Dependencies named by their function or class (`registerScriptlet`).
    dependencies: Vec<String>,
    /// Dependencies named by their registration's name (`builtinScriptlets.push`).
    dependency_names: Vec<String>,
    requires_trust: bool,
    isolated: bool,
}

/// How a registration is written.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Form {
    /// `registerScriptlet(function, { ... })`.
    Register,
    /// `builtinScriptlets.push({ fn: function, ... })`, uBlock Origin's older form.
    Push,
}

/// The top level of one module.
#[derive(Debug, Default)]
struct Scanned {
    /// Source text of each top-level `function` and `class` declaration, by name,
    /// without a leading `export`.
    declarations: Vec<(String, String)>,
    registrations: Vec<Registration>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Kind {
    Ident,
    Punct(u8),
    /// A string literal; its decoded value is kept apart.
    Str,
    Other,
}

#[derive(Debug, Clone)]
struct Token {
    kind: Kind,
    start: usize,
    end: usize,
    /// Brackets open before this token (for a closing bracket: after it).
    depth: usize,
    /// The value of a string literal.
    value: Option<String>,
}

/// Words after which a `/` starts a regular expression rather than a division.
const REGEX_AFTER: &[&str] = &[
    "return",
    "typeof",
    "instanceof",
    "in",
    "of",
    "new",
    "delete",
    "void",
    "throw",
    "case",
    "do",
    "else",
    "yield",
    "await",
];

fn scan(text: &str) -> Result<Scanned, String> {
    let tokens = tokenize(text)?;
    let mut scanned = Scanned::default();
    let mut i = 0;
    while i < tokens.len() {
        let t = &tokens[i];
        if t.depth != 0 || t.kind != Kind::Ident {
            i += 1;
            continue;
        }
        let word = &text[t.start..t.end];
        let next_word = |j: usize| {
            tokens
                .get(j)
                .filter(|t| t.kind == Kind::Ident)
                .map(|t| &text[t.start..t.end])
        };
        let declared = match word {
            "function" | "class" => Some(i + 1),
            "async" if next_word(i + 1) == Some("function") => Some(i + 2),
            _ => None,
        };
        if let Some(name_at) = declared {
            // A function or class expression (`const x = function () {}`) or a
            // generator (`function*`) declares nothing a registration could name.
            let Some(name) = next_word(name_at) else {
                i += 1;
                continue;
            };
            let end = declaration_end(&tokens, name_at)
                .ok_or_else(|| format!("the body of {name} does not end"))?;
            scanned
                .declarations
                .push((name.to_string(), text[t.start..end].to_string()));
            // Past the name, so `async function` is not read again from `function`.
            i = name_at + 1;
            continue;
        }
        let punct = |j: usize, c: u8| tokens.get(j).is_some_and(|t| t.kind == Kind::Punct(c));
        if word == "registerScriptlet" && punct(i + 1, b'(') {
            let (registration, next) = registration(text, &tokens, i + 2, Form::Register)
                .map_err(|e| format!("registerScriptlet at byte {}: {e}", t.start))?;
            scanned.registrations.push(registration);
            i = next;
            continue;
        }
        if word == "builtinScriptlets"
            && punct(i + 1, b'.')
            && next_word(i + 2) == Some("push")
            && punct(i + 3, b'(')
        {
            let (registration, next) = registration(text, &tokens, i + 4, Form::Push)
                .map_err(|e| format!("builtinScriptlets.push at byte {}: {e}", t.start))?;
            scanned.registrations.push(registration);
            i = next;
            continue;
        }
        i += 1;
    }
    Ok(scanned)
}

/// The end (byte offset) of the declaration whose name is token `name_at`: just after
/// the `}` that closes the first `{` opened at the top level after the name. Parameter
/// defaults sit inside parentheses, so their braces are never at the top level.
fn declaration_end(tokens: &[Token], name_at: usize) -> Option<usize> {
    let mut opened = false;
    for t in &tokens[name_at + 1..] {
        match t.kind {
            Kind::Punct(b'{') if t.depth == 0 => opened = true,
            Kind::Punct(b'}') if t.depth == 0 && opened => return Some(t.end),
            Kind::Punct(b';') if t.depth == 0 => return None,
            _ => {}
        }
    }
    None
}

/// Parses `IDENT , { key: value, ... } )` (`Form::Register`) or `{ fn: IDENT, key:
/// value, ... } )` (`Form::Push`) from token `at`; returns the registration and the index
/// after the closing parenthesis.
fn registration(
    text: &str,
    tokens: &[Token],
    at: usize,
    form: Form,
) -> Result<(Registration, usize), String> {
    let mut i = at;
    let mut next = || -> Result<&Token, String> {
        let t = tokens.get(i).ok_or("the call does not end")?;
        i += 1;
        Ok(t)
    };
    let word = |t: &Token| &text[t.start..t.end];
    let mut r = Registration::default();
    let expect = |t: &Token, c: u8| {
        if t.kind == Kind::Punct(c) {
            Ok(())
        } else {
            Err(format!("expected {:?}, found {:?}", c as char, word(t)))
        }
    };
    if form == Form::Register {
        let function = next()?;
        if function.kind != Kind::Ident {
            return Err("the first argument is not a name".to_string());
        }
        r.function = word(function).to_string();
        expect(next()?, b',')?;
    }
    expect(next()?, b'{')?;
    let mut seen = HashSet::new();
    loop {
        let key = next()?;
        if key.kind == Kind::Punct(b'}') {
            break;
        }
        if key.kind != Kind::Ident {
            return Err(format!("unexpected {:?} in the details", word(key)));
        }
        let key = word(key);
        if !seen.insert(key) {
            return Err(format!("{key} is given twice"));
        }
        expect(next()?, b':')?;
        let value = next()?;
        match (key, value.kind) {
            ("fn", Kind::Ident) if form == Form::Push => r.function = word(value).to_string(),
            ("name", Kind::Str) => {
                r.name = value
                    .value
                    .clone()
                    .ok_or("the name is not a plain string")?;
            }
            ("world", Kind::Str) => {
                r.isolated = match value.value.as_deref() {
                    Some("ISOLATED") => true,
                    Some("MAIN") => false,
                    other => return Err(format!("unknown world {other:?}")),
                }
            }
            ("requiresTrust", Kind::Ident) => {
                r.requires_trust = match word(value) {
                    "true" => true,
                    "false" => false,
                    other => return Err(format!("requiresTrust is {other:?}")),
                }
            }
            // uBlock Origin orders the invocations of a page by it; the engine keeps
            // the lists' order, and no list uses the one scriptlet that sets it.
            ("priority", Kind::Other) if word(value).bytes().all(|b| b.is_ascii_digit()) => {}
            ("aliases" | "dependencies", Kind::Punct(b'[')) => {
                let mut items = Vec::new();
                loop {
                    let item = next()?;
                    match item.kind {
                        Kind::Punct(b']') => break,
                        Kind::Punct(b',') => continue,
                        Kind::Str if key == "aliases" => {
                            items.push(item.value.clone().ok_or("an alias is not a plain string")?);
                        }
                        Kind::Ident if key == "dependencies" && form == Form::Register => {
                            items.push(word(item).to_string())
                        }
                        // The older form names them by their registration's name.
                        Kind::Str if key == "dependencies" && form == Form::Push => {
                            items.push(
                                item.value
                                    .clone()
                                    .ok_or("a dependency is not a plain string")?,
                            );
                        }
                        // uBlock Origin also lists dependencies by their resource name.
                        Kind::Str if key == "dependencies" => {
                            return Err("a dependency is named by a string".to_string());
                        }
                        _ => return Err(format!("unexpected {:?} in {key}", word(item))),
                    }
                }
                if key == "aliases" {
                    r.aliases = items;
                } else if form == Form::Push {
                    r.dependency_names = items;
                } else {
                    r.dependencies = items;
                }
            }
            _ => return Err(format!("unexpected value {:?} for {key}", word(value))),
        }
        let after = next()?;
        match after.kind {
            Kind::Punct(b',') => {}
            Kind::Punct(b'}') => break,
            _ => return Err(format!("unexpected {:?} after {key}", word(after))),
        }
    }
    expect(next()?, b')')?;
    if r.function.is_empty() {
        return Err(format!("{} is registered without a function", r.name));
    }
    if r.name.is_empty() {
        return Err(format!("{} is registered without a name", r.function));
    }
    Ok((r, i))
}

/// Splits `text` into tokens, with the bracket depth of each. Fails on anything left
/// open (a string, comment, template, regular expression or bracket) and on brackets
/// that do not match.
fn tokenize(text: &str) -> Result<Vec<Token>, String> {
    let b = text.as_bytes();
    let mut tokens: Vec<Token> = Vec::new();
    // Open brackets; `$` marks a template literal's `${`.
    let mut stack: Vec<u8> = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        let start = i;
        match c {
            b' ' | b'\t' | b'\n' | b'\r' => i += 1,
            b'/' if b.get(i + 1) == Some(&b'/') => {
                while i < b.len() && b[i] != b'\n' {
                    i += 1;
                }
            }
            b'/' if b.get(i + 1) == Some(&b'*') => {
                let end = text[i + 2..]
                    .find("*/")
                    .ok_or_else(|| format!("a comment at byte {i} does not end"))?;
                i += 2 + end + 2;
            }
            b'/' if regex_allowed(text, tokens.last()) => {
                i = regex_end(b, i)?;
                tokens.push(token(Kind::Other, start, i, stack.len()));
            }
            b'\'' | b'"' => {
                let (end, value) = string_end(text, i)?;
                i = end;
                let mut t = token(Kind::Str, start, i, stack.len());
                t.value = value;
                tokens.push(t);
            }
            b'`' => {
                i = template_part_end(b, i + 1, &mut stack)?;
                tokens.push(token(Kind::Other, start, i, stack.len()));
            }
            b'{' | b'(' | b'[' => {
                tokens.push(token(Kind::Punct(c), start, i + 1, stack.len()));
                stack.push(c);
                i += 1;
            }
            b'}' if stack.last() == Some(&b'$') => {
                // The end of a template literal's `${ ... }`: the literal goes on.
                stack.pop();
                i = template_part_end(b, i + 1, &mut stack)?;
                tokens.push(token(Kind::Other, start, i, stack.len()));
            }
            b'}' | b')' | b']' => {
                let open = match c {
                    b'}' => b'{',
                    b')' => b'(',
                    _ => b'[',
                };
                if stack.pop() != Some(open) {
                    return Err(format!("unmatched {:?} at byte {i}", c as char));
                }
                tokens.push(token(Kind::Punct(c), start, i + 1, stack.len()));
                i += 1;
            }
            c if c.is_ascii_alphabetic() || c == b'_' || c == b'$' || c >= 0x80 => {
                while i < b.len()
                    && (b[i].is_ascii_alphanumeric()
                        || b[i] == b'_'
                        || b[i] == b'$'
                        || b[i] >= 0x80)
                {
                    i += 1;
                }
                tokens.push(token(Kind::Ident, start, i, stack.len()));
            }
            c if c.is_ascii_digit() => {
                while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_' || b[i] == b'.')
                {
                    i += 1;
                }
                tokens.push(token(Kind::Other, start, i, stack.len()));
            }
            _ => {
                tokens.push(token(Kind::Punct(c), start, i + 1, stack.len()));
                i += 1;
            }
        }
    }
    if let Some(open) = stack.last() {
        return Err(format!("a {:?} is never closed", *open as char));
    }
    Ok(tokens)
}

fn token(kind: Kind, start: usize, end: usize, depth: usize) -> Token {
    Token {
        kind,
        start,
        end,
        depth,
        value: None,
    }
}

/// Whether a `/` after `previous` starts a regular expression literal: at the start, after
/// an operator or opening bracket, or after a keyword such as `return`. After a name, a
/// number, a literal or a closing `)` or `]` it is a division. After `}` (the end of a
/// block, where a statement starts) it is a regular expression.
fn regex_allowed(text: &str, previous: Option<&Token>) -> bool {
    match previous {
        None => true,
        Some(t) => match t.kind {
            Kind::Ident => REGEX_AFTER.contains(&&text[t.start..t.end]),
            Kind::Punct(b')' | b']') => false,
            Kind::Punct(_) => true,
            Kind::Str | Kind::Other => false,
        },
    }
}

/// The end of the regular expression literal starting at `at` (a `/`), flags included.
fn regex_end(b: &[u8], at: usize) -> Result<usize, String> {
    let mut i = at + 1;
    let mut in_class = false;
    loop {
        match b.get(i) {
            None | Some(b'\n') => {
                return Err(format!("a regular expression at byte {at} does not end"));
            }
            Some(b'\\') => i += 2,
            Some(b'[') => {
                in_class = true;
                i += 1;
            }
            Some(b']') => {
                in_class = false;
                i += 1;
            }
            Some(b'/') if !in_class => {
                i += 1;
                while i < b.len() && b[i].is_ascii_alphabetic() {
                    i += 1;
                }
                return Ok(i);
            }
            Some(_) => i += 1,
        }
    }
}

/// The end of the string literal starting at `at`, and its value when it holds only
/// plain characters and simple escapes (`None` otherwise; such a string can still be
/// skipped, but not used as a name).
fn string_end(text: &str, at: usize) -> Result<(usize, Option<String>), String> {
    let b = text.as_bytes();
    let quote = b[at];
    let mut i = at + 1;
    let mut value = Some(String::new());
    loop {
        match b.get(i) {
            None | Some(b'\n') => return Err(format!("a string at byte {at} does not end")),
            Some(&c) if c == quote => return Ok((i + 1, value)),
            Some(b'\\') => {
                let escaped = b.get(i + 1).copied();
                if let Some(v) = value.as_mut() {
                    match escaped {
                        Some(e @ (b'\\' | b'\'' | b'"')) => v.push(e as char),
                        _ => value = None,
                    }
                }
                // A backslash before a line break continues the string.
                i += 2;
            }
            Some(_) => {
                let ch = text[i..]
                    .chars()
                    .next()
                    .ok_or_else(|| format!("a string at byte {at} is cut"))?;
                if let Some(v) = value.as_mut() {
                    v.push(ch);
                }
                i += ch.len_utf8();
            }
        }
    }
}

/// Scans a template literal from `at` (just after its opening backtick or the `}` that
/// ends a `${ ... }`) to its closing backtick, or to a `${`, which is pushed on `stack`.
/// Returns the offset just after what it consumed.
fn template_part_end(b: &[u8], at: usize, stack: &mut Vec<u8>) -> Result<usize, String> {
    let mut i = at;
    loop {
        match b.get(i) {
            None => return Err(format!("a template literal at byte {at} does not end")),
            Some(b'\\') => i += 2,
            Some(b'`') => return Ok(i + 1),
            Some(b'$') if b.get(i + 1) == Some(&b'{') => {
                stack.push(b'$');
                return Ok(i + 2);
            }
            Some(_) => i += 1,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Hand-written modules in uBlock Origin's resource layout; no uBlock Origin code.
    const BASE: &str = r#"
export const registeredScriptlets = [];
export const registerScriptlet = (fn, details) => { registeredScriptlets.push(details); };
"#;

    const HELPERS: &str = r#"
import { registerScriptlet } from './base.js';
/* A comment with a brace { that is not code. */
export function markFn(key, value) {
    const re = /[}{]\/x/g; // braces in a regular expression and a comment }
    const t = `${key}: ${ { a: '}' }.a } and \` backtick`;
    if ( key === '' ) { return; }
    document.documentElement.dataset[key] = value + t.length * 0 + re.source.length * 0;
}
registerScriptlet(markFn, {
    name: 'mark.fn',
});
class Counter { constructor() { this.n = 0; } }
registerScriptlet(Counter, { name: 'counter.fn' });
"#;

    const SCRIPTLETS: &str = r#"
import { registerScriptlet } from './base.js';
import { markFn } from './helpers.js';
function mark(key = '', value = '') {
    markFn(key, value);
}
registerScriptlet(mark, {
    name: 'mark.js',
    aliases: [ 'mk.js', ],
    dependencies: [
        markFn,
        Counter,
    ],
});
function trustedMark(key = '', value = '') { markFn(key, value + '!'); }
registerScriptlet(trustedMark, {
    name: 'trusted-mark.js',
    requiresTrust: true,
    dependencies: [ markFn ],
});
function trustedLooking() {}
registerScriptlet(trustedLooking, {
    name: 'other.js',
    aliases: [ 'trusted-other.js' ],
});
function hideAway() {}
registerScriptlet(hideAway, {
    name: 'hide-away.js',
    world: 'ISOLATED',
});
"#;

    // uBlock Origin's older form, which its `scriptlets.js` still uses: the function is
    // `fn`, dependencies are named by their registrations' names.
    const OLDER: &str = r#"
import { registerScriptlet, registeredScriptlets } from './base.js';
export const builtinScriptlets = registeredScriptlets;
builtinScriptlets.push({
    name: 'flag.fn',
    fn: flagFn,
    dependencies: [ 'mark.fn' ],
});
function flagFn(key) { markFn(key, 'flag'); }
builtinScriptlets.push({
    name: 'flag.js',
    aliases: [
        'fl.js',
    ],
    fn: flag,
    dependencies: [
        'flag.fn',
        'counter.fn',
    ],
});
function flag(key = '') {
    flagFn(key);
    // Not at the top level: registers nothing.
    builtinScriptlets.push({ name: 'inner.js', fn: flag });
}
builtinScriptlets.push({
    name: 'trusted-flag.js',
    requiresTrust: true,
    fn: trustedFlag,
});
function trustedFlag() {}
builtinScriptlets.push({
    name: 'flag-away.js',
    fn: flagAway,
    world: 'ISOLATED',
});
function flagAway() {}
function usesFlag() { flagFn('x'); }
registerScriptlet(usesFlag, { name: 'uses-flag.js', dependencies: [ flagFn ] });
"#;

    fn files() -> Vec<(&'static str, &'static str)> {
        vec![
            ("base.js", BASE),
            ("helpers.js", HELPERS),
            ("scriptlets.js", SCRIPTLETS),
        ]
    }

    fn content(r: &Resource) -> String {
        String::from_utf8(BASE64.decode(&r.content).unwrap()).unwrap()
    }

    #[test]
    fn reads_scriptlets_with_their_dependencies_and_permissions() {
        let loaded = read(&files()).unwrap();
        let by_name = |n: &str| loaded.resources.iter().find(|r| r.name == n).unwrap();
        let mark = by_name("mark.js");
        assert_eq!(mark.aliases, ["mk.js"]);
        assert_eq!(mark.dependencies, ["mark.fn", "counter.fn"]);
        assert_eq!(
            mark.kind,
            ResourceType::Mime(MimeType::ApplicationJavascript)
        );
        assert!(content(mark).starts_with("function mark(key = '', value = '') {"));
        assert!(content(mark).ends_with('}'));
        assert_eq!(mark.permission.to_bits(), 0);
        // The helper's text runs to its own closing brace, past the braces in its regular
        // expression, template literal and comments, without the `export`.
        let helper = content(by_name("mark.fn"));
        assert!(helper.starts_with("function markFn(key, value) {"));
        assert!(helper.ends_with("re.source.length * 0;\n}"));
        assert_eq!(
            by_name("counter.fn").kind,
            ResourceType::Mime(MimeType::FnJavascript)
        );
        assert!(content(by_name("counter.fn")).starts_with("class Counter {"));
        // Trust comes from `requiresTrust` or from any `trusted-` name.
        assert_eq!(
            by_name("trusted-mark.js").permission.to_bits(),
            TRUSTED.to_bits()
        );
        assert_eq!(by_name("other.js").permission.to_bits(), TRUSTED.to_bits());
        // Isolated-world scriptlets are left out and named.
        assert_eq!(loaded.isolated, ["hide-away.js"]);
        assert!(loaded.resources.iter().all(|r| r.name != "hide-away.js"));
    }

    #[test]
    fn reads_the_older_registrations_with_dependencies_named_by_name() {
        let mut all = files();
        all.push(("older.js", OLDER));
        let loaded = read(&all).unwrap();
        let by_name = |n: &str| loaded.resources.iter().find(|r| r.name == n).unwrap();
        let flag = by_name("flag.js");
        assert_eq!(flag.aliases, ["fl.js"]);
        assert_eq!(flag.dependencies, ["flag.fn", "counter.fn"]);
        assert_eq!(
            flag.kind,
            ResourceType::Mime(MimeType::ApplicationJavascript)
        );
        assert!(content(flag).starts_with("function flag(key = '') {"));
        assert_eq!(flag.permission.to_bits(), 0);
        let helper = by_name("flag.fn");
        assert_eq!(helper.kind, ResourceType::Mime(MimeType::FnJavascript));
        assert_eq!(helper.dependencies, ["mark.fn"]);
        // A `registerScriptlet` dependency names a function the older form registered.
        assert_eq!(by_name("uses-flag.js").dependencies, ["flag.fn"]);
        assert_eq!(
            by_name("trusted-flag.js").permission.to_bits(),
            TRUSTED.to_bits()
        );
        assert_eq!(loaded.isolated, ["hide-away.js", "flag-away.js"]);
        assert!(
            loaded
                .resources
                .iter()
                .all(|r| r.name != "flag-away.js" && r.name != "inner.js")
        );
    }

    fn refused(files: &[(&str, &str)]) -> String {
        match read(files) {
            Ok(_) => panic!("the files were read"),
            Err(e) => e,
        }
    }

    #[test]
    fn refuses_a_scriptlet_that_is_not_a_plain_function() {
        // The engine would fill such a text as an unescaped template.
        for text in [
            "const x = function () {}; registerScriptlet(x, { name: 'x.js' });",
            "async function x() {} registerScriptlet(x, { name: 'x.js' });",
            "class x {} registerScriptlet(x, { name: 'x.js' });",
        ] {
            let error = refused(&[("a.js", text)]);
            assert!(
                error.contains("not a plain function") || error.contains("not declared"),
                "{text}: {error}"
            );
        }
    }

    #[test]
    fn refuses_registrations_of_another_shape() {
        for (text, why) in [
            (
                "function x() {} registerScriptlet(x, { name: 'x.js', run: go() });",
                "unexpected value",
            ),
            (
                "function x() {} registerScriptlet(x, { name: 'x.js', world: 'OTHER' });",
                "unknown world",
            ),
            (
                "function x() {} registerScriptlet(x, details);",
                "expected '{'",
            ),
            (
                "function x() {} registerScriptlet(x, { name: 'X.JS' });",
                "not a resource name",
            ),
            (
                "function x() {} registerScriptlet(x, { name: 'x.js', name: 'y.js' });",
                "given twice",
            ),
            (
                "function x() {} registerScriptlet(x, { name: 'x.js', dependencies: [ y ] });",
                "depends on unknown y",
            ),
            (
                "function x() {} registerScriptlet(x, { name: 'x\\u002ejs' });",
                "not a plain string",
            ),
            ("registerScriptlet(x, { name: 'x.js' });", "not declared"),
            (
                "function x() {} registerScriptlet(x, { name: 'x.js' }); registerScriptlet(x, { name: 'y.js' });",
                "registered twice",
            ),
            ("function x() {}", "register no scriptlet"),
        ] {
            let error = refused(&[("a.js", text)]);
            assert!(error.contains(why), "{text}: {error}");
        }
    }

    #[test]
    fn refuses_older_registrations_of_another_shape() {
        for (text, why) in [
            (
                "function x() {} builtinScriptlets.push({ name: 'x.js' });",
                "without a function",
            ),
            (
                "function x() {} builtinScriptlets.push({ name: 'x.js', fn: x, fn: x });",
                "given twice",
            ),
            (
                "function x() {} builtinScriptlets.push({ name: 'x.js', fn: 'x' });",
                "unexpected value",
            ),
            (
                "builtinScriptlets.push({ name: 'x.js', fn: x });",
                "not declared",
            ),
            (
                "class x {} builtinScriptlets.push({ name: 'x.js', fn: x });",
                "not a plain function",
            ),
            (
                "function x() {} builtinScriptlets.push({ name: 'x.js', fn: x, dependencies: [ 'y.fn' ] });",
                "depends on unknown y.fn",
            ),
            (
                "function x() {} function y() {} builtinScriptlets.push({ name: 'y.fn', fn: y }); \
                 builtinScriptlets.push({ name: 'x.js', fn: x, dependencies: [ y ] });",
                "unexpected \"y\" in dependencies",
            ),
            (
                // An alias is not a registration's name.
                "function x() {} function y() {} builtinScriptlets.push({ name: 'y.fn', aliases: [ 'z.fn' ], fn: y }); \
                 builtinScriptlets.push({ name: 'x.js', fn: x, dependencies: [ 'z.fn' ] });",
                "depends on unknown z.fn",
            ),
            (
                "function x() {} builtinScriptlets.push({ name: 'x.js', fn: x, dependencies: [ 'x\\u002efn' ] });",
                "not a plain string",
            ),
            (
                "function x() {} builtinScriptlets.push({ name: 'x.js', fn: x, run: go() });",
                "unexpected value",
            ),
            (
                "function x() {} builtinScriptlets.push(details);",
                "expected '{'",
            ),
            (
                "function x() {} builtinScriptlets.push({ name: 'x.js', fn: x }, more);",
                "expected ')'",
            ),
            (
                "function x() {} function y() {} registerScriptlet(x, { name: 'x.js' }); \
                 builtinScriptlets.push({ name: 'x.js', fn: y });",
                "registered twice",
            ),
            (
                "function x() {} registerScriptlet(x, { name: 'x.js' }); builtinScriptlets.push({ name: 'y.js', fn: x });",
                "registered twice",
            ),
            (
                // `fn` belongs to the older form only.
                "function x() {} registerScriptlet(x, { name: 'x.js', fn: x });",
                "unexpected value",
            ),
        ] {
            let error = refused(&[("a.js", text)]);
            assert!(error.contains(why), "{text}: {error}");
        }
    }

    #[test]
    fn refuses_files_it_cannot_scan() {
        for text in [
            "function x() { 'open string }",
            "function x() { /* open comment }",
            "function x() { const t = `${ open }",
            "function x() { return /open regex }",
            "function x() { ( }",
            "function x() { ",
        ] {
            assert!(read(&[("a.js", text)]).is_err(), "{text}");
        }
        assert!(
            refused(&[("a.js", "function x() {}"), ("b.js", "function x() {}")])
                .contains("more than one file")
        );
    }

    #[test]
    fn tells_regular_expressions_from_divisions() {
        let text = r#"
function f(a, b) {
    const half = a / 2 / b;
    const r = (a) / (b);
    if ( /}/.test(a) ) { return /{/; }
    return [a][0] / 1;
}
registerScriptlet(f, { name: 'f.js' });
"#;
        let loaded = read(&[("a.js", text)]).unwrap();
        assert!(content(&loaded.resources[0]).ends_with("return [a][0] / 1;\n}"));
    }
}
