//! The browser UI's protocol and placement: commands, menu and card placement on the
//! surface, page corners, the window icon, the PDF viewer's frame, the fullscreen hint,
//! the startup cover, and the catalogs plugin manifests are checked against.

pub(crate) mod commands;
pub(crate) mod corners;
pub(crate) mod fullscreen;
pub(crate) mod icon;
// Used for unpacked plugins (Linux) until plugin packages can be installed.
#[cfg_attr(not(any(test, target_os = "linux")), allow(dead_code))]
pub(crate) mod manifests;
pub(crate) mod notices;
pub(crate) mod pdf_viewer;
pub(crate) mod startup;
pub(crate) mod summary;
pub(crate) mod surface;
pub(crate) mod theme;
