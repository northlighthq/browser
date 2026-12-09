//! The settings of a Firefox profile that have an equivalent here: the download folder
//! from `prefs.js` and the default search engine from `search.json.mozlz4`. Other
//! preferences are only named when they were changed; `about:config` changes and
//! security preferences are never imported.

use super::mozlz4;
use crate::{Error, Setting, db};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::Path;

/// A value of `user_pref`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pref {
    Text(String),
    Number(i64),
    Bool(bool),
}

/// The `user_pref("name", value);` lines of a `prefs.js` file. Lines that do not parse
/// are skipped; the file is written by Firefox, but any program can edit it.
pub fn parse_prefs(text: &str) -> BTreeMap<String, Pref> {
    let mut out = BTreeMap::new();
    for line in text.lines() {
        let Some(rest) = line.trim().strip_prefix("user_pref(") else {
            continue;
        };
        let Some((name, rest)) = string(rest.trim_start()) else {
            continue;
        };
        let Some(rest) = rest.trim_start().strip_prefix(',') else {
            continue;
        };
        let rest = rest.trim_start();
        let (value, rest) = if let Some((s, rest)) = string(rest) {
            (Pref::Text(s), rest)
        } else if let Some(rest) = rest.strip_prefix("true") {
            (Pref::Bool(true), rest)
        } else if let Some(rest) = rest.strip_prefix("false") {
            (Pref::Bool(false), rest)
        } else {
            let end = rest
                .find(|c: char| !(c.is_ascii_digit() || c == '-'))
                .unwrap_or(rest.len());
            let Some((digits, after)) = rest.split_at_checked(end) else {
                continue;
            };
            let Ok(n) = digits.parse() else { continue };
            (Pref::Number(n), after)
        };
        if rest.trim_start().starts_with(')') {
            out.insert(name, value);
        }
    }
    out
}

/// A JavaScript string literal at the start of `text` (double or single quotes, with
/// `\\`, `\"`, `\'`, `\n`, `\t`, `\r` and `\uXXXX` escapes), and the rest.
fn string(text: &str) -> Option<(String, &str)> {
    let quote = text.chars().next().filter(|c| *c == '"' || *c == '\'')?;
    let mut out = String::new();
    // The quote is one byte, so the text after it starts at 1.
    let mut chars = text.get(1..)?.char_indices();
    while let Some((i, c)) = chars.next() {
        match c {
            c if c == quote => return Some((out, text.get(1 + i + 1..)?)),
            '\\' => match chars.next()?.1 {
                'n' => out.push('\n'),
                't' => out.push('\t'),
                'r' => out.push('\r'),
                'u' => {
                    let hex: String = (0..4)
                        .filter_map(|_| chars.next().map(|(_, c)| c))
                        .collect();
                    out.push(char::from_u32(u32::from_str_radix(&hex, 16).ok()?)?);
                }
                other => out.push(other),
            },
            c => out.push(c),
        }
    }
    None
}

/// Settings found in a profile's `prefs.js` and `search.json.mozlz4`.
pub fn read_profile(profile: &Path) -> Result<Vec<Setting>, Error> {
    let mut out = Vec::new();
    let prefs_path = profile.join("prefs.js");
    if prefs_path.exists() {
        let bytes = db::read_file(&prefs_path, "prefs.js")?;
        out.extend(settings_of(&parse_prefs(&String::from_utf8_lossy(&bytes))));
    }
    let search_path = profile.join("search.json.mozlz4");
    if search_path.exists() {
        let bytes = db::read_file(&search_path, "the search engine file")?;
        out.extend(search_engine(&mozlz4::decompress(&bytes)?)?);
    }
    Ok(out)
}

/// The settings `prefs` maps to.
pub fn settings_of(prefs: &BTreeMap<String, Pref>) -> Vec<Setting> {
    let mut out = Vec::new();
    // `folderList` 2 means "the folder in browser.download.dir"; 0 and 1 are the desktop
    // and the system's download folder.
    if prefs.get("browser.download.folderList") == Some(&Pref::Number(2))
        && let Some(Pref::Text(dir)) = prefs.get("browser.download.dir")
        && !dir.is_empty()
    {
        out.push(Setting::DownloadDir(dir.clone()));
    }
    for (name, label) in [
        ("browser.startup.homepage", "Home page"),
        ("browser.startup.page", "Pages opened at startup"),
        ("font.size.variable.x-western", "Font size"),
        ("browser.toolbars.bookmarks.visibility", "Bookmarks toolbar"),
    ] {
        if prefs.contains_key(name) {
            out.push(Setting::Unmapped(label.into()));
        }
    }
    out
}

/// The default engine of a decompressed `search.json`.
pub fn search_engine(json: &[u8]) -> Result<Option<Setting>, Error> {
    let file: Value = serde_json::from_slice(json)
        .map_err(|e| Error(format!("the search engine file is not valid JSON: {e}")))?;
    let Some(id) = file
        .pointer("/metaData/defaultEngineId")
        .and_then(Value::as_str)
    else {
        return Ok(None);
    };
    let engines = file.get("engines").and_then(Value::as_array);
    let Some(engine) = engines
        .into_iter()
        .flatten()
        .find(|e| e.get("id").and_then(Value::as_str) == Some(id))
    else {
        return Ok(None);
    };
    let name = engine
        .get("_name")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if name.is_empty() {
        return Ok(None);
    }
    let template = engine
        .get("_urls")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .find(|u| {
            u.get("type")
                .and_then(Value::as_str)
                .is_none_or(|t| t == "text/html")
        })
        .and_then(|u| {
            let mut template = u.get("template")?.as_str()?.to_string();
            let params: Vec<(String, String)> = u
                .get("params")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|p| {
                    Some((
                        p.get("name")?.as_str()?.to_string(),
                        p.get("value")?.as_str()?.to_string(),
                    ))
                })
                .collect();
            for (i, (k, v)) in params.iter().enumerate() {
                let sep = if i == 0 && !template.contains('?') {
                    '?'
                } else {
                    '&'
                };
                template.push_str(&format!("{sep}{k}={v}"));
            }
            let template = template.replace("{searchTerms}", "%s");
            (template.contains("%s") && !template.contains('{')).then_some(template)
        })
        .unwrap_or_default();
    Ok(Some(Setting::SearchEngine {
        name: name.to_string(),
        template,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn user_prefs_are_parsed_with_escapes() {
        let text = r#"// Mozilla User Preferences
user_pref("browser.download.dir", "/home/u/D\"l é");
user_pref("browser.download.folderList", 2);
user_pref('single', 'x\\y');
user_pref("flag", true);
user_pref("neg", -5);
user_pref("broken", "unterminated);
user_pref("noclose", 1
pref("not.user", 1);"#;
        let prefs = parse_prefs(text);
        assert_eq!(
            prefs.get("browser.download.dir"),
            Some(&Pref::Text("/home/u/D\"l é".into()))
        );
        assert_eq!(
            prefs.get("browser.download.folderList"),
            Some(&Pref::Number(2))
        );
        assert_eq!(prefs.get("single"), Some(&Pref::Text("x\\y".into())));
        assert_eq!(prefs.get("flag"), Some(&Pref::Bool(true)));
        assert_eq!(prefs.get("neg"), Some(&Pref::Number(-5)));
        assert_eq!(prefs.len(), 5);
        assert_eq!(
            settings_of(&prefs),
            [Setting::DownloadDir("/home/u/D\"l é".into())]
        );
    }

    #[test]
    fn the_download_folder_counts_only_when_chosen() {
        let prefs = parse_prefs(
            "user_pref(\"browser.download.dir\", \"/x\");\nuser_pref(\"browser.download.folderList\", 1);\nuser_pref(\"browser.startup.homepage\", \"https://h.test\");",
        );
        assert_eq!(settings_of(&prefs), [Setting::Unmapped("Home page".into())]);
    }

    #[test]
    fn the_default_search_engine_is_found() {
        let json = br#"{"version":9,"engines":[
            {"id":"ddg","_name":"DuckDuckGo","_loadPath":"[app]ddg"},
            {"id":"u1","_name":"Mine","_urls":[{"template":"https://s.test/find","params":[{"name":"q","value":"{searchTerms}"}]},
                                              {"type":"application/x-suggestions+json","template":"https://s.test/sug?q={searchTerms}"}]}],
            "metaData":{"defaultEngineId":"u1"}}"#;
        assert_eq!(
            search_engine(json).unwrap(),
            Some(Setting::SearchEngine {
                name: "Mine".into(),
                template: "https://s.test/find?q=%s".into()
            })
        );
        let builtin = br#"{"engines":[{"id":"ddg","_name":"DuckDuckGo"}],"metaData":{"defaultEngineId":"ddg"}}"#;
        assert_eq!(
            search_engine(builtin).unwrap(),
            Some(Setting::SearchEngine {
                name: "DuckDuckGo".into(),
                template: String::new()
            })
        );
        assert_eq!(search_engine(br#"{"engines":[]}"#).unwrap(), None);
        assert!(search_engine(b"x").is_err());
    }
}
