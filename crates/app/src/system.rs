//! Process setup: profile location, own systemd scope, heap and switch tuning.

pub(crate) mod heap;
pub(crate) mod profile;
#[cfg(target_os = "linux")]
pub(crate) mod scope;
pub(crate) mod tuning;
