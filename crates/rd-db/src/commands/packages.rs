//! The commands of `writer/packages.rs`.

use super::Reply;

/// The commands `Writer::handle_packages` applies.
pub(crate) enum PackagesCommand {
    /// Carries those fields onto the package and files an enqueue created (RD-107-02).
    CarryEnrichment {
        package_id: rd_core::PackageId,
        /// The union across the package's files, shown on the package header.
        package_fields: Vec<rd_core::EnrichmentField>,
        /// Per queue row, so a package of several releases keeps them apart.
        files: Vec<(rd_core::DownloadId, Vec<rd_core::EnrichmentField>)>,
        reply: Reply<()>,
    },
    UpdatePackages {
        ids: Vec<rd_core::PackageId>,
        change: crate::package_store::PackageChange,
        reply: Reply<Vec<rd_core::DownloadPackage>>,
    },
    RenamePackageDirectory {
        id: rd_core::PackageId,
        name: String,
        destination: String,
        reply: Reply<Option<rd_core::DownloadPackage>>,
    },
    ClearPreviousDestination {
        id: rd_core::PackageId,
        reply: Reply<()>,
    },
    /// The folder a package move is about to carry files to (RD-1580-20).
    RecordPackageMoveTarget {
        id: rd_core::PackageId,
        target: String,
        reply: Reply<()>,
    },
    /// The end of a package move (RD-1580-11); `false` when the destination changed meanwhile
    /// and the record now names `reached`.
    SettlePackageMove {
        id: rd_core::PackageId,
        reached: String,
        reply: Reply<bool>,
    },
    /// The commit of a torrent move (RD-1100-10); `false` when the package no longer names
    /// `from`.
    SwitchPackageDestination {
        id: rd_core::PackageId,
        from: String,
        to: String,
        reply: Reply<bool>,
    },
    ReorderPackages {
        ids: Vec<rd_core::PackageId>,
        reply: Reply<()>,
    },
    ReorderDownloads {
        package_id: rd_core::PackageId,
        ids: Vec<rd_core::DownloadId>,
        reply: Reply<()>,
    },
    SetPackageState {
        id: rd_core::PackageId,
        state: rd_core::PackageState,
        stage: Option<rd_core::PostprocessStage>,
        percent: Option<u8>,
        current: Option<String>,
        reply: Reply<()>,
    },
    SetPackageExtraction {
        id: rd_core::PackageId,
        result: Option<rd_core::ExtractionResult>,
        reply: Reply<()>,
    },
    /// Counts a post-processing run in or out (RD-1620-06); answers the count after it.
    ChangePostprocessAttempts {
        id: rd_core::PackageId,
        change: crate::postprocess_attempts_store::AttemptChange,
        reply: Reply<u32>,
    },
    /// Records the package's folder at an upload destination (RD-1650-22); `None` when another
    /// package has it.
    ClaimUploadFolder {
        id: rd_core::PackageId,
        place: String,
        folder: String,
        reply: Reply<Option<String>>,
    },
    /// Adds entries an unpack created in the package's folder to its record (RD-1390-07).
    RecordPackageOutputs {
        id: rd_core::PackageId,
        paths: Vec<String>,
        reply: Reply<()>,
    },
    /// Every file of the package back to `queued`, the package as the LinkGrabber handed it
    /// over (RD-1390-07); answers the reset rows.
    ResetPackage {
        id: rd_core::PackageId,
        forget_outputs: bool,
        reply: Reply<Vec<rd_core::DownloadFile>>,
    },
    /// What still keeps a finished package on the list; without anything, `remove` deletes it
    /// in the same transaction (RD-1730-05).
    SettleFinishedPackage {
        package: crate::FinishedPackage,
        remove: bool,
        reply: Reply<Option<crate::PackageHold>>,
    },
    /// Sets or removes (`None`) the package's own download limit (RD-1100-01).
    SetPackageSpeedLimit {
        id: rd_core::PackageId,
        bytes_per_second: Option<u64>,
        reply: Reply<()>,
    },
    /// Sets or removes (`None`) the moment the package's files may start from (RD-1240-14);
    /// `false` when there is no such package.
    SetPackageStartAfter {
        id: rd_core::PackageId,
        start_after: Option<rd_core::Timestamp>,
        reply: Reply<bool>,
    },
    /// Sets or removes (`None`) the package's own download window (RD-1240-30); `false` when
    /// there is no such package.
    SetPackageDownloadWindow {
        id: rd_core::PackageId,
        window: Option<rd_core::DownloadWindow>,
        reply: Reply<bool>,
    },
    /// Sets the queue's stop mark, replacing the one in force (RD-1210-02).
    SetStopMark {
        target: crate::StopMarkTarget,
        reply: Reply<crate::StopMark>,
    },
    /// Removes the stop mark; with `only`, only while it sits on that target (RD-1210-02).
    ClearStopMark {
        only: Option<crate::StopMarkTarget>,
        reply: Reply<bool>,
    },
}
