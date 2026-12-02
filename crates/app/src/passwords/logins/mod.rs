//! Saved logins: which forms are logins, where a saved password may go, how logins are
//! stored, and strong passwords for new accounts.
//!
//! Design constraints:
//! - Saved passwords are sealed under a vault keyring; nothing about them, not even
//!   which sites have one, is readable on disk without unlocking it (`record`, `store`).
//! - A password is filled only into a frame of exactly the origin it was saved on, that
//!   is also the tab's top-level origin, and only after the user picks it in the
//!   browser's own dropdown; never when a page loads (`origin`, `capture`). Filling on
//!   load is what lets an injected script or a hidden form harvest saved passwords.
//! - Everything a renderer reports is judged in the browser process against the URLs
//!   the browser committed (`capture`).
//! - The renderer side (`inject`) runs in the page's own JavaScript world, since CEF
//!   offers no isolated world; it takes every function it uses when the page's script
//!   context is created, before any page script runs, and keeps them where the page
//!   cannot reach.

pub mod capture;
pub mod generate;
pub mod hints;
pub mod inject;
pub mod options;
pub mod origin;
pub mod queue;
pub mod record;
pub mod review;
pub mod store;
pub mod tags;
