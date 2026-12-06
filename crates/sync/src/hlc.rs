//! Hybrid logical clocks (Kulkarni et al., "Logical Physical Clocks", 2014).
//!
//! Every change is stamped so that all devices order changes the same way, without a
//! server: a stamp is the wall-clock time in milliseconds, a counter for changes within
//! the same millisecond (or while the wall clock lags behind a stamp already seen), and
//! the device id, which breaks the remaining ties. The order is total, so "last writer
//! wins" picks the same value on every device.
//!
//! Design constraint: a device whose clock runs far ahead would win every conflict
//! until real time caught up, and every device that saw its stamps would carry them
//! forward. Stamps more than [`MAX_AHEAD_MS`] ahead of the local clock are therefore
//! not accepted ([`Stamp::too_far_ahead`]); the caller holds them back until they are
//! not.

use std::fmt;

use crate::id::DeviceId;

/// How far ahead of the local clock another device's stamp may be: one hour, more than
/// clocks kept by NTP drift apart, little enough that a wrong clock cannot pin a value
/// for long.
pub const MAX_AHEAD_MS: u64 = 60 * 60 * 1000;

/// A point in the order of changes. Ordered by time, then counter, then device.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Stamp {
    /// Milliseconds since the Unix epoch, as the writing device's clock read them (or
    /// later, when it had seen a later stamp).
    pub ms: u64,
    /// Changes within the same millisecond.
    pub counter: u32,
    /// The device that wrote the change.
    pub device: DeviceId,
}

impl Stamp {
    /// Whether the stamp is more than [`MAX_AHEAD_MS`] ahead of `now_ms`.
    pub fn too_far_ahead(&self, now_ms: u64) -> bool {
        self.ms > now_ms.saturating_add(MAX_AHEAD_MS)
    }
}

impl fmt::Debug for Stamp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Stamp({}.{} {})", self.ms, self.counter, self.device)
    }
}

/// One device's clock. The caller reads the wall clock and passes it in, so the clock
/// itself performs no I/O and tests control time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Clock {
    device: DeviceId,
    ms: u64,
    counter: u32,
}

impl Clock {
    /// A clock for `device` that continues after the last stamp it issued or saw
    /// (`ms`, `counter`), as kept in the device's state.
    pub fn new(device: DeviceId, ms: u64, counter: u32) -> Clock {
        Clock {
            device,
            ms,
            counter,
        }
    }

    /// The last stamp issued or seen, as `(ms, counter)`, to keep in the state.
    pub fn last(&self) -> (u64, u32) {
        (self.ms, self.counter)
    }

    /// A new stamp, later than every stamp this clock issued or saw.
    pub fn tick(&mut self, now_ms: u64) -> Stamp {
        if now_ms > self.ms {
            self.ms = now_ms;
            self.counter = 0;
        } else if self.counter == u32::MAX {
            // Four billion changes in one millisecond: move to the next one instead of
            // wrapping, which would go back in the order.
            self.ms = self.ms.saturating_add(1);
            self.counter = 0;
        } else {
            self.counter += 1;
        }
        Stamp {
            ms: self.ms,
            counter: self.counter,
            device: self.device,
        }
    }

    /// Takes note of another device's stamp, so the next [`Clock::tick`] is later. The
    /// caller only passes stamps it accepted (not [`Stamp::too_far_ahead`]).
    pub fn observe(&mut self, stamp: Stamp) {
        if (stamp.ms, stamp.counter) > (self.ms, self.counter) {
            self.ms = stamp.ms;
            self.counter = stamp.counter;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device(n: u8) -> DeviceId {
        DeviceId::from_bytes([n; 16])
    }

    #[test]
    fn stamps_follow_the_wall_clock_when_it_moves_forward() {
        let mut clock = Clock::new(device(1), 0, 0);
        let a = clock.tick(1_000);
        let b = clock.tick(2_000);
        assert_eq!((a.ms, a.counter), (1_000, 0));
        assert_eq!((b.ms, b.counter), (2_000, 0));
        assert!(b > a);
    }

    #[test]
    fn a_clock_that_goes_back_still_issues_later_stamps() {
        let mut clock = Clock::new(device(1), 0, 0);
        let a = clock.tick(5_000);
        let b = clock.tick(4_000);
        let c = clock.tick(5_000);
        assert!(b > a && c > b);
        assert_eq!((b.ms, b.counter), (5_000, 1));
        assert_eq!((c.ms, c.counter), (5_000, 2));
    }

    #[test]
    fn a_seen_stamp_moves_the_clock_past_it() {
        let mut clock = Clock::new(device(1), 0, 0);
        clock.tick(1_000);
        let remote = Stamp {
            ms: 9_000,
            counter: 7,
            device: device(2),
        };
        clock.observe(remote);
        let next = clock.tick(1_500);
        assert!(next > remote);
        assert_eq!((next.ms, next.counter), (9_000, 8));
        // An older stamp changes nothing.
        clock.observe(Stamp {
            ms: 10,
            counter: 0,
            device: device(3),
        });
        assert_eq!(clock.last(), (9_000, 8));
    }

    #[test]
    fn the_counter_never_wraps() {
        let mut clock = Clock::new(device(1), 7, u32::MAX);
        let next = clock.tick(7);
        assert_eq!((next.ms, next.counter), (8, 0));
    }

    #[test]
    fn equal_times_are_ordered_by_device() {
        let a = Stamp {
            ms: 1,
            counter: 0,
            device: device(1),
        };
        let b = Stamp {
            device: device(2),
            ..a
        };
        assert!(a < b);
    }

    #[test]
    fn stamps_past_the_limit_are_too_far_ahead() {
        let at = |ms| Stamp {
            ms,
            counter: 0,
            device: device(1),
        };
        assert!(!at(1_000 + MAX_AHEAD_MS).too_far_ahead(1_000));
        assert!(at(1_001 + MAX_AHEAD_MS).too_far_ahead(1_000));
        assert!(!at(u64::MAX).too_far_ahead(u64::MAX));
    }
}
