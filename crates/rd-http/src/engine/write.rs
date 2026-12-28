//! The body of a response written into the part file, and the checkpoints that make it
//! durable.

use std::time::Instant;

use bytes::Bytes;
use futures_util::{StreamExt, stream::BoxStream};
use rd_core::{ChunkId, Failure, FailureKind};

use crate::{
    ChunkSpec,
    pace::{Meter, StreamPace, WaitsFor},
    transform::MacWalker,
};

use super::{
    CHECKPOINT_BYTES, CHECKPOINT_INTERVAL, HttpDownloadError, failure::stalled, worker::Worker,
};

/// How writing a body ended.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Written {
    Complete,
    Paused,
    /// The connection became slow and is to be given up; everything before this offset is
    /// recorded.
    Slow(u64),
}

/// A response's body, which may go on past the end of the chunk it was opened for.
pub(super) struct Body {
    bytes: BoxStream<'static, reqwest::Result<Bytes>>,
    /// Received already and not written yet.
    ahead: Bytes,
    /// Where the body ends, if the server described it.
    pub(super) described_end: Option<u64>,
    /// What the diagnostics and the queue learn of it.
    pub(super) pace: StreamPace,
}

impl Body {
    /// `head` is what was already read of `response`.
    pub(super) fn new(head: Bytes, response: reqwest::Response, pace: StreamPace) -> Self {
        let described_end = response
            .headers()
            .get(reqwest::header::CONTENT_RANGE)
            .and_then(|range| range.to_str().ok())
            .and_then(crate::probe::parse_content_range_end);
        Self {
            described_end,
            pace,
            bytes: response.bytes_stream().boxed(),
            ahead: head,
        }
    }

    async fn next(&mut self) -> Option<reqwest::Result<Bytes>> {
        if self.ahead.is_empty() {
            self.bytes.next().await
        } else {
            Some(Ok(std::mem::take(&mut self.ahead)))
        }
    }
}

impl Worker {
    /// Whether nothing of `chunk` is missing at `position`.
    fn is_all(&self, chunk: &ChunkSpec, position: u64) -> bool {
        chunk.end.or(self.total_bytes) == Some(position)
    }

    /// Streams the body from `position` to the end of the chunk, checkpointing on the way.
    /// With `goes_past` the body holds the chunks after this one too, and what belongs to them
    /// is left in it.
    pub(super) async fn write_body(
        &self,
        chunk: &ChunkSpec,
        body: &mut Body,
        mut position: u64,
        goes_past: bool,
    ) -> Result<Written, HttpDownloadError> {
        // Lives as long as the body, which is borrowed again for every read.
        let meter = body.pace.shared_meter();
        let meter = meter.as_ref();
        let mut checkpoint_position = position;
        let mut checkpoint_time = Instant::now();
        // One accumulator per connection. It starts at the provider chunk this worker's
        // first byte falls in, which the resume plan has already aligned to a boundary.
        let mut walker: Option<MacWalker<'_>> = self
            .transform
            .as_ref()
            .and_then(|transform| transform.mac_walker(position));
        loop {
            if goes_past && chunk.end == Some(position) {
                break;
            }
            let waiting = meter.waits(WaitsFor::Hoster);
            let next = tokio::select! {
                () = self.cancellation.cancelled() => {
                    drop(waiting);
                    self.flush(meter, chunk.id, position).await?;
                    return Ok(Written::Paused);
                }
                () = meter.asked() => {
                    drop(waiting);
                    self.flush(meter, chunk.id, position).await?;
                    if self.is_all(chunk, position) {
                        // The last byte came before the question: there is no rest to ask for.
                        break;
                    }
                    return Ok(Written::Slow(position));
                }
                next = tokio::time::timeout(self.stall, body.next()) => next,
            };
            drop(waiting);
            // A connection that went quiet without closing (RD-1560-04): what arrived is kept,
            // as a pause keeps it, and the queue retries from there.
            let Ok(next) = next else {
                self.flush(meter, chunk.id, position).await?;
                return Err(stalled("the server stopped sending data"));
            };
            let Some(bytes) = next else { break };
            let mut bytes = match bytes {
                Ok(bytes) => bytes,
                Err(error) => {
                    self.keep(meter, chunk.id, position).await?;
                    return Err(self.network_failure(error));
                }
            };
            meter.received(bytes.len());
            if goes_past && let Some(end) = chunk.end {
                let left = usize::try_from(end.saturating_sub(position)).unwrap_or(usize::MAX);
                if bytes.len() > left {
                    body.ahead = bytes.split_off(left);
                }
            }
            position = self
                .write_bytes(meter, chunk, position, &bytes, walker.as_mut())
                .await?;
            if position.saturating_sub(checkpoint_position) >= CHECKPOINT_BYTES
                || checkpoint_time.elapsed() >= CHECKPOINT_INTERVAL
            {
                self.flush(meter, chunk.id, position).await?;
                checkpoint_position = position;
                checkpoint_time = Instant::now();
            }
        }

        if let Some(end) = chunk.end
            && position != end
        {
            self.keep(meter, chunk.id, position).await?;
            return Err(HttpDownloadError::Failure(
                Failure::coded(
                    FailureKind::Transient {
                        retry_after_seconds: None,
                    },
                    "download.response_truncated",
                    format!("response ended at byte {position}, expected {end}"),
                )
                .with_param("position", position)
                .with_param("expected", end),
            ));
        }
        self.flush(meter, chunk.id, position).await?;
        Ok(Written::Complete)
    }

    /// Writes one received buffer at `position` and returns the position after it.
    async fn write_bytes(
        &self,
        meter: &Meter,
        chunk: &ChunkSpec,
        position: u64,
        bytes: &[u8],
        walker: Option<&mut MacWalker<'_>>,
    ) -> Result<u64, HttpDownloadError> {
        if let Some(end) = chunk.end
            && position.saturating_add(bytes.len() as u64) > end
        {
            return Err(HttpDownloadError::RemoteChanged);
        }
        {
            let _waiting = meter.waits(WaitsFor::Limit);
            self.limiter.acquire(bytes.len()).await?;
        }
        // The transform runs here and nowhere else: the buffer is already allocated and
        // the offset it belongs at is already known, so decryption costs one pass over
        // bytes that were about to be copied anyway -- no second read, no second file.
        let mut plain = bytes.to_vec();
        if let Some(transform) = &self.transform {
            transform.apply(position, &mut plain);
        }
        let written = plain.len();
        let finished = match walker {
            Some(walker) => walker.feed(position, &plain)?,
            None => Vec::new(),
        };
        {
            let _waiting = meter.waits(WaitsFor::Drive);
            self.part
                .write_at(position, plain)
                .await
                .map_err(HttpDownloadError::Local)?;
        }
        meter.wrote(written);
        let position = position + written as u64;
        // Bytes are on disk and the database does not know it yet. The narrowest and most
        // dangerous window in the whole engine: a resume that trusts the file length here
        // would count bytes nothing ever confirmed.
        rd_core::failpoint!("http.after_chunk_write", || {
            HttpDownloadError::Failure(
                Failure::coded(
                    FailureKind::Transient {
                        retry_after_seconds: None,
                    },
                    "download.crash_point",
                    "crash point: http.after_chunk_write",
                )
                .with_param("point", "http.after_chunk_write"),
            )
        });
        self.record_macs(finished).await?;
        Ok(position)
    }

    /// Records the provider-chunk MACs one buffer finished.
    async fn record_macs(&self, finished: Vec<(usize, [u8; 16])>) -> Result<(), HttpDownloadError> {
        for (index, mac) in finished {
            // Computed but not yet written down. A restart that trusted the byte
            // checkpoint alone here would skip the chunk and never account for it,
            // which is why the resume plan rewinds to the last *recorded* MAC.
            rd_core::failpoint!("http.after_chunk_mac", || {
                HttpDownloadError::Failure(
                    Failure::coded(
                        FailureKind::Transient {
                            retry_after_seconds: None,
                        },
                        "download.crash_point",
                        "crash point: http.after_chunk_mac",
                    )
                    .with_param("point", "http.after_chunk_mac"),
                )
            });
            self.checkpoints
                .commit_chunk_mac(index as u64, mac)
                .await
                .map_err(HttpDownloadError::Internal)?;
            self.macs
                .lock()
                .map_err(|_| anyhow::anyhow!("mac state"))?
                .insert(index, mac);
        }
        Ok(())
    }

    /// Makes what arrived before a connection broke durable and records it, so the next attempt or
    /// the next source goes on from there (RD-1650-18).
    ///
    /// Only for a server that serves parts of the file, and not for a `POST`, which is not asked
    /// for the rest: nothing could be continued there, and the next attempt simply starts over.
    async fn keep(
        &self,
        meter: &Meter,
        chunk_id: ChunkId,
        position: u64,
    ) -> Result<(), HttpDownloadError> {
        if !self.require_range || self.method == rd_core::ReplayMethod::Post {
            return Ok(());
        }
        self.sync(meter).await?;
        self.checkpoints.keep(chunk_id, position).await?;
        Ok(())
    }

    async fn flush(
        &self,
        meter: &Meter,
        chunk_id: ChunkId,
        position: u64,
    ) -> Result<(), HttpDownloadError> {
        self.sync(meter).await?;
        self.checkpoints.commit(chunk_id, position).await?;
        // Recorded. A restart must resume at exactly this offset, re-fetching nothing.
        rd_core::failpoint!("http.after_db_checkpoint", || {
            HttpDownloadError::Failure(
                Failure::coded(
                    FailureKind::Transient {
                        retry_after_seconds: None,
                    },
                    "download.crash_point",
                    "crash point: http.after_db_checkpoint",
                )
                .with_param("point", "http.after_db_checkpoint"),
            )
        });
        Ok(())
    }

    /// Makes everything written so far durable.
    async fn sync(&self, meter: &Meter) -> Result<(), HttpDownloadError> {
        let waiting = meter.waits(WaitsFor::Drive);
        self.part
            .sync_data()
            .await
            .map_err(HttpDownloadError::Local)?;
        drop(waiting);
        // Durable on disk, not yet recorded. A restart here must resume from the *older*
        // checkpoint and rewrite the tail — never assume the sync implies the commit.
        rd_core::failpoint!("http.after_part_sync", || {
            HttpDownloadError::Failure(
                Failure::coded(
                    FailureKind::Transient {
                        retry_after_seconds: None,
                    },
                    "download.crash_point",
                    "crash point: http.after_part_sync",
                )
                .with_param("point", "http.after_part_sync"),
            )
        });
        Ok(())
    }
}
