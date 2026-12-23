//! A tracker list somebody changed, handed to the engine (RD-1630-06).
//!
//! The engine fixes a torrent's trackers when it adds it, and adds those the torrent names itself.
//! A changed list was only stored on the row: a removed tracker was asked further on, and an
//! added one not before the next start. Now the row's list, once a person changed it, replaces
//! the torrent's own at every add ([`TorrentService::add_row`]), and a torrent the engine holds with
//! an older list is taken out and added again ([`TorrentService::current_torrent`]). It keeps its
//! files and the pieces that are verified. Each asks for itself: a paused torrent when it is
//! resumed, a running one with its progress, a seed at the supervisor's next pass, which a change
//! brings on.
//!
//! What is allowed to be asked is decided after that, in `tracker_reach.rs`, for a chosen list as
//! for any other.

use std::{collections::HashMap, sync::Arc};

use anyhow::{Context, Result};
use librqbit::{
    AddTorrent, AddTorrentOptions, AddTorrentResponse, ManagedTorrent, Session,
    api::TorrentIdOrHash,
};
use rd_core::DownloadId;
use url::Url;

use crate::{ServiceInner, TorrentService, announce_list};

/// The chosen list each row's torrent has in the engine; none for a row with its torrent's own.
pub(crate) type AppliedTrackers = HashMap<DownloadId, Vec<Vec<String>>>;

/// Notes what a new session was started with; nothing of the one before counts any more.
pub(crate) fn session_started(inner: &ServiceInner, applied: AppliedTrackers) {
    *inner
        .applied_trackers
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = applied;
}

impl TorrentService {
    /// The list a person chose for the row; `None` while its torrent's own is in force. A row that
    /// cannot be read is an error here: a removed tracker must not come back over it.
    async fn chosen_trackers(&self, id: DownloadId) -> Result<Option<Vec<Vec<String>>>> {
        let state = self
            .inner
            .database
            .download_torrent_state(id)
            .await
            .context("read the torrent's tracker list")?;
        Ok(state.and_then(|state| state.chosen_trackers()))
    }

    /// Whether the engine has the row's torrent with an older tracker list.
    pub(crate) async fn trackers_changed(&self, id: DownloadId) -> bool {
        match self.chosen_trackers(id).await {
            Ok(Some(chosen)) => {
                let applied = self
                    .inner
                    .applied_trackers
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                applied.get(&id) != Some(&chosen)
            }
            Ok(None) => false,
            Err(error) => {
                tracing::warn!(download_id = %id, %error, "a changed tracker list was not looked for");
                false
            }
        }
    }

    /// The row's torrent leaves the engine, and with it the list it had there.
    pub(crate) fn forget_applied(&self, id: DownloadId) {
        self.inner.dropped_seeds.settle(id);
        self.inner.dropped_seeds.drop_torrent(id);
        self.inner
            .applied_trackers
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&id);
    }

    /// Adds the row's torrent to `session`, with the trackers a person chose when they did.
    pub(crate) async fn add_row(
        &self,
        session: &Arc<Session>,
        id: DownloadId,
        request: AddTorrent<'_>,
        mut options: AddTorrentOptions,
    ) -> Result<AddTorrentResponse> {
        let chosen = self.chosen_trackers(id).await?;
        let request = match &chosen {
            Some(chosen) => {
                // They are in the request itself, which also puts them into the engine's own copy.
                options.trackers = None;
                with_chosen(request, chosen)?
            }
            None => request,
        };
        let response = self.add_to(session, request, options).await?;
        if matches!(response, AddTorrentResponse::Added(..)) {
            self.inner.dropped_seeds.drop_torrent(id);
            let mut applied = self
                .inner
                .applied_trackers
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            match chosen {
                Some(chosen) => applied.insert(id, chosen),
                None => applied.remove(&id),
            };
        }
        Ok(response)
    }

    /// The row's torrent when `session` holds it, with the row's trackers: one that has an older
    /// list is added again first, and stands still then until it is started.
    ///
    /// The caller holds the row's add claim, so that no move of the files begins meanwhile.
    pub(crate) async fn current_torrent(
        &self,
        session: &Arc<Session>,
        id: DownloadId,
    ) -> Result<Option<(usize, Arc<ManagedTorrent>)>> {
        let Some((torrent_id, handle)) = self.held_torrent(session, id).await else {
            return Ok(None);
        };
        if !self.trackers_changed(id).await {
            return Ok(Some((torrent_id, handle)));
        }
        let replaced = self.replace_torrent(session, id, &handle).await?;
        tracing::info!(download_id = %id, "torrent taken up with its changed trackers");
        Ok(Some(replaced))
    }

    async fn replace_torrent(
        &self,
        session: &Arc<Session>,
        id: DownloadId,
        handle: &Arc<ManagedTorrent>,
    ) -> Result<(usize, Arc<ManagedTorrent>)> {
        // The engine's copy of the torrent: a magnet needs no peer to be resolved a second time.
        let torrent = handle.with_metadata(|metadata| metadata.torrent_bytes.clone())?;
        let folder = handle
            .output_folder()
            .to_str()
            .context("the torrent's folder has no readable name")?
            .to_owned();
        let mut options = self.add_options(id, &folder).await;
        // Started by the caller, past the kill switch and with the files checked.
        options.paused = true;
        // Paused already is refused, and is what is wanted.
        if let Err(error) = session.pause(handle).await {
            tracing::debug!(download_id = %id, %error, "torrent was not paused");
        }
        let verified = crate::resume::verified_pieces(session, handle);
        // Kept until it is added again: when that fails, the next attempt starts from here.
        self.inner.dropped_seeds.keep_torrent(id, torrent.to_vec());
        // Out of the registry first, or the supervisor takes a seed that is gone for finished.
        self.inner.registry.write().await.forget(id);
        session
            .delete(TorrentIdOrHash::Id(handle.id()), false)
            .await
            .context("take the torrent out of the session")?;
        if let Some(verified) = verified {
            // The session dropped its own copy with the torrent. Without this one every piece is
            // hashed again, which costs time and nothing else.
            crate::resume::write_verified_pieces(
                &self.inner,
                id,
                &handle.info_hash().as_string(),
                &verified,
            )
            .await;
        }
        let response = self
            .add_row(session, id, AddTorrent::from_bytes(torrent), options)
            .await
            .context("add the torrent again")?;
        match response {
            AddTorrentResponse::Added(torrent_id, handle) => Ok((torrent_id, handle)),
            AddTorrentResponse::AlreadyManaged(..) | AddTorrentResponse::ListOnly(_) => {
                anyhow::bail!("the torrent was added by somebody else meanwhile")
            }
        }
    }
}

/// `request` with exactly the `chosen` trackers.
fn with_chosen<'a>(request: AddTorrent<'a>, chosen: &[Vec<String>]) -> Result<AddTorrent<'a>> {
    Ok(match request {
        AddTorrent::TorrentFileBytes(bytes) => AddTorrent::from_bytes(
            announce_list::with_tiers(&bytes, chosen)
                .context("the torrent's tracker list is not readable")?,
        ),
        AddTorrent::Url(text) => match Url::parse(&text) {
            Ok(magnet) if magnet.scheme() == "magnet" => AddTorrent::from_url(
                announce_list::magnet_with(&magnet, &chosen.concat()).to_string(),
            ),
            // The address of a `.torrent`; no row hands one over (`fetch.rs`).
            _ => anyhow::bail!("the trackers of an unread torrent cannot be replaced"),
        },
    })
}
