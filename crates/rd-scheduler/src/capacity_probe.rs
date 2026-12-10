//! The free-space probe of the capacity supervision, under a deadline (RD-1560-06).
//!
//! The probe (`statvfs` behind [`rd_files::CapacityService::probe`]) runs in the one task that
//! also dispatches, ends a timed pause, checks the stop mark and applies download windows. On a
//! network share that stopped answering it can block for as long as the share does, and the
//! whole queue with it. A probe that misses [`CAPACITY_PROBE_TIMEOUT`] counts as "not
//! probeable" for that round, like an unreadable path.
//!
//! The blocking thread behind a late probe cannot be cancelled, so it is left to finish on its
//! own, and its path is not probed again until it has: a share that hangs for an hour costs one
//! thread, not one per round, and the rounds after the first do not wait for it at all.

use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use anyhow::Result;

use crate::SchedulerHandle;

/// How long one free-space probe may take before its target counts as not probeable for the
/// round. A local disk answers in microseconds and a healthy share in milliseconds; the
/// supervise loop ticks every 500 ms, so a hanging share delays one round by at most this.
pub(crate) const CAPACITY_PROBE_TIMEOUT: Duration = Duration::from_secs(1);

/// The probes still running past their deadline, by path.
#[derive(Debug, Default)]
pub(crate) struct CapacityProbes {
    outstanding: Mutex<HashSet<PathBuf>>,
    /// Test seams: a probe that never answers, and a failed read on a release.
    #[cfg(test)]
    pub(crate) seam: TestSeam,
}

impl CapacityProbes {
    /// Marks `path` as being probed; `false` while an earlier probe of it is still running.
    fn begin(&self, path: &Path) -> bool {
        self.outstanding
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(path.to_path_buf())
    }

    fn finish(&self, path: &Path) {
        self.outstanding
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(path);
    }
}

/// Takes the path out of the outstanding set when the probe ends, a panic included.
struct Outstanding {
    probes: Arc<CapacityProbes>,
    path: PathBuf,
}

impl Drop for Outstanding {
    fn drop(&mut self) {
        self.probes.finish(&self.path);
    }
}

impl SchedulerHandle {
    /// Free bytes on `path`, or `None` when it could not be probed this round: unreadable, still
    /// busy with an earlier probe, or not answering within [`CAPACITY_PROBE_TIMEOUT`].
    pub(crate) async fn probe_free_space(&self, path: &Path) -> Option<u64> {
        let probes = Arc::clone(&self.capacity_probes);
        if !probes.begin(path) {
            tracing::debug!(path = %path.display(), "an earlier free-space probe is still running");
            return None;
        }
        let outstanding = Outstanding {
            probes,
            path: path.to_path_buf(),
        };
        let capacity = self.capacity();
        let probe = tokio::spawn(async move {
            let result = run_probe(&outstanding, &capacity).await;
            drop(outstanding);
            result
        });
        match tokio::time::timeout(CAPACITY_PROBE_TIMEOUT, probe).await {
            Ok(Ok(Ok(free))) => Some(free),
            // An unreadable path (a detached network share) is not a capacity verdict; the
            // transfers on it fail with their own error instead.
            Ok(Ok(Err(error))) => {
                tracing::debug!(%error, path = %path.display(), "free space could not be probed");
                None
            }
            Ok(Err(error)) => {
                tracing::warn!(
                    %error,
                    path = %path.display(),
                    "the free-space probe ended abnormally"
                );
                None
            }
            Err(_) => {
                tracing::warn!(
                    path = %path.display(),
                    timeout_seconds = CAPACITY_PROBE_TIMEOUT.as_secs(),
                    "the free-space probe did not answer in time; not probed again until it does"
                );
                None
            }
        }
    }
}

async fn run_probe(outstanding: &Outstanding, capacity: &rd_files::CapacityService) -> Result<u64> {
    #[cfg(test)]
    outstanding.probes.seam.hang_if_asked().await;
    capacity.probe(&outstanding.path).await
}

/// What the tests set to make the capacity supervision fail the way a real disk or database can.
#[cfg(test)]
#[derive(Debug, Default)]
pub(crate) struct TestSeam {
    /// Every probe begun from now on hangs, as `statvfs` on a share that stopped answering.
    pub(crate) hang: std::sync::atomic::AtomicBool,
    /// Signalled when a hanging probe has begun.
    pub(crate) hanging: tokio::sync::Notify,
    /// How many of the next release reads fail.
    pub(crate) failing_release_reads: std::sync::atomic::AtomicUsize,
}

#[cfg(test)]
impl TestSeam {
    async fn hang_if_asked(&self) {
        if self.hang.load(std::sync::atomic::Ordering::Acquire) {
            self.hanging.notify_one();
            std::future::pending::<()>().await;
        }
    }

    /// Fails this release read when the test asked for one more failure.
    pub(crate) fn release_read(&self) -> Result<()> {
        let failing = &self.failing_release_reads;
        if failing
            .try_update(
                std::sync::atomic::Ordering::AcqRel,
                std::sync::atomic::Ordering::Acquire,
                |left| left.checked_sub(1),
            )
            .is_ok()
        {
            anyhow::bail!("the test failed this read");
        }
        Ok(())
    }
}
