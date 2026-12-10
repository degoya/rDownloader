//! The answers, requests and request readers the plugins' native suites share (RD-1560-35):
//! word-for-word copies of these stood in up to seven plugins' `tests.rs`.

use rd_plugin_types::AccountId;

use crate::{ClientIdentity, HostHttpRequest, HostHttpResponse, ResolveRequest, ResolvedHeader};

/// A JSON answer of `status` from `url` with `body`.
///
/// # Panics
///
/// When `url` is no URL.
#[must_use]
pub fn json_response(status: u16, url: &str, body: &str) -> HostHttpResponse {
    HostHttpResponse {
        status,
        final_url: url.parse().expect("URL"),
        headers: vec![ResolvedHeader {
            name: "Content-Type".to_owned(),
            value: "application/json".to_owned(),
        }],
        body: body.as_bytes().to_vec(),
    }
}

/// An HTML page, `200`, served from `url` with `body`.
///
/// # Panics
///
/// When `url` is no URL.
#[must_use]
pub fn html_response(url: &str, body: &str) -> HostHttpResponse {
    HostHttpResponse {
        status: 200,
        final_url: url.parse().expect("URL"),
        headers: vec![ResolvedHeader {
            name: "Content-Type".to_owned(),
            value: "text/html; charset=UTF-8".to_owned(),
        }],
        body: body.as_bytes().to_vec(),
    }
}

/// The first byte of `release.rar`, `206`, as the file server at `url` answers a range.
///
/// # Panics
///
/// When `url` is no URL.
#[must_use]
pub fn file_response(url: &str) -> HostHttpResponse {
    HostHttpResponse {
        status: 206,
        final_url: url.parse().expect("URL"),
        headers: vec![ResolvedHeader {
            name: "Content-Disposition".to_owned(),
            value: "attachment; filename=release.rar".to_owned(),
        }],
        body: vec![0],
    }
}

/// An answer of `status` from `url` without headers or body.
///
/// # Panics
///
/// When `url` is no URL.
#[must_use]
pub fn status_response(url: &str, status: u16) -> HostHttpResponse {
    HostHttpResponse {
        status,
        final_url: url.parse().expect("URL"),
        headers: Vec::new(),
        body: Vec::new(),
    }
}

/// The identity of a fresh account, without a proxy profile.
#[must_use]
pub fn account_client() -> ClientIdentity {
    ClientIdentity {
        account_id: Some(AccountId::new()),
        proxy_profile_id: None,
        tls_revision: 0,
    }
}

/// The identity of `account_id` at TLS revision 7, which no default produces: a suite that
/// asserts the revision on what the plugin answered sees the request's identity carried
/// through.
#[must_use]
pub fn revised_client(account_id: AccountId) -> ClientIdentity {
    ClientIdentity {
        account_id: Some(account_id),
        proxy_profile_id: None,
        tls_revision: 7,
    }
}

/// The identity of a request without an account or a proxy profile.
#[must_use]
pub fn guest_client() -> ClientIdentity {
    ClientIdentity {
        account_id: None,
        proxy_profile_id: None,
        tls_revision: 0,
    }
}

/// A request for `url` under a fresh account ([`account_client`]).
///
/// # Panics
///
/// When `url` is no URL.
#[must_use]
pub fn account_request(url: &str) -> ResolveRequest {
    ResolveRequest {
        url: url.parse().expect("URL"),
        client: account_client(),
    }
}

/// A request for `url` without an account ([`guest_client`]).
///
/// # Panics
///
/// When `url` is no URL.
#[must_use]
pub fn guest_request(url: &str) -> ResolveRequest {
    ResolveRequest {
        url: url.parse().expect("URL"),
        client: guest_client(),
    }
}

/// The template of the query parameter `name` the plugin put on `request`.
#[must_use]
pub fn query_value<'a>(request: &'a HostHttpRequest, name: &str) -> Option<&'a str> {
    request
        .query
        .iter()
        .find(|value| value.name == name)
        .map(|value| value.value_template.as_str())
}

/// The template of the header `name`, matched without regard to case, on `request`.
#[must_use]
pub fn header_of(request: &HostHttpRequest, name: &str) -> Option<String> {
    request
        .headers
        .iter()
        .find(|header| header.name.eq_ignore_ascii_case(name))
        .map(|header| header.value_template.clone())
}

/// The body of `request` as text.
#[must_use]
pub fn body_of(request: &HostHttpRequest) -> String {
    String::from_utf8_lossy(&request.body).into_owned()
}
