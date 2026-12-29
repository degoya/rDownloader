//! Persisted login sessions.
//!
//! Follows the `capture_tokens` shape: the bearer is never stored, only its SHA-256 digest,
//! so a database read — a backup, a copied file — yields no usable credential.
//!
//! Validation reads from the reader pool rather than going through the writer, because it
//! happens on every authenticated request and the writer is serialized. The one write on that
//! path, updating `last_used_at`, is deliberately *not* done every time: see
//! [`TOUCH_INTERVAL_SECONDS`].

use anyhow::{Context, Result};
use rd_core::{STAY_UNUSED, Session, SessionId, SessionLimits, SignedDuration, Timestamp};
use sqlx::{FromRow, SqliteConnection, SqlitePool};

use crate::parse_id;

/// How stale `last_used_at` may get before it is written again.
///
/// Writing it on every request would put one serialized write in front of every authenticated
/// call — an amplification the client controls — to make a timestamp accurate to the second.
/// The inventory exists to answer "is this still in use", and a minute's resolution answers
/// that as well as a second's.
pub const TOUCH_INTERVAL_SECONDS: i64 = 60;

/// A session to open.
pub struct NewSession {
    pub id: SessionId,
    pub token_sha256: String,
    pub user_agent: Option<String>,
    pub client_ip: Option<String>,
    pub lifetime_hours: i64,
    /// Whether it stays signed in past the session limits (RD-1750-05).
    pub stays: bool,
    pub signed_in_with: rd_core::SignInMethod,
    /// The settings key and the value a password sign-in was checked against.
    pub password: Option<(&'static str, serde_json::Value)>,
}

/// The switch as it is stored, asked where the row is written: a sign-in checked before it was
/// turned off must not open a staying session after the others were ended.
async fn stay_allowed(connection: &mut SqliteConnection) -> Result<bool> {
    let stored = sqlx::query_scalar::<_, Option<bool>>(
        "SELECT json_extract(value_json, '$.session_stay_signed_in') FROM settings \
         WHERE key = 'service.settings'",
    )
    .fetch_optional(connection)
    .await
    .context("read whether a session may stay signed in")?;
    Ok(stored.flatten() != Some(false))
}

/// Writes the session, or nothing and `None` when the password it was opened with has been
/// changed since it was checked: the change ended every session, and this one belongs to them.
pub(crate) async fn create_session(
    connection: &mut SqliteConnection,
    new: NewSession,
) -> Result<Option<Session>> {
    let NewSession {
        id,
        token_sha256,
        user_agent,
        client_ip,
        lifetime_hours,
        stays,
        signed_in_with,
        password,
    } = new;
    if let Some((key, checked)) = password {
        let stored =
            sqlx::query_scalar::<_, String>("SELECT value_json FROM settings WHERE key = ?")
                .bind(key)
                .fetch_optional(&mut *connection)
                .await
                .context("read the password a session is opened with")?;
        if stored != Some(serde_json::to_string(&checked)?) {
            return Ok(None);
        }
    }
    let stays = stays && stay_allowed(connection).await?;
    let now = Timestamp::now();
    let session = Session {
        id,
        created_at: now,
        last_used_at: now,
        expires_at: now + SignedDuration::from_hours(lifetime_hours),
        user_agent,
        client_ip,
        stays,
        signed_in_with: Some(signed_in_with),
        current: true,
    };
    sqlx::query(
        "INSERT INTO sessions (id, token_sha256, created_at, last_used_at, expires_at, \
         user_agent, client_ip, stays, signed_in_with) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(session.id.to_string())
    .bind(token_sha256)
    .bind(session.created_at)
    .bind(session.last_used_at)
    .bind(session.expires_at)
    .bind(&session.user_agent)
    .bind(&session.client_ip)
    .bind(session.stays)
    .bind(signed_in_with.as_str())
    .execute(connection)
    .await
    .context("insert session")?;
    Ok(Some(session))
}

/// The columns of [`SessionRow`].
pub(crate) const COLUMNS: &str =
    "id, created_at, last_used_at, expires_at, user_agent, client_ip, stays, signed_in_with";

/// The condition a live row meets; its parameters start at number `first`, in the order
/// [`bind_live`] binds them.
///
/// The limits are applied here, at read time, rather than written into `expires_at`, so a
/// shorter setting ends the sessions already past it on their next request (RD-130-09). A
/// session that stays signed in is past them and only asks when it was last used.
pub(crate) fn live(first: usize) -> String {
    let [stays_used, now, signed_in, used] = [first, first + 1, first + 2, first + 3];
    format!(
        "revoked_at IS NULL AND ((stays = 1 AND last_used_at > ?{stays_used}) \
         OR (expires_at > ?{now} AND created_at > ?{signed_in} AND last_used_at > ?{used}))"
    )
}

/// Binds the parameters of [`live`]: the oldest use of a session that stays signed in, now, the
/// oldest sign-in and the oldest use of any other. While nobody may stay signed in, the first
/// lies ahead of every use.
pub(crate) fn bind_live<'q, O>(
    query: sqlx::query::QueryAs<'q, sqlx::Sqlite, O, sqlx::sqlite::SqliteArguments>,
    limits: SessionLimits,
) -> sqlx::query::QueryAs<'q, sqlx::Sqlite, O, sqlx::sqlite::SqliteArguments> {
    let now = Timestamp::now();
    let stays_used_after = if limits.stay_signed_in {
        now - STAY_UNUSED
    } else {
        now + STAY_UNUSED
    };
    query
        .bind(stays_used_after)
        .bind(now)
        .bind(now - limits.max())
        .bind(now - limits.idle())
}

/// Advances `last_used_at`, and reports whether the row was still live.
pub(crate) async fn touch_session(
    connection: &mut SqliteConnection,
    id: SessionId,
) -> Result<bool> {
    let result =
        sqlx::query("UPDATE sessions SET last_used_at = ? WHERE id = ? AND revoked_at IS NULL")
            .bind(Timestamp::now())
            .bind(id.to_string())
            .execute(connection)
            .await
            .context("touch session")?;
    Ok(result.rows_affected() > 0)
}

/// Every live session under `limits`, newest first.
pub(crate) async fn list_sessions(
    pool: &SqlitePool,
    limits: SessionLimits,
) -> Result<Vec<Session>> {
    let query = format!(
        "SELECT {COLUMNS} FROM sessions WHERE {} ORDER BY last_used_at DESC",
        live(1)
    );
    let query = sqlx::query_as::<_, SessionRow>(sqlx::AssertSqlSafe(&*query));
    let rows = bind_live(query, limits)
        .fetch_all(pool)
        .await
        .context("list sessions")?;
    rows.into_iter()
        .map(|row| live_session(row, limits))
        .collect()
}

/// The live session with this id under `limits`, or `None` — one row by its primary key, where
/// asking "is this session still signed in" used to read the whole list (RD-1560-26).
pub(crate) async fn session_by_id(
    pool: &SqlitePool,
    id: SessionId,
    limits: SessionLimits,
) -> Result<Option<Session>> {
    let query = format!(
        "SELECT {COLUMNS} FROM sessions WHERE id = ?1 AND {}",
        live(2)
    );
    let query = sqlx::query_as::<_, SessionRow>(sqlx::AssertSqlSafe(&*query)).bind(id.to_string());
    let row = bind_live(query, limits)
        .fetch_optional(pool)
        .await
        .context("read session by id")?;
    row.map(|row| live_session(row, limits)).transpose()
}

/// A live row as the inventory shows it: `expires_at` is when it ends under `limits` if it
/// is not used again, not the expiry fixed at sign-in, which a shorter setting overrides.
pub(crate) fn live_session(row: SessionRow, limits: SessionLimits) -> Result<Session> {
    let mut session = Session::try_from(row)?;
    session.expires_at = limits.ends_at(&session);
    Ok(session)
}

/// Revokes one session by id. Returns whether it was live.
pub(crate) async fn revoke_session(
    connection: &mut SqliteConnection,
    id: SessionId,
) -> Result<bool> {
    let result =
        sqlx::query("UPDATE sessions SET revoked_at = ? WHERE id = ? AND revoked_at IS NULL")
            .bind(Timestamp::now())
            .bind(id.to_string())
            .execute(connection)
            .await
            .context("revoke session")?;
    Ok(result.rows_affected() > 0)
}

/// Revokes every session except `keep`, or all of them without one.
///
/// Keeping the caller's own session is the whole point: "sign out everywhere else" that also
/// signs you out is a worse tool than no tool, because the person reaching for it is usually
/// reacting to something and now has to log in again to see whether it worked.
pub(crate) async fn revoke_other_sessions(
    connection: &mut SqliteConnection,
    keep: Option<SessionId>,
) -> Result<u64> {
    let result =
        sqlx::query("UPDATE sessions SET revoked_at = ? WHERE revoked_at IS NULL AND id IS NOT ?")
            .bind(Timestamp::now())
            .bind(keep.map(|id| id.to_string()))
            .execute(connection)
            .await
            .context("revoke other sessions")?;
    Ok(result.rows_affected())
}

/// Revokes every live session, the caller's own included. Returns how many ended.
///
/// Separate from [`revoke_other_sessions`] with nobody to keep, which would do the same thing:
/// this is the one write that is *meant* to sign the caller out too.
pub(crate) async fn revoke_all(connection: &mut SqliteConnection) -> Result<u64> {
    let result = sqlx::query("UPDATE sessions SET revoked_at = ? WHERE revoked_at IS NULL")
        .bind(Timestamp::now())
        .execute(connection)
        .await
        .context("revoke all sessions")?;
    Ok(result.rows_affected())
}

/// Deletes rows that ended under `limits` more than thirty days ago.
///
/// Measured against the same three bounds a read applies, so a session that ended by idling
/// is not kept for the rest of a maximum lifetime it will never reach. One that stays signed in is
/// measured by its last use alone, unless it was ended.
pub(crate) async fn purge_expired(
    connection: &mut SqliteConnection,
    limits: SessionLimits,
) -> Result<u64> {
    let cutoff = Timestamp::now() - SignedDuration::from_hours(24 * 30);
    let result = sqlx::query(
        "DELETE FROM sessions WHERE (stays = 0 OR revoked_at < ? OR last_used_at < ?) \
         AND (expires_at < ? OR created_at < ? OR last_used_at < ?)",
    )
    .bind(cutoff)
    .bind(cutoff - STAY_UNUSED)
    .bind(cutoff)
    .bind(cutoff - limits.max())
    .bind(cutoff - limits.idle())
    .execute(connection)
    .await
    .context("purge expired sessions")?;
    Ok(result.rows_affected())
}

/// Notes that a machine token was used, at most once per [`TOUCH_INTERVAL_SECONDS`].
pub(crate) async fn touch_capture_token(
    connection: &mut SqliteConnection,
    token_sha256: &str,
) -> Result<()> {
    sqlx::query(
        "UPDATE capture_tokens SET last_used_at = ? WHERE token_sha256 = ? \
         AND revoked_at IS NULL AND (last_used_at IS NULL OR last_used_at < ?)",
    )
    .bind(Timestamp::now())
    .bind(token_sha256)
    .bind(Timestamp::now() - SignedDuration::from_secs(TOUCH_INTERVAL_SECONDS))
    .execute(connection)
    .await
    .context("touch capture token")?;
    Ok(())
}

#[derive(FromRow)]
pub(crate) struct SessionRow {
    id: String,
    created_at: Timestamp,
    last_used_at: Timestamp,
    expires_at: Timestamp,
    user_agent: Option<String>,
    client_ip: Option<String>,
    stays: bool,
    signed_in_with: Option<String>,
}

impl TryFrom<SessionRow> for Session {
    type Error = anyhow::Error;

    fn try_from(row: SessionRow) -> Result<Self> {
        Ok(Self {
            id: parse_id(&row.id)?,
            created_at: row.created_at,
            last_used_at: row.last_used_at,
            expires_at: row.expires_at,
            user_agent: row.user_agent,
            client_ip: row.client_ip,
            stays: row.stays,
            signed_in_with: row
                .signed_in_with
                .as_deref()
                .and_then(rd_core::SignInMethod::parse),
            // The caller decides; a row on its own does not know who is asking.
            current: false,
        })
    }
}

#[cfg(test)]
#[path = "session_store_tests.rs"]
mod tests;
