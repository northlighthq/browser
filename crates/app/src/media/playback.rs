//! What the page does while a video with SponsorBlock segments plays: skip, mute, offer
//! a button, offer the highlight, and take each back (`docs/adr/0055-sponsorblock.md`).
//!
//! The renderer keeps one [`Playback`] per tab main frame, fed with the segments the
//! browser planned for the video the frame shows. The page script reports every time
//! update of the media element (and checks again at the moment the next segment
//! starts, when [`Reaction::wake`] asks it to), and the user's gestures in the player;
//! this module answers with what to do. Keeping the decisions here, pure and tested,
//! leaves the page script only drawing and seeking, and means a page that feeds the
//! script false times can at most make its own video seek or mute within the segments
//! the browser sent for the video it shows.
//!
//! Rules, in the order they apply on a time update:
//! - Nothing happens while the time or the duration is not a usable number (live
//!   streams have an infinite duration), while YouTube plays an ad, or for segments
//!   marked on a video of another duration (ads and thumbnail previews play in media
//!   elements of their own durations).
//! - An automatic skip happens when playback crosses a segment's start, or when a video
//!   starts within [`START_WINDOW`] after it. A seek into a segment is the user's
//!   choice: it is offered with a button instead. An undone segment is never skipped
//!   again by itself. Overlapping automatic segments are skipped together.
//! - The highlight is jumped to, or offered, once when a video starts before it.
//! - Automatic mute segments mute the element while playback is inside them, however it
//!   got there, and unmute it after, unless it was muted before or the user unmuted it.
//! - A button is offered while playback is inside a segment set to "button", or inside
//!   an automatic one that was not skipped (sought into, or undone).

use super::sponsorblock::{Action, MAX_SEGMENTS, Mode, Planned};
use serde::Serialize;

/// A segment applies only while the media element's duration is within this many
/// seconds of the duration it was marked on.
pub const DURATION_TOLERANCE: f64 = 2.0;
/// Skip segments with less than this left to play are neither skipped nor offered.
pub const MIN_SKIP: f64 = 0.5;
/// A video that starts (or whose segments arrive) within this many seconds after a
/// segment's start counts as entering it: the lookup can take a moment after playback
/// began.
pub const START_WINDOW: f64 = 3.0;
/// Largest step between two time updates that still counts as playback crossing a
/// segment's start; the page reports seeks, so this only guards against gaps.
pub const MAX_STEP: f64 = 5.0;
/// The page is asked to check again at the next boundary when it comes within this many
/// seconds of media time (time updates come about four times a second at normal speed).
pub const WAKE_WITHIN: f64 = 1.0;
/// The highlight is offered only to a video that starts at least this long before it.
pub const HIGHLIGHT_LEAD: f64 = 1.0;

/// How playback reached the current time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Moved {
    /// By playing since the last update.
    No,
    /// By a seek the user (or the page) made.
    Seek,
    /// A new video or medium started in the element.
    Start,
}

/// The media element at one time update.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Moment {
    pub t: f64,
    pub duration: f64,
    /// Whether the element is muted now.
    pub muted: bool,
    pub moved: Moved,
    /// YouTube shows an ad in the player.
    pub ad: bool,
}

/// A notice for the player: which kind, for which segment (an index into the list).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", content = "index", rename_all = "lowercase")]
pub enum Notice {
    /// "Skipped: Sponsor", with Undo.
    Skipped(usize),
    /// "Muted: Sponsor", with Unmute.
    Muted(usize),
    /// "Sponsor", with Skip (or Mute), while the segment plays.
    Offer(usize),
    /// "Jump to highlight".
    Highlight(usize),
}

/// What the page does after a time update or a gesture.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize)]
pub struct Reaction {
    /// Seek the element to this time.
    pub seek: Option<f64>,
    /// Set the element's `muted` to this.
    pub mute: Option<bool>,
    /// Show this notice in place of the current one.
    pub notice: Option<Notice>,
    /// Take away the notice about this segment, if it still shows.
    pub withdraw: Option<usize>,
    /// Media seconds until the next boundary, when it is near: check again then.
    pub wake: Option<f64>,
    /// Whether the element plays the video the segments were marked on (the page
    /// draws them on that element's player).
    pub ours: bool,
    /// A segment was skipped, for the browser's count.
    #[serde(skip)]
    pub skipped: Option<usize>,
    /// A skipped segment was played after all, for the browser's count.
    #[serde(skip)]
    pub unskipped: Option<usize>,
}

/// The playback state of one video's segments in one document.
#[derive(Debug, Clone, PartialEq)]
pub struct Playback {
    items: Vec<Planned>,
    /// Never acted on automatically again (an undone skip, a mute the user undid).
    undone: Vec<bool>,
    /// Never offered again (the user closed the offer or used it).
    dismissed: Vec<bool>,
    /// Skipped and not undone, so that Undo applies and the count stays right.
    skipped: Vec<bool>,
    /// The time of the last update, kept while playback continues.
    previous: Option<f64>,
    /// Whether an update came since the segments arrived; the first counts as a start.
    started: bool,
    /// The mute segment that muted the element, and whether to unmute it after.
    muting: Option<(usize, bool)>,
    /// The segment whose button is offered.
    offer: Option<usize>,
    highlight_done: bool,
}

impl Playback {
    /// The state for a new list of segments (at most [`MAX_SEGMENTS`] are used).
    pub fn new(mut items: Vec<Planned>) -> Self {
        items.truncate(MAX_SEGMENTS);
        let n = items.len();
        Self {
            items,
            undone: vec![false; n],
            dismissed: vec![false; n],
            skipped: vec![false; n],
            previous: None,
            started: false,
            muting: None,
            offer: None,
            highlight_done: false,
        }
    }

    pub fn items(&self) -> &[Planned] {
        &self.items
    }

    /// Whether a media element of `duration` plays the video the segments were marked
    /// on, so that the page draws them on its player.
    pub fn ours(&self, duration: f64) -> bool {
        duration.is_finite()
            && duration > 0.0
            && (0..self.items.len()).any(|i| self.fits(i, duration))
    }

    fn fits(&self, i: usize, duration: f64) -> bool {
        let d = self.items[i].segment.span.video_duration;
        d == 0.0 || (d - duration).abs() <= DURATION_TOLERANCE
    }

    /// Whether `t` is inside segment `i` with enough of it left to act on.
    fn inside(&self, i: usize, t: f64) -> bool {
        let item = &self.items[i];
        let span = item.segment.span;
        let room = match item.segment.action {
            Action::Skip => MIN_SKIP,
            _ => 0.0,
        };
        span.start <= t && t < span.end && span.end - t >= room
    }

    /// The end of the run of skip segments starting with `first`: every segment
    /// `include` accepts that starts before the run's end extends it; never past
    /// `duration`.
    fn run_end(&self, first: usize, duration: f64, include: impl Fn(usize) -> bool) -> f64 {
        let mut target = self.items[first].segment.span.end;
        for _ in 0..self.items.len() {
            let further = (0..self.items.len())
                .filter(|&i| {
                    let s = self.items[i].segment;
                    s.action == Action::Skip
                        && include(i)
                        && s.span.start <= target
                        && target < s.span.end
                })
                .map(|i| self.items[i].segment.span.end)
                .fold(target, f64::max);
            if further <= target {
                break;
            }
            target = further;
        }
        target.min(duration)
    }

    fn automatic(&self, i: usize, action: Action, duration: f64) -> bool {
        let item = &self.items[i];
        item.mode == Mode::Auto
            && item.segment.action == action
            && !self.undone[i]
            && self.fits(i, duration)
    }

    /// What to do at a time update.
    pub fn tick(&mut self, m: Moment) -> Reaction {
        let mut r = Reaction::default();
        let usable = m.t.is_finite() && m.t >= 0.0 && m.duration.is_finite() && m.duration > 0.0;
        if !usable || m.ad {
            self.release_mute(&mut r);
            if let Some(old) = self.offer.take() {
                r.withdraw = Some(old);
            }
            self.previous = None;
            return r;
        }
        let (t, duration) = (m.t, m.duration);
        let moved = if self.started { m.moved } else { Moved::Start };
        self.started = true;
        let previous = match moved {
            Moved::No => self.previous.filter(|p| p.is_finite()),
            _ => None,
        };
        let n = self.items.len();
        r.ours = self.ours(duration);

        // Automatic skips.
        let entered = (0..n).find(|&i| {
            let start = self.items[i].segment.span.start;
            let crossed = previous.is_some_and(|p| p < start && t - p <= MAX_STEP);
            let begun = moved == Moved::Start && t - start <= START_WINDOW;
            self.automatic(i, Action::Skip, duration) && self.inside(i, t) && (crossed || begun)
        });
        if let Some(i) = entered {
            let target = self.run_end(i, duration, |j| self.automatic(j, Action::Skip, duration));
            self.skipped[i] = true;
            self.offer = None;
            self.previous = Some(target);
            r.seek = Some(target);
            r.notice = Some(Notice::Skipped(i));
            r.skipped = Some(i);
            r.wake = self.wake(target, duration);
            return r;
        }

        // The highlight, once, when a video starts before it.
        if moved == Moved::Start && !self.highlight_done {
            let poi = (0..n).find(|&i| {
                let item = &self.items[i];
                item.segment.action == Action::Poi
                    && item.mode != Mode::Bar
                    && self.fits(i, duration)
                    && t < item.segment.span.start - HIGHLIGHT_LEAD
            });
            if let Some(i) = poi {
                self.highlight_done = true;
                if self.items[i].mode == Mode::Auto {
                    let to = self.items[i].segment.span.start.min(duration);
                    self.previous = Some(to);
                    r.seek = Some(to);
                    r.wake = self.wake(to, duration);
                    return r;
                }
                r.notice = Some(Notice::Highlight(i));
            }
        }

        // Automatic mutes.
        let mute = (0..n).find(|&i| self.automatic(i, Action::Mute, duration) && self.inside(i, t));
        match (self.muting, mute) {
            (None, Some(i)) => {
                if !m.muted {
                    r.mute = Some(true);
                }
                self.muting = Some((i, !m.muted));
                r.notice.get_or_insert(Notice::Muted(i));
            }
            (Some((j, restore)), Some(i)) if i != j => self.muting = Some((i, restore)),
            (Some(_), None) => self.release_mute(&mut r),
            _ => {}
        }

        // Buttons.
        let offer = (0..n).find(|&i| self.offerable(i, t, duration));
        if offer != self.offer {
            if let Some(old) = self.offer {
                r.withdraw = Some(old);
            }
            if let Some(i) = offer
                && r.notice.is_none()
            {
                r.notice = Some(Notice::Offer(i));
            }
            self.offer = offer;
        }

        self.previous = Some(t);
        r.wake = self.wake(t, duration);
        r
    }

    fn offerable(&self, i: usize, t: f64, duration: f64) -> bool {
        let item = &self.items[i];
        let action = item.segment.action;
        let candidate = match (action, item.mode) {
            (Action::Skip, Mode::Auto | Mode::Manual) => true,
            (Action::Mute, Mode::Manual) => self.muting.map(|(j, _)| j) != Some(i),
            _ => false,
        };
        candidate && !self.dismissed[i] && self.fits(i, duration) && self.inside(i, t)
    }

    /// Unmutes the element if a mute segment muted it.
    fn release_mute(&mut self, r: &mut Reaction) {
        if let Some((i, restore)) = self.muting.take() {
            if restore {
                r.mute = Some(false);
            }
            r.withdraw = Some(i);
        }
    }

    /// Media seconds to the nearest start or end of a segment that matters, if it is
    /// within [`WAKE_WITHIN`].
    fn wake(&self, t: f64, duration: f64) -> Option<f64> {
        (0..self.items.len())
            .filter(|&i| self.fits(i, duration))
            .filter(|&i| {
                let item = &self.items[i];
                matches!(item.segment.action, Action::Skip | Action::Mute) && item.mode != Mode::Bar
            })
            .flat_map(|i| {
                let span = self.items[i].segment.span;
                [span.start, span.end]
            })
            .map(|b| b - t)
            .filter(|d| *d > 0.0 && *d <= WAKE_WITHIN)
            .min_by(f64::total_cmp)
    }

    /// The user pressed the button (or the key) of the offer or highlight of segment
    /// `i`: skips the segment (with any automatic or offered ones it runs into), mutes
    /// it, or jumps to the highlight. Does nothing for a segment the page cannot act on
    /// now.
    pub fn act(&mut self, i: usize, m: Moment) -> Reaction {
        let mut r = Reaction::default();
        let usable = m.t.is_finite() && m.duration.is_finite() && m.duration > 0.0;
        if i >= self.items.len() || !usable || !self.fits(i, m.duration) {
            return r;
        }
        let item = self.items[i];
        match item.segment.action {
            Action::Skip if self.inside(i, m.t) && item.mode != Mode::Bar => {
                let target = self.run_end(i, m.duration, |j| {
                    let mode = self.items[j].mode;
                    j == i || (!self.undone[j] && mode != Mode::Bar && self.fits(j, m.duration))
                });
                self.skipped[i] = true;
                self.dismissed[i] = true;
                self.offer = None;
                self.previous = Some(target);
                r.seek = Some(target);
                r.notice = Some(Notice::Skipped(i));
                r.skipped = Some(i);
                r.wake = self.wake(target, m.duration);
            }
            Action::Mute if self.inside(i, m.t) && item.mode == Mode::Manual => {
                self.dismissed[i] = true;
                self.offer = None;
                if self.muting.is_none() {
                    if !m.muted {
                        r.mute = Some(true);
                    }
                    self.muting = Some((i, !m.muted));
                }
                r.notice = Some(Notice::Muted(i));
            }
            Action::Poi if item.mode != Mode::Bar => {
                let to = item.segment.span.start.min(m.duration);
                self.highlight_done = true;
                self.previous = Some(to);
                r.seek = Some(to);
                r.withdraw = Some(i);
            }
            _ => {}
        }
        r
    }

    /// The user undid what the notice of segment `i` says: a skip plays the segment from
    /// its start (and offers to skip it after all); a mute unmutes. Neither happens by
    /// itself again for this video.
    pub fn undo(&mut self, i: usize, m: Moment) -> Reaction {
        let mut r = Reaction::default();
        if i >= self.items.len() {
            return r;
        }
        match self.items[i].segment.action {
            Action::Skip if self.skipped[i] => {
                let start = self.items[i].segment.span.start;
                self.skipped[i] = false;
                self.undone[i] = true;
                self.dismissed[i] = false;
                self.previous = Some(start);
                self.offer = Some(i);
                r.seek = Some(start);
                r.notice = Some(Notice::Offer(i));
                r.unskipped = Some(i);
                if m.duration.is_finite() && m.duration > 0.0 {
                    r.wake = self.wake(start, m.duration);
                }
            }
            Action::Mute if self.muting.map(|(j, _)| j) == Some(i) => {
                self.undone[i] = true;
                self.release_mute(&mut r);
            }
            _ => {}
        }
        r
    }

    /// The user closed the notice of segment `i`: it is not offered again.
    pub fn dismiss(&mut self, i: usize) {
        if let Some(d) = self.dismissed.get_mut(i) {
            *d = true;
        }
        if self.offer == Some(i) {
            self.offer = None;
        }
    }

    /// The user unmuted the element while a mute segment had muted it: that segment is
    /// not muted again, and the element is left as the user set it.
    pub fn unmuted_by_user(&mut self) -> Reaction {
        let mut r = Reaction::default();
        if let Some((i, _)) = self.muting.take() {
            self.undone[i] = true;
            r.withdraw = Some(i);
        }
        r
    }

    /// The segments go away (another video, the feature turned off): what the page
    /// must undo, which is unmuting an element a segment muted.
    pub fn finish(&mut self) -> Reaction {
        let mut r = Reaction::default();
        self.release_mute(&mut r);
        r
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::media::sponsorblock::{Category, Segment, Span};

    fn item(action: Action, mode: Mode, start: f64, end: f64) -> Planned {
        Planned {
            segment: Segment {
                category: Category::Sponsor,
                action,
                span: Span {
                    start,
                    end,
                    video_duration: 100.0,
                },
            },
            mode,
        }
    }

    fn skip(start: f64, end: f64) -> Planned {
        item(Action::Skip, Mode::Auto, start, end)
    }

    fn at(t: f64, moved: Moved) -> Moment {
        Moment {
            t,
            duration: 100.0,
            muted: false,
            moved,
            ad: false,
        }
    }

    /// A playback that has seen its first update (at 0 s), so later ones are not starts.
    fn playing(items: Vec<Planned>) -> Playback {
        let mut p = Playback::new(items);
        p.tick(at(0.0, Moved::Start));
        p
    }

    #[test]
    fn playback_crossing_a_start_skips_to_the_end() {
        let mut p = playing(vec![skip(10.0, 20.0)]);
        assert_eq!(p.tick(at(9.75, Moved::No)).seek, None);
        let r = p.tick(at(10.0, Moved::No));
        assert_eq!(r.seek, Some(20.0));
        assert_eq!(r.notice, Some(Notice::Skipped(0)));
        assert_eq!(r.skipped, Some(0));
        // Crossed between two updates, later in the segment.
        let mut p = playing(vec![skip(10.0, 20.0)]);
        p.tick(at(9.9, Moved::No));
        assert_eq!(p.tick(at(13.0, Moved::No)).seek, Some(20.0));
        // At the end (exclusive) or with less than MIN_SKIP left: nothing.
        let mut p = playing(vec![skip(10.0, 12.0)]);
        p.tick(at(9.9, Moved::No));
        assert_eq!(p.tick(at(12.0 - MIN_SKIP + 0.01, Moved::No)).seek, None);
        let mut p = playing(vec![skip(10.0, 12.0)]);
        p.tick(at(9.9, Moved::No));
        assert_eq!(p.tick(at(12.0 - MIN_SKIP, Moved::No)).seek, Some(12.0));
    }

    #[test]
    fn the_page_is_woken_at_the_next_start_so_skips_are_not_late() {
        let mut p = playing(vec![skip(10.0, 20.0)]);
        assert_eq!(p.tick(at(5.0, Moved::No)).wake, None);
        let wake = p.tick(at(9.25, Moved::No)).wake.unwrap();
        assert!((wake - 0.75).abs() < 1e-9, "{wake}");
        // After the skip, nothing is near.
        assert_eq!(p.tick(at(10.01, Moved::No)).wake, None);
        // Bar-only segments wake nothing.
        let mut p = playing(vec![item(Action::Skip, Mode::Bar, 10.0, 20.0)]);
        assert_eq!(p.tick(at(9.5, Moved::No)).wake, None);
    }

    #[test]
    fn a_seek_into_a_segment_is_offered_not_skipped() {
        let mut p = playing(vec![skip(10.0, 20.0)]);
        let r = p.tick(at(15.0, Moved::Seek));
        assert_eq!(r.seek, None);
        assert_eq!(r.notice, Some(Notice::Offer(0)));
        // Playing on inside it does not skip it either.
        assert_eq!(p.tick(at(15.25, Moved::No)).seek, None);
        // A seek that lands exactly on the start is a seek too.
        let mut p = playing(vec![skip(10.0, 20.0)]);
        assert_eq!(p.tick(at(10.0, Moved::Seek)).seek, None);
        // A seek to before the start, then playback crossing it: skipped.
        let mut p = playing(vec![skip(10.0, 20.0)]);
        p.tick(at(9.0, Moved::Seek));
        assert_eq!(p.tick(at(10.1, Moved::No)).seek, Some(20.0));
        // A jump larger than MAX_STEP is no playback crossing.
        let mut p = playing(vec![skip(10.0, 20.0)]);
        p.tick(at(2.0, Moved::No));
        assert_eq!(p.tick(at(15.0, Moved::No)).seek, None);
    }

    #[test]
    fn a_video_starting_in_a_segment_skips_it_even_when_the_answer_came_late() {
        let mut p = Playback::new(vec![skip(0.0, 8.0)]);
        assert_eq!(p.tick(at(0.25, Moved::Seek)).seek, Some(8.0));
        // The segments arrived 2.5 s into the video: still within the start window.
        let mut p = Playback::new(vec![skip(0.0, 8.0)]);
        assert_eq!(p.tick(at(2.5, Moved::No)).seek, Some(8.0));
        // Not beyond it: a video resumed in the middle of a segment plays.
        let mut p = Playback::new(vec![skip(0.0, 30.0)]);
        assert_eq!(p.tick(at(START_WINDOW + 0.1, Moved::No)).seek, None);
        // A new medium in the element starts again.
        let mut p = playing(vec![skip(0.0, 8.0)]);
        assert_eq!(p.tick(at(0.1, Moved::Start)).seek, Some(8.0));
    }

    #[test]
    fn undo_plays_the_segment_offers_it_and_never_skips_it_by_itself_again() {
        let mut p = playing(vec![skip(10.0, 20.0)]);
        p.tick(at(9.9, Moved::No));
        p.tick(at(10.1, Moved::No));
        let r = p.undo(0, at(20.0, Moved::No));
        assert_eq!(r.seek, Some(10.0));
        assert_eq!(r.unskipped, Some(0));
        assert_eq!(r.notice, Some(Notice::Offer(0)));
        // Playing from the start: no skip, the offer stays.
        let r = p.tick(at(10.0, Moved::Seek));
        assert_eq!((r.seek, r.notice), (None, None));
        assert_eq!(p.tick(at(10.25, Moved::No)).seek, None);
        // Seeking back before it and crossing again: still not skipped.
        p.tick(at(9.0, Moved::Seek));
        assert_eq!(p.tick(at(10.2, Moved::No)).seek, None);
        // A second undo of the same skip does nothing (the count stays right).
        assert_eq!(p.undo(0, at(10.5, Moved::No)), Reaction::default());
        // The offered button skips it after all.
        let r = p.act(0, at(12.0, Moved::No));
        assert_eq!(r.seek, Some(20.0));
        assert_eq!(r.skipped, Some(0));
    }

    #[test]
    fn manual_segments_are_offered_while_they_play_and_skipped_on_request() {
        let mut p = playing(vec![item(Action::Skip, Mode::Manual, 10.0, 20.0)]);
        p.tick(at(9.9, Moved::No));
        let r = p.tick(at(10.1, Moved::No));
        assert_eq!(r.seek, None);
        assert_eq!(r.notice, Some(Notice::Offer(0)));
        // The offer is not repeated on every update.
        assert_eq!(p.tick(at(10.35, Moved::No)).notice, None);
        // It goes when the segment ends.
        let mut q = p.clone();
        assert_eq!(q.tick(at(20.0, Moved::No)).withdraw, Some(0));
        // The button skips to its end.
        let r = p.act(0, at(11.0, Moved::No));
        assert_eq!(r.seek, Some(20.0));
        assert_eq!(r.notice, Some(Notice::Skipped(0)));
        // A request outside the segment (a late key press) does nothing.
        let mut p = playing(vec![item(Action::Skip, Mode::Manual, 10.0, 20.0)]);
        assert_eq!(p.act(0, at(25.0, Moved::No)), Reaction::default());
        assert_eq!(p.act(7, at(11.0, Moved::No)), Reaction::default());
    }

    #[test]
    fn a_closed_offer_does_not_come_back() {
        let mut p = playing(vec![item(Action::Skip, Mode::Manual, 10.0, 20.0)]);
        p.tick(at(10.1, Moved::Seek));
        p.dismiss(0);
        assert_eq!(p.tick(at(12.0, Moved::Seek)).notice, None);
    }

    #[test]
    fn bar_only_segments_are_never_acted_on() {
        let mut p = playing(vec![item(Action::Skip, Mode::Bar, 10.0, 20.0)]);
        p.tick(at(9.9, Moved::No));
        assert_eq!(
            p.tick(at(10.1, Moved::No)),
            Reaction {
                ours: true,
                ..Reaction::default()
            }
        );
        assert_eq!(p.act(0, at(11.0, Moved::No)), Reaction::default());
    }

    #[test]
    fn mute_segments_mute_and_restore() {
        let mut p = playing(vec![item(Action::Mute, Mode::Auto, 10.0, 20.0)]);
        p.tick(at(9.9, Moved::No));
        let r = p.tick(at(10.1, Moved::No));
        assert_eq!(r.mute, Some(true));
        assert_eq!(r.seek, None);
        assert_eq!(r.notice, Some(Notice::Muted(0)));
        // Muted already: nothing more to say.
        let mut muted = at(15.0, Moved::No);
        muted.muted = true;
        assert_eq!(p.tick(muted).mute, None);
        let r = p.tick(at(20.0, Moved::No));
        assert_eq!(r.mute, Some(false));
        assert_eq!(r.withdraw, Some(0));
        // A seek into the middle mutes too, and a seek out of it restores.
        let mut p = playing(vec![item(Action::Mute, Mode::Auto, 10.0, 20.0)]);
        assert_eq!(p.tick(at(15.0, Moved::Seek)).mute, Some(true));
        assert_eq!(p.tick(at(50.0, Moved::Seek)).mute, Some(false));
    }

    #[test]
    fn an_element_muted_before_stays_muted_and_a_user_unmute_wins() {
        let mut p = playing(vec![item(Action::Mute, Mode::Auto, 10.0, 20.0)]);
        let mut m = at(10.1, Moved::Seek);
        m.muted = true;
        assert_eq!(p.tick(m).mute, None);
        m.t = 21.0;
        m.moved = Moved::No;
        assert_eq!(p.tick(m).mute, None, "the user's own mute stays");
        let mut p = playing(vec![item(Action::Mute, Mode::Auto, 10.0, 20.0)]);
        p.tick(at(10.1, Moved::Seek));
        assert_eq!(p.unmuted_by_user().withdraw, Some(0));
        let r = p.tick(at(12.0, Moved::No));
        assert_eq!(r.mute, None);
        assert_eq!(p.tick(at(21.0, Moved::No)).mute, None);
        // Not muted again when playback comes back into it.
        assert_eq!(p.tick(at(11.0, Moved::Seek)).mute, None);
    }

    #[test]
    fn undo_of_a_mute_unmutes_and_finish_restores() {
        let mut p = playing(vec![item(Action::Mute, Mode::Auto, 10.0, 20.0)]);
        p.tick(at(10.1, Moved::Seek));
        let r = p.undo(0, at(11.0, Moved::No));
        assert_eq!(r.mute, Some(false));
        assert_eq!(p.tick(at(12.0, Moved::No)).mute, None);
        let mut p = playing(vec![item(Action::Mute, Mode::Auto, 10.0, 20.0)]);
        p.tick(at(10.1, Moved::Seek));
        assert_eq!(p.finish().mute, Some(false));
    }

    #[test]
    fn manual_mute_segments_offer_a_mute_button() {
        let mut p = playing(vec![item(Action::Mute, Mode::Manual, 10.0, 20.0)]);
        let r = p.tick(at(10.1, Moved::Seek));
        assert_eq!(r.mute, None);
        assert_eq!(r.notice, Some(Notice::Offer(0)));
        let r = p.act(0, at(11.0, Moved::No));
        assert_eq!(r.mute, Some(true));
        assert_eq!(r.seek, None);
        assert_eq!(r.notice, Some(Notice::Muted(0)));
        assert_eq!(p.tick(at(20.5, Moved::No)).mute, Some(false));
    }

    #[test]
    fn the_highlight_is_offered_or_jumped_to_once_at_the_start() {
        let poi = |mode| item(Action::Poi, mode, 42.0, 42.0);
        let mut p = Playback::new(vec![poi(Mode::Manual)]);
        assert_eq!(
            p.tick(at(0.2, Moved::Start)).notice,
            Some(Notice::Highlight(0))
        );
        assert_eq!(p.tick(at(0.1, Moved::Start)).notice, None, "only once");
        let r = p.act(0, at(3.0, Moved::No));
        assert_eq!((r.seek, r.withdraw), (Some(42.0), Some(0)));
        let mut p = Playback::new(vec![poi(Mode::Auto)]);
        assert_eq!(p.tick(at(0.2, Moved::Start)).seek, Some(42.0));
        // Started after the highlight, or on the bar only: nothing.
        let mut p = Playback::new(vec![poi(Mode::Manual)]);
        assert_eq!(p.tick(at(41.5, Moved::Start)).notice, None);
        let mut p = Playback::new(vec![poi(Mode::Bar)]);
        assert_eq!(p.tick(at(0.2, Moved::Start)).notice, None);
    }

    #[test]
    fn overlapping_segments_skip_to_the_furthest_end() {
        let mut p = playing(vec![
            skip(10.0, 20.0),
            skip(18.0, 30.0),
            skip(30.0, 35.0),
            skip(50.0, 60.0),
        ]);
        p.tick(at(9.9, Moved::No));
        assert_eq!(p.tick(at(10.1, Moved::No)).seek, Some(35.0));
        // A manual segment does not extend an automatic skip, but a manual skip runs on
        // into automatic ones.
        let manual = item(Action::Skip, Mode::Manual, 18.0, 30.0);
        let mut p = playing(vec![skip(10.0, 20.0), manual, skip(30.0, 35.0)]);
        p.tick(at(9.9, Moved::No));
        assert_eq!(p.tick(at(10.1, Moved::No)).seek, Some(20.0));
        assert_eq!(p.act(1, at(21.0, Moved::No)).seek, Some(35.0));
        // Never past the end of the media.
        let mut p = playing(vec![skip(90.0, 120.0)]);
        p.tick(at(89.9, Moved::No));
        assert_eq!(p.tick(at(90.1, Moved::No)).seek, Some(100.0));
    }

    #[test]
    fn ads_other_durations_and_nonsense_times_act_on_nothing() {
        let mut p = playing(vec![skip(10.0, 20.0)]);
        p.tick(at(9.9, Moved::No));
        let mut ad = at(10.1, Moved::No);
        ad.ad = true;
        assert_eq!(p.tick(ad), Reaction::default());
        // An ad of 15 s in the same element: not the marked video.
        let mut p = playing(vec![skip(10.0, 20.0)]);
        p.tick(at(9.9, Moved::No));
        let mut other = at(10.1, Moved::No);
        other.duration = 15.0;
        assert_eq!(p.tick(other).seek, None);
        assert!(!p.tick(other).ours);
        // Within the tolerance: the marked video.
        let mut p = playing(vec![skip(10.0, 20.0)]);
        p.tick(at(9.9, Moved::No));
        let mut close = at(10.1, Moved::No);
        close.duration = 100.0 + DURATION_TOLERANCE;
        assert_eq!(p.tick(close).seek, Some(20.0));
        for (t, duration) in [
            (f64::NAN, 100.0),
            (10.1, f64::NAN),
            (10.1, f64::INFINITY),
            (f64::INFINITY, 100.0),
            (10.1, 0.0),
            (-1.0, 100.0),
        ] {
            let mut p = playing(vec![skip(10.0, 20.0)]);
            p.tick(at(9.9, Moved::No));
            let m = Moment {
                t,
                duration,
                muted: false,
                moved: Moved::No,
                ad: false,
            };
            assert_eq!(p.tick(m).seek, None, "{t} {duration}");
        }
    }

    #[test]
    fn an_ad_during_a_mute_segment_restores_the_sound() {
        let mut p = playing(vec![item(Action::Mute, Mode::Auto, 10.0, 20.0)]);
        p.tick(at(10.1, Moved::Seek));
        let mut ad = at(10.2, Moved::No);
        ad.ad = true;
        assert_eq!(p.tick(ad).mute, Some(false));
    }

    #[test]
    fn an_unknown_marked_duration_does_not_hold_the_skip_back() {
        let mut unknown = skip(10.0, 20.0);
        unknown.segment.span.video_duration = 0.0;
        let mut p = playing(vec![unknown]);
        p.tick(at(9.9, Moved::No));
        let mut m = at(10.1, Moved::No);
        m.duration = 15.0;
        assert_eq!(p.tick(m).seek, Some(15.0));
    }

    #[test]
    fn reactions_reach_the_page_as_small_json() {
        let r = Reaction {
            seek: Some(20.0),
            notice: Some(Notice::Skipped(2)),
            skipped: Some(2),
            ours: true,
            ..Reaction::default()
        };
        assert_eq!(
            serde_json::to_string(&r).unwrap(),
            r#"{"seek":20.0,"mute":null,"notice":{"kind":"skipped","index":2},"withdraw":null,"wake":null,"ours":true}"#
        );
    }
}
