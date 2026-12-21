//! In-memory rate limits for sign-in requests.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use mttx_domain::{Clock, Timestamp};

/// A small sliding-window rate limiter.
pub struct RateLimiter {
    entries: Mutex<HashMap<String, Vec<Timestamp>>>,
    clock: Arc<dyn Clock>,
}

impl std::fmt::Debug for RateLimiter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RateLimiter").finish_non_exhaustive()
    }
}

impl RateLimiter {
    pub fn new(clock: Arc<dyn Clock>) -> Self {
        Self {
            entries: Mutex::new(HashMap::new()),
            clock,
        }
    }

    /// Record one request for `key`. Returns `Err(retry_after_secs)` when the
    /// limit would be exceeded.
    pub fn check(&self, key: &str, limit: usize, window: Duration) -> Result<(), u64> {
        let now = self.clock.now();
        let window_secs = i64::try_from(window.as_secs()).unwrap_or(i64::MAX);
        let mut entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        entries.retain(|_, times| {
            times.retain(|time| {
                now.unix_timestamp().saturating_sub(time.unix_timestamp()) < window_secs
            });
            !times.is_empty()
        });
        let times = entries.entry(key.to_owned()).or_default();
        if times.len() >= limit {
            let oldest = times.first().copied().unwrap_or(now);
            let elapsed = now
                .unix_timestamp()
                .saturating_sub(oldest.unix_timestamp())
                .max(0);
            let wait = window_secs.saturating_sub(elapsed);
            return Err(u64::try_from(wait).unwrap_or(1).max(1));
        }
        times.push(now);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    struct FixedClock(Mutex<Timestamp>);

    impl Clock for FixedClock {
        fn now(&self) -> Timestamp {
            *self.0.lock().unwrap_or_else(|error| error.into_inner())
        }
    }

    fn fixed_clock(now: Timestamp) -> Arc<FixedClock> {
        Arc::new(FixedClock(Mutex::new(now)))
    }

    fn set_clock(clock: &FixedClock, now: Timestamp) {
        *clock.0.lock().unwrap_or_else(|error| error.into_inner()) = now;
    }

    #[test]
    fn sliding_window_expires_entries_at_the_boundary() {
        let clock = fixed_clock(Timestamp::UNIX_EPOCH);
        let limiter = RateLimiter::new(clock.clone());
        let window = Duration::from_secs(60);
        assert!(limiter.check("ip", 2, window).is_ok());
        set_clock(&clock, Timestamp::UNIX_EPOCH.add_seconds(30));
        assert!(limiter.check("ip", 2, window).is_ok());
        assert_eq!(limiter.check("ip", 2, window), Err(30));
        set_clock(&clock, Timestamp::UNIX_EPOCH.add_seconds(60));
        assert!(limiter.check("ip", 2, window).is_ok());
    }

    #[test]
    fn allows_up_to_the_limit_per_key() {
        let clock = fixed_clock(Timestamp::UNIX_EPOCH);
        let limiter = RateLimiter::new(clock);
        let window = Duration::from_secs(60);
        for _ in 0..3 {
            assert_eq!(limiter.check("a", 3, window), Ok(()));
        }
        let retry = limiter.check("a", 3, window).unwrap_err();
        assert!((1..=60).contains(&retry), "{retry}");
        assert_eq!(limiter.check("b", 3, window), Ok(()));
    }

    #[test]
    fn rejected_requests_do_not_extend_the_wait() {
        let clock = fixed_clock(Timestamp::UNIX_EPOCH);
        let limiter = RateLimiter::new(clock.clone());
        let window = Duration::from_secs(1);
        assert_eq!(limiter.check("a", 1, window), Ok(()));
        for _ in 0..5 {
            assert!(limiter.check("a", 1, window).is_err());
        }
        set_clock(&clock, Timestamp::UNIX_EPOCH.add_seconds(1));
        assert_eq!(limiter.check("a", 1, window), Ok(()));
    }
}
