//! Process setup: the CEF app, profile location, own systemd scope, heap and switch
//! tuning, and the desktop portal's file chooser.

pub(crate) mod app;
pub(crate) mod contents;
pub(crate) mod exits;
pub(crate) mod flags;
pub(crate) mod generation;
pub(crate) mod heap;
#[cfg(target_os = "linux")]
pub(crate) mod portal;
pub(crate) mod profile;
#[cfg(target_os = "linux")]
pub(crate) mod scope;
pub(crate) mod tuning;
