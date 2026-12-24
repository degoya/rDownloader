//! The commands of `writer/collector.rs`.

use super::Reply;

/// What an intake answers: the batch, its packages and links, the archive passwords to vault,
/// and the vault references of links a deleting LinkFilter rule kept out (RD-1310-01).
pub(crate) type AddedBatch = (
    rd_core::CollectorBatch,
    Vec<rd_core::CollectorPackage>,
    Vec<rd_core::LinkCandidate>,
    crate::collector_store::BatchPasswords,
    Vec<String>,
);

/// The commands `Writer::handle_collector` applies: one enum per handler, so a command is
/// applied by the handler of its group and a new one does not compile until that handler matches
/// it (RD-1560-31).
// `Check` outweighs the other groups by its largest command; every message is as large as the
// largest command, as it was with one flat enum.
#[expect(clippy::large_enum_variant)]
pub(crate) enum CollectorCommand {
    CandidateFields(CandidateFieldsCommand),
    Intake(CollectorIntakeCommand),
    Order(CollectorOrderCommand),
    Check(CollectorCheckCommand),
    Mirrors(CollectorMirrorsCommand),
    Enqueue(CollectorEnqueueCommand),
}

/// The fields of one link candidate: its media, enrichment, provider and sign-in profile.
pub(crate) enum CandidateFieldsCommand {
    /// Appends probed playlist entries to the package the playlist's own link is in.
    AddMediaCandidates {
        playlist: rd_core::CandidateId,
        entries: Vec<rd_core::MediaCandidate>,
        reply: Reply<Vec<rd_core::LinkCandidate>>,
    },
    /// Stores the fields an enricher plugin contributed to a candidate (RD-090-14).
    SetCandidateEnrichment {
        id: rd_core::CandidateId,
        fields: Vec<rd_core::EnrichmentField>,
        reply: Reply<()>,
    },
    SetCandidateMediaInventory {
        id: rd_core::CandidateId,
        state: Box<rd_core::MediaCandidateState>,
        reply: Reply<()>,
    },
    /// Stores a resolved format selection (RD-080-01). Boxed because the update carries a
    /// whole variant and its criteria, which would otherwise widen every command.
    SetCandidateMediaSelection {
        id: rd_core::CandidateId,
        update: Box<rd_core::MediaSelectionUpdate>,
        reply: Reply<rd_core::LinkCandidate>,
    },
    SetCandidateMediaVariant {
        id: rd_core::CandidateId,
        variant_id: String,
        reply: Reply<rd_core::LinkCandidate>,
    },
    /// Re-routes a candidate to another provider after the check learned what it is
    /// (RD-080-06).
    SetCandidateProvider {
        id: rd_core::CandidateId,
        provider: String,
        reply: Reply<rd_core::LinkCandidate>,
    },
    /// Sets the cookie/authentication profile a candidate is queued with (RD-080-04).
    SetCandidateAuthProfile {
        id: rd_core::CandidateId,
        selection: rd_core::AuthProfileSelection,
        reply: Reply<rd_core::LinkCandidate>,
    },
}

/// Batches coming in, and candidates and packages going away.
// `AddCollectorBatch` outweighs the rest of the group; every message is as large as the largest
// command, as it was with one flat enum.
#[expect(clippy::large_enum_variant)]
pub(crate) enum CollectorIntakeCommand {
    AddCollectorBatch {
        intake: crate::collector_store::NewCollectorBatch,
        /// `vault://` reference per link, parallel to `intake.urls` (RD-110-38). Filled by
        /// `Database::add_collector_batch`, which is the only place that holds the vault.
        secret_fragment_refs: Vec<Option<String>>,
        /// Whether the browser extension announces this intake itself (RD-1270-05), read by
        /// `Database::add_collector_batch` from the request's task.
        by_extension: bool,
        reply: Reply<AddedBatch>,
    },
    DeleteCollectorPackage {
        id: rd_core::CollectorPackageId,
        reply: Reply<()>,
    },
    /// Answers the new packages whose archive password is still to be copied (RD-1620-16).
    RegroupBatches {
        batch_ids: Vec<rd_core::BatchId>,
        /// The batches' groups, read before the writer was asked.
        drafts: Vec<crate::collector_packages::RegroupDraft>,
        reply: Reply<Vec<crate::collector_packages::PasswordCopy>>,
    },
    DeleteCandidate {
        id: rd_core::CandidateId,
        reply: Reply<()>,
    },
    DeleteCandidates {
        reply: Reply<u64>,
    },
    /// Removes or marks the links a hand-over sent to a provider (RD-1440-07).
    SettleHandedOverCandidates {
        handed: Vec<(rd_core::CandidateId, rd_core::RemoteJobId)>,
        links: crate::HandedOverLinks,
        reply: Reply<u64>,
    },
}

/// The packages' settings and the order and grouping of packages and candidates.
pub(crate) enum CollectorOrderCommand {
    UpdateCollectorPackages {
        ids: Vec<rd_core::CollectorPackageId>,
        change: crate::collector_packages::CollectorPackageChange,
        reply: Reply<Vec<rd_core::CollectorPackage>>,
    },
    ReorderCollectorPackages {
        ids: Vec<rd_core::CollectorPackageId>,
        reply: Reply<()>,
    },
    ReorderGrabberEntries {
        entries: Vec<rd_core::GrabberEntryRef>,
        after: Option<rd_core::GrabberEntryRef>,
        reply: Reply<()>,
    },
    ReorderCandidates {
        package_id: rd_core::CollectorPackageId,
        ids: Vec<rd_core::CandidateId>,
        reply: Reply<()>,
    },
    MoveCandidates {
        ids: Vec<rd_core::CandidateId>,
        target: crate::collector_packages::MoveTarget,
        reply: Reply<rd_core::CollectorPackage>,
    },
    /// Decides every open link anew by the LinkFilter rules (RD-1240-09).
    ApplyLinkFilters {
        /// Counts what would change and writes nothing (RD-1310-01).
        dry_run: bool,
        /// The outcome, and the vault references of the rows a deleting rule removed.
        reply: Reply<(crate::LinkFilterOutcome, Vec<String>)>,
    },
    /// Shows links a LinkFilter rule hid; answers how many were hidden.
    ShowFilteredCandidates {
        ids: Vec<rd_core::CandidateId>,
        reply: Reply<u64>,
    },
}

/// The online check: claiming candidates and recording what it found.
// `RecordCandidateCheck` outweighs the rest of the group; every message is as large as the largest
// command, as it was with one flat enum.
#[expect(clippy::large_enum_variant)]
pub(crate) enum CollectorCheckCommand {
    ClaimCandidatesForCheck {
        ids: Vec<rd_core::CandidateId>,
        reply: Reply<Vec<rd_core::LinkCandidate>>,
    },
    RecordCandidateCheck {
        id: rd_core::CandidateId,
        result: Option<rd_core::LinkCheckResult>,
        error: Option<rd_core::CandidateMessage>,
        /// Restores the duplicate state after the check so the warning survives.
        was_duplicate: bool,
        /// The provider whose cache answered; kept only with a `cached` result (RD-130-11).
        cached_by: Option<String>,
        /// What the LinkFilter rules did with the link afterwards (RD-1310-01).
        reply: Reply<crate::link_filter_check::CheckFiltered>,
    },
    MarkCandidateUnsupported {
        id: rd_core::CandidateId,
        message: rd_core::CandidateMessage,
        /// The provider whose cache holds the file although no check source exists.
        cached_by: Option<String>,
        reply: Reply<()>,
    },
    SetCandidateFileName {
        id: rd_core::CandidateId,
        file_name: String,
        reply: Reply<rd_core::LinkCandidate>,
    },
}

/// Mirror groups: the preference, a pinned link and a dissolved group.
pub(crate) enum CollectorMirrorsCommand {
    /// Stores the standing mirror preference and re-chooses every group under it (RD-110-19).
    SetMirrorPreference {
        preference: rd_core::MirrorPreference,
        reply: Reply<()>,
    },
    /// Pins one candidate as its group's chosen mirror, or releases that pin.
    ///
    /// `false` means the link is in no mirror group, which the REST layer refuses.
    SetMirrorPin {
        id: rd_core::CandidateId,
        pinned: bool,
        reply: Reply<bool>,
    },
    /// Takes a proposed mirror group apart and records that its links differ (RD-110-34).
    DissolveMirrorGroup {
        id: rd_core::CandidateId,
        reply: Reply<crate::MirrorDissolve>,
    },
}

/// Handing a package over to the queue.
pub(crate) enum CollectorEnqueueCommand {
    ClaimPackageForEnqueue {
        id: rd_core::CollectorPackageId,
        only: Option<Vec<rd_core::CandidateId>>,
        reply: Reply<Vec<(rd_core::LinkCandidate, rd_core::LinkCandidateState)>>,
    },
    FinishPackageEnqueue {
        id: rd_core::CollectorPackageId,
        success: bool,
        restore: Vec<(rd_core::CandidateId, rd_core::LinkCandidateState)>,
        reply: Reply<()>,
    },
}

/// Lets a facade method hand `writer::request` the command of a group as it is.
macro_rules! wrap_collector_commands {
    ($($variant:ident($command:ident)),* $(,)?) => {
        $(
            impl From<$command> for super::WriterCommand {
                fn from(command: $command) -> Self {
                    Self::Collector(CollectorCommand::$variant(command))
                }
            }
        )*
    };
}

wrap_collector_commands! {
    CandidateFields(CandidateFieldsCommand),
    Intake(CollectorIntakeCommand),
    Order(CollectorOrderCommand),
    Check(CollectorCheckCommand),
    Mirrors(CollectorMirrorsCommand),
    Enqueue(CollectorEnqueueCommand),
}
