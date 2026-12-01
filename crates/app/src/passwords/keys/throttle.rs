//! A growing delay after wrong passwords and recovery codes, in memory.
//!
//! It slows down someone guessing at the keyboard (or a script driving the browser's
//! window). It does nothing against offline guessing: an infostealer that copied the
//! keyring file guesses on its own hardware, where no counter of ours applies, and a
//! counter kept in a file would be reset by the same adversary. Argon2id's cost is what
//! limits offline guessing; hardware methods have real counters of their own (the
//! security key's PIN retries, the TPM's dictionary-attack lockout).

use std::time::{Duration, Instant};

/// Wrong attempts allowed without any delay (typos).
pub const FREE_ATTEMPTS: u32 = 3;
/// Longest delay between attempts.
pub const MAX_DELAY: Duration = Duration::from_secs(5 * 60);

/// The delay after `failures` wrong attempts in a row: none for the first
/// [`FREE_ATTEMPTS`], then 1 s, doubling with each further failure up to [`MAX_DELAY`].
pub fn delay(failures: u32) -> Duration {
    if failures < FREE_ATTEMPTS {
        return Duration::ZERO;
    }
    let doublings = (failures - FREE_ATTEMPTS).min(16);
    Duration::from_secs(1u64 << doublings).min(MAX_DELAY)
}

/// The failure count of one keyring.
#[derive(Debug, Clone, Default)]
pub struct Throttle {
    failures: u32,
    last: Option<Instant>,
}

impl Throttle {
    /// How long to wait before the next attempt at `now`; `None`: it may go ahead.
    pub fn wait(&self, now: Instant) -> Option<Duration> {
        let last = self.last?;
        let ready = last + delay(self.failures);
        (ready > now).then(|| ready - now)
    }

    /// A wrong attempt at `now`.
    pub fn failed(&mut self, now: Instant) {
        self.failures = self.failures.saturating_add(1);
        self.last = Some(now);
    }

    /// A successful attempt: the count starts over.
    pub fn succeeded(&mut self) {
        *self = Throttle::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_delay_starts_after_the_free_attempts_and_doubles_to_a_cap() {
        let delays: Vec<u64> = (0..14).map(|n| delay(n).as_secs()).collect();
        assert_eq!(
            delays,
            [0, 0, 0, 1, 2, 4, 8, 16, 32, 64, 128, 256, 300, 300]
        );
        assert_eq!(delay(u32::MAX), MAX_DELAY);
    }

    #[test]
    fn attempts_wait_for_the_delay_and_success_resets_it() {
        let start = Instant::now();
        let mut throttle = Throttle::default();
        assert_eq!(throttle.wait(start), None);
        for _ in 0..FREE_ATTEMPTS {
            throttle.failed(start);
        }
        assert_eq!(throttle.wait(start), Some(Duration::from_secs(1)));
        assert_eq!(
            throttle.wait(start + Duration::from_millis(400)),
            Some(Duration::from_millis(600))
        );
        assert_eq!(throttle.wait(start + Duration::from_secs(1)), None);
        throttle.failed(start + Duration::from_secs(1));
        assert_eq!(
            throttle.wait(start + Duration::from_secs(1)),
            Some(Duration::from_secs(2))
        );
        throttle.succeeded();
        assert_eq!(throttle.wait(start + Duration::from_secs(1)), None);
        throttle.failed(start);
        assert_eq!(
            throttle.wait(start),
            None,
            "one typo after a success costs nothing"
        );
    }
}
