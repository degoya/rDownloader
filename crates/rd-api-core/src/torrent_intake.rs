//! Torrent intake shared by every path a torrent arrives on: the upload, a magnet link in the
//! queue, the LinkGrabber, the hot folders and the qBittorrent adapter.

use rd_scheduler::{FileSpec, PackageSpec};
use url::Url;

use crate::{ApiError, AppState, input_checks::optional_text};

/// Where a torrent package's name came from, which decides whether it is tidied (RD-1140-05).
pub enum TorrentName {
    /// Somebody gave the package this name; it stays as it is.
    Stated(String),
    /// Read off the torrent or its link; the package-name rules of the category apply.
    Derived(String),
}

/// Enqueues one torrent as a single-row package (shared by import and magnet links).
///
/// `start_paused` writes the row paused instead of queued (API-09).
pub async fn enqueue_torrent(
    state: &AppState,
    source: Url,
    name: TorrentName,
    size: Option<u64>,
    category_id: Option<rd_core::CategoryId>,
    priority: Option<rd_core::DownloadPriority>,
    start_paused: bool,
) -> Result<rd_core::DownloadPackage, ApiError> {
    enqueue_torrent_package(
        &state.database,
        &state.scheduler,
        TorrentEntry {
            source,
            name,
            size,
            category_id,
            priority,
            start_paused,
        },
    )
    .await
}

/// What one torrent enqueue needs besides the service components.
pub struct TorrentEntry {
    pub source: Url,
    pub name: TorrentName,
    pub size: Option<u64>,
    pub category_id: Option<rd_core::CategoryId>,
    /// The priority somebody chose; `None` inherits the category's default (RD-1590-06).
    pub priority: Option<rd_core::DownloadPriority>,
    /// Writes the row paused instead of queued (API-09); the qBittorrent adapter's `paused`
    /// and `stopped` reach it for a magnet as for a file (RD-1560-14).
    pub start_paused: bool,
}

/// Enqueues a torrent using explicit service components. Hotfolders use this in direct-enqueue
/// mode, where a complete [`AppState`] is deliberately not available, and so does the
/// qBittorrent adapter for a magnet.
pub async fn enqueue_torrent_with(
    database: &rd_db::Database,
    scheduler: &rd_scheduler::SchedulerHandle,
    entry: TorrentEntry,
) -> Result<rd_core::DownloadPackage, ApiError> {
    enqueue_torrent_package(database, scheduler, entry).await
}

async fn enqueue_torrent_package(
    database: &rd_db::Database,
    scheduler: &rd_scheduler::SchedulerHandle,
    entry: TorrentEntry,
) -> Result<rd_core::DownloadPackage, ApiError> {
    let TorrentEntry {
        source,
        name,
        size,
        category_id,
        priority,
        start_paused,
    } = entry;
    // A marker in the magnet's own name goes too; the package's name decides first (RD-1640-03).
    let (source, in_magnet) = match rd_files::split_magnet_name(source.as_str()) {
        Some((address, password)) => match Url::parse(&address) {
            Ok(address) => (address, Some(password)),
            Err(_) => (source, None),
        },
        None => (source, None),
    };
    let destination =
        crate::destination::intake_destination(database, scheduler, category_id).await?;
    let (name, derived) = match name {
        TorrentName::Stated(name) => (name, false),
        TorrentName::Derived(name) => (name, true),
    };
    let (name, in_name) = rd_files::split_file_name(&name);
    let clean = rd_files::sanitize_file_name(&name);
    // Only the package is renamed: the row keeps the torrent's own name. A torrent of one file
    // is named after that file, and its folder takes no `.mkv` from it (RD-1490-13).
    let package_name = if derived {
        let stem = rd_files::package_name_from_file_name(&clean);
        database.tidy_package_name(&stem, category_id).await?
    } else {
        clean.clone()
    };
    let (package, _) = scheduler
        .enqueue_package(
            PackageSpec {
                name: package_name,
                destination,
                category_id,
                priority,
                password: in_name.or(in_magnet),
                start_paused,
                postprocess_level: None,
                script: None,
                // Nothing looked at this: it is started from what the person chose.
                enrichment: Vec::new(),
            },
            vec![FileSpec {
                source,
                file_name: clean,
                size: size.and_then(|value| rd_core::ByteCount::new(value).ok()),
                account_id: None,
                proxy_profile_id: None,
                auth_profile: rd_core::AuthProfileSelection::Auto,
                kind: rd_core::DownloadKind::Torrent,
                media: None,
                replay: None,
                remote_credential_id: None,
                // A torrent is fetched from its swarm; another link is a different torrent.
                mirror_group: None,
                skipped: false,
                // Nothing looked at this: it is started from what the person chose.
                enrichment: Vec::new(),
                secret_fragment: None,
                source_set: None,
            }],
        )
        .await?;
    Ok(package)
}

/// Stores parsed torrent metadata as one immediately-reviewable LinkGrabber package.
// Pre-existing, unrelated to this branch: each parameter is an independently optional piece of
// caller-supplied metadata (source label, package name, category, priority, ...), not a natural
// struct — a scoped allow is preferred here over a speculative refactor.
#[expect(clippy::too_many_arguments)]
pub async fn add_torrent_to_collector(
    database: &rd_db::Database,
    torrent: &rd_torrent::TorrentService,
    content: &[u8],
    source: rd_core::IngressSource,
    source_label: Option<String>,
    package_name: Option<String>,
    category_id: Option<rd_core::CategoryId>,
    priority: Option<rd_core::DownloadPriority>,
) -> anyhow::Result<(
    rd_core::CollectorBatch,
    Vec<rd_core::CollectorPackage>,
    Vec<rd_core::LinkCandidate>,
)> {
    let (parsed, stored) = torrent.store_torrent_file(content).await?;
    let source_url = Url::from_file_path(&stored).map_err(|()| {
        anyhow::anyhow!("stored torrent path is not absolute: {}", stored.display())
    })?;
    // Cleaned around a password marker, which the store takes off (RD-1640-03).
    let display_name = rd_files::change_around_marker(&parsed.name, rd_files::sanitize_file_name);
    // The name of a one-file torrent is its file's; the package keeps no extension of it, as an
    // NZB's does not (RD-1490-13).
    let package_name = optional_text(package_name).unwrap_or_else(|| {
        rd_files::package_name_from_file_name(&rd_files::split_file_name(&display_name).0)
    });
    let intake = database
        .add_collector_batch(rd_db::NewCollectorBatch {
            package_hints: Vec::new(),
            mirror_hints: Vec::new(),
            source,
            source_label,
            package_name: Some(package_name),
            password: None,
            passwords: Vec::new(),
            category_id,
            priority,
            urls: vec![source_url],
            providers: vec![Some(rd_core::TORRENT_PROVIDER.to_owned())],
            file_names: vec![Some(display_name)],
            sizes: vec![Some(
                rd_core::ByteCount::new(parsed.total_bytes).map_err(anyhow::Error::msg)?,
            )],
            requests: Vec::new(),
            body_refs: Vec::new(),
            auto_check: false,
            source_attributes: Vec::new(),
        })
        .await?;
    // The file tree is stored on the candidate so it can be reviewed before queueing.
    let state = rd_core::TorrentCandidateState::ready(parsed.metadata);
    for candidate in &intake.2 {
        database
            .set_candidate_torrent_state(candidate.id, state.clone())
            .await?;
    }
    Ok(intake)
}

/// The fixed listen port another program holds, when that is why the torrent engine refused
/// (RD-1250-04). Here so an area without its own `rd-torrent` dependency can name the conflict.
#[must_use]
pub fn torrent_port_in_use(error: &anyhow::Error) -> Option<u16> {
    rd_torrent::port_in_use(error)
}

/// Refuses torrent work while the service is switched off.
pub async fn ensure_torrent_service_enabled(state: &AppState) -> Result<(), ApiError> {
    let settings = crate::settings_store::read_settings(state).await?;
    if settings.torrent_service_enabled {
        return Ok(());
    }
    Err(ApiError::bad_request(
        "torrent.service_disabled",
        "The BitTorrent service is switched off",
    ))
}

/// The source a torrent the online check re-routed is queued with (RD-130-18).
///
/// The check read the file to name the package (RD-120-68), so the address has been asked
/// once already. Queued with it, the engine would ask again, and an indexer that counts or
/// limits grabs counts two. The copy the check kept is stored like an upload instead and the
/// row gets its `file://` source. When there is no usable copy — expired, or the metadata
/// came from elsewhere — the address stays the source and the download fetches it again,
/// which is logged rather than left to happen silently.
pub async fn checked_torrent_source(
    state: &AppState,
    candidate: &rd_core::LinkCandidate,
    stored: &rd_core::TorrentCandidateState,
) -> Url {
    let Some(metadata) = stored
        .metadata
        .as_ref()
        .filter(|_| matches!(candidate.url.scheme(), "http" | "https"))
    else {
        return candidate.url.clone();
    };
    let url = rd_core::redact_url(&candidate.url);
    match state
        .queue
        .torrent
        .promote_prefetched(candidate.id, &metadata.info_hash)
        .await
    {
        Ok(Some(path)) => match Url::from_file_path(&path) {
            Ok(source) => return source,
            Err(()) => {
                tracing::warn!(path = %path.display(), "stored torrent path is not absolute");
            }
        },
        Ok(None) => tracing::info!(
            %url,
            "no kept copy of the torrent read at the check; the download fetches it again"
        ),
        Err(error) => tracing::warn!(
            %url,
            %error,
            "the torrent read at the check could not be reused; the download fetches it again"
        ),
    }
    candidate.url.clone()
}

/// Drops the torrents the check kept for links that are gone or queued (RD-130-18).
///
/// Called where links leave the LinkGrabber. A path that is missed only leaves a file behind
/// until its age runs out.
pub async fn prune_checked_torrents(state: &AppState) {
    match state.database.list_candidates().await {
        Ok(candidates) => {
            let open = candidates
                .into_iter()
                .filter(|candidate| candidate.state != rd_core::LinkCandidateState::Enqueued)
                .map(|candidate| candidate.id)
                .collect();
            state.queue.torrent.prune_prefetched(&open).await;
        }
        Err(error) => tracing::warn!(%error, "kept torrents could not be pruned"),
    }
}

/// Display name of a magnet link (its `dn` parameter, else the info hash tail).
pub fn magnet_name(url: &Url) -> String {
    url.query_pairs()
        .find(|(key, _)| key == "dn")
        .and_then(|(_, value)| optional_text(Some(value)))
        .unwrap_or_else(|| {
            url.query_pairs()
                .find(|(key, _)| key == "xt")
                .map(|(_, value)| {
                    let value = value.into_owned();
                    let tail = value.rsplit(':').next().unwrap_or(&value).to_owned();
                    format!("torrent-{}", tail.chars().take(12).collect::<String>())
                })
                .unwrap_or_else(|| "torrent".to_owned())
        })
}

#[cfg(test)]
mod tests {
    use super::{add_torrent_to_collector, magnet_name};

    const SINGLE_FILE_TORRENT: &[u8] =
        b"d4:infod6:lengthi1e4:name8:test.bin12:piece lengthi16384e6:pieces20:aaaaaaaaaaaaaaaaaaaaee";

    #[test]
    fn magnet_names_come_from_dn_or_hash() {
        let named = url::Url::parse(
            "magnet:?xt=urn:btih:aaaabbbbccccddddeeeeffff0000111122223333&dn=My+ISO",
        )
        .expect("magnet");
        assert_eq!(magnet_name(&named), "My ISO");
        let unnamed =
            url::Url::parse("magnet:?xt=urn:btih:aaaabbbbccccddddeeeeffff0000111122223333")
                .expect("magnet");
        assert_eq!(magnet_name(&unnamed), "torrent-aaaabbbbcccc");
    }

    #[tokio::test]
    async fn uploaded_torrent_uses_an_absolute_source_and_waits_in_the_linkgrabber() {
        // The service defaults are relative (`data/rdownloader.sqlite3`), which triggered the
        // original "Stored torrent path is not absolute" failure.
        let directory = tempfile::tempdir_in(".").expect("relative temporary directory");
        let current = std::env::current_dir().expect("current directory");
        let relative = directory
            .path()
            .strip_prefix(current)
            .expect("temporary directory below current directory");
        assert!(!relative.is_absolute());
        let database = rd_db::Database::open(relative.join("rdownloader.sqlite3"))
            .await
            .expect("database");
        let settings = rd_torrent::shared_settings(&database)
            .await
            .expect("torrent settings");
        let torrent = rd_torrent::TorrentService::start(
            database.clone(),
            settings,
            relative.join("data"),
            relative.join("downloads"),
        );

        let (_, packages, candidates) = add_torrent_to_collector(
            &database,
            &torrent,
            SINGLE_FILE_TORRENT,
            rd_core::IngressSource::Manual,
            Some("test.torrent".to_owned()),
            Some("Reviewed torrent".to_owned()),
            None,
            Some(rd_core::DownloadPriority::High),
        )
        .await
        .expect("torrent intake");

        assert_eq!(packages.len(), 1);
        assert_eq!(packages[0].name, "Reviewed torrent");
        assert_eq!(packages[0].priority, rd_core::DownloadPriority::High);
        assert_eq!(candidates.len(), 1);
        assert_eq!(candidates[0].state, rd_core::LinkCandidateState::Online);
        assert_eq!(
            candidates[0].provider.as_deref(),
            Some(rd_core::TORRENT_PROVIDER)
        );
        assert_eq!(candidates[0].file_name.as_deref(), Some("test.bin"));
        assert_eq!(candidates[0].size.map(rd_core::ByteCount::get), Some(1));
        let stored = candidates[0]
            .url
            .to_file_path()
            .expect("file URL points at stored torrent");
        assert!(stored.is_absolute());
        assert!(stored.exists());

        // Unnamed, a torrent of one file names the package after the file without its
        // extension, so the package folder is no `movie.mkv` (RD-1490-13).
        let (_, packages, candidates) = add_torrent_to_collector(
            &database,
            &torrent,
            b"d4:infod6:lengthi1e4:name9:movie.mkv12:piece lengthi16384e6:pieces20:bbbbbbbbbbbbbbbbbbbbee",
            rd_core::IngressSource::Api,
            None,
            None,
            None,
            None,
        )
        .await
        .expect("unnamed torrent intake");
        assert_eq!(packages[0].name, "movie");
        assert_eq!(candidates[0].file_name.as_deref(), Some("movie.mkv"));
        torrent.shutdown();
    }
}
