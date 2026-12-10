//! A container file, arriving either as a multipart upload or as base64 in a JSON body
//! (RD-120-31).
//!
//! ## One route, two bodies
//!
//! The four import routes — `containers/import`, `dlc/import`, `torrents/import` and
//! `nzb/imports` — each take a `multipart/form-data` upload, and a tool call or a script with a
//! JSON library has no convenient way to build one. They now take `application/json` as well,
//! **on the same route**, and [`UploadBody`] is the one place the two differ: it reads either
//! body into the same [`Upload`], and everything after that is the handler that was already
//! there. RD-120-29 found a second implementation answering from the manifest alone and
//! reporting every plugin as inactive; a second route for the same intake is how that starts,
//! so there is none. The same route also means the same entry in `scope_policy` — the JSON
//! form costs `api:intake` because it *is* the intake, not because a neighbour did.
//!
//! ## The size limit
//!
//! An upload route's body is capped at [`BODY_LIMIT_BYTES`] (65 MiB), and base64 turns three
//! bytes into four. A JSON body may therefore carry a file of at most
//! [`MAX_JSON_CONTAINER_BYTES`], 48 MiB: its encoding is exactly 64 MiB, which leaves one MiB
//! for the rest of the body. A larger file is refused under `container.too_large` before it
//! is decoded, and a body over the limit is refused under `request.body_too_large` — never
//! truncated. The multipart form keeps its own limits: an NZB of up to 64 MiB still arrives
//! that way, and a torrent is capped at 16 MiB either way, by the same check.
//!
//! Every other route reads at most [`DEFAULT_BODY_LIMIT_BYTES`] (RD-1560-09): the upload
//! routes carry [`upload_limit`], everything else the small default the router sets, so a
//! token that may only read or capture cannot make the service hold 65 MiB per request.

use axum::{
    Json,
    extract::{DefaultBodyLimit, FromRequest, Multipart, Request, rejection::JsonRejection},
    http::{HeaderMap, StatusCode, header},
    middleware::Next,
    response::{IntoResponse, Response},
};
use base64::{
    Engine, alphabet,
    engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig},
};
use serde::{Deserialize, de::DeserializeOwned};
use tower::layer::util::Stack;
use utoipa::ToSchema;

use crate::ApiError;

const MIB: usize = 1024 * 1024;

/// The body limit of the upload routes, and the transport's ceiling in front of every route.
///
/// Leaves room for multipart framing around the NZB handler's exact 64 MiB file limit.
pub const BODY_LIMIT_BYTES: usize = 65 * MIB;

/// The body limit of every route that takes no upload (RD-1560-09): a settings change, a list
/// of links or a bulk action is a few kilobytes, and two MiB leaves a long paste room.
pub const DEFAULT_BODY_LIMIT_BYTES: usize = 2 * MIB;

/// The largest cookie set a route takes: a mirror of `MAX_COOKIE_BYTES` in
/// `rd-api-access/src/browser_session_handlers.rs` (private there) and of the literal bound in
/// `rd-api-admin/src/config_handlers/accounts.rs`. Change all three together.
pub const MAX_COOKIE_SET_BYTES: usize = 4 * MIB;

/// The body limit of the routes that take a cookie set (RD-1560-09): the account form and the
/// browser session's delivery. JSON writes a tab or a line break of a Netscape cookie file as two
/// bytes, so the set may take twice its length; the rest of the body fits in the 64 KiB beside it.
pub const COOKIE_SET_BODY_LIMIT_BYTES: usize = 2 * MAX_COOKIE_SET_BYTES + 64 * 1024;

/// What one link of a capture batch may carry besides its request body: its address, file name,
/// referrer, user agent and headers as a browser sends them.
const CAPTURE_LINK_FRAMING_BYTES: usize = 16 * 1024;

/// The body limit of `capture/batches` (RD-1560-09): the most links a batch takes, each with the
/// base64 of the largest replayable request body and its framing, and 64 KiB for the rest.
pub const CAPTURE_BATCH_BODY_LIMIT_BYTES: usize = rd_core::MAX_CAPTURE_LINKS
    * (rd_core::MAX_REPLAY_BODY_B64 + CAPTURE_LINK_FRAMING_BYTES)
    + 64 * 1024;

// Both stay between the default and the upload routes' limit; past the latter the transport
// would refuse first and the route's own number would be a lie.
const _: () = assert!(COOKIE_SET_BODY_LIMIT_BYTES < BODY_LIMIT_BYTES);
const _: () = assert!(CAPTURE_BATCH_BODY_LIMIT_BYTES < BODY_LIMIT_BYTES);

/// The body limit the matched route's extractors read, so a refusal names the right number.
///
/// Set beside axum's `DefaultBodyLimit` by [`body_limit`], which is how every router and route
/// of the service sets either: the closer to the handler, the later it is inserted, and the later
/// one wins for both. A request without one is read against [`DEFAULT_BODY_LIMIT_BYTES`].
#[derive(Clone, Copy, Debug)]
pub struct BodyLimit(pub usize);

/// The layer that bounds a router's or a route's body extractors to `bytes`.
#[must_use]
pub fn body_limit(bytes: usize) -> Stack<axum::Extension<BodyLimit>, DefaultBodyLimit> {
    Stack::new(
        axum::Extension(BodyLimit(bytes)),
        DefaultBodyLimit::max(bytes),
    )
}

/// The layer of an upload route: a container, an NZB, a torrent, a plugin package, a restore
/// chunk or an exported document to import. Each of them has its case in rd-api's
/// `intake::input_limits` or `sources::compat_upload_limits` suite (RD-1560-09).
#[must_use]
pub fn upload_limit() -> Stack<axum::Extension<BodyLimit>, DefaultBodyLimit> {
    body_limit(BODY_LIMIT_BYTES)
}

/// The body limit of the routes reachable without a credential: sign-in, setup, passkeys, and
/// the qBittorrent adapter's login (audit 1.9.1, API-05).
///
/// Here rather than in `rd-api` so the compatibility adapters, which cannot depend on the
/// assembly, bound their public route by the same number.
pub const PUBLIC_BODY_LIMIT_BYTES: usize = 64 * 1024;

/// The largest file a JSON body may carry. Its base64 is exactly 64 MiB; see the module text.
pub const MAX_JSON_CONTAINER_BYTES: usize = 48 * MIB;

/// Standard alphabet, padding optional: `base64 -w0` pads, some encoders do not, and a missing
/// `=` is not a reason to refuse a file.
const BASE64: GeneralPurpose = GeneralPurpose::new(
    &alphabet::STANDARD,
    GeneralPurposeConfig::new().with_decode_padding_mode(DecodePaddingMode::Indifferent),
);

/// A container file handed in as JSON rather than as a multipart upload.
///
/// The fields are the multipart form's fields under the same names, and they are read by the
/// same code: `category_id` and `priority` stay strings for exactly that reason, so a value the
/// form refuses is refused here under the same code.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ContainerUpload {
    /// The file's bytes, base64 with the standard alphabet. Padding is optional and line breaks
    /// are ignored. At most 48 MiB once decoded.
    pub content: String,
    /// The file's name, as a browser upload would carry it. `/api/v1/containers/import` reads
    /// the format from its extension, and a `{{password}}` marker in it names the archive
    /// password, as it does for a dropped file.
    #[serde(default)]
    pub file_name: Option<String>,
    /// The package name to use instead of the one the file suggests.
    #[serde(default)]
    pub name: Option<String>,
    /// The category the result is filed under.
    #[serde(default)]
    pub category_id: Option<String>,
    /// `low`, `normal` or `high`.
    #[serde(default)]
    pub priority: Option<String>,
    /// `dlc`, `ccf`, `rsdf`, `txt`, `rdlinks` or `crawljob`, overriding the extension. Read by
    /// `/api/v1/containers/import` only; the other routes each take one format.
    #[serde(default)]
    pub format: Option<String>,
    /// The passphrase of an encrypted `.rdlinks` file (RD-1210-01). Read by
    /// `/api/v1/containers/import` only, never logged and never answered back.
    #[serde(default)]
    #[schema(value_type = Option<String>, write_only)]
    pub passphrase: Option<crate::links_file::Passphrase>,
    /// `true` queues every package once its links are checked, instead of leaving them in the
    /// LinkGrabber (RD-1210-01). Read by `/api/v1/containers/import` and
    /// `/api/v1/torrents/import`, whose package is queued at once (RD-1240-28).
    #[serde(default)]
    pub enqueue: Option<String>,
}

/// A request body before it is read: a multipart upload, or the JSON document `T` — what a
/// route that takes both a file and a tool's call accepts (the imports, the capture hand-over).
pub enum JsonOrMultipart<T> {
    Multipart(Multipart),
    Json(T),
}

/// An import request's body, before it is read: a multipart upload or a JSON document.
pub type UploadBody = JsonOrMultipart<ContainerUpload>;

/// What either body carried, in one shape.
#[derive(Debug, Default)]
pub struct Upload {
    pub name: Option<String>,
    pub category_id: Option<String>,
    pub priority: Option<String>,
    pub format: Option<String>,
    pub passphrase: Option<crate::links_file::Passphrase>,
    pub enqueue: Option<String>,
    pub file: Option<UploadedFile>,
}

/// The `file` part of an upload.
#[derive(Debug)]
pub struct UploadedFile {
    /// The name the file arrived under, if it had one.
    pub file_name: Option<String>,
    pub bytes: Vec<u8>,
}

impl<S: Send + Sync, T: DeserializeOwned + Send> FromRequest<S> for JsonOrMultipart<T> {
    /// A multipart body is refused exactly as the `Multipart` extractor always refused it; only
    /// a JSON body gets the codes below.
    type Rejection = Response;

    async fn from_request(request: Request, state: &S) -> Result<Self, Self::Rejection> {
        if is_json(request.headers()) {
            let limit = limit_of(&request);
            return match Json::<T>::from_request(request, state).await {
                Ok(Json(body)) => Ok(Self::Json(body)),
                Err(rejection) => Err(json_rejection(&rejection, limit).into_response()),
            };
        }
        Multipart::from_request(request, state)
            .await
            .map(Self::Multipart)
            .map_err(IntoResponse::into_response)
    }
}

impl UploadBody {
    /// Reads the body into an [`Upload`].
    ///
    /// Deferred rather than done in the extractor so a handler can refuse first — the torrent
    /// import checks its service switch before a single byte of the file is read.
    pub async fn read(self) -> Result<Upload, ApiError> {
        match self {
            Self::Multipart(multipart) => read_multipart(multipart).await,
            Self::Json(upload) => Ok(Upload {
                file: Some(UploadedFile {
                    bytes: decode_base64(&upload.content, MAX_JSON_CONTAINER_BYTES)?,
                    file_name: upload.file_name,
                }),
                name: upload.name,
                category_id: upload.category_id,
                priority: upload.priority,
                format: upload.format,
                passphrase: upload.passphrase,
                enqueue: upload.enqueue,
            }),
        }
    }
}

async fn read_multipart(mut multipart: Multipart) -> Result<Upload, ApiError> {
    let invalid = |error: axum::extract::multipart::MultipartError| {
        ApiError::bad_request("request.multipart_invalid", error.to_string())
    };
    let mut upload = Upload::default();
    while let Some(field) = multipart.next_field().await.map_err(invalid)? {
        let slot = match field.name() {
            Some("name") => &mut upload.name,
            Some("category_id") => &mut upload.category_id,
            Some("priority") => &mut upload.priority,
            Some("format") => &mut upload.format,
            Some("enqueue") => &mut upload.enqueue,
            // Kept apart from the other text fields: it goes into a type that never prints it.
            Some("passphrase") => {
                let text = field.text().await.map_err(invalid)?;
                upload.passphrase = Some(crate::links_file::Passphrase::new(text));
                continue;
            }
            Some("file") => {
                let file_name = field.file_name().map(str::to_owned);
                let bytes = field.bytes().await.map_err(invalid)?;
                upload.file = Some(UploadedFile {
                    file_name,
                    bytes: bytes.to_vec(),
                });
                continue;
            }
            _ => continue,
        };
        *slot = Some(field.text().await.map_err(invalid)?);
    }
    Ok(upload)
}

/// Decodes a base64 file, refusing it as too large before any of it is decoded.
///
/// Shared by the import routes and by a remote job's container, which has a smaller limit of
/// its own.
pub fn decode_base64(content: &str, max_bytes: usize) -> Result<Vec<u8>, ApiError> {
    let compact: String = content
        .chars()
        .filter(|character| !character.is_ascii_whitespace())
        .collect();
    if compact.len() > max_bytes.div_ceil(3) * 4 {
        return Err(too_large(max_bytes));
    }
    let bytes = BASE64.decode(compact.as_bytes()).map_err(|_| {
        ApiError::bad_request(
            "container.base64_invalid",
            "The content is not valid base64",
        )
    })?;
    // The bound above is rounded up to a whole group of four, which admits up to two bytes more.
    if bytes.len() > max_bytes {
        return Err(too_large(max_bytes));
    }
    Ok(bytes)
}

fn too_large(max_bytes: usize) -> ApiError {
    let max_mib = max_bytes / MIB;
    ApiError::payload_too_large(
        "container.too_large",
        format!("The file exceeds the {max_mib} MiB this request may carry"),
    )
    .with_param("max_mib", max_mib)
}

/// The limit the route's extractors read: the [`BodyLimit`] beside it, or the default when no
/// layer set one.
pub(crate) fn limit_of(request: &Request) -> usize {
    request
        .extensions()
        .get::<BodyLimit>()
        .map_or(DEFAULT_BODY_LIMIT_BYTES, |limit| limit.0)
}

/// `413 request.body_too_large` for a body over `limit` bytes.
///
/// `max_mib` is the limit rounded up to whole MiB, which is what the interface says; `max_bytes`
/// is exact, for the public routes' 64 KiB.
pub(crate) fn body_too_large(limit: usize) -> ApiError {
    let max_mib = limit.div_ceil(MIB);
    ApiError::payload_too_large(
        "request.body_too_large",
        format!("The request body exceeds the {max_mib} MiB the service accepts"),
    )
    .with_param("max_mib", max_mib)
    .with_param("max_bytes", limit)
}

/// Shared with `capture/file`, whose JSON body is a different document read the same way.
pub(crate) fn json_rejection(rejection: &JsonRejection, limit: usize) -> ApiError {
    if rejection.status() == StatusCode::PAYLOAD_TOO_LARGE {
        return body_too_large(limit);
    }
    ApiError::bad_request("request.body_invalid", rejection.body_text())
}

pub(crate) fn is_json(headers: &HeaderMap) -> bool {
    headers
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(';').next())
        .is_some_and(|mime| mime.trim().eq_ignore_ascii_case("application/json"))
}

/// Gives the transport's body ceiling, [`BODY_LIMIT_BYTES`], a stable code when a JSON request
/// runs into it.
///
/// `RequestBodyLimitLayer` answers a declared length over the limit before any route runs, with
/// a bare `413` and English text. A JSON client — a tool call, a script — reads codes, and a
/// status with no code tells it nothing it can translate. Restricted to JSON requests on
/// purpose: what a browser's multipart upload is answered with is unchanged.
pub async fn code_oversized_json(request: Request, next: Next) -> Response {
    let json = is_json(request.headers());
    let response = next.run(request).await;
    if json && response.status() == StatusCode::PAYLOAD_TOO_LARGE && !is_json(response.headers()) {
        return body_too_large(BODY_LIMIT_BYTES).into_response();
    }
    response
}

#[cfg(test)]
mod tests {
    use super::{MAX_JSON_CONTAINER_BYTES, decode_base64};

    #[test]
    fn padding_and_line_breaks_do_not_matter() {
        assert_eq!(decode_base64("aGVsbG8=", 16).expect("padded"), b"hello");
        assert_eq!(decode_base64("aGVsbG8", 16).expect("unpadded"), b"hello");
        assert_eq!(
            decode_base64("aGVs\nbG8=\n", 16).expect("wrapped"),
            b"hello"
        );
    }

    #[test]
    fn what_is_not_base64_says_so() {
        let error = decode_base64("not base64!", 16).expect_err("refused");
        assert_eq!(error.code(), "container.base64_invalid");
    }

    /// The limit is the decoded size, exactly: the rounding of the cheap bound must not let a
    /// file one byte over through.
    #[test]
    fn the_limit_is_exact() {
        use base64::Engine;
        let at = base64::engine::general_purpose::STANDARD.encode(vec![0_u8; 16]);
        assert_eq!(decode_base64(&at, 16).expect("at the limit").len(), 16);
        let over = base64::engine::general_purpose::STANDARD.encode(vec![0_u8; 17]);
        let error = decode_base64(&over, 16).expect_err("one byte over");
        assert_eq!(error.code(), "container.too_large");
    }

    /// 48 MiB is the file whose base64 is exactly 64 MiB, which is what fits under the body limit.
    #[test]
    fn the_json_limit_encodes_to_what_the_body_limit_leaves_room_for() {
        assert_eq!(MAX_JSON_CONTAINER_BYTES.div_ceil(3) * 4, 64 * 1024 * 1024);
        assert!(MAX_JSON_CONTAINER_BYTES.div_ceil(3) * 4 < super::BODY_LIMIT_BYTES);
    }
}
