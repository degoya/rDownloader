//! Target-independent 1fichier API logic: URL matching, request bodies, response shapes and
//! error classification. Shared verbatim by the native (`native.rs`) and WebAssembly
//! (`guest.rs`) adapters so both report byte-identical failure codes and messages; neither
//! `rd-core` nor `wit-bindgen`'s generated types are used here, only `serde`/`serde_json` and
//! `plugin_common`, which are available on every target.
//!
//! Read for the behaviour: JDownloader, `OneFichierCom.java` (GPL-3.0-or-later).

use plugin_common::address::Parts;
use plugin_common::failure::{ApiFailure, ErrorKind, HttpError, HttpWords};
use serde::Deserialize;

use crate::messages;

/// Bare hostnames (no `www.` prefix, no wildcards) this hoster's file links carry.
/// Mirrors `manifest.toml`'s `match_domains` (minus the `www.` variants, stripped in
/// [`file_id`]) and `rd-provider-registry`'s `1fichier` row.
pub(crate) const MATCH_HOSTS: &[&str] = &[
    "1fichier.com",
    "alterupload.com",
    "cjoint.net",
    "desfichiers.com",
    "megadl.fr",
    "mesfichiers.org",
    "dl4free.com",
    "tenvoi.com",
    "piecejointe.net",
    "pjointe.com",
];

/// Extracts the file id from a 1fichier link, e.g. `https://1fichier.com/?abc12defg3`.
///
/// Matches the pattern
/// `https?://(?:www\.)?<host>/\?([a-z0-9]{5,20})`: the host (`www.`-stripped) must be one of
/// [`MATCH_HOSTS`], the path must be exactly `/`, and the query must start with 5-20 lowercase
/// alphanumeric characters (a trailing `&lg=en` or similar is tolerated, as an
/// unanchored pattern would).
///
/// Read from [`Parts`] (RD-1560-27): credentials or a `\` refuse the link rather than being
/// mapped onto the provider's host, and the path is `/` or empty as written.
pub(crate) fn file_id<'a>(url: &Parts<'a>) -> Option<&'a str> {
    if !url.is_http() || url.credentials || !MATCH_HOSTS.contains(&url.site().as_str()) {
        return None;
    }
    if !matches!(url.path, "" | "/") {
        return None;
    }
    let query = url.query?;
    let end = query
        .char_indices()
        .find(|(_, character)| !(character.is_ascii_lowercase() || character.is_ascii_digit()))
        .map_or(query.len(), |(index, _)| index);
    let id = &query[..end];
    (5..=20).contains(&id.len()).then_some(id)
}

/// Reconstructs the canonical `https://<host>/?<id>` link 1fichier's API expects, preserving
/// the original (possibly aliased, possibly `www.`-prefixed) host — uploaders may restrict a
/// file to one specific domain, so normalizing away from it would make the link offline.
pub(crate) fn canonical_link(url: &Parts<'_>) -> Option<String> {
    let id = file_id(url)?;
    Some(format!("https://{}/?{id}", url.host_lower()))
}

/// JSON body `{"url": "<link>"}` used by `file/info.cgi` and `download/get_token.cgi`.
pub(crate) fn link_body(link: &str) -> Vec<u8> {
    serde_json::json!({ "url": link }).to_string().into_bytes()
}

/// Validates the raw download URL string `download/get_token.cgi` returns. Shared so a
/// malformed URL from the API produces the exact same `1fichier.invalid_url` failure on both
/// the native and guest adapters instead of one erroring and the other silently forwarding a
/// URL that later fails to parse deeper in the pipeline (or not at all, on the guest side,
/// where `ResolvedDownload.url` is a bare `String`).
pub(crate) fn parse_download_url(raw: &str) -> Result<String, ApiFailure> {
    plugin_common::failure::download_address(messages::INVALID_URL, raw)
}

/// `POST /v1/download/get_token.cgi` response.
#[derive(Deserialize)]
pub(crate) struct GetTokenResponse {
    pub(crate) status: Option<String>,
    pub(crate) message: Option<String>,
    pub(crate) url: Option<String>,
}

/// `POST /v1/file/info.cgi` response.
#[derive(Deserialize)]
pub(crate) struct FileInfoResponse {
    pub(crate) status: Option<String>,
    pub(crate) message: Option<String>,
    pub(crate) filename: Option<String>,
    pub(crate) size: Option<FlexibleU64>,
}

/// `POST /v1/user/info.cgi` response.
#[derive(Deserialize)]
pub(crate) struct UserInfoResponse {
    pub(crate) status: Option<String>,
    pub(crate) message: Option<String>,
    pub(crate) email: Option<String>,
    /// `0` = Free, `1` = Premium, `2` = Access.
    pub(crate) offer: Option<FlexibleU64>,
    pub(crate) subscription_end: Option<String>,
    /// CDN download credits, in gigabytes.
    pub(crate) cdn: Option<FlexibleU64>,
}

/// 1fichier reports several numeric fields as either a JSON number or a numeric string.
pub(crate) use plugin_flexible::FlexibleU64;

/// Classifies a `{"status":"KO","message":"..."}` envelope by the provider's `message` text.
/// Flood messages never carry an explicit retry delay, so a fixed 5-minute cooldown is used
/// instead of parsing one.
fn classify_message(message: &str) -> ApiFailure {
    let lower = message.to_ascii_lowercase();
    if lower.contains("flood detected") {
        ApiFailure::new(ErrorKind::RateLimited(Some(300)), messages::FLOOD)
    } else if lower.contains("not authenticated") || lower.contains("no such user") {
        ApiFailure::new(ErrorKind::AccountInvalid, messages::BAD_API_KEY)
    } else if lower.contains("must be a customer") {
        ApiFailure::new(ErrorKind::AuthRequired, messages::PREMIUM_REQUIRED)
    } else if lower.contains("resource not found") {
        ApiFailure::new(ErrorKind::Offline, messages::FILE_OFFLINE)
    } else {
        let text = messages::api_error(message);
        ApiFailure::new(ErrorKind::Permanent, (messages::API_ERROR, text.as_str()))
            .with_param("message", message)
    }
}

/// Checks a parsed envelope's `status`/`message` pair. 1fichier only ever sets `"status"` on
/// error responses (`"KO"`); a success response may omit it entirely or answer with a bare
/// `"OK"`, so anything other than an
/// explicit case-insensitive `"KO"` is treated as success.
pub(crate) fn error_from_status(status: Option<&str>, message: Option<&str>) -> Option<ApiFailure> {
    if !status.is_some_and(|value| value.eq_ignore_ascii_case("KO")) {
        return None;
    }
    Some(classify_message(
        message.unwrap_or("Unknown 1fichier API error"),
    ))
}

/// How 1fichier's codes name an HTTP status the JSON envelope doesn't otherwise explain, with
/// the mapping every plugin shares (`plugin_common::http_status`, RD-191-07): a 404 and a 410 are
/// the file deleted and final (`Permanent`, owner 2026-10-04), a 451 is `Offline` and retried,
/// and a 429 waits what its `Retry-After` says, five minutes without one -- longer than the
/// minute the other API plugins give a `429` (RD-1120-10), because a 429 here is the flood
/// protection `classify_message` waits out with the same fixed cooldown. A `5xx` without a
/// stated wait waits their five minutes.
pub(crate) const HTTP: HttpWords = HttpWords {
    unauthorized: messages::BAD_API_KEY,
    gone: messages::FILE_OFFLINE,
    unavailable: messages::FILE_OFFLINE,
    rate_limited: messages::FLOOD,
    server_error: messages::SERVER_ERROR,
    rate_limited_wait: Some(300),
    server_error_wait: Some(300),
    other: HttpError {
        code: messages::HTTP_ERROR,
        text: messages::http_error,
    },
};

#[cfg(test)]
mod tests {
    use super::*;
    use plugin_common::fixtures::url;

    #[test]
    fn file_id_accepts_supported_hosts_and_aliases() {
        assert_eq!(
            file_id(&url("https://1fichier.com/?abc12defg3")),
            Some("abc12defg3")
        );
        assert_eq!(
            file_id(&url("https://www.1fichier.com/?abc12defg3")),
            Some("abc12defg3")
        );
        assert_eq!(
            file_id(&url("https://alterupload.com/?abc12defg3")),
            Some("abc12defg3")
        );
    }

    #[test]
    fn file_id_tolerates_trailing_query_parameters() {
        assert_eq!(
            file_id(&url("https://1fichier.com/?abc12defg3&lg=en")),
            Some("abc12defg3")
        );
    }

    #[test]
    fn file_id_rejects_unsupported_shapes() {
        assert_eq!(file_id(&url("https://1fichier.com/")), None);
        assert_eq!(
            file_id(&url("https://1fichier.com/console/params.pl")),
            None
        );
        assert_eq!(file_id(&url("https://evil.example/?abc12defg3")), None);
        // Too short to be a real id (the pattern requires 5-20 chars).
        assert_eq!(file_id(&url("https://1fichier.com/?abcd")), None);
    }

    /// Stricter than the URL parser read before RD-1560-27: what that parser mapped onto a file
    /// link — credentials, a `\`, a dot segment — has no file id.
    #[test]
    fn a_disguised_link_has_no_file_id() {
        let own = "https://1fichier.com/?abc12defg3";
        assert_eq!(file_id(&url(own)), Some("abc12defg3"));
        assert_eq!(
            file_id(&url("https://WWW.1Fichier.com?abc12defg3")),
            Some("abc12defg3")
        );
        for link in plugin_common::foreign::around(own)
            .into_iter()
            .chain(plugin_common::foreign::mapped(own))
        {
            assert!(!crate::resolver::matches(&link), "{link}");
        }
    }

    #[test]
    fn canonical_link_preserves_the_original_host() {
        assert_eq!(
            canonical_link(&url("https://alterupload.com/?abc12defg3&lg=en")).as_deref(),
            Some("https://alterupload.com/?abc12defg3")
        );
    }

    #[test]
    fn parse_download_url_accepts_a_well_formed_url() {
        let parsed =
            parse_download_url("https://cdn123.1fichier.com/d/tok/release.rar").expect("valid URL");
        assert_eq!(
            parsed.as_str(),
            "https://cdn123.1fichier.com/d/tok/release.rar"
        );
    }

    #[test]
    fn parse_download_url_rejects_a_malformed_url() {
        // The single tested path both `native.rs` and `guest.rs` delegate to, so a malformed
        // `download/get_token.cgi` response can no longer be handled inconsistently between
        // the two adapters (native used to `Url::parse` and fail; guest used to pass the raw
        // string straight through unchecked).
        let failure = parse_download_url("not a url").expect_err("malformed URL");
        assert!(matches!(failure.kind, ErrorKind::Permanent));
        assert_eq!(failure.code, messages::INVALID_URL);
        assert!(
            failure.message.starts_with("Invalid provider URL:"),
            "{}",
            failure.message
        );
        assert!(
            failure.params.iter().any(|(name, _)| *name == "error"),
            "expected an `error` parameter"
        );
    }

    #[test]
    fn error_from_status_requires_an_explicit_ko() {
        assert!(error_from_status(None, None).is_none());
        assert!(error_from_status(Some("OK"), None).is_none());
        assert!(error_from_status(Some("ko"), Some("Resource not found #1")).is_some());
    }

    #[test]
    fn classify_message_maps_known_patterns() {
        let flood = classify_message("Flood detected: IP Locked #38");
        assert!(matches!(flood.kind, ErrorKind::RateLimited(Some(300))));
        assert_eq!(flood.code, messages::FLOOD.0);

        let auth = classify_message("Not authenticated #12");
        assert!(matches!(auth.kind, ErrorKind::AccountInvalid));
        assert_eq!(auth.code, messages::BAD_API_KEY.0);

        let premium = classify_message("Must be a customer (Premium, Access) #200");
        assert!(matches!(premium.kind, ErrorKind::AuthRequired));
        assert_eq!(premium.code, messages::PREMIUM_REQUIRED.0);

        let offline = classify_message("Resource not found #469");
        assert!(matches!(offline.kind, ErrorKind::Offline));
        assert_eq!(offline.code, messages::FILE_OFFLINE.0);

        let other = classify_message("Owner locked #649");
        assert!(matches!(other.kind, ErrorKind::Permanent));
        assert_eq!(other.code, messages::API_ERROR);
        assert!(other.message.contains("Owner locked #649"));
    }

    /// The shared mapping (RD-191-07): 404 and 410 are final, 451 offline and retried, all
    /// under `FILE_OFFLINE`; a 429 waits what its `Retry-After` says, or five minutes.
    #[test]
    fn ensure_http_status_follows_the_shared_mapping() {
        assert!(HTTP.ensure_http_status(200, None).is_ok());
        for gone in [404, 410] {
            let failure = HTTP.ensure_http_status(gone, None).expect_err("gone");
            assert!(matches!(failure.kind, ErrorKind::Permanent), "{gone}");
            assert_eq!(failure.code, messages::FILE_OFFLINE.0);
        }
        let blocked = HTTP.ensure_http_status(451, None).expect_err("blocked");
        assert!(matches!(blocked.kind, ErrorKind::Offline));
        assert_eq!(blocked.code, messages::FILE_OFFLINE.0);
        let refused = HTTP.ensure_http_status(403, None).expect_err("refused");
        assert!(matches!(refused.kind, ErrorKind::AccountInvalid));
        let limited = HTTP.ensure_http_status(429, Some(42)).expect_err("limited");
        assert!(matches!(limited.kind, ErrorKind::RateLimited(Some(42))));
        let flood = HTTP.ensure_http_status(429, None).expect_err("limited");
        assert!(matches!(flood.kind, ErrorKind::RateLimited(Some(300))));
        let other = HTTP.ensure_http_status(418, None).expect_err("other");
        assert!(matches!(other.kind, ErrorKind::Permanent));
        assert_eq!(other.code, messages::HTTP_ERROR);
    }
}
