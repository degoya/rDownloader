//! One connection fetching one chunk: request, resume position, then the body.

use std::{sync::Arc, time::Duration};

use rd_files::PartFile;
use rd_limits::ScopedLimiter;
use tokio_util::sync::CancellationToken;
use url::Url;

use crate::{
    ChunkSpec, QueryCredential, TransferClient,
    hostlimit::HostLimits,
    pace::{Answered, FilePace, StreamPace},
    query_credential::{Answer, send},
    transform::StreamTransform,
};

use super::{
    CheckpointSink, DownloadOutcome, HttpDownloadError, ReplayPayload,
    failure::{is_connection_refused, network_failure, stalled},
    write::{Body, Written},
};

#[derive(Clone)]
pub(super) struct Worker {
    pub(super) client: TransferClient,
    pub(super) limiter: ScopedLimiter,
    /// Shared across every transfer, so one host sees one budget.
    pub(super) hosts: HostLimits,
    /// Whether this worker's chunk is the whole file.
    pub(super) covers_whole_file: bool,
    pub(super) part: PartFile,
    pub(super) checkpoints: Arc<dyn CheckpointSink>,
    pub(super) cancellation: CancellationToken,
    pub(super) url: Url,
    pub(super) validator: Option<String>,
    /// Length of the file this transfer was planned for; a described range naming another
    /// one is a different file (TR-01).
    pub(super) total_bytes: Option<u64>,
    pub(super) require_range: bool,
    pub(super) headers: Arc<Vec<(String, String)>>,
    pub(super) method: rd_core::ReplayMethod,
    pub(super) body: Option<ReplayPayload>,
    pub(super) approved_origins: Arc<Vec<String>>,
    pub(super) captured_user_agent: Option<String>,
    /// How this stream's bytes become the file. `None` for every ordinary download.
    pub(super) transform: Option<Arc<StreamTransform>>,
    /// Finished provider-chunk MACs, shared with every other worker of this file.
    pub(super) macs: Arc<std::sync::Mutex<std::collections::BTreeMap<usize, [u8; 16]>>>,
    /// How long the server may send nothing, before its answer and within the body
    /// ([`super::STALL_TIMEOUT`]).
    pub(super) stall: Duration,
    /// The account's credential for the addresses that may carry it.
    pub(super) query: Option<Arc<QueryCredential>>,
    /// Where the pace of this file is noted.
    pub(super) pace: Option<FilePace>,
}

impl Worker {
    /// Fetches `chunk`, whose recorded offset moves on when its connection is replaced.
    pub(super) async fn run(
        self,
        chunk: &mut ChunkSpec,
    ) -> Result<DownloadOutcome, HttpDownloadError> {
        let query = self.query.clone();
        let outcome = self.fetch(chunk).await;
        // A failure may quote a header the server sent, and a server may repeat what it got.
        match query {
            Some(query) => outcome.map_err(|error| query.scrub(error)),
            None => outcome,
        }
    }

    async fn fetch(self, chunk: &mut ChunkSpec) -> Result<DownloadOutcome, HttpDownloadError> {
        if self.cancellation.is_cancelled() {
            return Ok(DownloadOutcome::Paused);
        }
        // One slot per host, held until this body is drained. Four chunks of one file and
        // several files of one hoster would otherwise open as many connections at once as
        // the queue happens to have work, which is what makes a hoster start answering
        // with throttle pages instead of bytes.
        let _slot = tokio::select! {
            () = self.cancellation.cancelled() => return Ok(DownloadOutcome::Paused),
            slot = self.hosts.acquire(&self.url) => slot,
        };
        let mut opened = self.open(chunk).await?;
        while let Some((mut body, position)) = opened {
            match self.write_body(chunk, &mut body, position, false).await? {
                Written::Complete => return Ok(DownloadOutcome::Complete),
                Written::Paused => break,
                Written::Slow(recorded) => {
                    chunk.committed = recorded;
                    opened = self.reopen(body, recorded, chunk).await?;
                }
            }
        }
        Ok(DownloadOutcome::Paused)
    }

    /// Gives up the slow connection of `body` and asks for `chunk` on a new one, from its
    /// recorded offset `position` and at the same address (RD-1710-03). The caller keeps the
    /// connection's slot or seat, so the server never sees one more than before.
    pub(super) async fn reopen(
        &self,
        body: Body,
        position: u64,
        chunk: &ChunkSpec,
    ) -> Result<Option<(Body, u64)>, HttpDownloadError> {
        let Some(replacement) = body.pace.replacement() else {
            // Given up while the last bytes were written: the old connection goes on.
            return Ok(Some((body, position)));
        };
        // The old connection is closed before anything else is asked for.
        drop(body);
        if let Err(error) = self.client.renew(replacement.began).await {
            tracing::warn!(%error, "no new client for a slow connection; it goes on with the old one");
        }
        let waits = replacement.waits();
        for (round, wait) in (1..).zip(waits) {
            tokio::select! {
                () = self.cancellation.cancelled() => return Ok(None),
                () = tokio::time::sleep(wait) => {}
            }
            let mut turn = tokio::select! {
                () = self.cancellation.cancelled() => return Ok(None),
                turn = replacement.turn() => turn,
            };
            // Another request of the same connection asked in this round, for all of them.
            if *turn >= round {
                continue;
            }
            let error = match self.open(chunk).await {
                Ok(Some((body, position))) => {
                    replacement.opened(&body.pace);
                    return Ok(Some((body, position)));
                }
                Ok(None) => return Ok(None),
                Err(error) => error,
            };
            if error.refuses_the_link() {
                *turn = waits.len();
                // The refusal answers a question only this replacement asked. It says nothing of
                // the file or the account, so it is no more than a connection that broke: the
                // queue goes on from the recorded offset as after any other.
                replacement.refused();
                let error = match &self.query {
                    Some(query) => query.scrub(error),
                    None => error,
                };
                tracing::warn!(%error, "the server did not continue a file on a new connection");
                return Err(not_continued());
            }
            // The server may count the old connection for some seconds after its end, and a
            // network may be gone for a moment. Any other answer names its own time.
            let again = is_connection_refused(&error) || !error.is_an_answer();
            *turn = if again { round } else { waits.len() };
            if *turn >= waits.len() {
                replacement.failed();
                return Err(error);
            }
        }
        Err(not_continued())
    }

    /// Asks for `chunk` and checks the answer; the body and the offset it starts at, or `None`
    /// when the transfer is stopped meanwhile. The caller holds the connection's slot.
    pub(super) async fn open(
        &self,
        chunk: &ChunkSpec,
    ) -> Result<Option<(Body, u64)>, HttpDownloadError> {
        let builder = self.build_request(chunk);
        // A server that accepted the connection and never answers held the file and this
        // host slot for good, and a pause waited for that answer (RD-1560-04).
        let answer = tokio::select! {
            () = self.cancellation.cancelled() => return Ok(None),
            sent = tokio::time::timeout(self.stall, send(self.query.as_deref(), builder)) => {
                match sent {
                    Ok(sent) => sent?,
                    Err(_) => return Err(stalled("the server sent no answer")),
                }
            }
        };
        let Answer {
            response,
            url,
            from_provider,
            ..
        } = answer;
        // Before the status and the range are looked at: a provider's refusal may arrive in
        // place of any part of the file (RD-1630-08).
        let (response, head) = match &self.query {
            Some(query) => {
                let inspected = tokio::select! {
                    () = self.cancellation.cancelled() => return Ok(None),
                    inspected = query.inspect(response, from_provider, self.stall) => inspected?,
                };
                (inspected.response, inspected.head)
            }
            None => (response, bytes::Bytes::new()),
        };
        self.check_response(&response, &url)?;
        let position = self.start_position(chunk, &response)?;
        let pace = self.pace.as_ref().map_or_else(StreamPace::default, |file| {
            // Only what the server has shown to serve in parts can go on elsewhere, and only
            // where no integrity value is computed along the way.
            let replaceable = self.client.is_renewable()
                && self.require_range
                && self.transform.is_none()
                && self.method == rd_core::ReplayMethod::Get
                && response.status() == reqwest::StatusCode::PARTIAL_CONTENT;
            file.stream(Answered::of(&response, replaceable), &self.limiter)
        });
        Ok(Some((Body::new(head, response, pace), position)))
    }

    /// What an error of the HTTP library becomes, without the credential of its address.
    pub(super) fn network_failure(&self, error: reqwest::Error) -> HttpDownloadError {
        match &self.query {
            Some(query) => query.network(error),
            None => network_failure(error),
        }
    }
}

/// What a file says that has to be asked for once more, after its connection was given up.
fn not_continued() -> HttpDownloadError {
    stalled("the server did not continue the file on a new connection")
}
