//! Downloads: saved to the download folder without asking, listed for the UI, and the
//! folder shown in the file manager. Downloaded files are never opened or run.

use super::*;

/// A download as shown in the UI.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
pub(in crate::shell) struct DownloadEntry {
    pub(in crate::shell) id: u32,
    /// File name on disk (not the full path).
    pub(in crate::shell) name: String,
    #[cfg_attr(test, ts(type = "number"))]
    received: i64,
    /// Negative when the server sent no size.
    #[cfg_attr(test, ts(type = "number"))]
    total: i64,
    pub(in crate::shell) state: DownloadState,
    #[serde(skip)]
    pub(in crate::shell) cancel: Option<DownloadItemCallback>,
}

#[derive(Serialize, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS))]
#[serde(rename_all = "snake_case")]
pub(in crate::shell) enum DownloadState {
    Running,
    Done,
    Canceled,
}

/// Opens `dir` in the desktop's file manager. Only directories the browser owns are
/// passed here, never a downloaded file, so nothing downloaded is ever executed.
#[cfg(target_os = "linux")]
pub(in crate::shell) fn open_directory(dir: &std::path::Path) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    // `spawn` returns once the process starts; the file manager runs on its own.
    std::process::Command::new("xdg-open")
        .arg(dir)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map(drop)
        .map_err(|e| format!("cannot open {} with xdg-open: {e}", dir.display()))
}

/// Opens `dir` in Explorer. Only directories the browser owns are passed here, never a
/// downloaded file, so nothing downloaded is ever executed.
#[cfg(windows)]
pub(in crate::shell) fn open_directory(dir: &std::path::Path) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    std::process::Command::new("explorer.exe")
        .arg(dir)
        .spawn()
        .map(drop)
        .map_err(|e| format!("cannot open {} with explorer.exe: {e}", dir.display()))
}

#[cfg(not(any(target_os = "linux", windows)))]
pub(in crate::shell) fn open_directory(_dir: &std::path::Path) -> Result<(), String> {
    Err(format!(
        "showing downloads is not supported on {}",
        std::env::consts::OS
    ))
}

/// The XDG download directory, reading the xdg-user-dirs configuration if present.
#[cfg(not(windows))]
pub(in crate::shell) fn download_directory() -> Result<std::path::PathBuf, String> {
    let env = |k: &str| std::env::var(k).ok();
    let config_home = env("XDG_CONFIG_HOME")
        .map(std::path::PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| env("HOME").map(|h| std::path::PathBuf::from(h).join(".config")));
    let user_dirs =
        config_home.and_then(|c| std::fs::read_to_string(c.join("user-dirs.dirs")).ok());
    downloads::directory(env, user_dirs.as_deref()).ok_or_else(|| "HOME is not set".to_string())
}

/// The user's Downloads folder.
#[cfg(windows)]
pub(in crate::shell) fn download_directory() -> Result<std::path::PathBuf, String> {
    downloads::windows_downloads_folder()
}

wrap_download_handler! {
    pub(super) struct SaveDownloadHandler;

    impl DownloadHandler {
        // The cef crate's default answer cancels every download.
        fn can_download(&self, _browser: Option<&mut Browser>, _url: Option<&CefString>, _request_method: Option<&CefString>) -> i32 {
            1
        }

        fn on_before_download(
            &self,
            _browser: Option<&mut Browser>,
            _download_item: Option<&mut DownloadItem>,
            suggested_name: Option<&CefString>,
            callback: Option<&mut BeforeDownloadCallback>,
        ) -> i32 {
            let (Some(callback), Some(dir)) = (callback, with_shell(|s| s.download_dir.clone())) else {
                eprintln!("error: download cancelled: no download directory");
                return 0;
            };
            if let Err(e) = std::fs::create_dir_all(&dir) {
                eprintln!("error: download cancelled: cannot create {}: {e}", dir.display());
                return 0;
            }
            let name = downloads::sanitize(&suggested_name.map(|n| n.to_string()).unwrap_or_default());
            let path = downloads::unique_path(&dir, &name, std::path::Path::exists);
            callback.cont(Some(&CefString::from(path.to_string_lossy().as_ref())), 0);
            1
        }

        fn on_download_updated(
            &self,
            _browser: Option<&mut Browser>,
            download_item: Option<&mut DownloadItem>,
            callback: Option<&mut DownloadItemCallback>,
        ) {
            let Some(item) = download_item else { return };
            let path = CefString::from(&item.full_path()).to_string();
            // The path is empty until the destination is chosen in `on_before_download`.
            if path.is_empty() {
                return;
            }
            let name = std::path::Path::new(&path)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or(path);
            let state = if item.is_complete() == 1 {
                DownloadState::Done
            } else if item.is_canceled() == 1 {
                DownloadState::Canceled
            } else {
                DownloadState::Running
            };
            let entry = DownloadEntry {
                id: item.id(),
                name,
                received: item.received_bytes(),
                total: item.total_bytes(),
                state,
                // Kept only while running: it is how the download is canceled.
                cancel: (state == DownloadState::Running).then(|| callback.cloned()).flatten(),
            };
            let (id, received, total) = (entry.id, entry.received, entry.total);
            let started = entry.name.clone();
            let previous = with_shell(|s| match s.downloads.iter_mut().find(|d| d.id == entry.id) {
                Some(existing) => Some(std::mem::replace(existing, entry).state),
                None => {
                    s.downloads.push(entry);
                    None
                }
            });
            push_state();
            if previous.is_none() {
                emit(EventKind::DownloadStarted, || Event::DownloadStarted { download: id, name: started });
            }
            match (previous, state) {
                (Some(DownloadState::Running) | None, DownloadState::Done) => {
                    emit(EventKind::DownloadCompleted, || Event::DownloadCompleted { download: id });
                }
                (Some(DownloadState::Running) | None, DownloadState::Canceled) => {
                    emit(EventKind::DownloadCanceled, || Event::DownloadCanceled { download: id });
                }
                (_, DownloadState::Running) => {
                    emit(EventKind::DownloadProgressed, || Event::DownloadProgressed { download: id, received, total });
                }
                _ => {}
            }
        }
    }
}
