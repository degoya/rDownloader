//! The first step of a run: its torrent in the session.

use std::ops::ControlFlow;

use anyhow::Result;
use librqbit::AddTorrentResponse;
use rd_core::{DownloadFile, DownloadPackage, FailureKind};
use rd_scheduler::RunOutcome;
use tokio_util::sync::CancellationToken;

use super::{Added, Ended, TorrentRunner, failed, transient};

impl TorrentRunner {
    /// Adds the row's torrent to the session, or takes up the one it holds; otherwise names
    /// what ends the pass first.
    pub(super) async fn add_to_session(
        &self,
        file: &DownloadFile,
        package: &DownloadPackage,
        network: Option<&rd_scheduler::TransferNetwork>,
        cancellation: &CancellationToken,
    ) -> Result<ControlFlow<Ended, Added>> {
        let (session, generation) = match self.service.session_slot().await {
            Ok(slot) => slot,
            Err(error) => {
                return Ok(ControlFlow::Break(failed(
                    transient(120),
                    "torrent.session_failed",
                    format!("torrent session could not be started: {error:#}"),
                )));
            }
        };
        tokio::fs::create_dir_all(&package.destination).await?;
        // Paused, or restored by a restart or a rebuild: nothing to add and, for a magnet,
        // nothing to resolve again.
        match self.service.current_torrent(&session, file.id).await {
            Ok(Some((torrent_id, handle))) => {
                return Ok(ControlFlow::Continue(Added {
                    session,
                    generation,
                    torrent_id,
                    handle,
                }));
            }
            Ok(None) => {}
            Err(_) if session.cancellation_token().is_cancelled() => {
                return Ok(ControlFlow::Break(Ended::EngineReplaced));
            }
            Err(error) => {
                return Ok(ControlFlow::Break(failed(
                    transient(300),
                    "torrent.add_failed",
                    format!("{error:#}"),
                )));
            }
        }
        let request = match self.service.request_for(file, network).await {
            Ok(request) => request,
            Err(failure) => {
                return Ok(ControlFlow::Break(Ended::With(RunOutcome::Failed(failure))));
            }
        };
        let options = self
            .service
            .add_options(file.id, &package.destination)
            .await;
        let replaced = session.cancellation_token();
        let added = tokio::select! {
            biased;
            () = replaced.cancelled() => return Ok(ControlFlow::Break(Ended::EngineReplaced)),
            added = self.service.add_unless_stopped(&session, file.id, request, options, cancellation) => added,
        };
        let Some(added) = added else {
            return Ok(ControlFlow::Break(Ended::With(RunOutcome::Stopped)));
        };
        let response = match added {
            Ok(response) => response,
            Err(_) if replaced.is_cancelled() => {
                return Ok(ControlFlow::Break(Ended::EngineReplaced));
            }
            Err(error) => {
                return Ok(ControlFlow::Break(failed(
                    transient(300),
                    "torrent.add_failed",
                    format!("{error:#}"),
                )));
            }
        };
        let (torrent_id, handle) = match response {
            AddTorrentResponse::Added(id, handle) => (id, handle),
            AddTorrentResponse::AlreadyManaged(id, handle) => {
                // Another torrent's handle is never this row's: retried, and the other torrent
                // is left alone instead of being deleted as a mismatch (RD-1240-28).
                let expected = self.service.job_state(file.id).await.metadata;
                let expected = expected
                    .as_ref()
                    .map(|metadata| metadata.info_hash.as_str());
                if crate::adding::is_foreign(&handle.info_hash().as_string(), expected) {
                    return Ok(ControlFlow::Break(failed(
                        transient(30),
                        "torrent.add_failed",
                        "the session answered with another torrent",
                    )));
                }
                (id, handle)
            }
            AddTorrentResponse::ListOnly(_) => {
                return Ok(ControlFlow::Break(failed(
                    FailureKind::Permanent,
                    "torrent.add_failed",
                    "unexpected list-only response",
                )));
            }
        };
        Ok(ControlFlow::Continue(Added {
            session,
            generation,
            torrent_id,
            handle,
        }))
    }
}
