//! Re-derives lost Apple push effects from state on a one-minute lease.

use std::sync::Arc;
use std::time::Duration;

use crate::apple_push;
use crate::lease;
use crate::state::ApiState;

const INTERVAL: Duration = Duration::from_secs(60);
const LEASE: &str = "effects/sweep";
const PUSH_INTERVAL_MINUTES: i64 = 15;
const LIMIT: u32 = 100;

pub async fn run(state: Arc<ApiState>) {
    loop {
        run_once(&state).await;
        tokio::time::sleep(INTERVAL).await;
    }
}

pub async fn run_once(state: &ApiState) {
    match lease::try_acquire(
        &*state.depot,
        &*state.clock,
        &*state.entropy,
        "sweep",
        LEASE,
        60,
    )
    .await
    {
        Ok(true) => {}
        Ok(false) => return,
        Err(error) => {
            tracing::error!(%error, "sweep: could not take the lease");
            return;
        }
    }
    let now = state.now();
    let cutoff = now.add_minutes(-PUSH_INTERVAL_MINUTES);
    let due = match state.depot.apple_push_due(now, cutoff, LIMIT).await {
        Ok(due) => due,
        Err(error) => {
            tracing::error!(%error, "sweep: could not list due Apple pushes");
            return;
        }
    };
    for (tenant, device) in due {
        if let Err(error) = apple_push::push_device(state, &tenant, &device).await {
            tracing::debug!(%tenant, device = %device.id, %error, "sweep: Apple push was not delivered");
        }
    }
}
