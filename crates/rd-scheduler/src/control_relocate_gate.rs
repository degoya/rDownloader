//! Stops a package move at one file, between the choice to move it and the first touch of its
//! data, for the tests of what may happen in that instant (RD-1620-08). Only in the tests.

use std::sync::{Arc, Mutex};

use rd_core::DownloadId;
use tokio::sync::Semaphore;

/// The gate a move passes before each file; open unless a test armed it for that file.
#[derive(Default)]
pub(crate) struct MoveGate(Mutex<Option<(DownloadId, Arc<Stop>)>>);

/// One armed stop.
pub(crate) struct Stop {
    reached: Semaphore,
    open: Semaphore,
}

impl MoveGate {
    /// Stops the next move that comes to `id`, once.
    pub(crate) fn arm(&self, id: DownloadId) -> Arc<Stop> {
        let stop = Arc::new(Stop {
            reached: Semaphore::new(0),
            open: Semaphore::new(0),
        });
        *rd_testkit::lock(&self.0) = Some((id, Arc::clone(&stop)));
        stop
    }

    pub(crate) async fn pass(&self, id: DownloadId) {
        let stop = rd_testkit::lock(&self.0)
            .take_if(|(armed, _)| *armed == id)
            .map(|(_, stop)| stop);
        if let Some(stop) = stop {
            stop.reached.add_permits(1);
            stop.open.acquire().await.expect("never closed").forget();
        }
    }
}

impl Stop {
    /// Waits until the move stands at the gate.
    pub(crate) async fn reached(&self) {
        tokio::time::timeout(std::time::Duration::from_secs(20), self.reached.acquire())
            .await
            .expect("the move never came to the file")
            .expect("never closed")
            .forget();
    }

    /// Lets the move go on.
    pub(crate) fn open(&self) {
        self.open.add_permits(1);
    }
}
