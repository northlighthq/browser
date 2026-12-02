//! Background tab memory: freezing, discarding and measuring.

pub(crate) mod governor;
pub(crate) mod locks;
#[cfg(target_os = "linux")]
pub(crate) mod memstat;
pub(crate) mod workers;
