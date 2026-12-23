//! Conversions between domain values and the text the tables store them as, and the close of a
//! connection whose work is done.

use std::str::FromStr;

use anyhow::{Context, Result};

/// Converts a stored textual identifier into a domain identifier.
pub(crate) fn parse_id<T>(value: &str) -> Result<T>
where
    T: FromStr,
    T::Err: std::error::Error + Send + Sync + 'static,
{
    value.parse::<T>().context("parse stored identifier")
}

/// Stores a serde enum as the bare string its JSON form quotes (`"queued"` -> `queued`).
pub(crate) fn enum_string<T: serde::Serialize>(value: T) -> Result<String> {
    Ok(serde_json::to_string(&value)?.trim_matches('"').to_owned())
}

/// An instant as the audit, log, collision and storage-operation tables store it: RFC 3339 in
/// UTC with milliseconds, so the text sorts the way the instants do.
pub(crate) fn timestamp(value: &rd_core::Timestamp) -> String {
    value.to_rfc3339_opts(rd_core::SecondsFormat::Millis, true)
}

/// The condition a text search over `column` carries, for a `WHERE` that already has one: empty
/// when `marked` texts are searched too, else that the text opens no `{{password}}` marker, in the
/// forms of `rd_core::may_hold_password_marker` (RD-1640-03).
pub(crate) fn unless_marked(column: &str, marked: bool) -> String {
    if marked {
        return String::new();
    }
    format!(" AND instr({column}, '{{{{') = 0 AND instr(lower({column}), '%7b%7b') = 0")
}

/// `LIKE` treats `%` and `_` as wildcards; a person searching for `100%` means the characters.
pub(crate) fn escape_like(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_")
}

/// Reads back an instant [`timestamp`] stored.
pub(crate) fn parse_time(value: &str) -> Result<rd_core::Timestamp> {
    rd_core::Timestamp::parse_rfc3339(value).context("parse stored timestamp")
}

/// Reads back a value [`enum_string`] stored.
pub(crate) fn parse_enum<T: serde::de::DeserializeOwned>(value: &str) -> Result<T> {
    serde_json::from_str(&format!("\"{value}\"")).context("parse stored enum")
}

/// The `LIMIT ? OFFSET ?` binds of one page of a list (RD-1120-17, RD-191-05): `offset` rows
/// skipped, then at most `limit`; `limit: None` is SQLite's `LIMIT -1`, every row after the
/// offset.
pub(crate) fn page_binds(offset: u64, limit: Option<u64>) -> (i64, i64) {
    (
        limit.map_or(-1, |limit| i64::try_from(limit).unwrap_or(i64::MAX)),
        i64::try_from(offset).unwrap_or(i64::MAX),
    )
}

/// Closes a connection whose work is done. A failed close is no failure of that work: SQLite
/// releases the handle when it drops, and nothing waits for it, so the error is only logged.
pub(crate) async fn close_quietly(connection: sqlx::SqliteConnection) {
    use sqlx::Connection as _;
    if let Err(error) = connection.close().await {
        tracing::debug!(%error, "a database connection did not close cleanly");
    }
}
