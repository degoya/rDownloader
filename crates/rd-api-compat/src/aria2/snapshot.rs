//! What the methods of one request read (RD-1560-22): the download list once per HTTP request,
//! when the first method needs it, and the packages only as far as an answer shows them.
//!
//! AriaNg polls with a `system.multicall` of its list methods and the global figures, and each
//! of them read both tables of its own: one poll loaded the queue four times. A method that
//! changes the queue drops what was read, so a `tellStatus` after a `pause` in the same batch
//! sees the pause.

use std::collections::{HashMap, HashSet};

use rd_core::{DownloadFile, DownloadId, DownloadPackage, PackageId};
use serde_json::Value;

use super::{
    rpc::RpcError,
    status::{self, List, PackageView},
};
use crate::AppState;

/// Up to this many packages an answer needs are read one by one; for more the table is read
/// once, so a list of a hundred tasks costs one query and not a hundred.
const SINGLE_PACKAGE_READS: usize = 8;

/// One request's view of the store, read when a method first needs it.
pub(super) struct Session<'a> {
    pub(super) state: &'a AppState,
    snapshot: Option<Snapshot>,
}

impl<'a> Session<'a> {
    pub(super) fn new(state: &'a AppState) -> Self {
        Self {
            state,
            snapshot: None,
        }
    }

    /// The snapshot, read now unless an earlier method of this request read it.
    pub(super) async fn snapshot(&mut self) -> Result<&mut Snapshot, RpcError> {
        let snapshot = match self.snapshot.take() {
            Some(snapshot) => snapshot,
            None => Snapshot::read(self.state).await?,
        };
        Ok(self.snapshot.insert(snapshot))
    }

    /// The snapshot with the package of the download `params` names read, for the methods on
    /// one task. A GID that names nothing is left to [`Snapshot::find`] to refuse.
    pub(super) async fn one(&mut self, params: &[Value]) -> Result<&Snapshot, RpcError> {
        let state = self.state;
        let snapshot = self.snapshot().await?;
        let package = snapshot
            .find(params)
            .ok()
            .map(|download| download.package_id);
        if let Some(package) = package {
            snapshot.read_packages(state, [package]).await?;
        }
        Ok(snapshot)
    }

    /// The members of `list`, cut to `window` as `tellWaiting` and `tellStopped` ask, with
    /// their packages read.
    pub(super) async fn members(
        &mut self,
        list: List,
        window: Option<(i64, i64)>,
    ) -> Result<(&Snapshot, Vec<&DownloadFile>), RpcError> {
        let state = self.state;
        let snapshot = self.snapshot().await?;
        let packages: Vec<PackageId> = snapshot
            .members(list, window)
            .iter()
            .map(|download| download.package_id)
            .collect();
        snapshot.read_packages(state, packages).await?;
        let snapshot: &Snapshot = snapshot;
        Ok((snapshot, snapshot.members(list, window)))
    }

    /// The queue changed: the next method reads it again.
    pub(super) fn changed(&mut self) {
        self.snapshot = None;
    }
}

/// Every download and its current rate, and the packages read so far.
pub(super) struct Snapshot {
    downloads: Vec<DownloadFile>,
    packages: HashMap<PackageId, DownloadPackage>,
    /// Whether `packages` holds the whole table.
    every_package: bool,
    rates: HashMap<DownloadId, u64>,
}

impl Snapshot {
    async fn read(state: &AppState) -> Result<Self, RpcError> {
        let downloads = state.database.list_downloads().await.map_err(unavailable)?;
        // Only what is moving: the scheduler's smoothed rate outlives a finished transfer by a
        // few seconds, as the native rates route filters too.
        let moving: HashSet<DownloadId> = downloads
            .iter()
            .filter(|download| download.state == rd_core::DownloadState::Downloading)
            .map(|download| download.id)
            .collect();
        let rates = state
            .scheduler
            .transfer_rates()
            .into_iter()
            .filter(|(id, _)| moving.contains(id))
            .collect();
        Ok(Self {
            downloads,
            packages: HashMap::new(),
            every_package: false,
            rates,
        })
    }

    /// Reads the packages among `ids` not read yet: one by one for a few, the table for more.
    async fn read_packages(
        &mut self,
        state: &AppState,
        ids: impl IntoIterator<Item = PackageId>,
    ) -> Result<(), RpcError> {
        if self.every_package {
            return Ok(());
        }
        let missing: HashSet<PackageId> = ids
            .into_iter()
            .filter(|id| !self.packages.contains_key(id))
            .collect();
        if missing.len() > SINGLE_PACKAGE_READS {
            self.packages = state
                .database
                .list_packages()
                .await
                .map_err(unavailable)?
                .into_iter()
                .map(|package| (package.id, package))
                .collect();
            self.every_package = true;
            return Ok(());
        }
        for id in missing {
            if let Some(package) = state.database.get_package(id).await.map_err(unavailable)? {
                self.packages.insert(id, package);
            }
        }
        Ok(())
    }

    /// The download the first parameter's GID names.
    pub(super) fn find(&self, params: &[Value]) -> Result<&DownloadFile, RpcError> {
        let wanted = params.first().and_then(Value::as_str).unwrap_or_default();
        status::find(&self.downloads, wanted).ok_or_else(|| not_found(wanted))
    }

    /// The status struct of a download, its package as far as it was read.
    pub(super) fn entry(&self, download: &DownloadFile) -> serde_json::Map<String, Value> {
        let package = self
            .packages
            .get(&download.package_id)
            .map(|package| PackageView {
                name: &package.name,
                destination: &package.destination,
            });
        let rate = self.rates.get(&download.id).copied().unwrap_or_default();
        status::entry(download, package.as_ref(), rate)
    }

    pub(super) fn in_list(&self, list: List) -> Vec<&DownloadFile> {
        self.downloads
            .iter()
            .filter(|download| status::list_of(download.state) == list)
            .collect()
    }

    fn members(&self, list: List, window: Option<(i64, i64)>) -> Vec<&DownloadFile> {
        let members = self.in_list(list);
        match window {
            Some((offset, num)) => status::window(&members, offset, num),
            None => members,
        }
    }

    /// Every moving download's rate together.
    pub(super) fn total_rate(&self) -> u64 {
        self.rates
            .values()
            .copied()
            .fold(0_u64, u64::saturating_add)
    }
}

pub(super) fn not_found(gid: &str) -> RpcError {
    RpcError::new(format!("GID {gid} is not found"))
}

/// A store that could not be read: said as this service's fault, with the cause in the log.
/// An empty list would be a statement -- "nothing is queued" -- and a front end acts on it.
pub(super) fn unavailable(error: anyhow::Error) -> RpcError {
    tracing::warn!(
        error = %format!("{error:#}"),
        "the aria2 adapter could not read the store"
    );
    RpcError::new("The download list could not be read; try again later.")
}
