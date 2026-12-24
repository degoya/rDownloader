//! Which answers tell a download address shortened (RD-1650-28).
//!
//! Who may operate the queue reads an address as it is stored. Everybody else is told scheme,
//! host, port and file name ([`rd_core::shorten_address`]), in every string of the answer, so a
//! field added tomorrow is covered. The routes are decided here:
//!
//! * a `GET` at `api:read` shortens, unless [`WHOLE_READS`] names it with a reason;
//! * the routes in [`BEYOND_READING`] answer download addresses and cost another scope;
//! * every other route answers no download address, or one the caller keeps as a setting.
//!
//! `rd-api`'s `download_address_rule_tests` walks the OpenAPI document and fails for an address
//! field that has no decision.
//!
//! A search over addresses would confirm what the short form leaves out, so for the same callers
//! the history searches the short form (`rd_db::HistoryQuery::search_whole_addresses`).

use axum::http::Method;
use serde_json::{Map, Value};

use crate::scope_policy;

/// Reading routes whose addresses are those of rDownloader itself -- its pages, its releases, the
/// helper programs -- or of no address at all, and are there to be opened.
const WHOLE_READS: &[&str] = &[
    "/api/v1/plugins/i18n/{locale}",
    "/api/v1/system/about",
    "/api/v1/system/about/licenses",
    "/api/v1/system/about/notices",
    "/api/v1/system/media",
    "/api/v1/system/tools",
    "/api/v1/system/update",
];

/// The routes that answer download addresses and cost another scope than `api:read`.
const BEYOND_READING: &[(&str, Method)] = &[
    ("/api/v1/accounts/{id}/remote-jobs", Method::POST),
    ("/api/v1/capture/batches", Method::POST),
    ("/api/v1/capture/click-and-load", Method::POST),
    ("/api/v1/capture/file", Method::POST),
    ("/api/v1/capture/nzb", Method::POST),
    ("/api/v1/collector/batches", Method::POST),
    (
        "/api/v1/collector/candidates/{id}/replay-preview",
        Method::GET,
    ),
    ("/api/v1/collector/packages/{id}/remote-job", Method::POST),
    ("/api/v1/collector/picks", Method::POST),
    ("/api/v1/collector/picks/{id}/resolve", Method::POST),
    ("/api/v1/containers/import", Method::POST),
    ("/api/v1/dlc/import", Method::POST),
    ("/api/v1/downloads", Method::POST),
    ("/api/v1/history/{id}/readd", Method::POST),
    ("/api/v1/indexers/grab", Method::POST),
    ("/api/v1/nzb/imports", Method::POST),
    ("/api/v1/nzb/imports/{id}/remote-job", Method::POST),
    ("/api/v1/packages/{id}/remote-job", Method::POST),
    ("/api/v1/remote-jobs", Method::GET),
    ("/api/v1/remote-jobs/{id}/choice", Method::POST),
    ("/api/v1/remote-jobs/{id}/discard", Method::POST),
    ("/api/v1/streams/record", Method::POST),
    ("/api/v1/streams/runs", Method::GET),
    ("/api/v1/subscriptions/items/{id}/remote-job", Method::POST),
    ("/api/v1/subscriptions/{id}/items/page", Method::GET),
    ("/api/v1/subscriptions/{id}/runs", Method::GET),
    ("/api/v1/torrents/import", Method::POST),
];

/// Whether the answer of this route, named as the policy table names it, is shortened for a
/// caller who may not operate the queue.
#[must_use]
pub fn shortened_on(path: &str, method: &Method) -> bool {
    let reading = scope_policy::Requirement::Scope(rd_core::Scope::Read);
    (*method == Method::GET
        && scope_policy::requirement(path, method) == Some(reading)
        && !WHOLE_READS.contains(&path))
        || BEYOND_READING
            .iter()
            .any(|(route, by)| *route == path && by == method)
}

/// Shortens the addresses in every string of `value`, at any depth; whether anything changed.
/// Beside a `file_name` an address without a name of its own takes that one.
pub fn shorten_value(value: &mut Value) -> bool {
    shorten(value, None)
}

fn shorten(value: &mut Value, file_name: Option<&str>) -> bool {
    match value {
        Value::String(text) => match rd_core::shorten_addresses(text, file_name) {
            Some(short) => {
                *text = short;
                true
            }
            None => false,
        },
        Value::Array(items) => items
            .iter_mut()
            .fold(false, |changed, item| shorten(item, file_name) | changed),
        Value::Object(map) => shorten_object(map),
        Value::Null | Value::Bool(_) | Value::Number(_) => false,
    }
}

/// An info hash finds the swarm as the magnet link does, so its own fields go with it: `null`
/// where the field may be, an empty text where it may not. A remote job's key is the info hash of
/// its magnet link, or a digest of its source.
fn drop_keys(map: &mut Map<String, Value>) -> bool {
    let mut changed = false;
    for (field, nothing) in [("info_hash", Value::Null), ("content_key", Value::from(""))] {
        if let Some(value) = map.get_mut(field)
            && value.is_string()
            && *value != nothing
        {
            *value = nothing;
            changed = true;
        }
    }
    changed
}

/// Whether `name` is the host of an address in `map`: what a name that was only a piece of the
/// address is told as ([`crate::address_names`]), and no file's name.
fn is_a_host(map: &Map<String, Value>, name: &str) -> bool {
    crate::address_names::addresses(map)
        .filter_map(|text| url::Url::parse(text).ok())
        .any(|address| address.host_str() == Some(name))
}

fn shorten_object(map: &mut Map<String, Value>) -> bool {
    let mut changed = drop_keys(map);
    if map.keys().any(|key| rd_core::may_hold_address(key)) {
        for (key, nested) in std::mem::take(map) {
            let short = rd_core::shorten_addresses(&key, None);
            changed |= short.is_some();
            map.insert(short.unwrap_or(key), nested);
        }
    }
    let file_name = map
        .get("file_name")
        .and_then(Value::as_str)
        .filter(|name| !is_a_host(map, name))
        .map(str::to_owned);
    map.values_mut().fold(changed, |changed, nested| {
        shorten(nested, file_name.as_deref()) | changed
    })
}

#[cfg(test)]
mod tests {
    use super::{BEYOND_READING, WHOLE_READS, shorten_value, shortened_on};
    use crate::scope_policy::{self, Requirement};
    use axum::http::Method;
    use rd_core::Scope;
    use serde_json::json;

    #[test]
    fn the_listed_routes_are_known_ones() {
        for (path, method) in BEYOND_READING {
            let cost = scope_policy::requirement(path, method);
            assert!(cost.is_some(), "{method} {path}");
            assert_ne!(cost, Some(Requirement::Scope(Scope::Queue)), "{path}");
            assert!(shortened_on(path, method), "{path}");
        }
        for path in WHOLE_READS {
            let cost = scope_policy::requirement(path, &Method::GET);
            assert_eq!(cost, Some(Requirement::Scope(Scope::Read)), "{path}");
            assert!(!shortened_on(path, &Method::GET), "{path}");
        }
        for path in ["/api/v1/downloads", "/api/v1/history", "/api/v1/packages"] {
            assert!(shortened_on(path, &Method::GET), "{path}");
        }
        // An edit sends these back as they were read.
        for path in ["/api/v1/subscriptions", "/api/v1/settings"] {
            assert!(!shortened_on(path, &Method::GET), "{path}");
        }
    }

    #[test]
    fn a_name_told_as_the_host_is_lent_to_no_address() {
        let mut answer = json!({
            "file_name": "cloud.example.org",
            "url": "https://cloud.example.org/s/QxT7bK2m",
            "mirrors": ["https://mirror.test/x/9b"],
        });
        assert!(shorten_value(&mut answer));
        assert_eq!(answer["url"], "https://cloud.example.org/");
        assert_eq!(answer["mirrors"][0], "https://mirror.test/");
    }

    #[test]
    fn a_row_lends_its_file_name_to_its_own_address_only() {
        let mut answer = json!({
            "file_name": "Movie.mkv",
            "source": "https://hoster.test/file/4f7a91",
            "mirrors": ["https://mirror.test/x/9b"],
            "request": { "effective_url": "https://cdn.test/s/77?sig=1" },
            "error": "GET https://hoster.test/file/4f7a91 failed",
            "seen": { "https://hoster.test/file/4f7a91": 1 },
            "id": 7,
            "torrent": { "info_hash": "ab12", "content_key": "ab12" },
        });
        assert!(shorten_value(&mut answer));
        assert_eq!(
            answer,
            json!({
                "file_name": "Movie.mkv",
                "source": "https://hoster.test/Movie.mkv",
                "mirrors": ["https://mirror.test/Movie.mkv"],
                "request": { "effective_url": "https://cdn.test/" },
                "error": "GET https://hoster.test/ failed",
                "seen": { "https://hoster.test/": 1 },
                "id": 7,
                "torrent": { "info_hash": null, "content_key": "" },
            })
        );
        assert!(!shorten_value(&mut answer), "twice changes nothing");
    }
}
