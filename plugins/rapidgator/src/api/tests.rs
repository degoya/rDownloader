//! Unit tests for [`super`]; the refusals have theirs in `api/errors/tests.rs`.

use super::*;
use plugin_common::failure::ErrorKind;
use plugin_common::fixtures::url;

#[test]
fn file_id_accepts_32_char_and_numeric_ids_across_hosts() {
    let id32 = "aBc123XYZ0aBc123XYZ0aBc123XYZ0aB";
    assert_eq!(id32.len(), 32);
    assert_eq!(
        file_id(&url(&format!("https://rapidgator.net/file/{id32}"))),
        Some(id32)
    );
    assert_eq!(
        file_id(&url(&format!("https://www.rapidgator.net/file/{id32}"))),
        Some(id32)
    );
    assert_eq!(file_id(&url("https://rg.to/file/123456")), Some("123456"));
    assert_eq!(
        file_id(&url("https://rapidgator.asia/file/123456")),
        Some("123456")
    );
}

#[test]
fn file_id_tolerates_a_trailing_name_html_segment() {
    let id32 = "aBc123XYZ0aBc123XYZ0aBc123XYZ0aB";
    assert_eq!(
        file_id(&url(&format!(
            "https://rapidgator.net/file/{id32}/movie-name.html"
        ))),
        Some(id32)
    );
    assert_eq!(
        file_id(&url("https://rapidgator.net/file/123456/movie-name.html")),
        Some("123456")
    );
}

#[test]
fn file_id_rejects_unsupported_shapes() {
    // Not 32 chars and not purely numeric.
    assert_eq!(file_id(&url("https://rapidgator.net/file/short")), None);
    assert_eq!(file_id(&url("https://rapidgator.net/")), None);
    assert_eq!(
        file_id(&url("https://rapidgator.net/article/premium")),
        None
    );
    assert_eq!(file_id(&url("https://evil.example/file/123456")), None);
}

/// Stricter than the URL parser read before RD-1560-27: what that parser mapped onto a file
/// link — credentials, a `\`, a dot segment — has no file id.
#[test]
fn a_disguised_link_has_no_file_id() {
    let own = "https://rapidgator.net/file/123456/movie-name.html";
    assert_eq!(file_id(&url(own)), Some("123456"));
    assert_eq!(
        file_id(&url("https://WWW.RapidGator.net/file/123456")),
        Some("123456")
    );
    for link in plugin_common::foreign::around(own)
        .into_iter()
        .chain(plugin_common::foreign::mapped(own))
    {
        assert!(!crate::resolver::matches(&link), "{link}");
    }
}

#[test]
fn parse_download_url_accepts_a_well_formed_url() {
    let parsed =
        parse_download_url("https://pr1.rapidgator.net/d/tok/release.rar").expect("valid URL");
    assert_eq!(
        parsed.as_str(),
        "https://pr1.rapidgator.net/d/tok/release.rar"
    );
}

#[test]
fn parse_download_url_rejects_a_malformed_url() {
    let failure = parse_download_url("not a url").expect_err("malformed URL");
    assert!(matches!(failure.kind, ErrorKind::Permanent));
    assert_eq!(failure.code, messages::INVALID_URL);
    assert!(
        failure.params.iter().any(|(name, _)| *name == "error"),
        "expected an `error` parameter"
    );
}

/// The recorded texts of the API, as they arrive in `status` and `details`.
#[test]
fn recorded_refusals_reach_their_code() {
    let of = |status, details, call| {
        let failure = error_from_envelope(Some(status), Some(details), call).expect("a refusal");
        (failure.code, failure.kind)
    };
    assert!(error_from_envelope(None, None, Call::Login).is_none());
    assert!(error_from_envelope(Some(200), None, Call::Login).is_none());
    assert_eq!(
        of(401, "Login or password is wrong", Call::Login),
        (messages::BAD_CREDENTIALS.0, ErrorKind::AccountInvalid)
    );
    assert_eq!(
        of(401, "Session not exist", Call::FileInfo),
        (messages::SESSION_INVALID.0, ErrorKind::AccountInvalid)
    );
    assert_eq!(
        of(999, "Some new provider error", Call::FileInfo),
        (messages::API_ERROR, ErrorKind::Transient(Some(1200)))
    );
}

/// A bare status the table leaves alone goes through the shared mapping.
#[test]
fn a_bare_status_falls_back_to_the_shared_mapping() {
    assert!(ensure_http_status(200, Call::Download, None).is_ok());
    let of = |status, call, wait| {
        let failure = ensure_http_status(status, call, wait).expect_err("a refusal");
        (failure.code, failure.kind)
    };
    assert_eq!(
        of(401, Call::Login, None),
        (messages::BAD_CREDENTIALS.0, ErrorKind::AccountInvalid)
    );
    for gone in [404, 410] {
        assert_eq!(
            of(gone, Call::FileInfo, None),
            (messages::FILE_OFFLINE.0, ErrorKind::Permanent)
        );
    }
    assert_eq!(
        of(404, Call::Download, None),
        (
            messages::DOWNLOAD_404_UNTRUSTED.0,
            ErrorKind::Transient(Some(1200))
        )
    );
    assert_eq!(
        of(429, Call::FileInfo, Some(90)),
        (messages::RATE_LIMITED.0, ErrorKind::RateLimited(Some(90)))
    );
    assert_eq!(
        of(503, Call::FileInfo, Some(45)),
        (messages::SERVER_ERROR.0, ErrorKind::Transient(Some(45)))
    );
}

#[test]
fn civil_date_formats_known_epoch_seconds() {
    assert_eq!(civil_date(0), "1970-01-01");
    assert_eq!(civil_date(951_868_800), "2000-03-01");
    assert_eq!(civil_date(1_709_164_800), "2024-02-29"); // leap day
    assert_eq!(civil_date(1_798_761_600), "2027-01-01");
}

#[test]
fn premium_until_states_the_end_date_only_while_premium() {
    assert_eq!(
        premium_until(true, Some(1_798_761_600)).as_deref(),
        Some("2027-01-01")
    );
    assert_eq!(premium_until(false, None), None);
    // A `premium_end_time` on a non-premium account (shouldn't happen, but defensive) is
    // ignored: it only counts inside the `is_premium` branch.
    assert_eq!(premium_until(false, Some(1_798_761_600)), None);
}
