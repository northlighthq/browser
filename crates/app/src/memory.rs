//! Background tab memory: freezing, discarding and measuring.

pub(crate) mod governor;
#[cfg(target_os = "linux")]
pub(crate) mod memstat;
pub(crate) mod workers;
