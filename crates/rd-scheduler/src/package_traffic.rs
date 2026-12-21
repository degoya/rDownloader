//! The account's traffic at the start and the end of a package, in the log (RD-1591-05).
//!
//! A hoster that bills a premium account by the link it makes rather than by the bytes it
//! serves shows that only in its own traffic counter, and nothing in the log or the diagnostic
//! bundle could say how much a package had cost. So when the first file of a package starts on an
//! account,
//! and again when no file of that package is left queued or working on it, the scheduler asks
//! the account for its traffic and logs what the hoster reports: numbers and ids only, under one
//! code the diagnostic bundle reads beside the warnings. A provider that reports no traffic logs
//! nothing, and a check that fails says so at `debug` and costs the download nothing.

use std::collections::HashSet;
use std::sync::{Arc, Mutex, PoisonError};

use rd_core::{AccountId, DownloadFile, PackageId};

use crate::SchedulerHandle;

/// The code the snapshot lines carry; the diagnostic bundle selects it.
pub const ACCOUNT_TRAFFIC_CODE: &str = "scheduler.account_traffic";

/// The pairs of a package and an account a snapshot was taken at the start of.
#[derive(Clone, Debug, Default)]
pub(crate) struct PackageTraffic {
    open: Arc<Mutex<HashSet<(PackageId, AccountId)>>>,
}

impl PackageTraffic {
    /// Whether this is the first file of `package` on `account` since the last end.
    fn begin(&self, package: PackageId, account: AccountId) -> bool {
        self.open
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert((package, account))
    }

    fn is_open(&self, package: PackageId, account: AccountId) -> bool {
        self.open
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains(&(package, account))
    }

    fn end(&self, package: PackageId, account: AccountId) -> bool {
        self.open
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&(package, account))
    }
}

impl SchedulerHandle {
    /// Before an attempt: the start snapshot, for the first file of the package on its account.
    pub(crate) fn package_traffic_before(&self, file: &DownloadFile) {
        let Some(account) = file.account_id else {
            return;
        };
        if self.package_traffic.begin(file.package_id, account) {
            self.spawn_traffic_snapshot(file.package_id, account, "package_start");
        }
    }

    /// After an attempt: the end snapshot, once no file of the package on that account is left
    /// queued or working.
    pub(crate) async fn package_traffic_after(&self, file: &DownloadFile) {
        let Some(account) = file.account_id else {
            return;
        };
        if !self.package_traffic.is_open(file.package_id, account) {
            return;
        }
        let files = match self.database.downloads_for_package(file.package_id).await {
            Ok(files) => files,
            Err(error) => {
                tracing::debug!(%error, package_id = %file.package_id, "the package's files were not read for its traffic snapshot");
                return;
            }
        };
        let busy = files
            .iter()
            .any(|other| other.account_id == Some(account) && other.state.is_queued_or_working());
        if !busy && self.package_traffic.end(file.package_id, account) {
            self.spawn_traffic_snapshot(file.package_id, account, "package_end");
        }
    }

    fn spawn_traffic_snapshot(&self, package: PackageId, account: AccountId, stage: &'static str) {
        let scheduler = self.clone();
        tokio::spawn(async move {
            match scheduler.resolvers.check_account(account).await {
                Ok(status) => {
                    let Some(left) = status.traffic_left.map(rd_core::ByteCount::get) else {
                        return;
                    };
                    // What is used beside what is left, where the provider reports it
                    // (RD-1600-05): two `bytes` alone hide traffic that grows back.
                    match status.traffic_used.map(rd_core::ByteCount::get) {
                        Some(used) => tracing::info!(
                            code = ACCOUNT_TRAFFIC_CODE,
                            account_id = %account,
                            package_id = %package,
                            stage,
                            bytes = left,
                            used_bytes = used,
                            "account traffic left"
                        ),
                        None => tracing::info!(
                            code = ACCOUNT_TRAFFIC_CODE,
                            account_id = %account,
                            package_id = %package,
                            stage,
                            bytes = left,
                            "account traffic left"
                        ),
                    }
                }
                Err(failure) => {
                    tracing::debug!(account_id = %account, package_id = %package, stage, error = %failure, "the account's traffic was not read");
                }
            }
        });
    }
}
