//! The audit stream's poll interval, under the test's control. A stream waits on the server's sleeper, and
//! each wait stays open until the test releases it, so a test steps through the polls one at a time.

use std::future::Future;
use std::pin::Pin;
use std::time::Duration;

use mttx_api_backend::state::Sleeper;
use tokio::sync::{Mutex, mpsc, oneshot};

/// How long a test waits for a stream to reach its next poll before it gives up.
const WAIT_LIMIT: Duration = Duration::from_secs(10);

/// Releases the server's poll waits one at a time, in the order the streams reached them.
pub struct PollGate {
    waits: Mutex<mpsc::UnboundedReceiver<oneshot::Sender<()>>>,
    /// A wait the test has seen but not released, so a stream stays parked until [`PollGate::release`].
    parked: Mutex<Option<oneshot::Sender<()>>>,
}

/// The server's sleeper. It reports each wait to its [`PollGate`] and completes when the gate releases it.
pub struct GatedSleeper {
    waits: mpsc::UnboundedSender<oneshot::Sender<()>>,
}

impl PollGate {
    pub fn new() -> (Self, GatedSleeper) {
        let (waits, reported) = mpsc::unbounded_channel();
        (
            Self {
                waits: Mutex::new(reported),
                parked: Mutex::new(None),
            },
            GatedSleeper { waits },
        )
    }

    /// Waits until a stream is waiting for its next poll, and keeps that stream parked there until
    /// [`PollGate::release`], so the test can change what the poll will see first.
    pub async fn parked(&self) {
        let mut parked = self.parked.lock().await;
        if parked.is_none() {
            *parked = Some(self.next_wait().await);
        }
    }

    /// Completes the wait a stream is parked on, or else the oldest wait, once a stream is waiting.
    pub async fn release(&self) {
        let parked = self.parked.lock().await.take();
        let wait = match parked {
            Some(wait) => wait,
            None => self.next_wait().await,
        };
        let _ = wait.send(());
    }

    async fn next_wait(&self) -> oneshot::Sender<()> {
        tokio::time::timeout(WAIT_LIMIT, async { self.waits.lock().await.recv().await })
            .await
            .expect("a stream reaches its next poll")
            .expect("the server is running")
    }
}

impl Sleeper for GatedSleeper {
    fn sleep(&self, _duration: Duration) -> Pin<Box<dyn Future<Output = ()> + Send + 'static>> {
        let (release, released) = oneshot::channel();
        let _ = self.waits.send(release);
        Box::pin(async move {
            let _ = released.await;
        })
    }
}
