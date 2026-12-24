//! MCP tools for a torrent's panel: detail, file plan, trackers and seeding (RD-120-32), and the
//! recheck and move of a torrent's data (RD-1100-10).
//!
//! RD-120-29 called the panel "a live technical panel measured in seconds". It is also the only
//! place a torrent's files, trackers and seeding are decided, so a caller that cannot open it
//! had no way to do any of that. The six read-outs are one tool with a `view`, all priced
//! `api:read` like their routes; the writes are one tool per decision, priced `api:queue`.

use axum::extract::State;
use rd_api_core::extract::{Json, Path, Query};
use rmcp::{handler::server::wrapper::Parameters, tool, tool_router};

use super::{
    RdMcpServer,
    error::{McpToolResult, api_error, parse_id, respond},
    params_config::IdParams,
    params_handling::{
        EngineView, EngineViewParams, IdBodyParams, SeedingParams, TorrentView, TorrentViewParams,
        TrackerAction, TrackersParams, body,
    },
};
use crate::{ApiError, torrent_control as control, torrent_trackers as trackers};

/// Serialises one route's answer, so the arms of a `view` match share a type.
fn value<T: serde::Serialize>(answer: T) -> Result<serde_json::Value, ApiError> {
    serde_json::to_value(answer)
        .map_err(|error| ApiError::bad_request("request.body_invalid", error.to_string()))
}

#[tool_router(router = torrent_router, vis = "pub(crate)")]
impl RdMcpServer {
    #[tool(
        description = "Read a queued torrent (the download id from list_downloads). view=summary: files, sizes, progress and the file plan; peers: connected peers, paged with limit and cursor; pieces: piece availability; stats: aggregate transfer figures; trackers: trackers and their announce state; seeding: the seeding policy in force and where each value comes from. A token without api:queue reads a tracker address without its path and parameters."
    )]
    pub async fn get_torrent_details(
        &self,
        Parameters(params): Parameters<TorrentViewParams>,
    ) -> McpToolResult {
        let id: rd_core::DownloadId = match parse_id(&params.id) {
            Ok(id) => id,
            Err(error) => return Ok(api_error(error)),
        };
        let state = State(self.state.clone());
        let result = async {
            match params.view {
                TorrentView::Summary => {
                    value(control::get_download_torrent(state, Path(id)).await?.0)
                }
                TorrentView::Peers => value(
                    trackers::torrent_peers(
                        state,
                        Path(id),
                        Query(trackers::PeerPageQuery {
                            limit: params.limit,
                            cursor: params.cursor,
                        }),
                    )
                    .await?
                    .0,
                ),
                TorrentView::Pieces => value(trackers::torrent_pieces(state, Path(id)).await?.0),
                TorrentView::Stats => value(trackers::torrent_stats(state, Path(id)).await?.0),
                TorrentView::Trackers => value(trackers::list_trackers(state, Path(id)).await?.0),
                TorrentView::Seeding => {
                    value(control::get_download_seeding(state, Path(id)).await?.0)
                }
            }
        }
        .await;
        respond(result)
    }

    #[tool(
        description = "Decide which files of a queued torrent are fetched and in which order. `body` is the REST body of PUT /api/v1/downloads/{id}/torrent/plan: included and excluded file indices, priorities [{index, priority}], exclusion_patterns (globs), sequential. Read the files with get_torrent_details view=summary first."
    )]
    pub async fn set_torrent_file_plan(
        &self,
        Parameters(params): Parameters<IdBodyParams>,
    ) -> McpToolResult {
        let result = async {
            let id = parse_id(&params.id)?;
            let request = body(serde_json::Value::Object(params.body))?;
            let Json(answer) = control::put_download_torrent_plan(
                State(self.state.clone()),
                Path(id),
                Json(request),
            )
            .await?;
            Ok(answer)
        }
        .await;
        respond(result)
    }

    #[tool(
        description = "Act on a queued torrent's trackers. action=set replaces the list with `trackers`, each {id} to keep an existing one (ids from get_torrent_details view=trackers) or {url} to add one, with an optional tier; the list is authoritative, so an entry left out is removed and not asked again, also one the torrent names itself; a running torrent takes the change up at once, a paused one when it is resumed. reannounce announces now; scrape asks for seeder and leecher counts. An entry with blocked local_network is on this machine or in the local network and is not asked while the setting torrent_local_trackers_allowed is off."
    )]
    pub async fn update_torrent_trackers(
        &self,
        Parameters(params): Parameters<TrackersParams>,
    ) -> McpToolResult {
        let id: rd_core::DownloadId = match parse_id(&params.id) {
            Ok(id) => id,
            Err(error) => return Ok(api_error(error)),
        };
        let state = State(self.state.clone());
        let result = async {
            match params.action {
                TrackerAction::Set => {
                    let request = body(serde_json::json!({
                        "trackers": params.trackers.unwrap_or_default(),
                    }))?;
                    value(
                        trackers::put_trackers(state, Path(id), Json(request))
                            .await?
                            .0,
                    )
                }
                TrackerAction::Reannounce => value(trackers::reannounce(state, Path(id)).await?.0),
                TrackerAction::Scrape => value(trackers::scrape_trackers(state, Path(id)).await?.0),
            }
        }
        .await;
        respond(result)
    }

    #[tool(
        description = "Override how long one queued torrent seeds. `body` is the REST body of PUT /api/v1/downloads/{id}/torrent/seeding: enabled, ratio, time_minutes, time_unlimited; a field left out keeps inheriting. clear=true drops the override so the category and global values apply again."
    )]
    pub async fn set_torrent_seeding(
        &self,
        Parameters(params): Parameters<SeedingParams>,
    ) -> McpToolResult {
        let result = async {
            let id = parse_id(&params.id)?;
            let state = State(self.state.clone());
            let Json(answer) = if params.clear.unwrap_or(false) {
                control::delete_download_seeding(state, Path(id)).await?
            } else {
                let request = body(serde_json::Value::Object(params.body))?;
                control::put_download_seeding(state, Path(id), Json(request)).await?
            };
            Ok(answer)
        }
        .await;
        respond(result)
    }

    #[tool(
        description = "Stop a finished torrent seeding now, whatever its ratio and time targets say."
    )]
    pub async fn stop_seeding(&self, Parameters(params): Parameters<IdParams>) -> McpToolResult {
        let result = async {
            let id = parse_id(&params.id)?;
            let Json(answer) =
                crate::torrent_handlers::stop_seeding(State(self.state.clone()), Path(id)).await?;
            Ok(answer)
        }
        .await;
        respond(result)
    }

    #[tool(
        description = "Check a queued torrent's data against its piece hashes again (the download id from list_downloads), e.g. after its files were replaced by hand. A seeding torrent is checked at once and keeps seeding, fetching again what no longer verifies; a running one is stopped, checked and runs on; any other is checked when it starts next. Refused with torrent.relocation_running while the torrent's files are being moved; ask again when the move is over. While the check runs, get_torrent_details view=stats shows `checking`; its result is `recheck` in view=summary (verified_bytes against total_bytes)."
    )]
    pub async fn recheck_torrent(&self, Parameters(params): Parameters<IdParams>) -> McpToolResult {
        let result = async {
            let id = parse_id(&params.id)?;
            let (_, Json(answer)) =
                crate::torrent_handlers::recheck_torrent(State(self.state.clone()), Path(id))
                    .await?;
            Ok(answer)
        }
        .await;
        respond(result)
    }

    #[tool(
        description = "Move a seeding or paused torrent's files to another folder; it keeps its queue row and seeds on from there after one check of its data. `body` is the REST body of POST /api/v1/downloads/{id}/torrent/move: storage_root_id (from list_configuration section storage_roots) and relative_path below that root; the package keeps a folder of its own name inside it. Refused when the package holds other downloads, the folder is taken or lies inside the torrent's own folder or around it (torrent.move_same_place, also by a link or a second mount), or a copy to another disk would not fit; torrent.move_busy means the torrent is being checked or added right now, so try again shortly. The move runs in the background: get_torrent_details view=summary shows `relocation` while it runs and `relocation_error` when it failed and everything was left where it was."
    )]
    pub async fn move_torrent(
        &self,
        Parameters(params): Parameters<IdBodyParams>,
    ) -> McpToolResult {
        let result = async {
            let id = parse_id(&params.id)?;
            let request = body(serde_json::Value::Object(params.body))?;
            let (_, Json(answer)) = crate::torrent_handlers::move_torrent(
                State(self.state.clone()),
                Path(id),
                Json(request),
            )
            .await?;
            Ok(answer)
        }
        .await;
        respond(result)
    }

    #[tool(
        description = "Set the seeding policy every torrent of one category inherits (category id from list_configuration section categories). `body` is {enabled, ratio, time_minutes, time_unlimited}; clear=true drops the category's policy so the global one applies."
    )]
    pub async fn set_category_seeding(
        &self,
        Parameters(params): Parameters<SeedingParams>,
    ) -> McpToolResult {
        let result = async {
            let id = parse_id(&params.id)?;
            let state = State(self.state.clone());
            let Json(answer) = if params.clear.unwrap_or(false) {
                control::delete_category_seeding(state, Path(id)).await?
            } else {
                let request = body(serde_json::Value::Object(params.body))?;
                control::put_category_seeding(state, Path(id), Json(request)).await?
            };
            Ok(answer)
        }
        .await;
        respond(result)
    }

    #[tool(
        description = "Read the torrent engine. view=capabilities: what it supports (sequential download, encryption, DHT, a speed limit per torrent, ...); view=network_status: bound interface, kill switch, proxy, blocklist and UPnP state, and port_in_use, the fixed listen port another program holds so the engine does not listen there."
    )]
    pub async fn get_torrent_engine(
        &self,
        Parameters(params): Parameters<EngineViewParams>,
    ) -> McpToolResult {
        let state = State(self.state.clone());
        match params.view {
            EngineView::Capabilities => respond(Ok::<_, ApiError>(
                crate::torrent_handlers::torrent_capabilities(state).await.0,
            )),
            EngineView::NetworkStatus => respond(Ok::<_, ApiError>(
                crate::torrent_handlers::torrent_network_status(state)
                    .await
                    .0,
            )),
        }
    }

    #[tool(
        description = "Test the torrent engine's incoming peer port from this machine alone; no outside service is asked. Starts the engine when it is not running. verdict: reachable (a peer connected in), listening (the listener answers locally, but no peer has connected in yet, so reachability from the internet is unproven), not_listening, or unavailable (the session could not start; see error, and port_in_use when another program holds the fixed listen port). Also reports listen_port, announce_port, local_tcp_accepted, live_torrents, incoming_peers and whether UPnP and a peer proxy are set; upnp_skipped (code torrent.upnp_no_ca_store, detail) says that UPnP was requested but left out because the system has no CA certificates. Refused with torrent.service_disabled while BitTorrent is switched off."
    )]
    pub async fn test_torrent_port(&self) -> McpToolResult {
        let result = async {
            let Json(answer) =
                crate::torrent_handlers::test_torrent_port(State(self.state.clone())).await?;
            Ok(answer)
        }
        .await;
        respond(result)
    }

    #[tool(
        description = "List this machine's network interfaces, the names the torrent engine can be bound to in the settings document (torrent bind interface)."
    )]
    pub async fn list_network_interfaces(&self) -> McpToolResult {
        respond(Ok::<_, ApiError>(
            crate::torrent_handlers::torrent_interfaces().await.0,
        ))
    }
}
