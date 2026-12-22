//! Which trackers the engine is given (RD-1620-15).
//!
//! A torrent and a magnet name their trackers themselves, and the engine asks whatever address
//! it is given. Trackers on the person's own network or on this machine are left out unless
//! `torrent_local_trackers_allowed` says otherwise. The range is `rd_core::address_scope`, asked
//! through `rd_http::check_target`: a literal address, or every address the name resolves to.
//!
//! The engine keeps a torrent's trackers as they were when it was added, so the list is settled in front of it, at every way in:
//! [`TorrentService::permitted`] for an add, [`settle_persisted`] for what a session restores.
//! A changed setting rebuilds the session. The row keeps every tracker and notes the blocked
//! ones, which is what the tracker list shows and what brings them back.
//!
//! The list is judged when the torrent is handed over; the requests themselves are the engine's.

use std::{
    collections::{HashMap, HashSet},
    path::Path,
    time::Duration,
};

use anyhow::{Context, Result};
use futures_util::{StreamExt, stream};
use librqbit::AddTorrent;
use rd_core::{
    DownloadFile, DownloadId, DownloadKind, DownloadState, TorrentJobState, TorrentMetadataInfo,
    TorrentTracker, TrackerBlock,
};
use rd_http::{AddressPolicy, HostLookup, SystemLookup, TargetRefusal, check_target};
use serde_json::Value;
use url::Url;

use crate::{ServiceInner, TorrentService, announce_list};

/// Names looked up at the same time.
const LOOKUPS: usize = 16;

/// Longest one judgement waits for names, however many there are.
const LOOKUP_DEADLINE: Duration = Duration::from_secs(5);

/// The trackers among `urls` that are on the person's own network or on this machine.
///
/// A name without an answer in time is not one of them: it may be a public tracker while the
/// network is still coming up. A name only a local network knows is, answer or not.
async fn local_among(
    lookup: &dyn HostLookup,
    urls: impl IntoIterator<Item = String>,
) -> HashSet<String> {
    let mut hosts: HashMap<String, (Url, Vec<String>)> = HashMap::new();
    for text in urls {
        // What does not parse or has no host, the engine cannot ask either.
        let Ok(url) = Url::parse(&text) else { continue };
        let Some(host) = url.host_str().map(str::to_ascii_lowercase) else {
            continue;
        };
        hosts
            .entry(host)
            .or_insert_with(|| (url, Vec::new()))
            .1
            .push(text);
    }
    let mut local = HashSet::new();
    let mut names = Vec::new();
    for (host, (url, texts)) in hosts {
        if is_local_name(&url, &host) {
            local.extend(texts);
        } else {
            names.push((url, texts));
        }
    }
    let policy = AddressPolicy::new(false);
    let policy = &policy;
    let judged: Vec<Vec<String>> = stream::iter(names)
        .map(|(url, texts)| async move {
            match check_target(policy, lookup, &url).await {
                Err(TargetRefusal::Refused(_)) => texts,
                Ok(_) | Err(TargetRefusal::Unresolved(_)) => Vec::new(),
            }
        })
        .buffer_unordered(LOOKUPS)
        .take_until(tokio::time::sleep(LOOKUP_DEADLINE))
        .collect()
        .await;
    local.extend(judged.into_iter().flatten());
    local
}

/// [`is_local_name`] for the host of `url`.
pub(crate) fn is_local_url(url: &Url) -> bool {
    url.host_str()
        .is_some_and(|host| is_local_name(url, &host.to_ascii_lowercase()))
}

/// Whether `host` is a name by which only a local network knows a machine.
fn is_local_name(url: &Url, host: &str) -> bool {
    if !matches!(url.host(), Some(url::Host::Domain(_))) {
        return false;
    }
    let host = host.trim_end_matches('.');
    // An address without its URL form (`udp://127.0.0.1` is parsed as a name) has a dot or a
    // digit in front and is left to the lookup, which reads it as the address it is.
    let single = !host.contains('.') && !host.starts_with(|first: char| first.is_ascii_digit());
    single
        || [".localhost", ".local", ".home.arpa", ".internal"]
            .iter()
            .any(|suffix| host.ends_with(suffix))
}

/// Sets the note on every tracker that was judged; `true` when one changed.
fn note(metadata: &mut TorrentMetadataInfo, judged: &[String], local: &HashSet<String>) -> bool {
    let mut changed = false;
    for tracker in &mut metadata.trackers {
        if !judged.contains(&tracker.url) {
            continue;
        }
        let blocked = local
            .contains(&tracker.url)
            .then_some(TrackerBlock::LocalNetwork);
        changed |= tracker.blocked != blocked;
        tracker.blocked = blocked;
    }
    changed
}

/// The trackers a row's source names: the magnet's, or those of its stored `.torrent`.
async fn source_trackers(
    data_dir: &Path,
    source: &Url,
    info_hash: Option<&str>,
) -> Vec<TorrentTracker> {
    if source.scheme() == "magnet" {
        return crate::metadata::magnet_trackers(source);
    }
    let folder = crate::torrent_folder(data_dir);
    let Some(path) = crate::fetch::copy_path(&folder, source, info_hash) else {
        return Vec::new();
    };
    match tokio::fs::read(&path).await {
        Ok(bytes) if bytes.len() <= crate::MAX_TORRENT_BYTES => crate::parse_torrent(&bytes)
            .map(|parsed| parsed.metadata.trackers)
            .unwrap_or_default(),
        Ok(_) | Err(_) => Vec::new(),
    }
}

fn urls_of(metadata: &TorrentMetadataInfo) -> Vec<String> {
    metadata
        .trackers
        .iter()
        .map(|tracker| tracker.url.clone())
        .collect()
}

impl TorrentService {
    pub(crate) async fn local_trackers_allowed(&self) -> bool {
        self.inner
            .settings
            .read()
            .await
            .torrent_local_trackers_allowed
    }

    /// What the settings leave out of `urls`.
    async fn left_out(&self, urls: Vec<String>) -> HashSet<String> {
        if self.local_trackers_allowed().await {
            return HashSet::new();
        }
        local_among(&SystemLookup, urls).await
    }

    /// Judges the row's trackers, notes the blocked ones and returns the state as stored.
    pub async fn judge_trackers(&self, id: DownloadId) -> Result<TorrentJobState> {
        let mut state = self.job_state(id).await;
        let Some(metadata) = state.metadata.as_mut() else {
            return Ok(state);
        };
        let judged = urls_of(metadata);
        let local = self.left_out(judged.clone()).await;
        if !note(metadata, &judged, &local) {
            return Ok(state);
        }
        self.update_job_state(id, move |state| {
            if let Some(metadata) = state.metadata.as_mut() {
                note(metadata, &judged, &local);
            }
        })
        .await
    }

    /// [`Self::judge_trackers`] where a failure to write the note is only logged.
    pub(crate) async fn note_blocked_trackers(&self, id: DownloadId) {
        if let Err(error) = self.judge_trackers(id).await {
            tracing::warn!(download_id = %id, %error, "the blocked trackers could not be noted");
        }
    }

    /// Gives a row that lists no tracker those its source names, so that the list shows what the
    /// engine asks and what is blocked.
    pub(crate) async fn name_trackers(&self, file: &DownloadFile) {
        let Some(metadata) = self.job_state(file.id).await.metadata else {
            return;
        };
        if !metadata.trackers.is_empty() {
            return;
        }
        let hash = Some(metadata.info_hash.as_str());
        let named = source_trackers(&self.inner.data_dir, &file.source, hash).await;
        if named.is_empty() {
            return;
        }
        self.record_job_state(file.id, move |state| {
            if let Some(metadata) = state.metadata.as_mut()
                && metadata.trackers.is_empty()
            {
                metadata.trackers = named;
            }
        })
        .await;
        self.note_blocked_trackers(file.id).await;
    }

    /// `request` and the additional `trackers` as the engine may have them.
    pub(crate) async fn permitted<'a>(
        &self,
        request: AddTorrent<'a>,
        trackers: Option<Vec<String>>,
    ) -> Result<(AddTorrent<'a>, Option<Vec<String>>)> {
        if self.local_trackers_allowed().await {
            return Ok((request, trackers));
        }
        let mut urls = trackers.clone().unwrap_or_default();
        let magnet = match &request {
            AddTorrent::Url(text) => Url::parse(text).ok().filter(|url| url.scheme() == "magnet"),
            AddTorrent::TorrentFileBytes(_) => None,
        };
        let tiers = match &request {
            AddTorrent::TorrentFileBytes(bytes) => {
                announce_list::tiers(bytes).context("the torrent's tracker list is not readable")?
            }
            AddTorrent::Url(_) => Vec::new(),
        };
        urls.extend(tiers.iter().flatten().cloned());
        if let Some(magnet) = &magnet {
            urls.extend(
                crate::metadata::magnet_trackers(magnet)
                    .into_iter()
                    .map(|tracker| tracker.url),
            );
        }
        let local = self.left_out(urls).await;
        if local.is_empty() {
            return Ok((request, trackers));
        }
        let request = match (request, magnet) {
            (AddTorrent::TorrentFileBytes(bytes), _) => AddTorrent::from_bytes(
                announce_list::with_tiers(&bytes, &without(tiers, &local))
                    .context("the torrent's tracker list is not readable")?,
            ),
            (AddTorrent::Url(_), Some(magnet)) => {
                AddTorrent::from_url(announce_list::magnet_without(&magnet, &local).to_string())
            }
            (request, None) => request,
        };
        let trackers = trackers.map(|mut trackers| {
            trackers.retain(|url| !local.contains(url));
            trackers
        });
        Ok((request, trackers))
    }
}

/// `tiers` without `left_out`, and without the tiers that leaves empty.
fn without(tiers: Vec<Vec<String>>, left_out: &HashSet<String>) -> Vec<Vec<String>> {
    tiers
        .into_iter()
        .map(|mut tier| {
            tier.retain(|url| !left_out.contains(url));
            tier
        })
        .filter(|tier| !tier.is_empty())
        .collect()
}

/// Brings the tracker lists of the persisted torrents in line with the setting, before the
/// engine reads them: it restores every torrent with the list in its stored `.torrent`.
///
/// A row's own trackers are put back where they are missing, so allowing them again is enough
/// to have them asked. A list that cannot be settled refuses the session.
pub(crate) async fn settle_persisted(inner: &ServiceInner, local_allowed: bool) -> Result<()> {
    let rows = match rows(inner).await {
        Ok(rows) => rows,
        Err(error) => {
            tracing::warn!(%error, "queue could not be read; only the stored torrents' own trackers are judged");
            Vec::new()
        }
    };
    let folder = crate::forget::session_folder(&inner.data_dir);
    let path = folder.join("session.json");
    let mut document: Value = match tokio::fs::read(&path).await {
        Ok(bytes) => {
            serde_json::from_slice(&bytes).with_context(|| format!("parse {}", path.display()))?
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Value::Null,
        Err(error) => return Err(error).with_context(|| format!("read {}", path.display())),
    };
    let mut stored = Vec::new();
    for torrent in document
        .get_mut("torrents")
        .and_then(Value::as_object_mut)
        .into_iter()
        .flat_map(serde_json::Map::values_mut)
    {
        let Some(hash) = torrent.get("info_hash").and_then(Value::as_str) else {
            continue;
        };
        let hash = hash.to_ascii_lowercase();
        let listed: Vec<String> = torrent
            .get("trackers")
            .and_then(Value::as_array)
            .map(|urls| {
                urls.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        let known: Vec<String> = rows
            .iter()
            .filter(|row| row.info_hash.as_deref() == Some(hash.as_str()))
            .flat_map(|row| row.trackers.iter().cloned())
            .collect();
        let file = folder.join(format!("{hash}.torrent"));
        let bytes = match tokio::fs::read(&file).await {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(error) => return Err(error).with_context(|| format!("read {}", file.display())),
        };
        stored.push((torrent, listed, known, file, bytes));
    }
    let local = if local_allowed {
        HashSet::new()
    } else {
        let listed = stored.iter().flat_map(|(_, listed, known, _, bytes)| {
            listed
                .iter()
                .chain(known)
                .cloned()
                .chain(announce_list::tiers(bytes).into_iter().flatten().flatten())
        });
        let of_rows = rows.iter().flat_map(|row| row.trackers.iter().cloned());
        local_among(&SystemLookup, listed.chain(of_rows).collect::<HashSet<_>>()).await
    };
    let mut changed = false;
    for (torrent, listed, known, file, bytes) in stored {
        // What is not readable here, the engine does not restore either.
        if let Some(before) = announce_list::tiers(&bytes) {
            let after = settled(before.clone(), &known, &local);
            if after != before
                && let Some(edited) = announce_list::with_tiers(&bytes, &after)
            {
                replace(&file, &edited).await?;
            }
        }
        let after: Vec<String> = settled(vec![listed.clone()], &known, &local)
            .into_iter()
            .flatten()
            .collect();
        if after != listed {
            torrent["trackers"] = Value::from(after);
            changed = true;
        }
    }
    if changed {
        replace(&path, &serde_json::to_vec(&document)?).await?;
    }
    for row in rows {
        note_row(inner, row, &local).await;
    }
    Ok(())
}

/// `tiers` without `left_out`, followed by those of `known` it does not name.
fn settled(
    tiers: Vec<Vec<String>>,
    known: &[String],
    left_out: &HashSet<String>,
) -> Vec<Vec<String>> {
    let mut tiers = without(tiers, left_out);
    for url in known {
        if !left_out.contains(url) && !tiers.iter().flatten().any(|listed| listed == url) {
            tiers.push(vec![url.clone()]);
        }
    }
    tiers
}

/// Replaces `path` through a temporary file, as the engine replaces its own list.
async fn replace(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut temporary = path.as_os_str().to_owned();
    temporary.push(".rdownloader.tmp");
    tokio::fs::write(&temporary, bytes)
        .await
        .with_context(|| format!("write {}", Path::new(&temporary).display()))?;
    tokio::fs::rename(&temporary, path)
        .await
        .with_context(|| format!("replace {}", path.display()))
}

/// A torrent row with every tracker it names.
struct Row {
    id: DownloadId,
    info_hash: Option<String>,
    trackers: Vec<String>,
    /// With the trackers of the source where the row listed none.
    metadata: Option<TorrentMetadataInfo>,
}

async fn rows(inner: &ServiceInner) -> Result<Vec<Row>> {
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
        let metadata = states.remove(&file.id).and_then(|state| state.metadata);
        let info_hash = crate::forget::info_hash_of(&file.source, metadata.as_ref())
            .await
            .map(|hash| hash.to_ascii_lowercase());
        let named = match metadata.as_ref() {
            Some(metadata) if !metadata.trackers.is_empty() => metadata.trackers.clone(),
            _ => source_trackers(&inner.data_dir, &file.source, info_hash.as_deref()).await,
        };
        rows.push(Row {
            id: file.id,
            info_hash,
            trackers: named.iter().map(|tracker| tracker.url.clone()).collect(),
            metadata: metadata.map(|metadata| TorrentMetadataInfo {
                trackers: named,
                ..metadata
            }),
        });
    }
    Ok(rows)
}

async fn note_row(inner: &ServiceInner, row: Row, local: &HashSet<String>) {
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
            if let Some(metadata) = state.metadata.as_mut() {
                if metadata.trackers.is_empty() {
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

#[cfg(test)]
#[path = "tracker_reach_tests.rs"]
mod tests;
