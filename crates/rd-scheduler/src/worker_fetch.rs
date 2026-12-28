//! The engine's run of an attempt: the chunks a content transform can account for, and the
//! progress recorded in the database.

use std::{collections::HashMap, ops::ControlFlow, sync::Arc};

use anyhow::Result;
use async_trait::async_trait;
use rd_core::{ChunkId, DownloadFile};
use rd_db::Database;
use rd_http::{
    CheckpointSink, DownloadEngine, DownloadOutcome, DownloadRequest, HttpDownloadError,
    TransformCheckpoint, plan_resume,
};
use tokio_util::sync::CancellationToken;

use super::super::{phases::plan_transfer, to_persisted};
use crate::SchedulerHandle;

/// What a transfer that starts over is planned from.
pub(in crate::worker) struct Replan<'a> {
    pub(in crate::worker) probe_result: &'a rd_http::ProbeResult,
    pub(in crate::worker) resolved_size: Option<rd_core::ByteCount>,
}

/// Runs the transfer. Where the server does not hand out the rest of what a broken connection
/// left, the file is fetched from its start in the same attempt (RD-1650-18).
pub(in crate::worker) async fn fetch(
    scheduler: &SchedulerHandle,
    file: &DownloadFile,
    client: rd_http::TransferClient,
    query: Option<Arc<rd_http::QueryCredential>>,
    request: DownloadRequest,
    replan: Replan<'_>,
    cancellation: CancellationToken,
) -> Result<DownloadOutcome, HttpDownloadError> {
    let again = crate::part_progress::only_kept(scheduler, file)
        .await?
        .then(|| request.clone());
    let outcome = fetch_once(
        scheduler,
        file,
        client.clone(),
        query.clone(),
        request,
        cancellation.clone(),
    )
    .await;
    let Some(mut request) = again else {
        return outcome;
    };
    let Err(error) = &outcome else {
        return outcome;
    };
    if !error.refuses_continuation()
        || !crate::part_progress::start_over_kept(scheduler, file).await?
    {
        return outcome;
    }
    if matches!(error, HttpDownloadError::RangeIgnored) {
        scheduler.host_limits().note_ranges_ignored(&request.url);
    }
    crate::part_progress::discard_part(&request.part_path).await;
    let ControlFlow::Continue((total_bytes, chunks)) =
        plan_transfer(scheduler, file, replan.probe_result, replan.resolved_size).await?
    else {
        return outcome;
    };
    request.total_bytes = total_bytes;
    request.chunks = chunks;
    if let Some(plan) = &mut request.transform {
        // The MACs went with the rows.
        plan.checkpoint = TransformCheckpoint::default();
    }
    fetch_once(scheduler, file, client, query, request, cancellation).await
}

/// Runs the transfer, checkpointing into the database.
async fn fetch_once(
    scheduler: &SchedulerHandle,
    file: &DownloadFile,
    client: rd_http::TransferClient,
    query: Option<Arc<rd_http::QueryCredential>>,
    mut request: DownloadRequest,
    cancellation: CancellationToken,
) -> Result<DownloadOutcome, HttpDownloadError> {
    let rewound = settle_transform_layout(scheduler, file, &mut request).await?;
    // The plan is final only now.
    crate::part_progress::note_plan(scheduler, file, &request.part_path)
        .await
        .map_err(HttpDownloadError::Local)?;
    // Which description the MACs this run produces belong to, so a continuation can tell its
    // own state from somebody else's.
    let mac_stream = request
        .transform
        .as_ref()
        .map(|plan| (file.id, plan.transform.fingerprint().to_owned()));
    let pace = scheduler.file_pace(file, &request.url).await;
    let engine = DownloadEngine::new(client, scheduler.scoped_limiter(file).await)
        .with_host_limits(scheduler.host_limits().clone())
        .with_account(scheduler.account_gate(file))
        .with_query_credential(query)
        .with_pace(Some(pace.clone()));
    // From here the chunks ask the limiter themselves; the dispatcher stops counting the
    // connections this file promised (RD-1130-02).
    scheduler.host_handed_over(file.id).await;
    let keeper = crate::part_progress::Keeper::new(scheduler, file, &request.part_path);
    let outcome = engine
        .download(
            request,
            Arc::new(DatabaseCheckpoint {
                database: scheduler.database.clone(),
                mac_stream,
                rewound,
                keeper,
            }),
            cancellation,
        )
        .await;
    pace.ended(crate::pace::ended(&outcome));
    if outcome.is_err() && pace.link_holds() {
        // Only the new connection was missing: the next attempt asks for no other link.
        scheduler.account_links.keep(file.id);
    }
    outcome
}

/// Brings the chunk rows to the layout a transformed file is fetched in (RD-1620-17).
///
/// The integrity value of such a file is computed in order from the provider's own chunk
/// boundaries, so the engine fetches it over one connection unless every planned chunk begins on
/// one ([`plan_resume`]). It decided that for itself while the rows kept the several chunks the
/// size alone had planned: the first of them ended long before the connection did, its row took
/// no progress from there on, and the attempt failed and began at zero every time. The same
/// decision is therefore made here first and written down, for a fresh plan and for the rows an
/// earlier version left.
///
/// Answers the recorded offset of every chunk that keeps its row and is still fetched again from
/// its last finished MAC.
async fn settle_transform_layout(
    scheduler: &SchedulerHandle,
    file: &DownloadFile,
    request: &mut DownloadRequest,
) -> Result<HashMap<ChunkId, u64>> {
    let Some(plan) = &request.transform else {
        return Ok(HashMap::new());
    };
    let resume = plan_resume(
        &plan.transform,
        request.chunks.clone(),
        &plan.checkpoint,
        request.total_bytes,
    );
    if !resume.collapsed && !resume.restarted {
        // Continued below what was recorded, on bytes the MACs of the same description vouch
        // for. The rows stay: resetting them would drop those MACs and the finished part.
        return Ok(request
            .chunks
            .iter()
            .zip(&resume.chunks)
            .filter(|(recorded, planned)| planned.committed < recorded.committed)
            .map(|(recorded, _)| (recorded.id, recorded.committed))
            .collect());
    }
    tracing::info!(
        download_id = %file.id,
        planned = request.chunks.len(),
        chunks = resume.chunks.len(),
        "the recorded chunks do not fit this file's integrity value; it is fetched from the start"
    );
    // A chunk plan is only replaced while nothing is recorded as fetched.
    scheduler.database.reset_transfer(file.id).await?;
    scheduler
        .database
        .prepare_transfer(
            file.id,
            request.total_bytes,
            request.etag.clone(),
            request.last_modified.clone(),
            resume.chunks.iter().map(to_persisted).collect(),
        )
        .await?;
    request.chunks = resume.chunks;
    Ok(HashMap::new())
}

struct DatabaseCheckpoint {
    database: Database,
    /// Which download and which transform description the chunk MACs belong to. `None` for
    /// an ordinary transfer, which produces none.
    mac_stream: Option<(rd_core::DownloadId, String)>,
    /// The offset recorded for each chunk the transform rewound, see
    /// [`settle_transform_layout`].
    rewound: HashMap<ChunkId, u64>,
    /// What broken connections left, told apart from checkpoints.
    keeper: crate::part_progress::Keeper,
}

#[async_trait]
impl CheckpointSink for DatabaseCheckpoint {
    async fn commit(&self, chunk_id: ChunkId, committed_offset: u64) -> Result<()> {
        // Bytes fetched a second time for their MAC: the row already counts them and takes no
        // offset below the one it holds. A continuation starts from the finished MACs, never
        // from this number alone, so it promises nothing that is not there.
        if self
            .rewound
            .get(&chunk_id)
            .is_some_and(|recorded| committed_offset < *recorded)
        {
            return Ok(());
        }
        self.database
            .checkpoint_chunk(chunk_id, committed_offset)
            .await
    }

    /// An offset below the recorded one, as after a rewind for the MACs, is left out there too.
    async fn keep(&self, chunk_id: ChunkId, committed_offset: u64) -> Result<()> {
        self.keeper.keep(chunk_id, committed_offset).await
    }

    async fn commit_chunk_mac(&self, index: u64, mac: [u8; 16]) -> Result<()> {
        let Some((download_id, fingerprint)) = &self.mac_stream else {
            // A run with no transform has no MAC to record; a call here would be a bug in
            // the engine rather than something to write down.
            return Ok(());
        };
        self.database
            .checkpoint_chunk_mac(*download_id, fingerprint.clone(), index, mac)
            .await
    }
}
