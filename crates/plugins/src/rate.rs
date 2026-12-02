//! Rate limits on what plugins ask for, with the clock passed in.
//!
//! Two shapes cover the documents' limits: a token bucket for "n per second with a
//! burst" (every request, `docs/plugins/ipc.md` section 6; storage; log lines) and a
//! sliding window for "n per minute" (`docs/plugins/host-api.md` section 3: notices,
//! tab and workspace writes, fetches). Both are pure, so every limit is a unit test
//! with an injected clock.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// `rate` tokens per second, at most `burst` saved up; starts full.
#[derive(Debug, Clone)]
pub struct Bucket {
    rate: u32,
    burst: u32,
    /// Tokens in thousandths, so that sub-token refills between close calls add up.
    milli: u64,
    at: Option<Instant>,
}

impl Bucket {
    pub fn new(rate: u32, burst: u32) -> Self {
        Self {
            rate,
            burst,
            milli: u64::from(burst) * 1000,
            at: None,
        }
    }

    /// Takes one token at `now`; false when there is none.
    pub fn take(&mut self, now: Instant) -> bool {
        if let Some(at) = self.at {
            let elapsed = now.saturating_duration_since(at);
            let refill = elapsed
                .as_millis()
                .saturating_mul(u128::from(self.rate))
                .min(u128::from(u64::MAX));
            let full = u64::from(self.burst) * 1000;
            self.milli = self
                .milli
                .saturating_add(u64::try_from(refill).unwrap_or(u64::MAX))
                .min(full);
        }
        self.at = Some(now);
        if self.milli >= 1000 {
            self.milli -= 1000;
            true
        } else {
            false
        }
    }
}

/// At most `limit` uses within any `window`.
#[derive(Debug, Clone)]
pub struct Window {
    limit: usize,
    window: Duration,
    uses: VecDeque<Instant>,
}

impl Window {
    pub fn new(limit: usize, window: Duration) -> Self {
        Self {
            limit,
            window,
            uses: VecDeque::new(),
        }
    }

    /// Records a use at `now`; false (and nothing recorded) when the window is full.
    pub fn take(&mut self, now: Instant) -> bool {
        while self
            .uses
            .front()
            .is_some_and(|at| now.saturating_duration_since(*at) >= self.window)
        {
            self.uses.pop_front();
        }
        if self.uses.len() >= self.limit {
            return false;
        }
        self.uses.push_back(now);
        true
    }

    /// Uses within the window at `now`.
    pub fn count(&mut self, now: Instant) -> usize {
        while self
            .uses
            .front()
            .is_some_and(|at| now.saturating_duration_since(*at) >= self.window)
        {
            self.uses.pop_front();
        }
        self.uses.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bucket_allows_its_burst_then_its_rate() {
        let start = Instant::now();
        let mut bucket = Bucket::new(50, 200);
        for i in 0..200 {
            assert!(bucket.take(start), "token {i} of the burst");
        }
        assert!(!bucket.take(start));
        // 20 ms refill one token at 50 per second.
        assert!(!bucket.take(start + Duration::from_millis(19)));
        assert!(bucket.take(start + Duration::from_millis(20)));
        assert!(!bucket.take(start + Duration::from_millis(20)));
        // A long pause refills to the burst, never past it.
        let later = start + Duration::from_secs(3600);
        for _ in 0..200 {
            assert!(bucket.take(later));
        }
        assert!(!bucket.take(later));
    }

    #[test]
    fn a_bucket_adds_up_refills_shorter_than_one_token() {
        let start = Instant::now();
        let mut bucket = Bucket::new(1, 1);
        assert!(bucket.take(start));
        // 4 × 250 ms make one token, though each call alone refills a quarter.
        for i in 1..4 {
            assert!(!bucket.take(start + Duration::from_millis(250 * i)));
        }
        assert!(bucket.take(start + Duration::from_millis(1000)));
    }

    #[test]
    fn a_window_counts_uses_and_forgets_them_when_they_leave_it() {
        let start = Instant::now();
        let mut window = Window::new(10, Duration::from_secs(60));
        for i in 0..10 {
            assert!(window.take(start + Duration::from_secs(i)));
        }
        assert!(!window.take(start + Duration::from_secs(59)));
        assert_eq!(window.count(start + Duration::from_secs(59)), 10);
        // The first use leaves the window 60 s after it was made.
        assert!(window.take(start + Duration::from_secs(60)));
        assert!(!window.take(start + Duration::from_secs(60)));
        assert_eq!(window.count(start + Duration::from_secs(200)), 0);
    }

    #[test]
    fn a_refused_use_is_not_counted() {
        let start = Instant::now();
        let mut window = Window::new(1, Duration::from_secs(10));
        assert!(window.take(start));
        for s in 1..10 {
            assert!(!window.take(start + Duration::from_secs(s)));
        }
        assert!(window.take(start + Duration::from_secs(10)));
    }
}
