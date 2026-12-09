//! Startup hardening, privacy defaults, content blocking and what the site cards show.

pub(crate) mod certificate;
pub(crate) mod clickfix;
pub(crate) mod components;
pub(crate) mod confusables;
#[cfg(target_os = "linux")]
pub(crate) mod cookie_key;
pub(crate) mod cookies;
pub(crate) mod disguise;
pub(crate) mod flood;
pub(crate) mod guard;
pub(crate) mod lookalike;
pub(crate) mod permissions;
pub(crate) mod privacy;
pub(crate) mod prompts;
pub(crate) mod relaunch;
pub(crate) mod reuse;
pub(crate) mod scam;
pub(crate) mod shield;
pub(crate) mod site_data;
pub(crate) mod sitecard;
pub(crate) mod sites;
pub(crate) mod web_store;
pub(crate) mod webauthn;
pub(crate) mod widevine;
