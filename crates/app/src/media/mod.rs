//! Media in pages: skipping the segments of YouTube videos that the SponsorBlock
//! community marked (`docs/adr/0053-sponsorblock.md`).

pub(crate) mod lookup;
pub(crate) mod skipper;
pub(crate) mod sponsorblock;
