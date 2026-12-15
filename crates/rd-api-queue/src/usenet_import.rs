//! Usenet servers taken over from SABnzbd or NZBGet (RD-1590-02).
//!
//! Two steps, both with the file: the preview reads it and answers what each server would become,
//! never with its password; the takeover reads the same file again and creates the servers the
//! person chose, by the keys the preview gave. Nothing of the file is kept between the two — no
//! decrypted or decoded password waits anywhere for the second call — and nothing is written into
//! SABnzbd or NZBGet.
//!
//! A server goes through the same creation as a typed one (`insert_usenet_server`), so its
//! password lands in `rd-secrets` and nowhere else. A quota is taken over with the action `pause`
//! and no reset day (the owner's decision); a relaxed certificate check in the file is only a
//! hint, the check stays on here.

use axum::extract::State;
use rd_api_core::{
    extract::Json,
    foreign_config::{self, ForeignFormat, ForeignServer},
    import_upload::{self, ImportFileBody},
};
use rd_secrets::ExposeSecret;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::{
    ApiError, AppState, dto::CreateUsenetServerRequest, usenet_handlers::insert_usenet_server,
};

/// The most connections a server takes here (`validate_server_fields`).
const MAX_CONNECTIONS: u32 = 32;
/// The longest server name (`validate_name`); a numbered copy keeps room for its suffix.
const NAME_LIMIT: usize = 100;
const NAME_BASE_LIMIT: usize = 90;

/// The file says `0` connections, which is "off" there; the server is taken over switched off.
pub const HINT_CONNECTIONS_OFF: &str = "usenet_import.connections_off";
/// More connections than a server takes here; capped.
pub const HINT_CONNECTIONS_CAPPED: &str = "usenet_import.connections_capped";
/// The name is taken here; the server gets a numbered one.
pub const HINT_RENAMED: &str = "usenet_import.renamed";

/// What the takeover would do with one server.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum UsenetImportStatus {
    /// Can be taken over; `hints` may name what changes on the way.
    Ready,
    /// A server with the same host, port and user is here already (`existing_id`).
    Exists,
    /// The file names no host.
    Incomplete,
    /// Cannot be taken over; `reason` says why.
    Refused,
}

/// One server of the file as it would be created here. Never carries its password.
#[derive(Debug, Serialize, ToSchema)]
pub struct UsenetImportCandidate {
    /// Names the server in the takeover's `keys`: SABnzbd's section name, NZBGet's `ServerN`.
    pub key: String,
    /// The name it gets here; numbered when the file's name is taken.
    pub name: String,
    /// The server's host name.
    pub host: String,
    /// The server's port.
    pub port: u16,
    /// Whether it connects with TLS.
    pub tls: bool,
    /// The user name, when the file has one.
    pub username: Option<String>,
    /// Whether the file holds a password for it. The password itself is never answered.
    pub has_password: bool,
    /// Connections, capped at what a server takes here.
    pub max_connections: u16,
    /// The file's order, compacted to 0, 1, 2 …; lower goes first, as there.
    pub priority: i32,
    /// Whether it is taken over switched on.
    pub enabled: bool,
    /// The quota taken over with the action `pause` and no reset day.
    pub quota_bytes: Option<u64>,
    /// What the takeover would do with it.
    pub status: UsenetImportStatus,
    /// Why the server is refused, a stable code.
    pub reason: Option<String>,
    /// What changes on the way, stable codes under `usenet_import.`.
    pub hints: Vec<String>,
    /// The file's settings that have nothing to map onto here, by their names in the file.
    pub ignored: Vec<String>,
    /// Whether the interface ticks it at first: switched on and ready.
    pub selected: bool,
    /// The server here it matches, when `status` is `exists`.
    pub existing_id: Option<rd_core::UsenetServerId>,
}

/// What the preview answers.
#[derive(Debug, Serialize, ToSchema)]
pub struct UsenetImportPreview {
    /// Which program's configuration the file is.
    pub format: ForeignFormat,
    /// Every server of the file, in file order.
    pub servers: Vec<UsenetImportCandidate>,
}

/// The takeover's choices, sent as JSON text in the `choices` field beside the file.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct UsenetImportChoices {
    /// The `key`s of the servers to create, as the preview answered them.
    pub keys: Vec<String>,
}

/// One chosen server that was not created, or created without its quota.
#[derive(Debug, Serialize, ToSchema)]
pub struct UsenetImportRefusal {
    /// The candidate's `key`.
    pub key: String,
    /// Why, a stable code.
    pub code: String,
}

/// What the takeover did.
#[derive(Debug, Serialize, ToSchema)]
pub struct UsenetImportOutcome {
    /// The servers created.
    pub created: Vec<rd_core::UsenetServer>,
    /// The servers refused, with why.
    pub refused: Vec<UsenetImportRefusal>,
}

/// Preview the Usenet servers in a SABnzbd or NZBGet configuration.
///
/// The upload is `sabnzbd.ini`, a SABnzbd backup or `nzbget.conf`. The answer lists each server
/// with its status and whether a password is present, never the password; nothing is stored.
#[utoipa::path(post, path = "/api/v1/usenet/server-import/preview", tag = "usenet", request_body(content((Vec<u8> = "multipart/form-data"), (import_upload::ImportFileUpload = "application/json"))), responses((status = 200, body = UsenetImportPreview), (status = 400, description = "The file is no SABnzbd or NZBGet configuration, not UTF-8, or a damaged or hostile archive (`import.*`)"), (status = 413, description = "The file is over 1 MiB (text) or 16 MiB (archive): `import.too_large`")))]
pub async fn preview_usenet_server_import(
    State(state): State<AppState>,
    body: ImportFileBody,
) -> Result<Json<UsenetImportPreview>, ApiError> {
    let file = import_upload::read_import_file(body).await?;
    let config = foreign_config::read(&file)?;
    drop(file);
    let existing = state.database.list_usenet_servers().await?;
    let servers = config.servers();
    Ok(Json(UsenetImportPreview {
        format: config.format(),
        servers: candidates(&servers, &existing),
    }))
}

/// Take over the chosen Usenet servers from a SABnzbd or NZBGet configuration.
///
/// The same file as for the preview, with the servers to create; passwords go straight into the
/// secret store. The answer lists what was created and what was refused, and why.
#[utoipa::path(post, path = "/api/v1/usenet/server-import", tag = "usenet", request_body(content((Vec<u8> = "multipart/form-data"), (import_upload::ImportFileUpload = "application/json"))), responses((status = 200, body = UsenetImportOutcome), (status = 400, description = "As the preview, or `choices` missing or not `{\"keys\": [...]}`: `import.choices_invalid`"), (status = 413, description = "`import.too_large`")))]
pub async fn import_usenet_servers(
    State(state): State<AppState>,
    body: ImportFileBody,
) -> Result<Json<UsenetImportOutcome>, ApiError> {
    let file = import_upload::read_import_file(body).await?;
    let choices: UsenetImportChoices = file
        .choices
        .as_deref()
        .and_then(|text| serde_json::from_str(text).ok())
        .ok_or_else(|| {
            ApiError::bad_request(
                "import.choices_invalid",
                "The takeover needs the chosen entries beside the file",
            )
        })?;
    let config = foreign_config::read(&file)?;
    drop(file);
    let existing = state.database.list_usenet_servers().await?;
    let servers = config.servers();
    let previews = candidates(&servers, &existing);
    let mut outcome = UsenetImportOutcome {
        created: Vec::new(),
        refused: choices
            .keys
            .iter()
            .filter(|key| !previews.iter().any(|preview| &preview.key == *key))
            .map(|key| refusal(key, "usenet_import.server_unknown"))
            .collect(),
    };
    for (server, preview) in servers.iter().zip(previews) {
        if !choices.keys.contains(&preview.key) {
            continue;
        }
        if let Some(code) = blocked(&preview) {
            outcome.refused.push(refusal(&preview.key, &code));
            continue;
        }
        create(&state, server, preview, &mut outcome).await;
    }
    Ok(Json(outcome))
}

/// Why a chosen server cannot be created; a server that exists may be created again on purpose.
fn blocked(preview: &UsenetImportCandidate) -> Option<String> {
    match preview.status {
        UsenetImportStatus::Ready | UsenetImportStatus::Exists => None,
        UsenetImportStatus::Incomplete => Some("usenet_import.host_missing".to_owned()),
        UsenetImportStatus::Refused => preview.reason.clone(),
    }
}

async fn create(
    state: &AppState,
    server: &ForeignServer,
    preview: UsenetImportCandidate,
    outcome: &mut UsenetImportOutcome,
) {
    let request = CreateUsenetServerRequest {
        name: preview.name,
        host: preview.host,
        port: preview.port,
        tls: preview.tls,
        username: preview.username,
        password: server
            .password
            .as_ref()
            .map(|password| password.expose_secret().to_owned()),
        proxy_profile_id: None,
        priority: preview.priority,
        max_connections: preview.max_connections,
        enabled: preview.enabled,
    };
    let created = match insert_usenet_server(state, request).await {
        Ok(created) => created,
        Err(error) => {
            outcome.refused.push(refusal(&preview.key, error.code()));
            return;
        }
    };
    let Some(limit_bytes) = preview.quota_bytes else {
        outcome.created.push(created);
        return;
    };
    let quota = rd_db::UsenetQuotaInput {
        limit_bytes: Some(limit_bytes),
        action: rd_core::UsenetQuotaAction::Pause,
        reset_on: None,
        reset_usage: true,
    };
    match state.database.set_usenet_quota(created.id, quota).await {
        Ok(with_quota) => outcome.created.push(with_quota),
        Err(error) => {
            tracing::warn!(%error, "an imported NNTP server was created without its quota");
            outcome
                .refused
                .push(refusal(&preview.key, "usenet_import.quota_failed"));
            outcome.created.push(created);
        }
    }
}

fn refusal(key: &str, code: &str) -> UsenetImportRefusal {
    UsenetImportRefusal {
        key: key.to_owned(),
        code: code.to_owned(),
    }
}

/// Maps the file's servers onto what would be created here, against the servers already here.
pub(crate) fn candidates(
    servers: &[ForeignServer],
    existing: &[rd_core::UsenetServer],
) -> Vec<UsenetImportCandidate> {
    // The file's ranks, compacted: lower first, ties in file order.
    let mut order: Vec<usize> = (0..servers.len()).collect();
    order.sort_by_key(|index| (servers[*index].rank, *index));
    let mut priorities = vec![0_i32; servers.len()];
    for (position, index) in order.into_iter().enumerate() {
        priorities[index] = i32::try_from(position).unwrap_or(i32::MAX);
    }
    let mut taken: Vec<String> = existing
        .iter()
        .map(|server| server.name.to_lowercase())
        .collect();
    servers
        .iter()
        .zip(priorities)
        .map(|(server, priority)| candidate(server, priority, existing, &mut taken))
        .collect()
}

fn candidate(
    server: &ForeignServer,
    priority: i32,
    existing: &[rd_core::UsenetServer],
    taken: &mut Vec<String>,
) -> UsenetImportCandidate {
    let mut hints: Vec<String> = server.hints.iter().map(|hint| (*hint).to_owned()).collect();
    let host = server.host.trim().to_ascii_lowercase();
    let mut enabled = server.enabled;
    if server.connections == 0 {
        enabled = false;
        hints.push(HINT_CONNECTIONS_OFF.to_owned());
    } else if server.connections > MAX_CONNECTIONS {
        hints.push(HINT_CONNECTIONS_CAPPED.to_owned());
    }
    let max_connections = u16::try_from(server.connections.clamp(1, MAX_CONNECTIONS)).unwrap_or(1);
    let existing_id = existing
        .iter()
        .find(|known| {
            known.host.eq_ignore_ascii_case(&host)
                && known.port == server.port
                && known.username.as_deref() == server.username.as_deref()
        })
        .map(|known| known.id);
    let reason = server.refusal.map(str::to_owned).or_else(|| {
        if !host.is_empty() && url::Host::parse(&host).is_err() {
            Some("usenet.host_invalid".to_owned())
        } else if server.username.is_some() != server.password.is_some() {
            Some("usenet.credentials_incomplete".to_owned())
        } else {
            None
        }
    });
    let status = if reason.is_some() {
        UsenetImportStatus::Refused
    } else if host.is_empty() {
        UsenetImportStatus::Incomplete
    } else if existing_id.is_some() {
        UsenetImportStatus::Exists
    } else {
        UsenetImportStatus::Ready
    };
    let name = unique_name(&server.name, taken);
    if !name.eq_ignore_ascii_case(server.name.trim()) {
        hints.push(HINT_RENAMED.to_owned());
    }
    UsenetImportCandidate {
        key: server.key.clone(),
        name,
        host,
        port: server.port,
        tls: server.tls,
        username: server.username.clone(),
        has_password: server.password.is_some(),
        max_connections,
        priority,
        enabled,
        quota_bytes: server.quota_bytes,
        status,
        reason,
        hints,
        ignored: server
            .ignored
            .iter()
            .map(|field| (*field).to_owned())
            .collect(),
        selected: status == UsenetImportStatus::Ready && enabled,
        existing_id,
    }
}

/// The file's name, or a numbered one when a server here or one before it in the file has it.
fn unique_name(name: &str, taken: &mut Vec<String>) -> String {
    let name = name.trim();
    let mut chosen: String = name.chars().take(NAME_LIMIT).collect();
    let base: String = name.chars().take(NAME_BASE_LIMIT).collect();
    let mut number = 2;
    while taken.contains(&chosen.to_lowercase()) {
        chosen = format!("{base} ({number})");
        number += 1;
    }
    taken.push(chosen.to_lowercase());
    chosen
}

#[cfg(test)]
#[path = "usenet_import_tests.rs"]
mod tests;
