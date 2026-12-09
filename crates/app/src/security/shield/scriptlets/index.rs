//! The scriptlet index: every scriptlet rule of the enabled lists and the code those
//! rules use, compiled once on the filter-lists worker and handed to each tab's
//! renderers through the browser's `extra_info` (`shield::inject`).
//!
//! It exists because CEF delivers nothing else to a renderer before a new document's
//! first script: the first page of a site in a renderer of its own (a new tab, a
//! navigation to another site, a frame of another site) would otherwise get its
//! scriptlets late (`docs/adr/0054-*`). With the index, the renderer finds the frame's
//! scriptlets itself, synchronously, when the document's script context is created.
//!
//! Privacy: the index is the same for every tab and does not depend on where a tab goes.
//! It holds only public data the user's lists already hold, the rules' text compiled by
//! the engine, and code that passed the hash pinning (`scriptlets::Loaded`). Per-site
//! choices (sites allowed ads, hiding turned off) are never in it; whether a renderer may
//! use it at all is decided by the browser (`shield::scriptlet_index`).
//!
//! Matching is the engine's: the index is an engine compiled by
//! [`lists::compile_catalog`] from the same list texts and with the same permission bits
//! as the browser's engine, but from their `+js(...)` lines only, so
//! `url_cosmetic_resources` gives a renderer the scriptlets the browser would give it.
//! Scriptlet rules depend on nothing else: the engine selects them by host name and
//! `#@#+js(...)` exceptions only, never by network rules.
//!
//! Memory: CEF copies `extra_info` into every browser it creates and each renderer of a
//! browser gets its own copy, so the index is kept small: the serialized engine and only
//! the resources the rules name (with their dependencies), deflated. A renderer keeps
//! the compressed bytes and decodes them only for a document that needs them.

use crate::security::shield::lists::{self, FilterList};
use adblock::Engine;
use adblock::resources::{
    InMemoryResourceStorage, MimeType, PermissionMask, Resource, ResourceType,
};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// Marks the format of the decompressed index; anything else is refused.
const MAGIC: &[u8; 4] = b"NLS1";
/// Largest compressed index a renderer accepts (real lists make about 90 KB).
pub const MAX_COMPRESSED: usize = 4 * 1024 * 1024;
/// Largest decompressed index a renderer decodes (real lists make about 300 KB).
const MAX_DECOMPRESSED: usize = 32 * 1024 * 1024;
/// Deflate level: the best ratio; the index is compressed once per list change.
const LEVEL: u8 = 9;

/// A compressed index, ready to be put in a browser's `extra_info`.
#[derive(Clone)]
pub struct Index {
    /// The deflated (zlib) index.
    pub bytes: Arc<[u8]>,
    /// The scriptlet rules it was compiled from.
    #[cfg(test)]
    pub rules: usize,
    /// The resources it carries.
    #[cfg(test)]
    pub resources: usize,
}

/// A resource as the index carries it: its text as is, not in base64.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct IndexResource {
    name: String,
    aliases: Vec<String>,
    kind: ResourceType,
    text: String,
    dependencies: Vec<String>,
    permission: u8,
}

/// The lines of a list that can be scriptlet rules: the engine reads a rule as a
/// scriptlet injection (or its `#@#` exception) only when its selector starts with
/// `+js(`, and parses each line on its own (adblock 0.13 has no `!#if` blocks), so every
/// other line can be left out without changing how these are read.
pub fn script_lines(text: &str) -> String {
    let mut kept = String::new();
    for line in text.lines().filter(|l| l.contains("+js(")) {
        kept.push_str(line);
        kept.push('\n');
    }
    kept
}

/// The name of the resource a scriptlet rule line invokes, as the engine looks it up:
/// the first argument, with `.js` added unless present. `None` for an exception of every
/// scriptlet (`#@#+js()`) and for lines without `+js(`.
fn invoked_name(line: &str) -> Option<String> {
    let start = line.find("+js(")? + "+js(".len();
    let args = &line[start..];
    let end = args.find([',', ')']).unwrap_or(args.len());
    let mut name = args[..end].trim();
    for quote in ['\'', '"', '`'] {
        if name.len() >= 2 && name.starts_with(quote) && name.ends_with(quote) {
            name = &name[1..name.len() - 1];
        }
    }
    if name.is_empty() {
        return None;
    }
    Some(if name.ends_with(".js") {
        name.to_string()
    } else {
        format!("{name}.js")
    })
}

/// The function name the engine reads from a scriptlet's text, with its own pattern
/// (`^function\s+([^\(\)\{\}\s]+)\s*\(` in adblock's `resource_storage.rs`). A scriptlet
/// whose text does not match is filled in as a template, without escaping its arguments,
/// so the index refuses to carry one.
pub fn engine_function_name(text: &str) -> Option<&str> {
    let rest = text.strip_prefix("function")?;
    let after_space = rest.trim_start_matches(char::is_whitespace);
    if after_space.len() == rest.len() {
        return None;
    }
    let end = after_space
        .find(|c: char| matches!(c, '(' | ')' | '{' | '}') || c.is_whitespace())
        .unwrap_or(after_space.len());
    if end == 0 {
        return None;
    }
    let name = &after_space[..end];
    after_space[end..]
        .trim_start_matches(char::is_whitespace)
        .starts_with('(')
        .then_some(name)
}

/// The resources that `lines` (scriptlet rule lines) can invoke, with every dependency,
/// in the order of `resources`. Names are looked up like the engine does: by name or
/// alias, dependencies by name or alias too.
fn used_resources<'a>(lines: &[&str], resources: &'a [Resource]) -> Vec<&'a Resource> {
    let mut by_name: HashMap<&str, usize> = HashMap::new();
    for (i, resource) in resources.iter().enumerate() {
        by_name.entry(&resource.name).or_insert(i);
    }
    for (i, resource) in resources.iter().enumerate() {
        for alias in &resource.aliases {
            by_name.entry(alias).or_insert(i);
        }
    }
    let mut used = HashSet::new();
    let mut pending: Vec<usize> = lines
        .iter()
        .filter_map(|line| invoked_name(line))
        .filter_map(|name| by_name.get(name.as_str()).copied())
        .collect();
    while let Some(i) = pending.pop() {
        if used.insert(i) {
            pending.extend(
                resources[i]
                    .dependencies
                    .iter()
                    .filter_map(|d| by_name.get(d.as_str()).copied()),
            );
        }
    }
    resources
        .iter()
        .enumerate()
        .filter(|(i, _)| used.contains(i))
        .map(|(_, r)| r)
        .collect()
}

/// Builds the index of `lists` (each list's text, as the browser's engine is compiled
/// from it, with `granted` the lists trusted in it) and `resources` (verified scriptlet
/// code). Fails if a resource it would carry is not text or a scriptlet is not a plain
/// function the engine calls by name.
pub fn build(
    lists: &[(FilterList, &str)],
    granted: &[FilterList],
    resources: &[Resource],
) -> Result<Index, String> {
    let kept: Vec<(FilterList, String)> = lists
        .iter()
        .map(|(list, text)| (*list, script_lines(text)))
        .collect();
    let lines: Vec<&str> = kept.iter().flat_map(|(_, t)| t.lines()).collect();
    let engine = lists::compile_catalog(kept.iter().map(|(l, t)| (*l, t.clone())), granted);
    let mut carried = Vec::new();
    for resource in used_resources(&lines, resources) {
        let bytes = BASE64
            .decode(&resource.content)
            .map_err(|e| format!("the resource {} is not base64: {e}", resource.name))?;
        let text = String::from_utf8(bytes)
            .map_err(|_| format!("the resource {} is not UTF-8 text", resource.name))?;
        let scriptlet = matches!(
            resource.kind,
            ResourceType::Template | ResourceType::Mime(MimeType::ApplicationJavascript)
        );
        if scriptlet && engine_function_name(&text).is_none() {
            return Err(format!(
                "the scriptlet {} is not a plain function the engine calls by name",
                resource.name
            ));
        }
        carried.push(IndexResource {
            name: resource.name.clone(),
            aliases: resource.aliases.clone(),
            kind: resource.kind.clone(),
            text,
            dependencies: resource.dependencies.clone(),
            permission: resource.permission.to_bits(),
        });
    }
    let serialized = engine.serialize();
    let json = serde_json::to_vec(&carried)
        .map_err(|e| format!("cannot encode the scriptlet resources: {e}"))?;
    let engine_len = u32::try_from(serialized.len())
        .map_err(|_| "the scriptlet engine is too large".to_string())?;
    let mut raw = Vec::with_capacity(MAGIC.len() + 4 + serialized.len() + json.len());
    raw.extend_from_slice(MAGIC);
    raw.extend_from_slice(&engine_len.to_le_bytes());
    raw.extend_from_slice(&serialized);
    raw.extend_from_slice(&json);
    let bytes = miniz_oxide::deflate::compress_to_vec_zlib(&raw, LEVEL);
    if bytes.len() > MAX_COMPRESSED || raw.len() > MAX_DECOMPRESSED {
        return Err(format!(
            "the scriptlet index is too large ({} bytes, {} compressed)",
            raw.len(),
            bytes.len()
        ));
    }
    Ok(Index {
        bytes: bytes.into(),
        #[cfg(test)]
        rules: lines.len(),
        #[cfg(test)]
        resources: carried.len(),
    })
}

/// Decodes an index into an engine with its resources. Fails, saying why, on anything
/// that is not an index this build made.
pub fn decode(bytes: &[u8]) -> Result<Engine, String> {
    if bytes.len() > MAX_COMPRESSED {
        return Err(format!(
            "the scriptlet index is too large ({} bytes)",
            bytes.len()
        ));
    }
    let raw = miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(bytes, MAX_DECOMPRESSED)
        .map_err(|e| format!("cannot decompress the scriptlet index: {e}"))?;
    let rest = raw
        .strip_prefix(MAGIC.as_slice())
        .ok_or("the scriptlet index has an unknown format")?;
    let (len, rest) = rest
        .split_first_chunk::<4>()
        .ok_or("the scriptlet index is truncated")?;
    let len = u32::from_le_bytes(*len) as usize;
    if rest.len() < len {
        return Err("the scriptlet index is truncated".to_string());
    }
    let (serialized, json) = rest.split_at(len);
    let mut engine = Engine::default();
    engine
        .deserialize(serialized)
        .map_err(|e| format!("cannot read the scriptlet index's engine: {e:?}"))?;
    let carried: Vec<IndexResource> = serde_json::from_slice(json)
        .map_err(|e| format!("cannot read the scriptlet index's resources: {e}"))?;
    let mut storage = InMemoryResourceStorage::default();
    for r in carried {
        let name = r.name.clone();
        storage
            .add_resource(Resource {
                name: r.name,
                aliases: r.aliases,
                kind: r.kind,
                content: BASE64.encode(r.text),
                dependencies: r.dependencies,
                permission: PermissionMask::from_bits(r.permission),
            })
            .map_err(|e| format!("the scriptlet index's resource {name} is refused: {e}"))?;
    }
    engine.use_resource_storage(storage);
    Ok(engine)
}

/// The script for a frame at `url` from a decoded index: the engine's scriptlet code for
/// the URL, wrapped like the browser wraps it (`scriptlets::wrap`); empty where none
/// applies or the frame is not a web page.
pub fn script(engine: &Engine, url: &str) -> String {
    if !crate::security::shield::cosmetic::applies_to(url) {
        return String::new();
    }
    super::wrap(&engine.url_cosmetic_resources(url).injected_script)
}

#[cfg(test)]
#[path = "index_tests.rs"]
mod tests;
