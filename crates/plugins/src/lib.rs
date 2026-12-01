//! The browser's plugin logic that needs no CEF: the capabilities plugins are granted,
//! the events they observe and the bus that delivers them, and the component model of
//! their contributions.
//!
//! The browser (`app`) owns the window, the tabs and every CEF call; it emits events and
//! carries out what this crate decides. Keeping the decisions here, as pure logic with
//! the clock and the browser's state passed in, lets them be tested without a browser
//! and keeps CEF's threading rules out of them.

pub mod bus;
pub mod capabilities;
pub mod components;
pub mod events;

/// A tab, as the browser's tab list numbers them.
pub type TabId = u32;
/// A workspace, as the browser numbers them.
pub type WorkspaceId = u32;
/// A tab group, as the browser numbers them.
pub type GroupId = u32;

/// Where `cargo test` writes the UI page's TypeScript types, relative to `bindings/` in
/// the crate being tested (this one, or `app`, whose UI types contain types of this
/// crate).
#[cfg(any(test, feature = "ts"))]
const UI_BINDINGS: &str = "../../app/ui/src/bindings/";

/// Where `cargo test` writes the plugin SDK's TypeScript types (events and their
/// parts), relative to `bindings/` in the crate being tested: `bindings/` of `ipc`,
/// the crate of the plugin protocol, so that every type the SDK is generated from ends
/// up in one place. Separate from the UI page's types, so the plugin API and the UI can
/// change on their own schedules.
#[cfg(any(test, feature = "ts"))]
const SDK_BINDINGS: &str = "../../ipc/bindings/";
