//! A stored name as the read scope is told it (RD-1640-03).
//!
//! A name that has to match an address, a torrent's swarm or a file on disk is stored as it came,
//! its `{{password}}` marker included. Who may read archive passwords
//! ([`crate::auth::reads_archive_passwords`]) is answered it whole; every other caller is
//! answered it with the password masked.
//!
//! One mask over the whole answer rather than one per field: `auth::require_session` applies it
//! to every `GET` the policy table prices at `api:read` and to the few other routes that answer
//! stored names ([`answers_stored_names`]), the event stream to an event's payload and the MCP
//! server to the answer of a tool over such a route, so a field added tomorrow is covered. An
//! answer without a marker leaves byte for byte as it came. Every other answer stays whole: two
//! braces in a setting are a placeholder of a template.
//!
//! A search over stored names would answer what the mask hides, so for the same callers a marked
//! name matches none (`rd_db::HistoryQuery::search_marked`, `rd_db::Database::search_queue`).

use axum::{
    body::Body,
    http::{HeaderMap, Method, header},
    response::{IntoResponse, Response},
};
use rd_core::{mask_password_marker, may_hold_password_marker};
use serde_json::Value;

use crate::{ApiError, scope_policy};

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

/// Masks the marker in every string of `value`, at any depth.
pub fn mask_value(value: &mut Value) {
    match value {
        Value::String(text) => {
            if may_hold_password_marker(text) {
                *text = mask_password_marker(text);
            }
        }
        Value::Array(items) => items.iter_mut().for_each(mask_value),
        Value::Object(map) => map.values_mut().for_each(mask_value),
        Value::Null | Value::Bool(_) | Value::Number(_) => {}
    }
}

/// `text` with every marker masked, `None` when it holds none. A JSON document is masked string
/// by string, because its own closing braces would read as the end of a marker; anything else as
/// prose.
#[must_use]
pub fn mask_text(text: &str) -> Option<String> {
    if !may_hold_password_marker(text) {
        return None;
    }
    let masked = match serde_json::from_str::<Value>(text) {
        Ok(mut value) => {
            mask_value(&mut value);
            value.to_string()
        }
        Err(_) => mask_password_marker(text),
    };
    Some(masked)
}

/// The bodies that carry names: documents, one document per line, and a table.
#[derive(Clone, Copy)]
enum Form {
    Document,
    Lines,
    Table,
}

impl Form {
    /// `None` for a body that is no such text; the event stream, which never ends, among them.
    fn of(headers: &HeaderMap) -> Option<Self> {
        let content_type = headers.get(header::CONTENT_TYPE)?.to_str().ok()?;
        match content_type.split(';').next()?.trim() {
            "application/json" => Some(Self::Document),
            "application/x-ndjson" => Some(Self::Lines),
            "text/csv" => Some(Self::Table),
            _ => None,
        }
    }

    fn mask(self, text: &str) -> Option<String> {
        if !may_hold_password_marker(text) {
            return None;
        }
        match self {
            Self::Document => mask_text(text),
            Self::Lines => Some(
                text.split_inclusive('\n')
                    .map(|line| {
                        match line.strip_suffix('\n') {
                            Some(document) => mask_text(document).map(|masked| masked + "\n"),
                            None => mask_text(line),
                        }
                        .unwrap_or_else(|| line.to_owned())
                    })
                    .collect(),
            ),
            Self::Table => Some(mask_cells(text)),
        }
    }
}

/// A CSV table masked cell by cell, so a marker without its end never reaches into the next one.
fn mask_cells(table: &str) -> String {
    let mut quoted = false;
    table
        .split_inclusive(|character: char| {
            if character == '"' {
                quoted = !quoted;
            }
            !quoted && matches!(character, ',' | '\n')
        })
        .map(mask_password_marker)
        .collect()
}

/// `response` as a caller who reads no archive password gets it.
pub(crate) async fn mask_response(response: Response) -> Response {
    let Some(form) = Form::of(response.headers()) else {
        return response;
    };
    let (mut parts, body) = response.into_parts();
    let bytes = match axum::body::to_bytes(body, usize::MAX).await {
        Ok(bytes) => bytes,
        Err(error) => return ApiError::from(anyhow::Error::new(error)).into_response(),
    };
    let masked = std::str::from_utf8(&bytes)
        .ok()
        .and_then(|text| form.mask(text));
    match masked {
        Some(text) => {
            parts.headers.remove(header::CONTENT_LENGTH);
            Response::from_parts(parts, Body::from(text))
        }
        None => Response::from_parts(parts, Body::from(bytes)),
    }
}

#[cfg(test)]
mod tests {
    use super::{BEYOND_READING, Form, answers_stored_names, mask_text};
    use crate::scope_policy;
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
        let masked = mask_text(document).expect("a marker");
        let read: serde_json::Value = serde_json::from_str(&masked).expect("still JSON");
        assert_eq!(read["a"]["b"]["name"], "Movie{{[redacted]}}.rar");
        assert_eq!(read["a"]["b"]["open"], "x{{y");
        assert_eq!(read["c"][0], "%7B%7B[redacted]%7D%7D");
        assert_eq!(read["n"], u64::MAX);
        for untouched in [r#"{"a":{"b":{}}}"#, "", "Movie.rar"] {
            assert_eq!(mask_text(untouched), None, "{untouched}");
        }
    }

    #[test]
    fn an_export_keeps_its_lines_and_cells() {
        let lines = "{\"name\":\"A{{one}}\"}\n{\"name\":\"B\"}\n";
        assert_eq!(
            Form::Lines.mask(lines).as_deref(),
            Some("{\"name\":\"A{{[redacted]}}\"}\n{\"name\":\"B\"}\n")
        );
        let table = "A{{one}},\"B{{t,\"\"wo}}\",C{{open,D}}\r\nE,{{f}}\r\n";
        assert_eq!(
            Form::Table.mask(table).as_deref(),
            Some("A{{[redacted]}},\"B{{[redacted]}}\",C{{open,D}}\r\nE,{{[redacted]}}\r\n")
        );
    }
}
