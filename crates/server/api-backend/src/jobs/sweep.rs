//! Re-derives lost Apple push effects from state on a one-minute lease.

use std::sync::Arc;
use std::time::Duration;

use mttx_authz::{Background, Server, Sweep};

use crate::jobs::apple_push;
use crate::lease;
use crate::state::ApiState;

const INTERVAL: Duration = Duration::from_secs(60);
const LEASE: &str = "effects/sweep";
const PUSH_INTERVAL_MINUTES: i64 = 15;
const LIMIT: u32 = 100;

pub async fn run(state: Arc<ApiState>, background: Background) {
    loop {
        run_once(&state, &background).await;
        tokio::time::sleep(INTERVAL).await;
    }
}

/// Re-pushes the Apple devices with due work. The sweep grant is minted inside the lease, and
/// the pushes run while the lease is held.
pub async fn run_once(state: &ApiState, background: &Background) {
    let now = state.now();
    let cutoff = now.add_minutes(-PUSH_INTERVAL_MINUTES);
    let swept = lease::while_held(&state.store.depot, &*state.time.clock, &*state.time.entropy, "sweep", LEASE, 60, || async {
        let grant = background.system::<Sweep, _>(Server);
        let due = state
            .store.depot
            .apple_push_due(&grant, cutoff, LIMIT)
            .await?;
        for (tenant, device) in due {
            if let Err(error) = apple_push::push_device(state, &tenant, &device).await {
                tracing::debug!(%tenant, device = %device.id, %error, "sweep: Apple push was not delivered");
            }
        }
        Ok::<(), mttx_depot::Error>(())
    })
    .await;
    if let Err(error) = swept {
        tracing::error!(%error, "sweep: could not run");
    }
}
