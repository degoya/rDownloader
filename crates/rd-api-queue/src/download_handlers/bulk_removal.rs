//! Removing many downloads at once (RD-1120-17): what [`super::remove_download`] does for one
//! file, with the rows going through the database writer together.
//!
//! One removal per file used to cost one writer transaction each, and the package was judged
//! anew after every one, which reads all its other files: 500 downloads took about 14 s on the
//! server, and a package of a thousand files a minute (RD-1640-07). The checks, the cancels
//! and the files on disk are still per file; the rows go in one transaction, and their package
//! is judged once.

use std::collections::HashSet;

use rd_core::DownloadId;
use rd_db::StoreErrorKind;

use super::{
    CANCEL_WAIT_ROUNDS, CANCEL_WAIT_STEP, Discard, cancel_if_running, discard_data, refused,
};
use crate::AppState;

/// Removes `files`, each with the data its [`Discard`] names. One answer per file, in order: a
/// file that refuses stays, and the others go.
///
/// A running file is cancelled first, then every file goes in one removal. A cancelled file
/// whose worker has not let go yet is tried again, together with the others like it, every
/// 200 ms for up to five seconds. A waiting file that the dispatcher started in between is
/// cancelled then and waited for the same way.
pub(crate) async fn remove_files(
    state: &AppState,
    files: &[(DownloadId, Discard)],
) -> Vec<anyhow::Result<()>> {
    let mut outcomes = Vec::with_capacity(files.len());
    let mut pending = Vec::new();
    let mut cancelled = HashSet::new();
    for &(id, discard) in files {
        match cancel_if_running(state, id).await {
            Ok(running) => {
                if running {
                    cancelled.insert(id);
                }
                pending.push((outcomes.len(), id, discard));
                outcomes.push(Ok(()));
            }
            Err(error) => outcomes.push(Err(error)),
        }
    }
    for round in 0..=CANCEL_WAIT_ROUNDS {
        if round > 0 {
            tokio::time::sleep(CANCEL_WAIT_STEP).await;
        }
        let answers = remove_together(state, &pending).await;
        let mut waiting = Vec::new();
        for ((index, id, discard), answer) in pending.into_iter().zip(answers) {
            if let Err(error) = &answer
                && round < CANCEL_WAIT_ROUNDS
                && still_letting_go(state, id, error, &mut cancelled).await
            {
                waiting.push((index, id, discard));
            } else if let Some(slot) = outcomes.get_mut(index) {
                *slot = answer;
            }
        }
        if waiting.is_empty() {
            break;
        }
        pending = waiting;
    }
    outcomes
}

/// Whether a refused file is worth another try: its worker was told to stop, before the first
/// try or just now.
async fn still_letting_go(
    state: &AppState,
    id: DownloadId,
    error: &anyhow::Error,
    cancelled: &mut HashSet<DownloadId>,
) -> bool {
    if refused(error, StoreErrorKind::NotFound) {
        return false;
    }
    if cancelled.contains(&id) {
        return true;
    }
    if refused(error, StoreErrorKind::WrongState)
        && matches!(cancel_if_running(state, id).await, Ok(true))
    {
        cancelled.insert(id);
        return true;
    }
    false
}

/// One removal through the scheduler of the files whose data went as asked; each removed file's
/// torrent leaves the engine session with it, as in [`super::remove_download`].
async fn remove_together(
    state: &AppState,
    files: &[(usize, DownloadId, Discard)],
) -> Vec<anyhow::Result<()>> {
    let mut outcomes = Vec::with_capacity(files.len());
    let mut rows = Vec::with_capacity(files.len());
    let mut torrents = Vec::with_capacity(files.len());
    for &(_, id, discard) in files {
        match discard_data(state, id, discard).await {
            Ok(torrent) => {
                rows.push(id);
                torrents.push((outcomes.len(), torrent));
                outcomes.push(Ok(()));
            }
            Err(error) => outcomes.push(Err(error)),
        }
    }
    let answers = state.scheduler.remove_many(&rows).await;
    for ((index, torrent), answer) in torrents.into_iter().zip(answers) {
        if answer.is_ok() {
            state.queue.torrent.forget_located(torrent).await;
        }
        if let Some(slot) = outcomes.get_mut(index) {
            *slot = answer;
        }
    }
    outcomes
}
