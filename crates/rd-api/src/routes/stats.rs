//! The metrics exposition and the transfer statistics (RD-110-01), with the traffic per Usenet
//! server (RD-1100-05) and the speed per hoster (RD-1750-02).

use axum::{
    Router,
    routing::{get, post},
};
use utoipa::OpenApi;

use crate::{AppState, data_reset_handlers, hoster_speed_handlers, metrics, stats_handlers};

/// Session- or token-authenticated routes of this area.
pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/v1/metrics", get(metrics::scrape_metrics))
        .route(
            "/api/v1/stats/transfers",
            get(stats_handlers::transfer_stats),
        )
        .route(
            "/api/v1/stats/transfers/clear",
            post(data_reset_handlers::clear_transfer_stats),
        )
        .route(
            "/api/v1/stats/usenet-servers",
            get(stats_handlers::usenet_server_traffic),
        )
        .route(
            "/api/v1/stats/hosters",
            get(hoster_speed_handlers::hoster_speed),
        )
}

/// OpenAPI operations of this area.
#[derive(OpenApi)]
#[openapi(paths(
    metrics::scrape_metrics,
    stats_handlers::transfer_stats,
    data_reset_handlers::clear_transfer_stats,
    stats_handlers::usenet_server_traffic,
    hoster_speed_handlers::hoster_speed,
))]
pub(crate) struct Doc;
