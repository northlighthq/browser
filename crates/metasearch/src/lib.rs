//! The browser's own metasearch (ADR 0070): what a search asks each source, how each
//! source's answer becomes results, and how the answers merge into one list.
//!
//! Every answer is hostile input from the network. This crate turns it into plain
//! values without any `unsafe` code of its own (`forbid(unsafe_code)`), with size,
//! count and depth limits, and keeps only what the results page needs: cleaned
//! http(s) addresses, plain text and the names of the sources. It does no I/O and
//! knows nothing of CEF: the browser fetches and calls in here. Results pages are read
//! on a worker thread; the sources card's answers ([`card`]), bounded to 256 KB like
//! the search suggestions', are read on CEF's UI thread as those are.
//!
//! The design rests on the search being the user's own act: one request per enabled
//! source for each search the user makes, the next page only when the user asks, no
//! prefetching and no suggestions (see [`source::request`]).

#![forbid(unsafe_code)]
// Everything in this crate reads hostile input, and a panic ends the whole process (the release
// profile aborts on panic): indexing and slicing that can panic are refused here.
#![deny(clippy::indexing_slicing, clippy::string_slice)]

pub mod card;
pub mod html;
pub mod link;
pub mod merge;
pub mod source;
pub mod text;

mod adapters;
