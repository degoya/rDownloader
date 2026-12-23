//! The `.torrent` behind an http(s) address, fetched by rDownloader itself (RD-1320-05).
//!
//! librqbit's `AddTorrent::from_url` fetches with a client of its own: no authentication
//! profile, no proxy, no custom CA, no address rule. A link the check read keeps that copy
//! (RD-130-18), but one queued without a check — or after the kept copy expired — went to
//! the tracker around all of it: without the session cookie a private tracker wants, and past
//! the proxy that may be the only way out. The runner fetches the file through the client the
//! row's own HTTP transfer would use and hands librqbit the bytes.
//!
//! The copy is stored by info hash where an uploaded torrent lives, so a retry, a seed re-added
//! after a restart and a recheck take it from there: the tracker is asked once, and a seed
//! that has no queue run to go out on never asks it at all.

use std::path::PathBuf;

use anyhow::{Context, Result};
use librqbit::AddTorrent;
use rd_core::{DownloadFile, Failure, FailureKind};
use rd_scheduler::TransferNetwork;

use crate::{MAX_TORRENT_BYTES, TorrentService, parse_torrent};

impl TorrentService {
    /// The engine request for `file`: a magnet or a stored `.torrent` as it is, an http(s)
    /// address as the bytes it answers with, fetched through `network`. A torrent the session let
    /// go of and was not given back comes before all of them (`dropped_seeds.rs`).
    ///
    /// `network` is `None` where no queue run asks — a seed re-added after a restart — and the
    /// copy fetched before is then the only source: the address is never handed to librqbit.
    pub(crate) async fn request_for(
        &self,
        file: &DownloadFile,
        network: Option<&TransferNetwork>,
    ) -> Result<AddTorrent<'static>, Failure> {
        // Taken out of the session and not added again since: what the session held.
        if let Some(torrent) = self.inner.dropped_seeds.torrent(file.id) {
            return Ok(AddTorrent::from_bytes(torrent));
        }
        if !is_http(&file.source) {
            return add_request(&file.source).await.map_err(|error| {
                Failure::coded(
                    FailureKind::Permanent,
                    "torrent.source_invalid",
                    format!("{error:#}"),
                )
            });
        }
        if let Some(path) = self.stored_copy_path(file).await
            && let Ok(bytes) = tokio::fs::read(&path).await
            && bytes.len() <= MAX_TORRENT_BYTES
        {
            return Ok(AddTorrent::from_bytes(bytes));
        }
        let Some(network) = network else {
            return Err(add_failed(
                "the .torrent file was never fetched, and is fetched only by a queue run",
            ));
        };
        let bytes = fetch(network, &file.source).await.map_err(add_failed)?;
        if let Err(error) = self.store_torrent_file(&bytes).await {
            // Costs a second fetch at the next attempt, nothing more.
            tracing::warn!(download_id = %file.id, %error, "a fetched torrent could not be kept");
        }
        Ok(AddTorrent::from_bytes(bytes))
    }

    /// Where the `.torrent` behind `file` is stored: its `file://` source, or for an http(s)
    /// source the copy fetched for it, by the info hash its run recorded. `None` for a magnet
    /// and for an address whose torrent is not known yet.
    pub(crate) async fn stored_copy_path(&self, file: &DownloadFile) -> Option<PathBuf> {
        let info_hash = if is_http(&file.source) {
            self.job_state(file.id)
                .await
                .metadata
                .map(|metadata| metadata.info_hash)
        } else {
            None
        };
        copy_path(
            &self.torrent_file_directory(),
            &file.source,
            info_hash.as_deref(),
        )
    }
}

/// [`TorrentService::stored_copy_path`] for a source whose info hash is at hand.
pub(crate) fn copy_path(
    directory: &std::path::Path,
    source: &url::Url,
    info_hash: Option<&str>,
) -> Option<PathBuf> {
    if source.scheme() == "file" {
        return source.to_file_path().ok();
    }
    if !is_http(source) {
        return None;
    }
    // A hash is hex; anything else is no file name of ours.
    info_hash
        .filter(|hash| hash.chars().all(|character| character.is_ascii_hexdigit()))
        .map(|hash| directory.join(format!("{hash}.torrent")))
}

/// Turns a source into a librqbit request: a magnet and an http(s) address go straight to
/// the session, `file://` points at a stored `.torrent` file. Neither a queue row's nor a
/// LinkGrabber link's http(s) address comes here: [`TorrentService::request_for`] and
/// `rd_api_queue::torrent_candidate` fetch it on the row's or the link's own network (RD-1320-05).
///
/// A stored `.torrent` is read without blocking the runtime, and only when it is no larger
/// than `MAX_TORRENT_BYTES`, the limit it was stored under.
pub(crate) async fn add_request(source: &url::Url) -> Result<AddTorrent<'static>> {
    if source.scheme() == "file" {
        let path = source
            .to_file_path()
            .ok()
            .context("stored .torrent path is invalid")?;
        let length = tokio::fs::metadata(&path)
            .await
            .with_context(|| format!("read stored .torrent {}", path.display()))?
            .len();
        anyhow::ensure!(
            length <= crate::MAX_TORRENT_BYTES as u64,
            "stored .torrent {} exceeds the 16 MiB limit",
            path.display()
        );
        let bytes = tokio::fs::read(&path)
            .await
            .with_context(|| format!("read stored .torrent {}", path.display()))?;
        anyhow::ensure!(
            bytes.len() <= crate::MAX_TORRENT_BYTES,
            "stored .torrent {} exceeds the 16 MiB limit",
            path.display()
        );
        return Ok(AddTorrent::from_bytes(bytes));
    }
    Ok(AddTorrent::from_url(source.to_string()))
}

fn is_http(source: &url::Url) -> bool {
    matches!(source.scheme(), "http" | "https")
}

/// Fetches and validates the `.torrent` at `url` through the row's own client.
async fn fetch(network: &TransferNetwork, url: &url::Url) -> Result<Vec<u8>, String> {
    let client = network
        .client()
        .await
        .map_err(|error| format!("{error:#}"))?;
    let fetched = rd_http::fetch_document(
        &client.client,
        url.clone(),
        &client.headers,
        MAX_TORRENT_BYTES,
    )
    .await
    .map_err(without_url)?;
    parse_torrent(&fetched.bytes)
        .map_err(|error| format!("the address did not answer with a torrent: {error:#}"))?;
    Ok(fetched.bytes)
}

/// The error without the address: a private tracker's download address carries the passkey.
fn without_url(error: anyhow::Error) -> String {
    match error.downcast::<reqwest::Error>() {
        Ok(error) => error.without_url().to_string(),
        Err(error) => format!("{error:#}"),
    }
}

fn add_failed(reason: impl Into<String>) -> Failure {
    Failure::coded(
        FailureKind::Transient {
            retry_after_seconds: Some(300),
        },
        "torrent.add_failed",
        format!("the .torrent file could not be fetched: {}", reason.into()),
    )
}

#[cfg(test)]
#[path = "add_request_tests.rs"]
mod add_request_tests;

#[cfg(test)]
#[path = "fetch_tests.rs"]
mod tests;
