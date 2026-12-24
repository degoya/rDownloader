//! A stored name as the read scope is told it (RD-1640-03).
//!
//! A name that has to match an address, a torrent's swarm or a file on disk is stored as it came,
//! its `{{password}}` marker included. Who may read archive passwords
//! ([`crate::auth::reads_archive_passwords`]) is answered it whole; every other caller is
//! answered it with the password masked.
//!
//! One mask over the whole answer rather than one per field ([`crate::withheld`]):
//! `auth::require_session` applies it to every `GET` the policy table prices at `api:read` and to
//! the few other routes that answer stored names ([`answers_stored_names`]), the event stream to
//! an event's payload and the MCP server to the answer of a tool over such a route, so a field
//! added tomorrow is covered. Every other answer stays whole: two braces in a setting are a
//! placeholder of a template.
//!
//! A search over stored names would answer what the mask hides, so for the same callers a marked
//! name matches none (`rd_db::HistoryQuery::search_marked`, `rd_db::Database::search_queue`).

use axum::http::Method;
use rd_core::{mask_password_marker, may_hold_password_marker};
use serde_json::Value;

use crate::scope_policy;

/// The routes that answer stored names and cost another scope than `api:read`.
const BEYOND_READING: &[(&str, Method)] = &[
    ("/api/v1/history/{id}/readd", Method::POST),
    ("/api/v1/subscriptions/{id}/items/page", Method::GET),
];

/// Whether the answer of this route, named as the policy table names it, is masked for a caller
/// who reads no archive password.
#[must_use]
pub fn answers_stored_names(path: &str, method: &Method) -> bool {
    let reading = scope_policy::Requirement::Scope(rd_core::Scope::Read);
    (*method == Method::GET && scope_policy::requirement(path, method) == Some(reading))
        || BEYOND_READING
            .iter()
            .any(|(route, by)| *route == path && by == method)
}

/// Masks the marker in every string of `value`, at any depth; whether anything changed.
pub fn mask_value(value: &mut Value) -> bool {
    match value {
        Value::String(text) => {
            if !may_hold_password_marker(text) {
                return false;
            }
            let masked = mask_password_marker(text);
            let changed = masked != *text;
            *text = masked;
            changed
        }
        Value::Array(items) => items
            .iter_mut()
            .fold(false, |changed, item| mask_value(item) | changed),
        Value::Object(map) => map
            .values_mut()
            .fold(false, |changed, nested| mask_value(nested) | changed),
        Value::Null | Value::Bool(_) | Value::Number(_) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::{BEYOND_READING, answers_stored_names};
    use crate::scope_policy;
    use crate::withheld::Withheld;
    use axum::http::Method;

    #[test]
    fn the_routes_that_answer_stored_names_are_known_ones() {
        for (path, method) in BEYOND_READING {
            assert!(scope_policy::requirement(path, method).is_some(), "{path}");
            assert!(answers_stored_names(path, method), "{path}");
        }
        assert!(answers_stored_names("/api/v1/packages", &Method::GET));
        // Templates with two braces stand in these, and an edit sends them back.
        for path in [
            "/api/v1/settings",
            "/api/v1/subscriptions",
            "/api/v1/notifications/rules",
        ] {
            assert!(!answers_stored_names(path, &Method::GET), "{path}");
        }
    }

    #[test]
    fn a_document_is_masked_string_by_string() {
        let document = r#"{"a":{"b":{"name":"Movie{{s3cret}}.rar","open":"x{{y"}},"c":["%7B%7Bs3cret%7D%7D"],"n":18446744073709551615}"#;
        let names = rd_core::AddressNames::default();
        let passwords = Withheld {
            passwords: true,
            addresses: false,
        };
        let masked = passwords.rewrite_text(document, &names).expect("a marker");
        let read: serde_json::Value = serde_json::from_str(&masked).expect("still JSON");
        assert_eq!(read["a"]["b"]["name"], "Movie{{[redacted]}}.rar");
        assert_eq!(read["a"]["b"]["open"], "x{{y");
        assert_eq!(read["c"][0], "%7B%7B[redacted]%7D%7D");
        assert_eq!(read["n"], u64::MAX);
        for untouched in [r#"{"a":{"b":{}}}"#, "", "Movie.rar"] {
            assert_eq!(
                passwords.rewrite_text(untouched, &names),
                None,
                "{untouched}"
            );
        }
    }
}
