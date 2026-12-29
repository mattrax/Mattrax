//! The server's background work, counted, so a test can wait until the work a request started has finished.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use mttx_api_backend::state::Spawner;
use tokio::sync::watch;

const WAIT_LIMIT: Duration = Duration::from_secs(10);

/// How many tasks the server has spawned that have not finished.
pub struct Tasks {
    running: watch::Receiver<usize>,
}

/// The server's spawner. It runs each task on the test's runtime and counts it until it ends.
pub struct CountingSpawner {
    running: Arc<watch::Sender<usize>>,
}

struct Finished(Arc<watch::Sender<usize>>);

impl Drop for Finished {
    fn drop(&mut self) {
        self.0.send_modify(|running| *running -= 1);
    }
}

pub fn counted() -> (Tasks, CountingSpawner) {
    let (sender, running) = watch::channel(0);
    (
        Tasks { running },
        CountingSpawner {
            running: Arc::new(sender),
        },
    )
}

impl Spawner for CountingSpawner {
    fn spawn(&self, task: Pin<Box<dyn Future<Output = ()> + Send + 'static>>) {
        self.running.send_modify(|running| *running += 1);
        let finished = Finished(Arc::clone(&self.running));
        tokio::spawn(async move {
            let _finished = finished;
            task.await;
        });
    }
}

impl Tasks {
    /// Waits until every task the server has spawned has finished.
    pub async fn finished(&self) {
        let mut running = self.running.clone();
        tokio::time::timeout(WAIT_LIMIT, running.wait_for(|running| *running == 0))
            .await
            .expect("the server's background work finishes")
            .expect("the server keeps its spawner");
    }
}
