//! In-memory rate limits for sign-in requests.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// A small sliding-window rate limiter.
#[derive(Debug, Default)]
pub struct RateLimiter {
    entries: Mutex<HashMap<String, Vec<Instant>>>,
}

impl RateLimiter {
    pub fn new() -> Self {
        Self::default()
    }

    /// Record one request for `key`. Returns `Err(retry_after_secs)` when the
    /// limit would be exceeded.
    pub fn check(&self, key: &str, limit: usize, window: Duration) -> Result<(), u64> {
        let now = Instant::now();
        let mut entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        entries.retain(|_, times| {
            times.retain(|time| now.duration_since(*time) < window);
            !times.is_empty()
        });
        let times = entries.entry(key.to_owned()).or_default();
        if times.len() >= limit {
            let oldest = times.first().copied().unwrap_or(now);
            let wait = window.saturating_sub(now.duration_since(oldest));
            return Err(wait.as_secs().max(1));
        }
        times.push(now);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn allows_up_to_the_limit_per_key() {
        let limiter = RateLimiter::new();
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
        let limiter = RateLimiter::new();
        let window = Duration::from_millis(50);
        assert_eq!(limiter.check("a", 1, window), Ok(()));
        for _ in 0..5 {
            assert!(limiter.check("a", 1, window).is_err());
        }
        std::thread::sleep(Duration::from_millis(60));
        assert_eq!(limiter.check("a", 1, window), Ok(()));
    }
}
