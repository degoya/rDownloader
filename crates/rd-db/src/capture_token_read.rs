//! One token by id, for the routes that change or revoke a single token (RD-1560-26).
//!
//! Re-scoping, limiting and revoking a token each loaded the whole token list to find one
//! row in it. This is the same row, read by its key.

use anyhow::Result;
use rd_core::{CaptureToken, CaptureTokenId, Timestamp};
use sqlx::FromRow;

use crate::{Database, parse_id};

impl Database {
    /// The unrevoked token `id`, if it holds any of `scopes`; `None` otherwise.
    ///
    /// The row [`Self::list_capture_tokens`] shows for the same `scopes`, and by the same rule:
    /// exact membership, unrevoked, an expired token included (it stays listed until somebody
    /// revokes it, RD-1110-07).
    pub async fn capture_token(
        &self,
        id: CaptureTokenId,
        scopes: &[&str],
    ) -> Result<Option<CaptureToken>> {
        let row = sqlx::query_as::<_, TokenRow>(
            "SELECT id, label, scopes_json, created_at, last_used_at, revoked_at, expires_at, \
             calls_per_minute \
             FROM capture_tokens WHERE id = ? AND revoked_at IS NULL",
        )
        .bind(id.to_string())
        .fetch_optional(&self.readers)
        .await?;
        let Some(row) = row else {
            return Ok(None);
        };
        let token = CaptureToken {
            id: parse_id(&row.id)?,
            label: row.label,
            scopes: serde_json::from_str(&row.scopes_json)?,
            created_at: row.created_at,
            last_used_at: row.last_used_at,
            revoked_at: row.revoked_at,
            expires_at: row.expires_at,
            // A value no `u32` holds reads as no limit, as in the list.
            calls_per_minute: row
                .calls_per_minute
                .and_then(|value| u32::try_from(value).ok()),
        };
        Ok(token
            .scopes
            .iter()
            .any(|held| scopes.contains(&held.as_str()))
            .then_some(token))
    }
}

#[derive(FromRow)]
struct TokenRow {
    id: String,
    label: String,
    scopes_json: String,
    created_at: Timestamp,
    last_used_at: Option<Timestamp>,
    revoked_at: Option<Timestamp>,
    expires_at: Option<Timestamp>,
    calls_per_minute: Option<i64>,
}

#[cfg(test)]
#[path = "capture_token_read_tests.rs"]
mod tests;
