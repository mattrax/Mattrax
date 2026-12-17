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
    use super::*;

    struct FixedClock(Mutex<Timestamp>);

    impl Clock for FixedClock {
        fn now(&self) -> Timestamp {
            *self.0.lock().unwrap_or_else(|error| error.into_inner())
        }
    }

    #[test]
    fn sliding_window_expires_entries_at_the_boundary() {
        let clock = Arc::new(FixedClock(Mutex::new(Timestamp::UNIX_EPOCH)));
        let limiter = RateLimiter::new(clock.clone());
        let window = Duration::from_secs(60);
        assert!(limiter.check("ip", 2, window).is_ok());
        *clock.0.lock().unwrap_or_else(|error| error.into_inner()) =
            Timestamp::UNIX_EPOCH.add_seconds(30);
        assert!(limiter.check("ip", 2, window).is_ok());
        assert_eq!(limiter.check("ip", 2, window), Err(30));
        *clock.0.lock().unwrap_or_else(|error| error.into_inner()) =
            Timestamp::UNIX_EPOCH.add_seconds(60);
        assert!(limiter.check("ip", 2, window).is_ok());
    }
}
