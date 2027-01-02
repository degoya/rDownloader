//! The supervise loop and the dispatch pass that starts queued files, one attempt each.

use std::{
    collections::{HashMap, HashSet},
    sync::atomic::Ordering,
    time::Duration,
};

use anyhow::Result;
use rd_core::{DownloadId, DownloadState, PackageId, Timestamp};
use tokio_util::sync::CancellationToken;

use crate::{BlockReason, SchedulerHandle, hoster_speed::Look, rates};

#[path = "dispatch_admission.rs"]
mod admission;
#[path = "dispatch_attempt.rs"]
mod attempt;
#[path = "dispatch_order.rs"]
mod order;
#[path = "dispatch_selection.rs"]
mod selection;

use admission::{Claim, Slots};
use selection::Turn;

/// How far a dispatch pass looked (RD-1560-20).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Pass {
    /// It went through the files that may start; what it found waiting for a host or an
    /// account is the current answer.
    Looked,
    /// Every counted place was taken, so it looked at no file that needs one: a file of a kind
    /// that runs beside the limit at most. What the last full pass found waiting stands.
    Full,
}

impl SchedulerHandle {
    pub(crate) async fn supervise(self) {
        let mut ticker = tokio::time::interval(Duration::from_millis(500));
        // A round that ran long (a slow probe, a busy database) is not made up for with a burst
        // of passes back to back; the next one comes on the next whole tick (RD-1560-06).
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut capacity_tick: u64 = 0;
        loop {
            tokio::select! {
                () = self.shutdown.cancelled() => return,
                _ = ticker.tick() => {
                    capacity_tick = capacity_tick.wrapping_add(1);
                    // Free space changes slowly compared to the dispatch loop, so it is
                    // probed every fourth tick instead of twice a second.
                    if capacity_tick.is_multiple_of(4)
                        && let Err(error) = self.supervise_capacity().await
                    {
                        tracing::error!(%error, "storage capacity supervision failed");
                    }
                    // As often, a tick later: a window's end resumes what it paused within
                    // seconds, and an edit to a package's window reaches its transfers as fast
                    // (RD-1240-30).
                    if capacity_tick % 4 == 1
                        && let Err(error) = self.supervise_download_windows().await
                    {
                        tracing::error!(%error, "the download window could not be applied");
                    }
                    // The schedule is evaluated every fifteen seconds; a window boundary is
                    // a minute-grained event, so this is far finer than it needs to be.
                    if capacity_tick.is_multiple_of(30)
                        && let Err(error) = self.supervise_bandwidth().await
                    {
                        tracing::error!(%error, "bandwidth supervision failed");
                    }
                    // Once a second. The traffic budget above measures queue-wide totals every
                    // fifteen seconds, which says nothing about how fast one entry is moving.
                    if capacity_tick.is_multiple_of(2)
                        && let Err(error) = self.supervise_rates().await
                    {
                        tracing::error!(%error, "transfer rate sampling failed");
                    }
                    // Every ten seconds: what a crash may lose of the speed per hoster.
                    if capacity_tick.is_multiple_of(20) {
                        self.keep_hoster_speeds().await;
                    }
                    // Every five minutes: what a restart may lose of it.
                    if capacity_tick.is_multiple_of(600) {
                        self.keep_pace().await;
                    }
                    // Once a minute: its intervals are counted in hours (RD-191-12).
                    if capacity_tick.is_multiple_of(120)
                        && let Err(error) = self.supervise_auto_retry().await
                    {
                        tracing::error!(%error, "the automatic retry of failed downloads failed");
                    }
                    // Every tick, and before the dispatch below: the end of a pause is the
                    // moment its files may start, not up to a second later.
                    if let Err(error) = self.supervise_queue_pause().await {
                        tracing::error!(%error, "the timed queue pause could not be ended");
                    }
                    self.supervise_account_traffic().await;
                    // Before the dispatch below as well: once the marked file or package is
                    // done, this tick's pass must already find the queue held (RD-1210-02).
                    if let Err(error) = self.supervise_stop_mark().await {
                        tracing::error!(%error, "the stop mark could not be checked");
                    }
                    if let Err(error) = self.schedule_runnable().await {
                        tracing::error!(%error, "queue supervision failed");
                    }
                }
            }
        }
    }

    /// Folds the current byte counters into the smoothed per-download rates.
    ///
    /// Its own read of the queue rather than the dispatch loop's: that one returns early while
    /// a budget, a hold or post-processing keeps the queue back, and a rate frozen at whatever
    /// it was when the hold began would be worse than one that decays to nothing.
    ///
    /// Only the files that hold a slot are read, state and bytes in one query: only those move
    /// bytes, and the whole table once a second was most of what an idle queue cost (audit
    /// 1.9.1, TR-08); a row each was one query per running file (RD-1560-20). The files that
    /// ended since the last look come along in the same query, for their last bytes.
    pub(crate) async fn supervise_rates(&self) -> Result<()> {
        let running = self
            .active
            .lock()
            .await
            .tokens
            .keys()
            .copied()
            .collect::<HashSet<_>>();
        let mut asked = running.iter().copied().collect::<Vec<_>>();
        asked.extend(self.hoster_speeds.ended(&running));
        let figures = if asked.is_empty() {
            Vec::new()
        } else {
            self.running_figures(&asked).await?
        };
        let observations: Vec<rates::RateObservation> = figures
            .iter()
            .filter(|figures| running.contains(&figures.id))
            .map(|figures| rates::RateObservation {
                id: figures.id,
                committed_bytes: figures.committed_bytes.get(),
                // Only a running transfer moves bytes. Verifying, repairing, extracting and
                // seeding do not, and neither does anything that is waiting.
                transferring: figures.state == DownloadState::Downloading,
            })
            .collect();
        let now = std::time::Instant::now();
        self.rates.observe(now, &observations);
        let look = Look {
            now,
            running: &running,
            figures: &figures,
            rates: &self.rates.rates(),
        };
        self.hoster_speeds
            .look(&look, |scope| self.config.bandwidth.binding_limit(scope));
        self.look_at_pace().await;
        Ok(())
    }

    /// The current smoothed rate of every running download, in bytes per second.
    ///
    /// Empty until the supervise loop has sampled twice; a rate needs two readings to exist.
    /// A download that holds no slot has no entry.
    #[must_use]
    pub fn transfer_rates(&self) -> HashMap<DownloadId, u64> {
        self.rates.rates()
    }

    pub(crate) async fn schedule_runnable(&self) -> Result<()> {
        // Rebuilt by every pass that looked, so a file that was paused, removed or started
        // meanwhile stops being listed as waiting for its host, and a held queue lists none.
        let mut host_waits = HashMap::new();
        let result = if self.dispatch_held().await {
            // A held queue holds no file back for its accounts either.
            self.settle_account_waits(HashMap::new());
            Ok(Pass::Looked)
        } else {
            self.dispatch_pass(Timestamp::now(), &mut host_waits).await
        };
        let now = std::time::Instant::now();
        let mut active = self.active.lock().await;
        if matches!(result, Ok(Pass::Full)) {
            // Nothing that waits for a host was looked at: the last answer stands.
            active.host.expire(now);
        } else {
            active.host.settle(host_waits, now);
        }
        result.map(|_| ())
    }

    /// One pass over the startable files in list order as of `now`, the queue not held;
    /// `host_waits` collects the ones held back because their host has no free connection
    /// (RD-1130-02). Which file is offered a place and which keeps its own:
    /// `dispatch_selection.rs` (RD-1250-07).
    pub(crate) async fn dispatch_pass(
        &self,
        now: Timestamp,
        host_waits: &mut HashMap<DownloadId, String>,
    ) -> Result<Pass> {
        // Rebuilt by every pass like the host waits (RD-1540-01): `account_route.rs`.
        let mut routes = crate::account_route::RoutePass::default();
        let result = self.dispatch_files(now, host_waits, &mut routes).await;
        // A full pass routed no file to an account; what the last one found waiting stands.
        if !matches!(result, Ok(Pass::Full)) {
            self.settle_account_waits(routes.waits);
        }
        result
    }

    /// The pass itself; `routes` gathers what the account choice read and held back.
    async fn dispatch_files(
        &self,
        now: Timestamp,
        host_waits: &mut HashMap<DownloadId, String>,
        routes: &mut crate::account_route::RoutePass,
    ) -> Result<Pass> {
        let active_limit = self.active_limit().await;
        // Only the rows that can start, through the state index: an idle queue of finished
        // downloads used to be loaded whole, JSON and all, twice a second (audit 1.9.1, TR-08).
        // With every counted place taken, only the kinds that run beside the limit, and none at
        // all when there is no such kind (RD-1560-20).
        let (files, pass) = match self.beside_a_full_limit(active_limit).await {
            None => (self.startable_downloads().await?, Pass::Looked),
            Some(kinds) if kinds.is_empty() => return Ok(Pass::Full),
            Some(kinds) => (self.startable_beside_the_limit(&kinds).await?, Pass::Full),
        };
        if !files
            .iter()
            .any(|file| selection::turn(file, now) == Turn::Offered)
        {
            return Ok(pass);
        }
        // The packages of these rows only, in one narrow read: every package, finished ones and
        // their JSON included, and then every category used to be read here (RD-1560-20).
        let package_ids: Vec<PackageId> = files
            .iter()
            .map(|file| file.package_id)
            .collect::<HashSet<_>>()
            .into_iter()
            .collect();
        let packages = self.package_gates(&package_ids).await?;
        // A package whose "not before" lies ahead keeps its waiting files out of this pass; once
        // the moment has passed it holds nothing (RD-1240-14).
        let not_due: HashSet<PackageId> = packages
            .iter()
            .filter(|package| package.start_after.is_some_and(|at| at > now))
            .map(|package| package.id)
            .collect();
        // A package held by its download window or by the schedule's pause keeps its waiting
        // files out of this pass as well (RD-1240-30).
        let gate = self.download_gate(&packages, now).await;
        let destinations = crate::capacity::destinations_of(&packages);
        // A mirror group's members, read once per package and pass: the check below needs a
        // file's siblings in every state, not only the startable ones.
        let mut groups: HashMap<PackageId, Vec<rd_core::DownloadFile>> = HashMap::new();
        // A switched-off kind is blocked once per pass, not once per waiting file of it.
        let mut blocked_kinds: Vec<rd_core::DownloadKind> = Vec::new();
        // Places kept by files further up the list whose retry is close: no file after them
        // takes one (RD-1250-07).
        let mut kept = 0_usize;
        // Package by package, when the setting is on (RD-1410-01): `dispatch_order.rs`.
        let mut order = self
            .package_order(&files, |file| {
                // A drive may stay away for good; the packages after it go elsewhere.
                not_due.contains(&file.package_id) || gate.holds(file) || crate::drives::waits(file)
            })
            .await;
        for mut file in files {
            if let Some(order) = order.as_mut() {
                order.look_at(&file);
            }
            if not_due.contains(&file.package_id) || gate.holds(&file) {
                continue;
            }
            match selection::turn(&file, now) {
                Turn::Offered => {}
                Turn::KeepsPlace => {
                    if self.takes_a_counted_place(file.kind) {
                        kept += 1;
                    }
                    continue;
                }
                Turn::Waits => continue,
            }
            // Another file of its drive looked less than a minute ago (RD-1630-04).
            if crate::drives::waits(&file)
                && destinations
                    .get(&file.package_id)
                    .is_some_and(|folder| self.drives.is_away(folder, now))
            {
                continue;
            }
            if order.as_ref().is_some_and(|order| !order.admits(&file))
                && self.takes_a_counted_place(file.kind)
            {
                continue;
            }
            // The account it starts on, or none free for its hoster (RD-1540-01).
            if !self.route_account(&mut file, now, routes).await? {
                continue;
            }
            if !self
                .may_start(&file, now, &destinations, &mut groups, &mut blocked_kinds)
                .await?
            {
                continue;
            }
            let host = self.host_claim(&file);
            let places = active_limit
                .saturating_sub(kept)
                .saturating_sub(self.active.lock().await.counted());
            if places == 0 && self.takes_a_counted_place(file.kind) {
                continue;
            }
            let Some(Slots {
                external,
                provider_permit,
                account_seat,
            }) = self.acquire_slots(&file, routes, places).await?
            else {
                continue;
            };
            let exempt = external
                .as_ref()
                .is_some_and(|(runner, _)| !runner.counts_against_global_limit());
            let pooled = external
                .as_ref()
                .is_some_and(|(runner, _)| runner.shares_one_global_slot());
            let cancellation = CancellationToken::new();
            let place_back = CancellationToken::new();
            match self
                .claim_slot(
                    &file,
                    exempt,
                    pooled,
                    active_limit.saturating_sub(kept),
                    host,
                    &cancellation,
                    &place_back,
                )
                .await
            {
                Claim::ShuttingDown => return Ok(pass),
                Claim::Refused => continue,
                Claim::HostBusy(host) => {
                    host_waits.insert(file.id, host);
                    continue;
                }
                Claim::Claimed => {}
            }
            if let Some(order) = order.as_mut() {
                order.started(file.id);
            }
            let scheduler = self.clone();
            tokio::spawn(async move {
                let (runner, kind_permit) = external.unzip();
                let held = (provider_permit, account_seat, kind_permit);
                // Dropped when the file's check begins, and with the attempt at the latest.
                let until_checked = async {
                    place_back.cancelled().await;
                    drop(held);
                };
                let attempt = async {
                    scheduler.run_file(file, cancellation, runner).await;
                    place_back.cancel();
                };
                tokio::join!(attempt, until_checked);
            });
        }
        Ok(pass)
    }

    /// Whether the queue holds back new starts this pass.
    async fn dispatch_held(&self) -> bool {
        // Only running checks are left before the stop mark (RD-1790-02).
        if self.checks.held_for_stop_mark() {
            return true;
        }
        if self.pause_during_postprocess.load(Ordering::Acquire)
            && self.config.postprocess_hold.is_held()
        {
            return true;
        }
        // An exhausted traffic budget holds back new starts only; transfers already running
        // finish, so nothing is thrown away at the period boundary. Battery and metered
        // operation hold the queue the same way.
        self.config.bandwidth.budget_exceeded().await.is_some()
            || self.network_hold().await.is_some()
    }

    /// How many files may run at once.
    async fn active_limit(&self) -> usize {
        // The active profile may cap parallelism more tightly than the base setting.
        self.config
            .bandwidth
            .max_active_files()
            .await
            .map(|value| value as usize)
            .map_or_else(
                || self.max_active_files.load(Ordering::Acquire),
                |profile_limit| profile_limit.min(self.max_active_files.load(Ordering::Acquire)),
            )
    }

    /// Whether a kind is currently switched off.
    async fn kind_disabled(&self, kind: rd_core::DownloadKind) -> bool {
        self.disabled_kinds.lock().await.contains(&kind)
    }

    /// Puts every queued job of a now-disabled kind into `Blocked`.
    ///
    /// Blocking rather than skipping: a job that is silently passed over on every pass looks
    /// identical to one that is merely waiting its turn, and there is nothing in the queue
    /// that says why it never starts.
    async fn block_queued_of_kind(&self, kind: rd_core::DownloadKind) {
        let files = match self.startable_downloads().await {
            Ok(files) => files,
            Err(error) => {
                // Said rather than swallowed (audit 1.9.1, TR-18): the next pass tries again,
                // but a database that keeps refusing should show up in the log.
                tracing::warn!(%error, ?kind, "queued jobs of a disabled kind were not read");
                return;
            }
        };
        for file in files
            .into_iter()
            .filter(|file| file.kind == kind && file.state == DownloadState::Queued)
        {
            if let Err(error) = self
                .database
                .block_download(file.id, BlockReason::KindDisabled.as_str())
                .await
            {
                tracing::warn!(%error, download = %file.id, "could not block a disabled kind");
            }
        }
    }
}
