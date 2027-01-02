//! The torrents a request is about, read as far as it needs them (RD-1560-22).
//!
//! Finding a torrent by its hash reads the downloads and their torrent states: the hash is in
//! the stored metadata or the magnet, and the store keeps no index of it. The packages and the
//! categories are read only for the torrents the request names -- one row each for a few, the
//! table for `all` -- so a client asking for one torrent's properties no longer reads all four
//! tables.

use std::collections::{HashMap, HashSet};

use axum::response::Response;
use rd_core::{DownloadPackage, PackageId};

use super::{TorrentQuery, map};
use crate::AppState;

/// Up to this many packages are read one row at a time; more, and the table is read once.
const SINGLE_PACKAGE_READS: usize = 8;

/// Which torrents a request is about.
pub(crate) enum Wanted {
    /// Every torrent: `torrents/info`, or `hashes=all`.
    All,
    /// The torrents of these normalised hashes.
    Hashes(HashSet<String>),
}

impl Wanted {
    /// One torrent, by the hash a client sent.
    pub(crate) fn one(hash: &str) -> Self {
        Self::Hashes(HashSet::from([map::normalize_hash(hash)]))
    }

    fn takes(&self, hash: &str) -> bool {
        match self {
            Self::All => true,
            Self::Hashes(hashes) => hashes.contains(hash),
        }
    }
}

/// The hashes named by a request, normalised. `all` means every torrent.
pub(crate) fn wanted(query: &TorrentQuery, form: &HashMap<String, String>) -> Wanted {
    let raw = query
        .hashes
        .as_deref()
        .or(query.hash.as_deref())
        .or_else(|| form.get("hashes").map(String::as_str))
        .or_else(|| form.get("hash").map(String::as_str))
        .unwrap_or_default();
    if raw.trim().eq_ignore_ascii_case("all") {
        return Wanted::All;
    }
    Wanted::Hashes(
        raw.split('|')
            .flat_map(|part| part.split(','))
            .map(map::normalize_hash)
            .filter(|hash| !hash.is_empty())
            .collect(),
    )
}

/// The wanted torrents in queue order, each a package with its job row and real info hash.
///
/// A store that cannot be read answers `503` rather than an empty list. An empty list is a
/// statement -- "you have no torrents" -- and Sonarr and Radarr act on it, marking every one
/// they are waiting for as gone.
pub(crate) async fn views(
    state: &AppState,
    wanted: &Wanted,
) -> Result<Vec<map::TorrentView>, Box<Response>> {
    let unavailable = |error: anyhow::Error| Box::new(super::unavailable(&error));
    let read = async {
        anyhow::Ok((
            state.database.list_downloads().await?,
            state.database.all_download_torrent_states().await?,
        ))
    };
    let (downloads, torrent_states) = read.await.map_err(unavailable)?;
    // The hash; for a torrent of one file, that file's path inside the package folder; and
    // whether an application handed the torrent over.
    type Known = (String, Option<Vec<String>>, bool);
    let known: HashMap<rd_core::DownloadId, Known> = torrent_states
        .into_iter()
        .filter_map(|(id, job)| {
            let handed_over = job.handed_over;
            let metadata = job.metadata?;
            let single_file = match metadata.files.as_slice() {
                [file] => Some(file.path.clone()),
                _ => None,
            };
            let hash = map::normalize_hash(&metadata.info_hash);
            Some((id, (hash, single_file, handed_over)))
        })
        .collect();
    let hashed: Vec<(rd_core::DownloadFile, Known)> = downloads
        .into_iter()
        .filter_map(|download| {
            let known = known
                .get(&download.id)
                .cloned()
                .or_else(|| Some((map::hash_from_magnet(&download.source)?, None, false)))?;
            wanted.takes(&known.0).then_some((download, known))
        })
        .collect();
    let ids: HashSet<PackageId> = hashed
        .iter()
        .map(|(download, _)| download.package_id)
        .collect();
    let packages = packages(state, wanted, ids).await.map_err(unavailable)?;
    let categories = if packages
        .values()
        .any(|package| package.category_id.is_some())
    {
        state
            .database
            .list_categories()
            .await
            .map_err(unavailable)?
    } else {
        Vec::new()
    };
    Ok(hashed
        .into_iter()
        .filter_map(|(download, (hash, single_file, handed_over))| {
            let package = packages.get(&download.package_id)?.clone();
            let category = categories
                .iter()
                .find(|category| Some(category.id) == package.category_id)
                .map(|category| category.name.clone())
                .unwrap_or_default();
            Some(map::TorrentView {
                package,
                download,
                hash,
                category,
                single_file,
                handed_over,
            })
        })
        .collect())
}

/// The packages of the wanted torrents: the table for every torrent or for many, one row each
/// for a few.
async fn packages(
    state: &AppState,
    wanted: &Wanted,
    ids: HashSet<PackageId>,
) -> anyhow::Result<HashMap<PackageId, DownloadPackage>> {
    if matches!(wanted, Wanted::All) || ids.len() > SINGLE_PACKAGE_READS {
        return Ok(state
            .database
            .list_packages()
            .await?
            .into_iter()
            .map(|package| (package.id, package))
            .collect());
    }
    let mut packages = HashMap::with_capacity(ids.len());
    for id in ids {
        if let Some(package) = state.database.get_package(id).await? {
            packages.insert(id, package);
        }
    }
    Ok(packages)
}
