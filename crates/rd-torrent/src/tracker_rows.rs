//! The queue's torrent rows with the trackers they name, read before a session restores its
//! torrents (`tracker_reach.rs`).

use std::collections::{HashMap, HashSet};

use anyhow::Result;
use rd_core::{DownloadId, DownloadKind, DownloadState, TorrentJobState, TorrentMetadataInfo};

use crate::{
    ServiceInner,
    tracker_reach::{note, source_trackers},
};

/// A torrent row with every tracker it names.
pub(crate) struct Row {
    pub(crate) id: DownloadId,
    pub(crate) info_hash: Option<String>,
    pub(crate) trackers: Vec<String>,
    /// The list a person chose, which the torrent's own does not add to (RD-1630-06).
    pub(crate) chosen: Option<Vec<Vec<String>>>,
    /// With the trackers of the source where the row listed none.
    metadata: Option<TorrentMetadataInfo>,
}

pub(crate) async fn rows(inner: &ServiceInner) -> Result<Vec<Row>> {
    let mut states: HashMap<DownloadId, TorrentJobState> = inner
        .database
        .all_download_torrent_states()
        .await?
        .into_iter()
        .collect();
    let mut rows = Vec::new();
    for file in inner.database.list_downloads().await? {
        // A completed row has left the engine and is asked about no tracker again.
        if file.kind != DownloadKind::Torrent || file.state == DownloadState::Completed {
            continue;
        }
        let state = states.remove(&file.id).unwrap_or_default();
        let chosen = state.chosen_trackers();
        let metadata = state.metadata;
        let info_hash = crate::forget::info_hash_of(&file.source, metadata.as_ref())
            .await
            .map(|hash| hash.to_ascii_lowercase());
        let named = match metadata.as_ref() {
            Some(metadata) if chosen.is_some() || !metadata.trackers.is_empty() => {
                metadata.trackers.clone()
            }
            _ => source_trackers(&inner.data_dir, &file.source, info_hash.as_deref()).await,
        };
        rows.push(Row {
            id: file.id,
            info_hash,
            trackers: named.iter().map(|tracker| tracker.url.clone()).collect(),
            chosen,
            metadata: metadata.map(|metadata| TorrentMetadataInfo {
                trackers: named,
                ..metadata
            }),
        });
    }
    Ok(rows)
}

pub(crate) async fn note_row(inner: &ServiceInner, row: Row, local: &HashSet<String>) {
    let Some(mut metadata) = row.metadata else {
        return;
    };
    if !note(&mut metadata, &row.trackers, local) {
        return;
    }
    let named = metadata.trackers;
    let (judged, local) = (row.trackers, local.clone());
    let noted = inner
        .database
        .update_download_torrent_state(row.id, move |state| {
            let edited = state.trackers_edited;
            if let Some(metadata) = state.metadata.as_mut() {
                if !edited && metadata.trackers.is_empty() {
                    metadata.trackers = named;
                }
                note(metadata, &judged, &local);
            }
            Ok::<_, std::convert::Infallible>(())
        })
        .await;
    if let Err(error) = noted {
        tracing::warn!(download_id = %row.id, %error, "the blocked trackers could not be noted");
    }
}
