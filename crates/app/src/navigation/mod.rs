//! Address bar, search, history, bookmarks, browser pages and downloads.

pub(crate) mod bookmarks;
pub(crate) mod copied_image;
pub(crate) mod downloads;
pub(crate) mod error_page;
pub(crate) mod external;
pub(crate) mod fetch;
// Its users, the file chooser's portal and links from other programs, are Linux's.
#[cfg(target_os = "linux")]
pub(crate) mod file_urls;
pub(crate) mod history;
pub(crate) mod keyword;
pub(crate) mod live;
pub(crate) mod omnibox;
pub(crate) mod printing;
pub(crate) mod saved_page;
pub(crate) mod search;
pub(crate) mod search_skin;
pub(crate) mod suggest;
pub(crate) mod uploads;
