//! The torrent state rDownloader persists next to a link candidate and a queue row.
//!
//! Both are typed JSON blobs, following the `media_json` / `request_json` precedent: the
//! blob carries a [`TORRENT_CONTRACT_VERSION`] so a future format change is detectable
//! instead of silently misreading old rows.

use serde::{Deserialize, Serialize};

use crate::Timestamp;

use super::{
    metadata::{TorrentMetadataInfo, TorrentTracker},
    plan::{TorrentFilePlan, TorrentFilePriority},
    policy::SeedingPolicyOverride,
};

/// Version of the persisted torrent blobs.
pub const TORRENT_CONTRACT_VERSION: u32 = 1;

/// Whether the metadata behind a candidate is known yet. Magnets start out `Pending` and
/// become `Ready` once the engine has resolved the info dictionary.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum TorrentMetadataState {
    #[default]
    Pending,
    Ready,
    Failed,
}

/// Torrent state stored on a link candidate, i.e. before the torrent is queued.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default)]
pub struct TorrentCandidateState {
    pub contract_version: u32,
    pub metadata_state: TorrentMetadataState,
    pub metadata: Option<TorrentMetadataInfo>,
    /// Why metadata resolution failed, redaction-safe.
    pub metadata_error: Option<String>,
    pub plan: TorrentFilePlan,
}

impl Default for TorrentCandidateState {
    fn default() -> Self {
        Self {
            contract_version: TORRENT_CONTRACT_VERSION,
            metadata_state: TorrentMetadataState::Pending,
            metadata: None,
            metadata_error: None,
            plan: TorrentFilePlan::default(),
        }
    }
}

impl TorrentCandidateState {
    /// Candidate state for a torrent whose metadata is already known.
    #[must_use]
    pub fn ready(metadata: TorrentMetadataInfo) -> Self {
        Self {
            metadata_state: TorrentMetadataState::Ready,
            metadata: Some(metadata),
            ..Self::default()
        }
    }

    /// Whether the blob was written by a newer version of rDownloader.
    #[must_use]
    pub fn is_future_contract(&self) -> bool {
        self.contract_version > TORRENT_CONTRACT_VERSION
    }

    /// The list-sized view of this state.
    #[must_use]
    pub fn summary(&self) -> TorrentCandidateSummary {
        let Some(metadata) = self.metadata.as_ref() else {
            return TorrentCandidateSummary {
                metadata_state: self.metadata_state,
                file_count: 0,
                selected_count: 0,
                selected_bytes: crate::ByteCount::default(),
                total_bytes: crate::ByteCount::default(),
                has_exclusions: !self.plan.exclusion_patterns.is_empty(),
            };
        };
        let resolved = super::plan::resolve_plan(metadata, &self.plan);
        let selected_count = resolved.files.iter().filter(|file| file.included).count();
        TorrentCandidateSummary {
            metadata_state: self.metadata_state,
            file_count: u32::try_from(metadata.files.len()).unwrap_or(u32::MAX),
            selected_count: u32::try_from(selected_count).unwrap_or(u32::MAX),
            selected_bytes: resolved.selected_bytes,
            total_bytes: resolved.total_bytes,
            has_exclusions: !self.plan.exclusion_patterns.is_empty(),
        }
    }
}

/// Bounded summary of a candidate's torrent state.
///
/// The full file tree can hold thousands of entries, which would bloat every LinkGrabber
/// list response. Lists carry this summary; the tree itself is fetched per candidate.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, utoipa::ToSchema)]
pub struct TorrentCandidateSummary {
    pub metadata_state: TorrentMetadataState,
    pub file_count: u32,
    pub selected_count: u32,
    pub selected_bytes: crate::ByteCount,
    pub total_bytes: crate::ByteCount,
    pub has_exclusions: bool,
}

/// How long a torrent has been seeding, across restarts.
///
/// `std::time::Instant` cannot survive a process restart, which is why the seed clock used
/// to reset on every start. Persisting a wall-clock start plus the already accumulated
/// duration keeps the elapsed time correct over any number of restarts.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default)]
pub struct SeedAccounting {
    /// Start of the current seeding stretch; `None` while not seeding.
    pub started_at: Option<Timestamp>,
    /// Seconds seeded in earlier stretches.
    pub accumulated_seconds: u64,
}

impl SeedAccounting {
    /// Total seconds seeded, including the currently running stretch.
    #[must_use]
    pub fn seeded_seconds(&self, now: Timestamp) -> u64 {
        let running = self
            .started_at
            .map(|started| (now - started).as_secs().max(0) as u64)
            .unwrap_or_default();
        self.accumulated_seconds.saturating_add(running)
    }

    /// Opens a new seeding stretch, keeping what was already accumulated.
    pub fn start(&mut self, now: Timestamp) {
        if self.started_at.is_none() {
            self.started_at = Some(now);
        }
    }

    /// Closes the running stretch and folds it into the accumulated total.
    pub fn stop(&mut self, now: Timestamp) {
        self.accumulated_seconds = self.seeded_seconds(now);
        self.started_at = None;
    }
}

/// A recheck of a torrent's data against its piece hashes (RD-1100-10).
///
/// Written when the check is asked for and completed by whoever adds the torrent next — the
/// seed that is re-added in place, or the runner when the row starts again — once the engine
/// has hashed every piece.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, utoipa::ToSchema)]
pub struct TorrentRecheck {
    pub requested_at: Timestamp,
    /// `None` while the check has not run yet or is still running.
    pub finished_at: Option<Timestamp>,
    /// Bytes of the selected files whose pieces verified.
    pub verified_bytes: u64,
    /// Bytes of the selected files; anything short of it is fetched again.
    pub total_bytes: u64,
}

impl TorrentRecheck {
    /// A check asked for now that has not run yet.
    #[must_use]
    pub fn requested(now: Timestamp) -> Self {
        Self {
            requested_at: now,
            finished_at: None,
            verified_bytes: 0,
            total_bytes: 0,
        }
    }

    /// Whether the check has been asked for and has not reported yet.
    #[must_use]
    pub fn is_pending(&self) -> bool {
        self.finished_at.is_none()
    }
}

/// The journal of a torrent whose files are being moved to another folder (RD-1100-10).
///
/// Written before the first file moves and cleared once the move is finished or taken back.
/// A start that finds it knows a move was interrupted: when the package already names `to`
/// the move is finished, otherwise it is taken back to `from`.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, utoipa::ToSchema)]
pub struct TorrentRelocation {
    /// The package folder the files are moved out of.
    pub from: String,
    /// The package folder the files are moved into.
    pub to: String,
    pub started_at: Timestamp,
}

/// Torrent state stored on a queue row.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default)]
pub struct TorrentJobState {
    pub contract_version: u32,
    pub metadata: Option<TorrentMetadataInfo>,
    /// Whether a person changed the tracker list. The list in `metadata` then replaces the one
    /// the torrent or the magnet names, an empty one included (RD-1630-06).
    pub trackers_edited: bool,
    pub plan: TorrentFilePlan,
    /// Lowest priority tier the emulation has opened so far; `None` means "not started".
    /// Persisted so the staging survives a restart instead of beginning again at the top.
    pub open_tier: Option<TorrentFilePriority>,
    pub seeding: SeedingPolicyOverride,
    pub seed: SeedAccounting,
    /// The last recheck asked for, with its result once it ran.
    pub recheck: Option<TorrentRecheck>,
    /// The move of the torrent's files that is under way; `None` when none is.
    pub relocation: Option<TorrentRelocation>,
    /// The mount points of its old and its new folder when it began: while one of them is missing, the
    /// move can neither be finished nor taken back (RD-1670-03).
    pub relocation_drives: [Option<String>; 2],
    /// Why the last move was taken back; cleared when the next one starts.
    pub relocation_error: Option<String>,
    /// Whether an application handed the torrent over through the qBittorrent adapter. Only such a
    /// torrent may be taken away again with its finished files (RD-1780-01); `false` for every
    /// torrent from before 1.78.
    pub handed_over: bool,
}

impl Default for TorrentJobState {
    fn default() -> Self {
        Self {
            contract_version: TORRENT_CONTRACT_VERSION,
            metadata: None,
            trackers_edited: false,
            plan: TorrentFilePlan::default(),
            open_tier: None,
            seeding: SeedingPolicyOverride::default(),
            seed: SeedAccounting::default(),
            recheck: None,
            relocation: None,
            relocation_drives: [None, None],
            relocation_error: None,
            handed_over: false,
        }
    }
}

impl TorrentJobState {
    /// Carries a reviewed candidate state over to the queue row.
    #[must_use]
    pub fn from_candidate(candidate: TorrentCandidateState) -> Self {
        Self {
            metadata: candidate.metadata,
            plan: candidate.plan,
            ..Self::default()
        }
    }

    /// Replaces the tracker list by the one a person chose; nothing while the metadata is unknown.
    pub fn set_trackers(&mut self, trackers: Vec<TorrentTracker>) {
        let Some(metadata) = self.metadata.as_mut() else {
            return;
        };
        let before = std::mem::replace(&mut metadata.trackers, trackers);
        // Saved unchanged, the torrent's own list stays in force.
        self.trackers_edited |= tiers_of(&before) != tiers_of(&metadata.trackers);
    }

    /// The tracker list a person chose, tier by tier; `None` while the torrent's own is in force.
    #[must_use]
    pub fn chosen_trackers(&self) -> Option<Vec<Vec<String>>> {
        let metadata = self.metadata.as_ref().filter(|_| self.trackers_edited)?;
        Some(tiers_of(&metadata.trackers))
    }

    /// Whether the blob was written by a newer version of rDownloader.
    #[must_use]
    pub fn is_future_contract(&self) -> bool {
        self.contract_version > TORRENT_CONTRACT_VERSION
    }
}

/// The announce URLs grouped by tier, the lowest tier first and each in its listed order.
fn tiers_of(trackers: &[TorrentTracker]) -> Vec<Vec<String>> {
    let mut tiers: std::collections::BTreeMap<u16, Vec<String>> = std::collections::BTreeMap::new();
    for tracker in trackers {
        tiers
            .entry(tracker.tier)
            .or_default()
            .push(tracker.url.clone());
    }
    tiers.into_values().collect()
}

#[cfg(test)]
mod tests {
    use crate::{ByteCount, SignedDuration, Timestamp, TorrentTracker, TrackerOrigin};

    use super::{
        SeedAccounting, TorrentCandidateState, TorrentJobState, TorrentMetadataInfo,
        TorrentMetadataState, TorrentRecheck,
    };

    fn tracker(url: &str, tier: u16) -> TorrentTracker {
        TorrentTracker::new(url.to_owned(), tier, TrackerOrigin::Metadata)
    }

    #[test]
    fn a_changed_tracker_list_replaces_the_torrent_s_own() {
        let own = vec![
            tracker("http://a.example/announce", 0),
            tracker("http://b.example/announce", 1),
        ];
        let mut state = TorrentJobState::default();
        state.set_trackers(own.clone());
        assert!(
            state.chosen_trackers().is_none(),
            "nothing is known of the torrent yet"
        );
        state.metadata = Some(TorrentMetadataInfo {
            info_hash: "5bc6b46b9d9bab54fba6c9dc7aae44f0f46c4949".to_owned(),
            name: "fixture".to_owned(),
            total_bytes: ByteCount::new(1).expect("size"),
            piece_length: 16_384,
            piece_count: 1,
            private: false,
            files: Vec::new(),
            trackers: own.clone(),
            web_seeds: Vec::new(),
        });
        state.set_trackers(own.clone());
        assert!(state.chosen_trackers().is_none(), "saved unchanged");

        state.set_trackers(vec![
            tracker("http://c.example/announce", 1),
            tracker("http://a.example/announce", 0),
        ]);
        assert_eq!(
            state.chosen_trackers(),
            Some(vec![
                vec!["http://a.example/announce".to_owned()],
                vec!["http://c.example/announce".to_owned()],
            ])
        );

        state.set_trackers(Vec::new());
        assert_eq!(state.chosen_trackers(), Some(Vec::new()));
        // Put back by hand, the torrent's own list is a chosen one all the same.
        state.set_trackers(own);
        assert_eq!(state.chosen_trackers().map(|tiers| tiers.len()), Some(2));
    }

    #[test]
    fn a_default_candidate_waits_for_metadata() {
        let state = TorrentCandidateState::default();
        assert_eq!(state.metadata_state, TorrentMetadataState::Pending);
        assert!(state.plan.is_untouched());
        assert!(!state.is_future_contract());
    }

    #[test]
    fn seed_time_survives_a_restart() {
        let start = Timestamp::from_unix_seconds(1_000).expect("valid");
        let mut accounting = SeedAccounting::default();
        accounting.start(start);
        // First stretch: 10 minutes, then the process stops.
        accounting.stop(start + SignedDuration::from_mins(10));
        assert_eq!(accounting.accumulated_seconds, 600);
        assert!(accounting.started_at.is_none());

        // After the restart the clock continues instead of resetting.
        let resume = start + SignedDuration::from_hours(5);
        accounting.start(resume);
        assert_eq!(
            accounting.seeded_seconds(resume + SignedDuration::from_mins(5)),
            900
        );
    }

    #[test]
    fn starting_twice_does_not_restart_the_stretch() {
        let start = Timestamp::from_unix_seconds(1_000).expect("valid");
        let mut accounting = SeedAccounting::default();
        accounting.start(start);
        accounting.start(start + SignedDuration::from_mins(3));
        assert_eq!(
            accounting.seeded_seconds(start + SignedDuration::from_mins(4)),
            240
        );
    }

    #[test]
    fn a_blob_from_a_newer_version_is_detectable() {
        let json = serde_json::json!({ "contract_version": 99 });
        let state: TorrentJobState = serde_json::from_value(json).expect("defaults fill in");
        assert!(state.is_future_contract());
    }

    #[test]
    fn an_empty_blob_deserializes_to_the_defaults() {
        let state: TorrentJobState =
            serde_json::from_value(serde_json::json!({})).expect("defaults fill in");
        assert!(state.metadata.is_none());
        assert!(state.seeding.is_empty());
        assert_eq!(state.seed.accumulated_seconds, 0);
        assert!(state.recheck.is_none());
        assert!(state.relocation.is_none());
    }

    #[test]
    fn a_requested_recheck_is_pending_until_it_reports() {
        let now = Timestamp::from_unix_seconds(1_000).expect("valid");
        let mut recheck = TorrentRecheck::requested(now);
        assert!(recheck.is_pending());
        recheck.finished_at = Some(now);
        assert!(!recheck.is_pending());
    }
}
