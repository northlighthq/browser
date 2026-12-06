//! Commands from the settings: search engines, suggestions, content blocking, downloads.

use super::*;

/// Makes the theme follow the system's, or stop following it.
pub(in crate::shell) fn set_follow_system_theme(follow: bool) -> Result<(), String> {
    with_shell(|s| s.follow_system = follow);
    settings_changed(Setting::FollowSystemTheme)
}

/// Makes `engine` the default search engine.
pub(in crate::shell) fn set_search_engine(engine: EngineId) -> Result<(), String> {
    if with_shell(|s| search::engine(engine, &s.custom_engines).is_some()) {
        with_shell(|s| s.search = engine);
        settings_changed(Setting::SearchEngine)
    } else {
        Err(format!(
            "cannot search with {engine:?}: there is no such engine"
        ))
    }
}

/// Adds a custom search engine, or changes custom engine `id`.
pub(in crate::shell) fn save_search_engine(
    id: Option<u32>,
    name: String,
    search_url: String,
    suggest_url: Option<String>,
    keyword: Option<String>,
) -> Result<(), String> {
    with_shell(|s| {
        search::saved(
            &s.custom_engines,
            id,
            name,
            search_url,
            suggest_url,
            keyword,
        )
        .map(|engines| s.custom_engines = engines)
        .map_err(|e| format!("cannot save the search engine: {e}"))
    })
    .and_then(|()| settings_changed(Setting::SearchEngines))
}

/// Removes custom search engine `id`; the default goes back to the built-in one if it was
/// the default.
pub(super) fn remove_search_engine(id: u32) -> Result<(), String> {
    let removed = with_shell(|s| {
        let before = s.custom_engines.len();
        s.custom_engines.retain(|e| e.id != id);
        if s.search == EngineId::Custom(CustomRef { custom: id }) {
            s.search = EngineId::default();
        }
        s.custom_engines.len() < before
    });
    if removed {
        settings_changed(Setting::SearchEngines)
    } else {
        Err(format!(
            "cannot remove search engine {id}: there is no such engine"
        ))
    }
}

/// Turns the search engine's suggestions on or off; off cancels a request under way.
pub(super) fn set_remote_suggestions(enabled: bool) -> Result<(), String> {
    let request = with_shell(|s| {
        s.remote_suggestions = enabled;
        if enabled {
            return None;
        }
        s.suggestions.retain(|x| x.kind != SuggestionKind::Search);
        s.suggest_pending.take().and_then(|p| p.request)
    });
    if let Some(request) = request {
        request.cancel();
    }
    settings_changed(Setting::RemoteSuggestions)
}

/// Turns content blocking on or off.
pub(super) fn set_ad_blocking(enabled: bool) -> Result<(), String> {
    with_shell(|s| s.ad_blocking = enabled);
    shield::set_enabled(enabled);
    send_scriptlet_gate();
    settings_changed(Setting::AdBlocking)
}

/// Adds or removes a filter list.
pub(super) fn set_filter_list(list: FilterList, enabled: bool) -> Result<(), String> {
    let lists = with_shell(|s| {
        s.filter_lists.retain(|l| *l != list);
        if enabled {
            s.filter_lists.push(list);
        }
        s.filter_lists.clone()
    });
    shield::configure(lists);
    settings_changed(Setting::FilterLists)
}

/// Turns scriptlets on or off. On also turns on the lists most scriptlet rules are in
/// (`FilterList::SCRIPTLET_LISTS`), as the setting's text says; off leaves the lists as
/// they are.
pub(super) fn set_scriptlets(enabled: bool) -> Result<(), String> {
    let lists = with_shell(|s| {
        s.scriptlets = enabled;
        s.filters.scriptlets.enabled = enabled;
        if !enabled {
            return None;
        }
        let missing: Vec<FilterList> = FilterList::SCRIPTLET_LISTS
            .into_iter()
            .filter(|l| !s.filter_lists.contains(l))
            .collect();
        if missing.is_empty() {
            return None;
        }
        s.filter_lists.extend(missing);
        Some(s.filter_lists.clone())
    });
    if let Some(lists) = lists {
        shield::configure(lists);
    }
    shield::set_scriptlets(enabled);
    send_scriptlet_gate();
    // Plugins see an ad blocking change; which part changed is not in the event catalog.
    settings_changed(Setting::AdBlocking)
}

/// Allows or blocks content on the active tab's site for this session, and reloads it.
pub(super) fn set_site_allowed(w: WindowId, allowed: bool) -> Result<(), String> {
    let active = with_shell(|s| {
        let id = s.win(w).tabs.active()?;
        s.entries
            .get(&id)
            .map(|e| (e.url.clone(), e.browser.clone()))
    });
    match active.and_then(|(url, browser)| Some((shield::site(&url)?, browser))) {
        Some((site, browser)) => {
            shield::set_site_allowed(&site, allowed);
            send_scriptlet_gate();
            // Rules already applied to the page stay until it loads again.
            if let Some(browser) = browser {
                browser.reload();
            }
            push_state();
            Ok(())
        }
        None => Err("the active tab shows no web page whose site could be allowed".to_string()),
    }
}

/// Sets the download folder; `None` goes back to the default one.
pub(in crate::shell) fn set_download_dir(path: Option<String>) -> Result<(), String> {
    match path.map(std::path::PathBuf::from) {
        Some(dir) if !dir.is_absolute() => Err(format!(
            "cannot save downloads in {}: not an absolute path",
            dir.display()
        )),
        custom => {
            let default = custom.is_none();
            with_shell(|s| {
                s.download_dir = custom.clone();
                s.custom_download_dir = custom;
            });
            if default {
                find_default_download_dir();
            }
            settings_changed(Setting::DownloadDir)
        }
    }
}

/// Cancels running download `id`.
pub(super) fn cancel_download(id: u32) -> Result<(), String> {
    match with_shell(|s| {
        s.downloads
            .iter_mut()
            .find(|d| d.id == id)
            .map(|d| d.control.take())
    }) {
        Some(Some(callback)) => {
            callback.cancel();
            Ok(())
        }
        Some(None) => Err(format!("cannot cancel download {id}: it is not running")),
        None => Err(format!("cannot cancel download {id}: no such download")),
    }
}

/// Pauses running download `id` (`pause`), or resumes it after a pause or an
/// interruption. CEF reports the new state through `on_download_updated`.
pub(super) fn pause_download(id: u32, pause: bool) -> Result<(), String> {
    let verb = if pause { "pause" } else { "resume" };
    match with_shell(|s| {
        s.downloads
            .iter()
            .find(|d| d.id == id)
            .map(|d| d.control.clone())
    }) {
        Some(Some(control)) => {
            if pause {
                control.pause();
            } else {
                control.resume();
            }
            Ok(())
        }
        Some(None) => Err(format!("cannot {verb} download {id}: it is not running")),
        None => Err(format!("cannot {verb} download {id}: no such download")),
    }
}

/// Opens finished download `id` in a new tab, never with another program: nothing
/// downloaded is executed.
pub(super) fn open_download(w: WindowId, id: u32) -> Result<(), String> {
    let found = with_shell(|s| {
        s.downloads
            .iter()
            .find(|d| d.id == id)
            .map(|d| (d.state, d.path.clone()))
    });
    match found {
        Some((DownloadState::Done, path)) => match downloads::file_url(&path) {
            Some(url) => new_tab(w, &url, Open::Normal, None),
            None => Err(format!(
                "cannot open download {id}: its path is not absolute"
            )),
        },
        Some(_) => Err(format!("cannot open download {id}: it has not finished")),
        None => Err(format!("cannot open download {id}: no such download")),
    }
}

/// Removes download `id` from the list and, when it finished, deletes its file; a
/// running download must be canceled first.
pub(super) fn delete_download(id: u32) -> Result<(), String> {
    let removed = with_shell(|s| {
        let index = s
            .downloads
            .iter()
            .position(|d| d.id == id)
            .ok_or_else(|| "no such download".to_string())?;
        if s.downloads[index].state == DownloadState::Running {
            return Err("it is still running; cancel it first".to_string());
        }
        Ok(s.downloads.remove(index))
    });
    match removed {
        Ok(entry) => {
            push_state();
            // A canceled download left no file behind.
            if entry.state == DownloadState::Done {
                delete_download_file(id, entry.path);
            }
            Ok(())
        }
        Err(e) => Err(format!("cannot delete download {id}: {e}")),
    }
}
