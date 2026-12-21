//! Depot-backed leases used to serialize key generation across replicas.

use std::sync::Arc;

use mttx_depot::Depot;
use mttx_domain::Clock;

/// Holds a depot lease for as long as the guard lives and releases it in the
/// background when dropped.
pub(crate) struct LeaseGuard {
    depot: Arc<dyn Depot>,
    name: String,
    holder: String,
}

impl LeaseGuard {
    /// Try to acquire `name` for `duration_seconds`. Returns `Ok(None)` when
    /// another replica holds the lease.
    pub async fn try_acquire(
        depot: &Arc<dyn Depot>,
        clock: &dyn Clock,
        label: &str,
        name: &str,
        duration_seconds: i64,
    ) -> Result<Option<Self>, mttx_depot::Error> {
        let holder = format!("{label}-{}", ulid::Ulid::generate());
        let now = clock.now();
        let expires_at = now.add_seconds(duration_seconds);
        let acquired = depot.lease_acquire(name, &holder, now, expires_at).await?;
        Ok(acquired.then(|| Self {
            depot: Arc::clone(depot),
            name: name.to_owned(),
            holder,
        }))
    }
}

impl Drop for LeaseGuard {
    fn drop(&mut self) {
        let depot = Arc::clone(&self.depot);
        let name = self.name.clone();
        let holder = self.holder.clone();
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn(async move {
                let _ = depot.lease_release(&name, &holder).await;
            });
        }
    }
}
