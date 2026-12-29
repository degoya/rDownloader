//! How fast each hoster delivers (RD-1750-02), measured in the supervise loop's look at the
//! running files and written in batches.
//!
//! Once a second the byte counter of every file in the state `downloading` is compared with the
//! second before. Files of one hoster add up, and the second counts once for the hoster however
//! many there are; a file that hangs counts its time too. Time in which nothing was downloading
//! is not counted, so a pause lowers no average.
//!
//! The counters are the checkpoints, which are written every two seconds or eight megabytes. A
//! single second may therefore hold the bytes of several, and the highest speed is taken over
//! [`PEAK_WINDOW`] instead. What a file had loaded before its first look belongs to no
//! measurement, so a file shorter than two seconds leaves next to nothing.
//!
//! Only a name rDownloader knows is kept: a domain of a resolver plugin's manifest or of the
//! account's catalogue. Every other server is one of the "other addresses". Usenet is no hoster
//! and counts for everything together only. A torrent and a recording are in no figure: a
//! torrent that checks the data it has looks as if it loaded it, and a recording runs as fast as
//! its stream does. What they load still counts as traffic beside a hoster.

use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::{Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};

use anyhow::Result;
use rd_core::{DownloadFigures, DownloadFile, DownloadId, DownloadKind, DownloadState};
use rd_db::{Database, EVERY_HOSTER, HosterSpeedFigures, OTHER_ADDRESSES};
use rd_limits::{BindingLimit, LimitSource, TransferScope};

use crate::{SchedulerHandle, hoster_catalogue};

/// The span the highest speed is measured over. Five checkpoints of a slow connection fit into
/// it, so one that lands just inside or outside moves the figure by a fifth at most.
const PEAK_WINDOW: Duration = Duration::from_secs(10);
/// A longer gap between two looks is no measurement: the machine slept or the loop hung.
const LONGEST_STEP: Duration = Duration::from_secs(60);
/// Looks for which the source of a file that does not run is kept: its attempt notes it shortly
/// before the first look, and its last bytes are counted at the look after it ended.
const KEPT_LOOKS: u8 = 5;

/// A row of the statistics: the hoster, and the service that fetched for it.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
struct Group {
    hoster: String,
    via: String,
}

impl Group {
    fn everything() -> Self {
        Self {
            hoster: EVERY_HOSTER.to_owned(),
            via: String::new(),
        }
    }
}

/// Where the bytes of a file count.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum Place {
    /// For its hoster and for everything together.
    Hoster { hoster: String, via: String },
    /// For everything together.
    Everything,
    /// Only as traffic beside the hosters.
    Beside,
}

/// What an attempt notes about its file.
struct Source {
    place: Place,
    scope: TransferScope,
    /// Looks since the file was last seen running.
    absent: u8,
}

/// What one look adds to a group.
#[derive(Default)]
struct Step {
    bytes: u64,
    limited: bool,
    braked: bool,
}

/// The last steps of a group, for its highest speed.
#[derive(Default)]
struct Window {
    steps: VecDeque<(Duration, u64)>,
    span: Duration,
    bytes: u64,
}

impl Window {
    /// Adds a step; answers the speed over the window once that is full.
    fn push(&mut self, elapsed: Duration, bytes: u64) -> Option<u64> {
        self.steps.push_back((elapsed, bytes));
        self.span += elapsed;
        self.bytes = self.bytes.saturating_add(bytes);
        while let Some((oldest, loaded)) = self.steps.front().copied()
            && self.span.saturating_sub(oldest) >= PEAK_WINDOW
        {
            self.steps.pop_front();
            self.span = self.span.saturating_sub(oldest);
            self.bytes = self.bytes.saturating_sub(loaded);
        }
        (self.span >= PEAK_WINDOW).then(|| (self.bytes as f64 / self.span.as_secs_f64()) as u64)
    }
}

/// What was measured for a group since the last flush.
#[derive(Clone, Default)]
struct Measured {
    bytes: u64,
    active: Duration,
    peak: u64,
    line_bytes: u64,
    limited: Duration,
    braked: Duration,
}

impl Measured {
    fn merge(&mut self, other: &Self) {
        self.bytes = self.bytes.saturating_add(other.bytes);
        self.active += other.active;
        self.peak = self.peak.max(other.peak);
        self.line_bytes = self.line_bytes.saturating_add(other.line_bytes);
        self.limited += other.limited;
        self.braked += other.braked;
    }

    fn figures(&self, group: &Group) -> HosterSpeedFigures {
        let millis = |time: Duration| u64::try_from(time.as_millis()).unwrap_or(u64::MAX);
        HosterSpeedFigures {
            hoster: group.hoster.clone(),
            via: group.via.clone(),
            bytes: self.bytes,
            active_ms: millis(self.active),
            peak_bytes_per_second: self.peak,
            line_bytes: self.line_bytes,
            limited_ms: millis(self.limited),
            braked_ms: millis(self.braked),
        }
    }
}

#[derive(Default)]
struct Meter {
    sources: HashMap<DownloadId, Source>,
    /// The byte counters of the files that were downloading at the last look.
    files: HashMap<DownloadId, u64>,
    looked_at: Option<Instant>,
    windows: HashMap<Group, Window>,
    pending: HashMap<Group, Measured>,
}

/// One look at the running files.
pub(crate) struct Look<'a> {
    pub(crate) now: Instant,
    /// The files that hold a slot.
    pub(crate) running: &'a HashSet<DownloadId>,
    /// State and bytes of those files and of the ones [`HosterSpeeds::ended`] names.
    pub(crate) figures: &'a [DownloadFigures],
    /// The smoothed rate of each running file.
    pub(crate) rates: &'a HashMap<DownloadId, u64>,
}

/// The measurement the scheduler's clones share.
#[derive(Default)]
pub(crate) struct HosterSpeeds {
    meter: Mutex<Meter>,
    /// One flush at a time, so a periodic one and the last one cannot interleave.
    flushing: tokio::sync::Mutex<()>,
}

/// Whether the limit a file is bound by, found at `source`, also binds a file of `other`.
fn shares(source: LimitSource, scope: &TransferScope, other: &TransferScope) -> bool {
    match source {
        LimitSource::Manual | LimitSource::Global => true,
        LimitSource::Protocol => scope.kind == other.kind,
        LimitSource::Host => scope.host == other.host,
        LimitSource::Account => scope.account_id == other.account_id,
        LimitSource::Category => scope.category_id == other.category_id,
        LimitSource::Package => scope.package_id == other.package_id,
    }
}

impl Meter {
    /// Whether the files under `limit` together use at least three quarters of it. A limit far
    /// above what arrives holds nobody back, and blaming it would be as wrong as blaming the
    /// hoster; the last quarter is left for the swings of the measurement.
    fn nearly_used_up(
        &self,
        limit: BindingLimit,
        scope: &TransferScope,
        rates: &HashMap<DownloadId, u64>,
    ) -> bool {
        let together = self
            .sources
            .iter()
            .filter(|(_, source)| shares(limit.source, scope, &source.scope))
            .filter_map(|(id, _)| rates.get(id))
            .fold(0_u64, |sum, rate| sum.saturating_add(*rate));
        u128::from(together) * 4 >= u128::from(limit.bytes_per_second) * 3
    }

    fn look(&mut self, look: &Look<'_>, limit: impl Fn(&TransferScope) -> Option<BindingLimit>) {
        self.sources.retain(|id, source| {
            source.absent = if look.running.contains(id) {
                0
            } else {
                source.absent.saturating_add(1)
            };
            source.absent < KEPT_LOOKS
        });
        let elapsed = self
            .looked_at
            .replace(look.now)
            .map(|before| look.now.saturating_duration_since(before))
            .filter(|elapsed| !elapsed.is_zero() && *elapsed <= LONGEST_STEP);
        let before = std::mem::take(&mut self.files);
        self.files = look
            .figures
            .iter()
            .filter(|file| {
                file.state == DownloadState::Downloading && look.running.contains(&file.id)
            })
            .map(|file| (file.id, file.committed_bytes.get()))
            .collect();
        let Some(elapsed) = elapsed else {
            self.windows.clear();
            return;
        };

        let mut steps: HashMap<Group, Step> = HashMap::new();
        let mut line_bytes = 0_u64;
        for file in look.figures {
            let (Some(earlier), Some(source)) = (before.get(&file.id), self.sources.get(&file.id))
            else {
                continue;
            };
            // A counter that fell started over; there is nothing to measure across that.
            let bytes = file.committed_bytes.get().saturating_sub(*earlier);
            if bytes == 0 && !self.files.contains_key(&file.id) {
                continue;
            }
            line_bytes = line_bytes.saturating_add(bytes);
            let own = match &source.place {
                Place::Beside => continue,
                Place::Everything => None,
                Place::Hoster { hoster, via } => Some(Group {
                    hoster: hoster.clone(),
                    via: via.clone(),
                }),
            };
            let bound = limit(&source.scope);
            let braked =
                bound.is_some_and(|bound| self.nearly_used_up(bound, &source.scope, look.rates));
            for group in own.into_iter().chain([Group::everything()]) {
                let step = steps.entry(group).or_default();
                step.bytes = step.bytes.saturating_add(bytes);
                step.limited |= bound.is_some();
                step.braked |= braked;
            }
        }
        // A hoster that paused starts a new window: its highest speed is one of an unbroken run.
        self.windows.retain(|group, _| steps.contains_key(group));
        for (group, step) in steps {
            let peak = self
                .windows
                .entry(group.clone())
                .or_default()
                .push(elapsed, step.bytes)
                .unwrap_or(0);
            let part = |applied: bool| if applied { elapsed } else { Duration::ZERO };
            self.pending.entry(group).or_default().merge(&Measured {
                bytes: step.bytes,
                active: elapsed,
                peak,
                line_bytes,
                limited: part(step.limited),
                braked: part(step.braked),
            });
        }
    }
}

impl HosterSpeeds {
    fn lock(&self) -> MutexGuard<'_, Meter> {
        // A poisoned lock only means a panic elsewhere held it; the data is intact.
        self.meter.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The attempt of `id` is about to transfer: whose bytes these are, and which limits apply.
    pub(crate) fn begins(&self, id: DownloadId, place: Place, scope: TransferScope) {
        self.lock().sources.insert(
            id,
            Source {
                place,
                scope,
                absent: 0,
            },
        );
    }

    /// The files that were downloading at the last look and hold no slot any more: read once
    /// more for the bytes of their last second.
    pub(crate) fn ended(&self, running: &HashSet<DownloadId>) -> Vec<DownloadId> {
        self.lock()
            .files
            .keys()
            .filter(|id| !running.contains(id))
            .copied()
            .collect()
    }

    /// Adds what was loaded since the last look.
    pub(crate) fn look(
        &self,
        look: &Look<'_>,
        limit: impl Fn(&TransferScope) -> Option<BindingLimit>,
    ) {
        self.lock().look(look, limit);
    }

    /// Writes what was measured since the last flush. A database that refuses it loses
    /// nothing: the next flush carries the figures.
    pub(crate) async fn flush(&self, database: &Database) -> Result<()> {
        let _flushing = self.flushing.lock().await;
        let measured = std::mem::take(&mut self.lock().pending);
        if measured.is_empty() {
            return Ok(());
        }
        // A stop here is a crash between measuring and writing: the figures were only ever in
        // memory, and the restart goes on from what the last flush wrote.
        rd_core::failpoint!("scheduler.before_hoster_speed_flushed", || anyhow::anyhow!(
            "crash point scheduler.before_hoster_speed_flushed"
        ));
        let figures = measured
            .iter()
            .map(|(group, measured)| measured.figures(group))
            .collect();
        let written = database.record_hoster_speed(figures).await;
        if written.is_err() {
            let mut meter = self.lock();
            for (group, figures) in measured {
                meter.pending.entry(group).or_default().merge(&figures);
            }
        }
        written
    }
}

/// Where a file counts: `known` is the name of its hoster, where rDownloader knows one, `via`
/// the service whose account fetches it.
fn place_of(kind: DownloadKind, known: Option<&str>, via: Option<String>) -> Place {
    match kind {
        DownloadKind::Usenet => Place::Everything,
        DownloadKind::Torrent | DownloadKind::Record => Place::Beside,
        DownloadKind::Http
        | DownloadKind::Media
        | DownloadKind::Gallery
        | DownloadKind::Ftp
        | DownloadKind::Sftp
        | DownloadKind::Plugin
        | DownloadKind::ObjectStorage => Place::Hoster {
            hoster: known
                .map(rd_core::canonical_host)
                // A name without a dot is no domain, whatever a catalogue calls it.
                .filter(|name| name.contains('.'))
                .unwrap_or_else(|| OTHER_ADDRESSES.to_owned()),
            via: via.unwrap_or_default(),
        },
    }
}

impl SchedulerHandle {
    /// Notes whose bytes the attempt of `file` loads, right before it does.
    pub(crate) async fn note_speed_source(&self, file: &DownloadFile, scope: TransferScope) {
        let (mut known, mut via) = (None, None);
        if file.kind == DownloadKind::Http {
            known = self.resolvers.claimed_domain(&file.source);
            if let Some(id) = file.account_id {
                known = known.or_else(|| {
                    let hosters = hoster_catalogue::cached_catalogue(id)?;
                    hoster_catalogue::entry_for(&hosters, &file.source).map(str::to_owned)
                });
                via = match self.database.get_account(id).await {
                    Ok(account) => {
                        account.and_then(|account| rd_core::multihoster_slug(&account.provider))
                    }
                    Err(error) => {
                        tracing::debug!(%error, "the account of a transfer was not read");
                        None
                    }
                };
            }
        }
        let place = place_of(file.kind, known.as_deref(), via);
        self.hoster_speeds.begins(file.id, place, scope);
    }

    /// Writes the measured speeds; what a refused write held goes with the next one.
    pub(crate) async fn keep_hoster_speeds(&self) {
        if let Err(error) = self.hoster_speeds.flush(&self.database).await {
            tracing::warn!(%error, "the speed per hoster could not be written; kept for the next time");
        }
    }
}

#[cfg(test)]
#[path = "hoster_speed_tests.rs"]
mod tests;
