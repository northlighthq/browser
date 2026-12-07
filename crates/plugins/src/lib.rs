//! The browser's plugin logic that needs no CEF: the capabilities plugins are granted,
//! the events they observe and the bus that delivers them, the component model of
//! their contributions, and the plugin hosts' placement, supervision and broker.
//!
//! The browser (`app`) owns the window, the tabs and every CEF call; it emits events and
//! carries out what this crate decides. Keeping the decisions here, as pure logic with
//! the clock and the browser's state passed in, lets them be tested without a browser
//! and keeps CEF's threading rules out of them.

pub mod blocking;
pub mod broker;
pub mod bus;
pub mod capabilities;
pub mod components;
pub mod consent;
pub mod events;
pub mod gesture;
#[cfg(target_os = "linux")]
pub mod hosts;
pub mod install;
pub mod layout;
pub mod net;
pub mod netrules;
pub mod newtab;
pub mod patch;
pub mod pause;
pub mod pieces;
pub mod placement;
pub mod rate;
pub mod resolve;
pub mod row_icons;
pub mod scope;
pub mod scripts;
pub mod settings;
pub mod store;
pub mod styles;
pub mod supervisor;
pub mod timers;
pub mod unpacked;
pub mod widgets;

pub use ipc::{GroupId, TabId, WorkspaceId};

/// Where `cargo test` writes the UI page's TypeScript types, relative to `bindings/` in
/// the crate being tested (this one, or `app`, whose UI types contain types of this
/// crate).
#[cfg(any(test, feature = "ts"))]
const UI_BINDINGS: &str = "../../app/ui/src/bindings/";

/// Where `cargo test` writes the plugin SDK's TypeScript types (widget layouts,
/// capabilities and their parts), relative to `bindings/` in the crate being tested
/// (this one, or `app`): `bindings/` of this crate. The SDK (uqlock/devkit) keeps copies
/// of them beside those of the plugin protocol (uqlock/commons). Separate from the UI
/// page's types, so the plugin API and the UI can change on their own schedules.
#[cfg(any(test, feature = "ts"))]
const SDK_BINDINGS: &str = "../../plugins/bindings/";
