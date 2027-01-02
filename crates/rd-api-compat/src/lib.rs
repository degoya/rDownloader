//! Compatibility adapters for automation clients that speak someone else's API.
//!
//! Kept apart from `/api/v1` on purpose. These surfaces exist to satisfy clients written
//! against SABnzbd, qBittorrent and aria2, so their shapes, their status vocabulary and their
//! error conventions are theirs, not ours — and the native contract must never be bent to make
//! one of them fit. They translate at the edge and reuse the same handlers, validation and error
//! codes underneath.

#![warn(unreachable_pub)]

pub(crate) mod aria2;
mod category;
pub(crate) mod qbittorrent;
pub(crate) mod sabnzbd;

use axum::Router;

// The modules of the crates below, at this crate's root, so that a module here names them as
// `crate::…` exactly as it did while the HTTP surface was one crate (RD-160-06).
use rd_api_core::{ApiError, AppState, client, destination, dto, torrent_intake};
use rd_api_intake::{collector_enqueue, nzb_handlers};
use rd_api_queue::{download_handlers, package_handlers, torrent_control};

/// Every compatibility route, merged into the application router.
///
/// Takes the state because the qBittorrent half authenticates with a layer rather than with a
/// call inside each handler, and a layer needs the state at build time. SABnzbd needs no such
/// thing: it has a single entry point, so a mode added to its `match` is behind the check by
/// construction. aria2 takes it for its own switch, which a layer reads per request.
pub fn routes(state: &AppState) -> Router<AppState> {
    sabnzbd::routes()
        .merge(qbittorrent::routes(state))
        .merge(aria2::routes(state))
}

/// The answer to a key over its call limit (RD-1200-04), the same on every adapter: a plain
/// `429` with `Retry-After`, which SABnzbd, qBittorrent and aria2 clients back off on.
pub(crate) fn rate_limited(retry_after_seconds: u64) -> axum::response::Response {
    use axum::response::IntoResponse;
    (
        axum::http::StatusCode::TOO_MANY_REQUESTS,
        [(
            axum::http::header::RETRY_AFTER,
            retry_after_seconds.to_string(),
        )],
        "Too many calls for this API key; try again later.",
    )
        .into_response()
}
