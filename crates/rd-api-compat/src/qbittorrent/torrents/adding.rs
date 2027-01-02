//! `torrents/add`: a torrent file or a link handed over by an *arr client.

use axum::extract::FromRequest;

use super::*;

/// What one `torrents/add` call asks for, whichever of the two encodings it came in.
#[derive(Default)]
struct AddRequest {
    files: Vec<axum::body::Bytes>,
    urls: Vec<String>,
    category: Option<String>,
    paused: bool,
}

impl AddRequest {
    /// One text field. Both encodings go through here, so they differ only in how a field is
    /// read, never in what it means or how it is checked.
    fn text_field(&mut self, name: &str, value: &str) {
        match name {
            "urls" => self.urls.extend(
                value
                    .lines()
                    .map(str::trim)
                    .filter(|line| !line.is_empty())
                    .map(str::to_owned),
            ),
            "category" => self.category = Some(value.to_owned()),
            "paused" | "stopped" => self.paused = value.trim().eq_ignore_ascii_case("true"),
            // `savepath`, `tags`, `sequentialDownload` and the rest are read by qBittorrent
            // and ignored here: categories and routing rules decide where a download lands.
            _ => {}
        }
    }
}

/// `POST /api/v2/torrents/add`: a `.torrent` upload, a magnet, or both.
///
/// qBittorrent queues immediately, so this bypasses the LinkGrabber review the native
/// upload keeps — an automation client has already decided what it wants and polls for the
/// torrent to appear. It answers an empty 200, as older qBittorrent does; clients fail only on
/// `Fails.`.
///
/// The body is `multipart/form-data` or `application/x-www-form-urlencoded`, as qBittorrent
/// takes it: Sonarr and Radarr send a magnet as a plain form (`urls`, `category`, `paused`) and
/// only a `.torrent` upload as multipart (RD-1430-12). A file travels in multipart only; any
/// other content type is refused like an unreadable torrent.
pub(crate) async fn add(
    State(state): State<AppState>,
    request: axum::extract::Request,
) -> Response {
    let Some(AddRequest {
        files,
        urls,
        category,
        paused,
    }) = read_request(&state, request).await
    else {
        return failure();
    };
    if files.is_empty() && urls.is_empty() {
        return failure();
    }
    // Every link is checked before the first file is queued (RD-1560-14): refused half-way, the
    // files would be queued already, and the client's retry would queue them a second time.
    let Some(magnets) = urls
        .iter()
        .map(String::as_str)
        .map(magnet)
        .collect::<Option<Vec<_>>>()
    else {
        return failure();
    };
    let Ok(category_id) =
        crate::category::resolve_category(&state, category.as_deref(), "qBittorrent").await
    else {
        return failure();
    };
    // Before the first one is queued as well: refused behind the LinkGrabber's intake, a torrent
    // stayed there, and every retry of the client added it once more (RD-1780-01).
    if let Err(error) =
        crate::destination::intake_destination(&state.database, &state.scheduler, category_id).await
    {
        return refused(&error);
    }
    for content in &files {
        let parsed = match state.queue.torrent.store_torrent_file(content).await {
            Ok((parsed, _)) => parsed,
            // It could not be kept, a full data folder for one.
            Err(error) if error.chain().any(|cause| cause.is::<std::io::Error>()) => {
                return refused(&error.into());
            }
            // The one thing that is wrong with the torrent itself.
            Err(_) => return failure(),
        };
        let hash = map::normalize_hash(&parsed.info_hash);
        match is_queued(&state, &hash, category_id).await {
            Ok(true) => continue,
            Ok(false) => {}
            Err(unavailable) => return *unavailable,
        }
        if let Err(error) = add_file(&state, content, category_id, paused).await {
            return refused(&error);
        }
    }
    for magnet in magnets {
        if let Some(hash) = map::hash_from_magnet(&magnet) {
            match is_queued(&state, &hash, category_id).await {
                Ok(true) => continue,
                Ok(false) => {}
                Err(unavailable) => return *unavailable,
            }
        }
        if let Err(error) = add_magnet(&state, magnet, category_id, paused).await {
            return refused(&error);
        }
    }
    ok()
}

/// Whether the torrent is loading or seeding here already for the same category. Handed over
/// once more it is answered like a new one and not queued twice: both rows would carry one hash,
/// and the client could not tell them apart (RD-1780-01). One that finished or failed is loaded
/// again, as the client wants it.
async fn is_queued(
    state: &AppState,
    hash: &str,
    category_id: Option<rd_core::CategoryId>,
) -> Result<bool, Box<Response>> {
    use rd_core::{DownloadState, PackageState};
    Ok(views(state, &Wanted::one(hash)).await?.iter().any(|view| {
        // Without a category asked for, the routing rules chose one; any is the same then.
        category_id.is_none_or(|id| view.package.category_id == Some(id))
            && match view.download.state {
                DownloadState::Seeding => true,
                DownloadState::Completed | DownloadState::Failed | DownloadState::Cancelled => {
                    false
                }
                _ => view.package.state != PackageState::Failed,
            }
    }))
}

/// Marks the torrents of `package` as handed over by an application, which is what later lets it
/// take them away with their files. A mark that cannot be written costs only that: the torrent
/// is queued, and refusing the call now would have the client send it a second time.
async fn mark_handed_over(state: &AppState, package: rd_core::PackageId) {
    let marked = async {
        for file in state.database.downloads_for_package(package).await? {
            if file.kind != rd_core::DownloadKind::Torrent {
                continue;
            }
            let Ok(_) = state
                .database
                .update_download_torrent_state(file.id, |stored| {
                    stored.handed_over = true;
                    Ok::<_, std::convert::Infallible>(())
                })
                .await?;
        }
        anyhow::Ok(())
    };
    if let Err(error) = marked.await {
        tracing::warn!(
            package_id = %package,
            error = %format!("{error:#}"),
            "the torrent could not be marked as handed over; its files will not be removed for the application"
        );
    }
}

/// Reads the body by its media type; `None` for any other type or a body that cannot be read.
async fn read_request(state: &AppState, request: axum::extract::Request) -> Option<AddRequest> {
    let media_type = request
        .headers()
        .get(axum::http::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(';').next())
        .map(|value| value.trim().to_ascii_lowercase())?;
    match media_type.as_str() {
        "multipart/form-data" => {
            let multipart = Multipart::from_request(request, state).await.ok()?;
            read_multipart(multipart).await
        }
        "application/x-www-form-urlencoded" => {
            let body = axum::body::Bytes::from_request(request, state).await.ok()?;
            let mut add = AddRequest::default();
            for (name, value) in url::form_urlencoded::parse(&body) {
                add.text_field(&name, &value);
            }
            Some(add)
        }
        _ => None,
    }
}

async fn read_multipart(mut multipart: Multipart) -> Option<AddRequest> {
    let mut add = AddRequest::default();
    while let Some(field) = multipart.next_field().await.ok()? {
        let name = field.name().unwrap_or_default().to_owned();
        if matches!(name.as_str(), "torrents" | "fileselect[]") {
            add.files.push(field.bytes().await.ok()?);
        } else if let Ok(text) = field.text().await {
            add.text_field(&name, &text);
        }
    }
    Some(add)
}

pub(super) async fn add_file(
    state: &AppState,
    content: &[u8],
    category_id: Option<rd_core::CategoryId>,
    paused: bool,
) -> Result<(), crate::ApiError> {
    let (_, packages, _) = crate::torrent_intake::add_torrent_to_collector(
        &state.database,
        &state.queue.torrent,
        content,
        rd_core::IngressSource::Api,
        Some("qbittorrent".to_owned()),
        None,
        category_id,
        None,
    )
    .await?;
    for package in packages {
        let queued =
            crate::collector_enqueue::enqueue_package(state, package.id, paused, None).await?;
        mark_handed_over(state, queued.package.id).await;
    }
    Ok(())
}

/// `url` as a magnet, or `None` for anything else.
///
/// Only magnets: an `http(s)` entry here would ask the service to fetch a URL chosen by the
/// caller, which is the same refusal the SABnzbd adapter makes for `addurl`.
fn magnet(url: &str) -> Option<url::Url> {
    url::Url::parse(url)
        .ok()
        .filter(|parsed| parsed.scheme() == "magnet")
}

/// Queues one magnet, paused when the client asked for it (`paused` or `stopped`), as a file
/// is (RD-1560-14).
async fn add_magnet(
    state: &AppState,
    magnet: url::Url,
    category_id: Option<rd_core::CategoryId>,
    paused: bool,
) -> Result<(), crate::ApiError> {
    let name = crate::torrent_intake::magnet_name(&magnet);
    let package = crate::torrent_intake::enqueue_torrent_with(
        &state.database,
        &state.scheduler,
        crate::torrent_intake::TorrentEntry {
            source: magnet,
            name: crate::torrent_intake::TorrentName::Derived(name),
            size: None,
            category_id,
            // qBittorrent names no package priority: the category decides (RD-1590-06).
            priority: None,
            start_paused: paused,
        },
    )
    .await?;
    mark_handed_over(state, package.id).await;
    Ok(())
}

/// The torrent is fine and is not taken all the same: no space, no usable target, a store that
/// failed. `409` with the reason, where `415` sent the person looking at the torrent.
fn refused(error: &crate::ApiError) -> Response {
    tracing::warn!(
        error = error.message(),
        "a torrent handed over by an application was not taken"
    );
    (
        axum::http::StatusCode::CONFLICT,
        failure_body(error.message()),
    )
        .into_response()
}

/// qBittorrent's failure body for `torrents/add`: the request or the torrent is not valid.
pub(super) fn failure() -> Response {
    (
        axum::http::StatusCode::UNSUPPORTED_MEDIA_TYPE,
        "Torrent file is not valid",
    )
        .into_response()
}
