//! The settings of a Chromium profile that have an equivalent here, from its
//! `Preferences` file (JSON). Only these are looked at; Chromium's flags, policies and
//! security settings are never read.

use crate::{Error, Setting};
use serde_json::Value;

/// Settings found in `text`: the default search engine when the user picked one that
/// is stored in the file, the download folder, and the names of other settings that
/// were changed but have no equivalent.
pub fn parse(text: &str) -> Result<Vec<Setting>, Error> {
    let prefs: Value = serde_json::from_str(text)
        .map_err(|e| Error(format!("the preferences file is not valid JSON: {e}")))?;
    let mut out = Vec::new();
    let engine = prefs.pointer("/default_search_provider_data/template_url_data");
    if let Some(engine) = engine {
        let name = engine
            .get("short_name")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let url = engine
            .get("url")
            .and_then(Value::as_str)
            .unwrap_or_default();
        // Chromium's own placeholders (`{google:baseURL}` ...) have no meaning here.
        let template = url.replace("{searchTerms}", "%s");
        let usable = template.contains("%s") && !template.contains('{');
        if !name.is_empty() {
            out.push(Setting::SearchEngine {
                name: name.to_string(),
                template: if usable { template } else { String::new() },
            });
        }
    }
    if let Some(dir) = prefs
        .pointer("/download/default_directory")
        .and_then(Value::as_str)
        && !dir.is_empty()
    {
        out.push(Setting::DownloadDir(dir.to_string()));
    }
    for (pointer, label) in [
        ("/homepage", "Home page"),
        ("/session/startup_urls", "Pages opened at startup"),
        ("/browser/show_home_button", "Home button"),
        ("/bookmark_bar/show_on_all_tabs", "Bookmarks bar"),
        ("/webkit/webprefs/default_font_size", "Font size"),
    ] {
        if prefs.pointer(pointer).is_some() {
            out.push(Setting::Unmapped(label.into()));
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_search_engine_and_download_folder_are_found() {
        let text = r#"{"default_search_provider_data":{"template_url_data":{
            "short_name":"Startpage","url":"https://www.startpage.com/do/search?q={searchTerms}"}},
            "download":{"default_directory":"/home/u/Dl"},
            "homepage":"https://h.test/","profile":{"exit_type":"Normal"}}"#;
        assert_eq!(
            parse(text).unwrap(),
            [
                Setting::SearchEngine {
                    name: "Startpage".into(),
                    template: "https://www.startpage.com/do/search?q=%s".into()
                },
                Setting::DownloadDir("/home/u/Dl".into()),
                Setting::Unmapped("Home page".into()),
            ]
        );
    }

    #[test]
    fn engines_with_chromium_placeholders_keep_only_their_name() {
        let text = r#"{"default_search_provider_data":{"template_url_data":{
            "short_name":"Google","url":"{google:baseURL}search?q={searchTerms}"}}}"#;
        assert_eq!(
            parse(text).unwrap(),
            [Setting::SearchEngine {
                name: "Google".into(),
                template: String::new()
            }]
        );
        assert!(parse("{}").unwrap().is_empty());
        assert!(parse("nope").is_err());
    }
}
