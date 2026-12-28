//! Depot-backed leases for work that must run once across replicas.
//!
//! A lease is never released early. It runs out at its expiry, and that expiry
//! is what lets the next run start, so the lease row doubles as the last-run marker.

use std::future::Future;
use std::time::Duration;

use mttx_depot::{Depot, Expect};
use mttx_domain::{Clock, Entropy};

use crate::state::ApiState;

/// Takes lease `name` for `duration_seconds` from the injected clock. Returns
/// `false` while another holder's lease is still running.
pub(crate) async fn try_acquire(
    depot: &Depot,
    clock: &dyn Clock,
    entropy: &dyn Entropy,
    label: &str,
    name: &str,
    duration_seconds: i64,
) -> Result<bool, mttx_depot::Error> {
    let holder = format!("{label}-{}", mttx_domain::new_ulid(clock, entropy));
    let now = clock.now();
    let expires_at = now.add_seconds(duration_seconds);
    depot
        .ephemeral_put(
            "depot-lease",
            name,
            Expect::Absent,
            Some((holder.as_bytes(), expires_at)),
            now,
        )
        .await
}

/// Runs `work` while this replica holds lease `name`, and returns its result. Returns `None`
/// when another replica holds the lease, so `work` doesn't run. A system grant is minted inside
/// `work`, so it exists only while the lease is held.
pub(crate) async fn while_held<T, E, Fut>(
    state: &ApiState,
    label: &str,
    name: &str,
    duration_seconds: i64,
    work: impl FnOnce() -> Fut,
) -> Result<Option<T>, E>
where
    Fut: Future<Output = Result<T, E>>,
    E: From<mttx_depot::Error>,
{
    if !try_acquire(
        &state.depot,
        &*state.clock,
        &*state.entropy,
        label,
        name,
        duration_seconds,
    )
    .await?
    {
        return Ok(None);
    }
    work().await.map(Some)
}

/// Polls `check` until it yields a value or `timeout` runs out, for work that
/// another replica holding the lease is doing.
pub(crate) async fn poll_until<T, E, F, Fut>(
    timeout: Duration,
    mut check: F,
) -> Result<Option<T>, E>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<Option<T>, E>>,
{
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        if let Some(value) = check().await? {
            return Ok(Some(value));
        }
        if tokio::time::Instant::now() >= deadline {
            return Ok(None);
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

#[cfg(test)]
mod tests {
    #![allow(
        clippy::unwrap_used,
        clippy::disallowed_types,
        clippy::disallowed_methods,
        reason = "test code"
    )]

    use std::sync::{Arc, Mutex};

    use mttx_domain::{SystemEntropy, Timestamp};

    use super::*;

    struct SharedClock(Arc<Mutex<Timestamp>>);

    impl Clock for SharedClock {
        fn now(&self) -> Timestamp {
            *self.0.lock().unwrap()
        }
    }

    #[tokio::test]
    async fn a_second_replica_waits_for_the_lease_to_run_out() {
        let at = Arc::new(Mutex::new(
            Timestamp::from_unix_timestamp(1_800_000_000).unwrap(),
        ));
        let depot: Arc<Depot> = Arc::new(
            Depot::connect(
                "sqlite::memory:",
                Arc::new(SharedClock(Arc::clone(&at))),
                Arc::new(SystemEntropy),
            )
            .await
            .unwrap(),
        );
        let first_replica = SharedClock(Arc::clone(&at));
        let second_replica = SharedClock(Arc::clone(&at));

        assert!(
            try_acquire(
                &depot,
                &first_replica,
                &SystemEntropy,
                "heartbeat",
                "heartbeat",
                3600
            )
            .await
            .unwrap()
        );
        assert!(
            !try_acquire(
                &depot,
                &second_replica,
                &SystemEntropy,
                "heartbeat",
                "heartbeat",
                3600
            )
            .await
            .unwrap()
        );

        *at.lock().unwrap() = Timestamp::from_unix_timestamp(1_800_003_601).unwrap();
        assert!(
            try_acquire(
                &depot,
                &second_replica,
                &SystemEntropy,
                "heartbeat",
                "heartbeat",
                3600
            )
            .await
            .unwrap()
        );
    }
}
