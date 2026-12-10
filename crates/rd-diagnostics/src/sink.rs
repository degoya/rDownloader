//! Drains the capture channel into the database and keeps the store within retention, together
//! with the persisted events and the expired sessions (DB-09) and the download history
//! (RD-1100-04).
//!
//! Records are written in batches — one writer command per batch — so a chatty minute costs
//! the serialized writer a handful of transactions rather than a thousand. The sweep reads the
//! retention settings on every run, because a person who lowers them expects the store to
//! shrink without a restart, and deletes in bounded steps with a yield between them: the
//! writer serves queue mutations in the gaps, which is what "deletion never blocks the queue"
//! means in practice.

use std::time::Duration;

use anyhow::Result;
use rd_core::{
    AuditRetentionSettings, HistoryRetentionSettings, LogRetentionSettings, SignedDuration,
    Timestamp,
};
use rd_db::{Database, NewLogRecord, PruneReport};
use tokio::{sync::oneshot, task::JoinHandle, time::Instant};

use crate::capture::LogStream;

/// Records per writer command.
pub(crate) const FLUSH_BATCH: usize = 200;
/// How long a record waits in the buffer at most; an empty buffer waits for nothing.
pub const FLUSH_INTERVAL: Duration = Duration::from_millis(250);
/// How often the sweep runs regardless of traffic.
pub(crate) const SWEEP_INTERVAL: Duration = Duration::from_secs(60);
/// A sweep also runs after this many records since the last one.
pub(crate) const SWEEP_AFTER_RECORDS: u64 = 2_000;
/// Rows one prune command removes at most.
pub const PRUNE_BATCH: u64 = 2_000;
/// Audit rows one prune command removes at most. Smaller than the log batch on purpose: the
/// audit log is orders of magnitude quieter, so a sweep has little to do and there is no
/// reason for it to hold the writer for as long.
pub(crate) const AUDIT_PRUNE_BATCH: u64 = 500;

/// Starts the sink. It ends when every sender is gone or when [`LogSink::finish`] asks it to.
pub fn spawn(stream: LogStream, database: Database) -> LogSink {
    let (stop, stopped) = oneshot::channel();
    LogSink {
        stop,
        task: tokio::spawn(run(stream, database, stopped)),
    }
}

/// The running sink, kept by whoever stops the service so the last lines of the stop reach
/// the store.
pub struct LogSink {
    stop: oneshot::Sender<()>,
    task: JoinHandle<()>,
}

impl LogSink {
    /// Stores what the channel holds right now and ends the sink, waiting at most `within`.
    /// Answers whether the sink finished in that time. Records captured after this call stay
    /// on stderr only.
    pub async fn finish(self, within: Duration) -> bool {
        // A sink that already ended has nothing left to store.
        let _ = self.stop.send(());
        tokio::time::timeout(within, self.task).await.is_ok()
    }
}

async fn run(mut stream: LogStream, database: Database, mut stop: oneshot::Receiver<()>) {
    let mut buffer: Vec<NewLogRecord> = Vec::with_capacity(FLUSH_BATCH);
    let mut since_sweep = 0u64;
    // Armed by the first record into an empty buffer and cleared by the flush (RD-1560-23): a
    // four-times-a-second tick woke the task all day to find nothing to write.
    let mut flush_at: Option<Instant> = None;
    let mut sweep_tick = tokio::time::interval(SWEEP_INTERVAL);
    sweep_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    // A `LogSink` dropped without `finish` closes the stop channel; the sink then keeps
    // running until the senders are gone, as it did before there was a way to stop it.
    let mut stop_open = true;
    loop {
        tokio::select! {
            asked = &mut stop, if stop_open => {
                if asked.is_ok() {
                    buffer.extend(stream.drain_ready());
                    flush(&database, &mut buffer).await;
                    return;
                }
                stop_open = false;
            }
            received = stream.receiver.recv() => match received {
                Some(record) => {
                    buffer.push(record);
                    if flush_at.is_none() {
                        flush_at = Some(Instant::now() + FLUSH_INTERVAL);
                    }
                    if buffer.len() >= FLUSH_BATCH {
                        since_sweep += flush(&database, &mut buffer).await;
                        flush_at = None;
                    }
                }
                None => {
                    flush(&database, &mut buffer).await;
                    return;
                }
            },
            // Without a deadline the branch is off; the sleep it builds is never polled.
            () = tokio::time::sleep_until(flush_at.unwrap_or_else(Instant::now)),
                if flush_at.is_some() =>
            {
                since_sweep += flush(&database, &mut buffer).await;
                flush_at = None;
            }
            _ = sweep_tick.tick() => {
                sweep(&database).await;
                since_sweep = 0;
            }
        }
        if since_sweep >= SWEEP_AFTER_RECORDS {
            sweep(&database).await;
            since_sweep = 0;
        }
    }
}

/// Writes the buffer and empties it; a failed write is reported once and the records are
/// dropped rather than retried, because a store that cannot be written must not grow a
/// backlog in memory that the next failure doubles.
async fn flush(database: &Database, buffer: &mut Vec<NewLogRecord>) -> u64 {
    if buffer.is_empty() {
        return 0;
    }
    let batch = std::mem::take(buffer);
    match database.append_log_records(batch).await {
        Ok(stored) => stored,
        Err(error) => {
            tracing::warn!(%error, "could not store log records");
            0
        }
    }
}

/// One retention sweep against the settings as they are now, for the log, the audit log and the
/// download history.
///
/// The audit log is swept here rather than in a task of its own: it shares the settings read
/// and the writer, it needs the same "bounded batches with a yield between them" rule, and a
/// second timer would only add a second way for the writer to be busy.
async fn sweep(database: &Database) {
    sweep_history(database).await;
    let settings: LogRetentionSettings = match database.service_settings_or_default().await {
        Ok(settings) => settings,
        Err(error) => {
            tracing::warn!(%error, "could not read log retention settings");
            return;
        }
    };
    if let Err(error) = prune(database, &settings).await {
        tracing::warn!(%error, "log retention sweep failed");
    }
    let audit: AuditRetentionSettings = match database.service_settings_or_default().await {
        Ok(settings) => settings,
        Err(error) => {
            tracing::warn!(%error, "could not read audit retention settings");
            return;
        }
    };
    if let Err(error) = prune_audit(database, &audit).await {
        tracing::warn!(%error, "audit retention sweep failed");
    }
    let history: HistoryRetentionSettings = match database.service_settings_or_default().await {
        Ok(settings) => settings,
        Err(error) => {
            tracing::warn!(%error, "could not read download history retention settings");
            return;
        }
    };
    if let Err(error) = prune_download_history(database, &history).await {
        tracing::warn!(%error, "download history retention sweep failed");
    }
}

/// Applies the download history's retention (RD-1100-04). Returns the entries removed.
///
/// One writer command: the history holds at most the retention's cap of small rows, so there
/// is no backlog to work off in steps.
pub async fn prune_download_history(
    database: &Database,
    settings: &HistoryRetentionSettings,
) -> Result<u64> {
    let older_than = Timestamp::now()
        - SignedDuration::from_hours(24 * i64::from(settings.history_retention_days));
    database
        .prune_download_history(u64::from(settings.history_retention_entries), older_than)
        .await
}

/// The two tables nothing else keeps small while the service runs (DB-09): persisted events
/// past their retention, deleted in bounded batches, and sessions past their grace period.
/// Both used to be swept only at start, so a service that ran for months kept every one.
async fn sweep_history(database: &Database) {
    if let Err(error) = database.purge_old_events().await {
        tracing::warn!(%error, "event retention sweep failed");
    }
    let purged = match database.session_limits().await {
        Ok(limits) => database.purge_expired_sessions(limits).await,
        Err(error) => Err(error),
    };
    if let Err(error) = purged {
        tracing::warn!(%error, "session retention sweep failed");
    }
}

/// Applies the audit retention in bounded steps until nothing is over the cap. Returns the
/// rows removed.
///
/// A record is removed *whole* — the table has no update path at all (migration `0079`
/// aborts one), so "retention" here can only mean deleting old rows and never editing them.
pub(crate) async fn prune_audit(
    database: &Database,
    settings: &AuditRetentionSettings,
) -> Result<u64> {
    let older_than = Timestamp::now()
        - SignedDuration::from_hours(24 * i64::from(settings.audit_retention_days));
    in_batches(|| {
        database.prune_audit_records(
            u64::from(settings.audit_retention_records),
            Some(older_than),
            AUDIT_PRUNE_BATCH,
        )
    })
    .await
}

/// Applies the retention in bounded steps until nothing is over the cap. Returns the rows
/// removed.
pub async fn prune(database: &Database, settings: &LogRetentionSettings) -> Result<u64> {
    let older_than =
        Timestamp::now() - SignedDuration::from_hours(24 * i64::from(settings.log_retention_days));
    in_batches(|| {
        database.prune_log_records(
            u64::from(settings.log_retention_records),
            Some(older_than),
            PRUNE_BATCH,
        )
    })
    .await
}

/// Runs bounded prune steps until nothing is over the cap. Returns the rows removed.
async fn in_batches<Step, Pruned>(mut step: Step) -> Result<u64>
where
    Step: FnMut() -> Pruned,
    Pruned: Future<Output = Result<PruneReport>>,
{
    let mut removed = 0u64;
    loop {
        let report = step().await?;
        removed += report.deleted;
        if report.remaining_over_cap == 0 {
            return Ok(removed);
        }
        // Let the writer serve whoever was waiting before the next batch.
        tokio::task::yield_now().await;
    }
}

/// Stores whatever the channel holds right now. What the running sink does on a tick, for
/// callers that need the store current at a known point — tests, mostly.
#[cfg(any(test, feature = "test-support"))]
pub async fn drain_now(stream: &mut LogStream, database: &Database) -> Result<u64> {
    let records = stream.drain_ready();
    if records.is_empty() {
        return Ok(0);
    }
    database.append_log_records(records).await
}
