//! Consent to what plugins may do (`docs/plugins/permissions.md`): the install card,
//! the hold-to-confirm decision, asks for optional capabilities and the audit counts.
//!
//! Every decision here is the browser's, made from the verified manifest, the times at
//! which the browser itself received the user's actions and the grants it keeps; the UI
//! page only draws and reports. The clock is passed in.

pub mod asks;
pub mod audit;
pub mod card;
pub mod hold;

#[cfg(test)]
pub(crate) mod testing;
