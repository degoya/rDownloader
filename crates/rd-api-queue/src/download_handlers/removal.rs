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

/// Removes one queue row, and with it the row's torrent from the engine session. The payload
/// stays on disk, as for every other kind of download.
///
/// Every removal ends here or in [`super::bulk_removal::remove_files`], its form for many
/// rows: the single `DELETE`, the bulk action, package deletion, and through that auto-remove,
/// the SABnzbd and qBittorrent compatibility APIs and MCP. Only the single `DELETE` used to
/// forget the torrent, so a torrent removed any other way stayed in the persisted librqbit
/// session and had its files created again on every start (RD-120-68).
pub(crate) async fn remove_download(state: &AppState, id: DownloadId) -> anyhow::Result<()> {
    let torrent = discard_data(state, id, Discard::Nothing).await?;
    state.scheduler.remove(id).await?;
    state.queue.torrent.forget_located(torrent).await;
    Ok(())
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
    /// What a finished torrent wrote, for the application that handed it over: nothing that is
    /// not provably the torrent's own (RD-1780-01).
    HandedOver,
}

/// Deletes the data `discard` names, ahead of the row. Data first, row last: a crash in
/// between leaves a row that knows less data, never data that no row knows. The caller decides
/// what counts as unfinished.
///
/// Answers where the row's torrent is, for the caller to forget once the row is gone: its info
/// hash is stored on the row, so it is located first.
pub(super) async fn discard_data(
    state: &AppState,
    id: DownloadId,
    discard: Discard,
) -> anyhow::Result<rd_torrent::TorrentLocation> {
    let torrent = state.queue.torrent.locate(id).await;
    // A seed holds its files open, and Windows refuses to delete an open file: a seeding
    // torrent leaves the engine before its files go (RD-1540-06). No worker runs a seed, so
    // nothing is cut off; the scheduler below refuses a row that works.
    if !matches!(discard, Discard::Nothing | Discard::HandedOver)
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
        // The engine let go of it when it finished, and is not asked to delete by info hash:
        // another row can have the same torrent.
        Discard::HandedOver => {
            state.scheduler.discard_handed_over(id).await?;
            return Ok(torrent);
        }
    }
    if discard != Discard::Nothing {
        state.queue.torrent.discard_located(torrent.clone()).await;
    }
    Ok(torrent)
}

/// How often, and how far apart, a removal is tried again while a cancelled worker lets go.
pub(super) const CANCEL_WAIT_ROUNDS: usize = 25;
pub(super) const CANCEL_WAIT_STEP: std::time::Duration = std::time::Duration::from_millis(200);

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
