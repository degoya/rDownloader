//! The one removal path and the reset: a row leaves the queue with its torrent, an active file
//! is cancelled first and given a moment to let go (RD-1280-08 split it from the handlers).

use super::*;

/// Discards a file's data and queues it again from zero.
///
/// A torrent additionally leaves the persisted librqbit session, because a handle that still
/// knows the old pieces would resume them instead of fetching the data again.
pub(crate) async fn reset_download_file(
    state: &AppState,
    id: DownloadId,
    delete_completed_files: bool,
) -> anyhow::Result<()> {
    state.scheduler.reset(id, delete_completed_files).await?;
    state.queue.torrent.forget(id).await;
    Ok(())
}

/// Removes one queue row, and with it the row's torrent from the engine session.
///
/// The one removal path: the single `DELETE`, the bulk action, package deletion — and through
/// that auto-remove, the SABnzbd and qBittorrent compatibility APIs and MCP — all end here.
/// Only the single `DELETE` used to forget the torrent, so a torrent removed any other way
/// stayed in the persisted librqbit session and had its files created again on every start
/// (RD-120-68). The torrent is located first because its info hash is stored on the row.
/// The payload stays on disk, as for every other kind of download.
pub(crate) async fn remove_download(state: &AppState, id: DownloadId) -> anyhow::Result<()> {
    remove_download_discarding(state, id, Discard::Nothing).await
}

/// What a removal deletes from disk besides the staging file, which always goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Discard {
    /// The data stays where it is.
    Nothing,
    /// What an unfinished file wrote outside staging: tool fragments beside the target, an
    /// unfinished torrent's files (RD-180-21).
    Unfinished,
    /// That, and the finished payload in the package folder.
    All,
}

/// [`remove_download`], and the data `discard` names goes first. Data first, row last — a
/// crash in between leaves a row that knows less data, never data that no row knows. The
/// caller decides what counts as unfinished.
async fn remove_download_discarding(
    state: &AppState,
    id: DownloadId,
    discard: Discard,
) -> anyhow::Result<()> {
    let torrent = state.queue.torrent.locate(id).await;
    // A seed holds its files open, and Windows refuses to delete an open file: a seeding
    // torrent leaves the engine before its files go (RD-1540-06). No worker runs a seed, so
    // nothing is cut off; the scheduler below refuses a row that works.
    if discard != Discard::Nothing
        && state
            .database
            .get_download(id)
            .await?
            .is_some_and(|file| file.state == rd_core::DownloadState::Seeding)
    {
        state.queue.torrent.discard_located(torrent.clone()).await;
    }
    match discard {
        Discard::Nothing => {}
        Discard::Unfinished => state.scheduler.discard_partial(id).await?,
        Discard::All => state.scheduler.discard_all(id).await?,
    }
    if discard != Discard::Nothing {
        state.queue.torrent.discard_located(torrent.clone()).await;
    }
    state.scheduler.remove(id).await?;
    state.queue.torrent.forget_located(torrent).await;
    Ok(())
}

/// How often, and how far apart, a removal is tried again while a cancelled worker lets go.
pub(super) const CANCEL_WAIT_ROUNDS: usize = 25;
pub(super) const CANCEL_WAIT_STEP: std::time::Duration = std::time::Duration::from_millis(200);

/// Cancels an active file first and waits briefly for its token to clear before removal.
///
/// `discard` as in [`remove_download_discarding`].
pub(crate) async fn remove_with_cancel(
    state: &AppState,
    id: DownloadId,
    discard: Discard,
) -> anyhow::Result<()> {
    if cancel_if_running(state, id).await? {
        for _ in 0..CANCEL_WAIT_ROUNDS {
            tokio::time::sleep(CANCEL_WAIT_STEP).await;
            if remove_download_discarding(state, id, discard).await.is_ok() {
                return Ok(());
            }
        }
    }
    remove_download_discarding(state, id, discard).await
}

/// Cancels the file when something works on it; answers whether it did.
pub(super) async fn cancel_if_running(state: &AppState, id: DownloadId) -> anyhow::Result<bool> {
    let running = state
        .database
        .get_download(id)
        .await?
        .is_some_and(|current| {
            matches!(
                current.state,
                rd_core::DownloadState::Resolving
                    | rd_core::DownloadState::Downloading
                    | rd_core::DownloadState::Verifying
                    | rd_core::DownloadState::Repairing
                    | rd_core::DownloadState::Extracting
            )
        });
    if running {
        state.scheduler.cancel(id).await?;
    }
    Ok(running)
}
