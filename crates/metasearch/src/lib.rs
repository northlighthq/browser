//! The browser's own metasearch (ADR 0068): what a search asks each source, how each
//! source's answer becomes results, and how the answers merge into one list.
//!
//! Every answer is hostile input from the network. This crate turns it into plain
//! values without any `unsafe` code of its own (`forbid(unsafe_code)`), with size,
//! count and depth limits, and keeps only what the results page needs: cleaned
//! http(s) addresses, plain text and the names of the sources. It does no I/O and
//! knows nothing of CEF: the browser fetches, and calls in here on a worker thread,
//! never on CEF's UI or IO thread.
//!
//! The design rests on the search being the user's own act: one request per enabled
//! source for each search the user makes, the next page only when the user asks, no
//! prefetching and no suggestions (see [`source::request`]).

#![forbid(unsafe_code)]

pub mod html;
pub mod link;
pub mod merge;
pub mod source;
pub mod text;

mod adapters;
