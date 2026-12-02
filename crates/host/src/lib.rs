//! The plugin host: the process that runs plugin logic, away from the browser
//! (`docs/adr/0018-wasm-plugin-host.md`, `docs/plugins/process-model.md`).
//!
//! The browser starts it with one socket and nothing else. Before it reads a byte from
//! that socket it builds its own sandbox ([`sandbox`]), because Chromium's sandbox does
//! not cover processes Chromium did not launch. It then speaks the plugin protocol
//! (`ipc`) on the socket and nothing else: it has no files, no network and no CEF, and
//! every frame it cannot decode ends it with a non-zero status, since only a broken or
//! compromised browser sends one.
//!
//! The crate is a library so that the sandbox and the protocol loop can be shared with
//! other host executables (a JavaScript engine needs a process of its own per plugin,
//! with the same sandbox and framing) and tested without the binary. The binaries are
//! `plugin-host` (`src/main.rs`, WebAssembly through [`wasm`]) and `plugin-host-js`
//! (`src/main_js.rs`, JavaScript through [`js`]).

pub mod abi;
pub mod args;
#[cfg(target_os = "linux")]
pub mod js;
#[cfg(target_os = "linux")]
pub mod sandbox;
pub mod scheduler;
#[cfg(target_os = "linux")]
mod server;
#[cfg(target_os = "linux")]
pub mod wasm;

#[cfg(target_os = "linux")]
pub use server::{Engine, run};
