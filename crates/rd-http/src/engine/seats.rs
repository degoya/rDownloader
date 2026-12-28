//! A file whose connections take the seats of its account (RD-1690-02): as many tasks as chunks
//! are left, each waiting for a seat, and a chunk chosen only once a seat is there.
//!
//! While the account is full, a connection asks for the chunks behind its own as well and goes on
//! with them on the same answer, as long as no other connection took them and no other file waits
//! for a seat. A hoster that counts a connection for some seconds after its end would otherwise
//! refuse the next one at the end of every chunk. The recorded chunks stay as they were planned.

use std::sync::{Arc, Mutex, PoisonError};

use tokio::task::JoinSet;

use crate::{AccountGate, ChunkSpec, wind_down::wind_down};

use super::{
    DownloadOutcome, HttpDownloadError,
    failure::is_connection_refused,
    worker::Worker,
    write::{Body, Written},
};

/// The chunks of one file that no connection has taken yet.
#[derive(Debug, Default)]
struct Left {
    /// In the order of the file.
    chunks: Vec<ChunkSpec>,
    /// Where the chunks end that are being fetched.
    fetched_to: Vec<u64>,
}

#[derive(Debug, Default)]
pub(super) struct Chunks {
    left: Mutex<Left>,
}

/// Whether nothing of `chunk` is there yet, so that a connection may run into it.
fn untouched(chunk: &ChunkSpec) -> bool {
    chunk.committed == chunk.start
}

impl Chunks {
    pub(super) fn new(mut chunks: Vec<ChunkSpec>) -> Self {
        chunks.sort_by_key(|chunk| chunk.start);
        Self {
            left: Mutex::new(Left {
                chunks,
                fetched_to: Vec::new(),
            }),
        }
    }

    fn with<T>(&self, apply: impl FnOnce(&mut Left) -> T) -> T {
        apply(&mut self.left.lock().unwrap_or_else(PoisonError::into_inner))
    }

    fn len(&self) -> usize {
        self.with(|left| left.chunks.len())
    }

    /// The chunk for a new connection: the first one no running connection is about to reach,
    /// else the middle of the longest row one of them is about to run into.
    fn take(&self) -> Option<ChunkSpec> {
        self.with(|left| {
            let mut longest = (0, 0);
            let mut from = 0;
            while from < left.chunks.len() {
                let mut to = from + 1;
                while to < left.chunks.len()
                    && untouched(&left.chunks[to])
                    && left.chunks[to - 1].end == Some(left.chunks[to].start)
                {
                    to += 1;
                }
                let first = &left.chunks[from];
                if !(untouched(first) && left.fetched_to.contains(&first.start)) {
                    longest = (from, 1);
                    break;
                }
                if to - from > longest.1 {
                    longest = (from + (to - from) / 2, to - from);
                }
                from = to;
            }
            (longest.1 > 0).then(|| left.remove(longest.0))
        })
    }

    /// The chunk that begins where `chunk` ends, for the connection that fetched it and whose
    /// answer reaches to `answered`.
    fn take_next(&self, chunk: &ChunkSpec, answered: Option<u64>) -> Option<ChunkSpec> {
        self.with(|left| {
            let index = left.chunks.iter().position(|next| {
                Some(next.start) == chunk.end
                    && untouched(next)
                    && next.end.is_some()
                    && next.end <= answered
            })?;
            Some(left.remove(index))
        })
    }

    /// The end of the row of untaken chunks behind `chunk`, its own end without one.
    fn row_end(&self, chunk: &ChunkSpec) -> Option<u64> {
        self.with(|left| {
            let mut end = chunk.end;
            for next in &left.chunks {
                if Some(next.start) == end && untouched(next) && next.end.is_some() {
                    end = next.end;
                }
            }
            end
        })
    }

    fn put_back(&self, chunk: ChunkSpec) {
        self.with(|left| {
            left.done(&chunk);
            let at = left
                .chunks
                .partition_point(|other| other.start < chunk.start);
            left.chunks.insert(at, chunk);
        });
    }

    fn done(&self, chunk: &ChunkSpec) {
        self.with(|left| left.done(chunk));
    }
}

impl Left {
    fn remove(&mut self, index: usize) -> ChunkSpec {
        let chunk = self.chunks.remove(index);
        self.fetched_to.extend(chunk.end);
        chunk
    }

    fn done(&mut self, chunk: &ChunkSpec) {
        self.fetched_to.retain(|end| Some(*end) != chunk.end);
    }
}

/// How far the answer goes: the server may send less than it was asked for.
fn reach(asked: &ChunkSpec, body: &Body) -> Option<u64> {
    match (asked.end, body.described_end) {
        (Some(asked), Some(described)) => Some(asked.min(described)),
        (asked, _) => asked,
    }
}

/// Fetches `chunks`; `worker` is what every connection is made of.
pub(super) async fn run(
    worker: &Worker,
    account: &AccountGate,
    chunks: Chunks,
) -> Result<DownloadOutcome, HttpDownloadError> {
    let connections = chunks.len();
    let chunks = Arc::new(chunks);
    let mut tasks = JoinSet::new();
    for _ in 0..connections {
        let (worker, account) = (worker.clone(), account.clone());
        let chunks = Arc::clone(&chunks);
        tasks.spawn(async move {
            let outcome = connection(&worker, &account, &chunks).await;
            // A failure may quote a header the server sent, and a server may repeat what it got.
            match &worker.query {
                Some(query) => outcome.map_err(|error| query.scrub(error)),
                None => outcome,
            }
        });
    }
    while let Some(ended) = tasks.join_next().await {
        let outcome = match ended {
            Ok(Ok(DownloadOutcome::Complete)) => continue,
            Ok(outcome) => outcome,
            Err(error) => Err(anyhow::Error::new(error).into()),
        };
        wind_down(&mut tasks, &worker.cancellation).await;
        return outcome;
    }
    Ok(DownloadOutcome::Complete)
}

/// One connection after the other until no chunk is left.
async fn connection(
    worker: &Worker,
    account: &AccountGate,
    chunks: &Chunks,
) -> Result<DownloadOutcome, HttpDownloadError> {
    'seats: loop {
        let entered = tokio::select! {
            () = worker.cancellation.cancelled() => return Ok(DownloadOutcome::Paused),
            entered = account.enter(&worker.hosts, &worker.url, || chunks.len() > 0) => entered?,
        };
        let Some(mut seat) = entered else {
            return Ok(DownloadOutcome::Complete);
        };
        let Some(mut chunk) = chunks.take() else {
            seat.unused();
            continue;
        };
        // An integrity value computed on the way needs a connection for each chunk.
        let mut asked = chunk.clone();
        if worker.require_range && worker.transform.is_none() && account.is_full() {
            asked.end = chunks.row_end(&chunk);
        }
        let (mut body, mut position) = match worker.open(&asked).await {
            Ok(Some(opened)) => opened,
            Ok(None) => return Ok(DownloadOutcome::Paused),
            Err(error) if is_connection_refused(&error) => {
                seat.refused();
                drop(seat);
                chunks.put_back(chunk);
                if account.asks_on() {
                    // The file goes on with what it has; the account's book says when somebody
                    // asks again.
                    continue;
                }
                return Err(error);
            }
            Err(error) => return Err(error),
        };
        seat.accepted();
        let goes_past = asked.end != chunk.end;
        let mut reaches = reach(&asked, &body);
        loop {
            match worker
                .write_body(&chunk, &mut body, position, goes_past)
                .await?
            {
                Written::Complete => {}
                Written::Paused => return Ok(DownloadOutcome::Paused),
                // The seat stays taken: the new connection sits where the old one sat.
                Written::Slow(recorded) => {
                    chunk.committed = recorded;
                    asked.start = chunk.start;
                    asked.committed = recorded;
                    match worker.reopen(body, recorded, &asked).await {
                        Ok(Some(opened)) => (body, position) = opened,
                        Ok(None) => return Ok(DownloadOutcome::Paused),
                        // No place for the new one either: the chunk waits for a seat like any
                        // other, from what is recorded.
                        Err(error) if is_connection_refused(&error) => {
                            seat.not_replaced();
                            chunks.put_back(chunk);
                            if account.asks_on() {
                                continue 'seats;
                            }
                            return Err(error);
                        }
                        Err(error) => return Err(error),
                    }
                    reaches = reach(&asked, &body);
                    continue;
                }
            }
            let next = (goes_past && seat.goes_on())
                .then(|| chunks.take_next(&chunk, reaches))
                .flatten();
            chunks.done(&chunk);
            let Some(next) = next else { break };
            position = next.start;
            chunk = next;
        }
        // The connection ends before its seat is free.
        drop(body);
        drop(seat);
    }
}

#[cfg(test)]
#[path = "seats_tests.rs"]
mod tests;
