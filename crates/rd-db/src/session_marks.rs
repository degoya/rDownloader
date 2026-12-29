//! The marks a session that stays signed in has held (RD-1750-05).
//!
//! Such a session has no maximum lifetime, which was the one bound on how long a copied cookie
//! is worth something. In its place the mark is replaced once a day of use, and a replaced one
//! that turns up again ends the session: two hold it.
//!
//! Handing out and taking into use are two steps, because an answer can get lost. The mark in
//! force stays in force until one that was handed out is used; every one handed out may be the
//! one, and with its first use the others are spent. Without a bound on the unused ones, whoever
//! copied the cookie could take each new mark and throw it away, and the copy would never be
//! noticed.

use anyhow::{Context, Result};
use rd_core::{
    MARK_ISSUE_LIMIT, MARK_ISSUE_PAUSE, MARK_RENEW_AFTER, MarkIssue, MarkState, SessionId,
    SessionLimits, SessionMark, SignedDuration, Timestamp,
};
use sqlx::{Connection, FromRow, SqliteConnection, SqlitePool};

use crate::{
    parse_id,
    session_store::{COLUMNS, SessionRow, bind_live, live, live_session},
};

/// How long a spent mark is remembered: as long as a browser could still hold its cookie.
const KEPT: SignedDuration = SignedDuration::from_hours(24 * 400);

#[derive(FromRow)]
struct MarkRow {
    #[sqlx(flatten)]
    session: SessionRow,
    in_force: bool,
    spent_at: Option<Timestamp>,
}

/// The live session a digest belongs to and where that mark stands, read in one statement: two
/// would let a mark change its place in between and be found in neither.
pub(crate) async fn session_mark(
    pool: &SqlitePool,
    token_sha256: &str,
    limits: SessionLimits,
) -> Result<Option<SessionMark>> {
    let query = format!(
        "SELECT {COLUMNS}, token_sha256 = ?1 AS in_force, \
         (SELECT spent_at FROM session_marks WHERE token_sha256 = ?1) AS spent_at \
         FROM sessions WHERE (token_sha256 = ?1 \
         OR id = (SELECT session_id FROM session_marks WHERE token_sha256 = ?1)) AND {}",
        live(2)
    );
    let query = sqlx::query_as::<_, MarkRow>(sqlx::AssertSqlSafe(&*query)).bind(token_sha256);
    let row = bind_live(query, limits)
        .fetch_optional(pool)
        .await
        .context("read session")?;
    row.map(|row| {
        let state = if row.in_force {
            MarkState::InForce
        } else {
            match row.spent_at {
                None => MarkState::Issued,
                Some(spent_at) => MarkState::spent(spent_at, Timestamp::now()),
            }
        };
        Ok(SessionMark {
            session: live_session(row.session, limits)?,
            state,
        })
    })
    .transpose()
}

/// Has the next statements written through to the disk, or goes back to the usual setting.
///
/// The database runs with `synchronous = NORMAL`, where a power cut may take the last writes.
/// Lost here, a browser would hold a mark nobody knows, or an ended session would be back.
/// Outside a transaction only; `SQLite` ignores it inside one.
async fn write_through(connection: &mut SqliteConnection, on: bool) -> Result<()> {
    let pragma = if on {
        "PRAGMA synchronous = FULL"
    } else {
        "PRAGMA synchronous = NORMAL"
    };
    sqlx::query(pragma)
        .execute(connection)
        .await
        .context("change how sessions are written")?;
    Ok(())
}

/// Hands out a new mark for the session whose mark in force is `current`, if one is due.
///
/// Ends the session instead when [`MARK_ISSUE_LIMIT`] were handed out and none was ever used.
pub(crate) async fn issue(
    connection: &mut SqliteConnection,
    current: &str,
    fresh: &str,
) -> Result<MarkIssue> {
    write_through(connection, true).await?;
    let outcome = issue_durably(connection, current, fresh).await;
    write_through(connection, false).await?;
    outcome
}

async fn issue_durably(
    connection: &mut SqliteConnection,
    current: &str,
    fresh: &str,
) -> Result<MarkIssue> {
    #[derive(FromRow)]
    struct Standing {
        id: String,
        renewed_at: Option<Timestamp>,
        created_at: Timestamp,
        unused: i64,
        last_issued: Option<Timestamp>,
    }
    let now = Timestamp::now();
    let mut transaction = connection.begin().await.context("begin mark issue")?;
    let Some(standing) = sqlx::query_as::<_, Standing>(
        "SELECT id, renewed_at, created_at, \
         (SELECT COUNT(*) FROM session_marks WHERE session_id = sessions.id AND spent_at IS NULL) \
         AS unused, \
         (SELECT MAX(issued_at) FROM session_marks WHERE session_id = sessions.id \
         AND spent_at IS NULL) AS last_issued \
         FROM sessions WHERE token_sha256 = ? AND stays = 1 AND revoked_at IS NULL",
    )
    .bind(current)
    .fetch_optional(&mut *transaction)
    .await
    .context("read the session to renew")?
    else {
        return Ok(MarkIssue::NotDue);
    };
    let passed = |since: Timestamp, wait: SignedDuration| {
        // A moment in the future is one a wrong clock wrote; waiting for it could take years.
        since > now || now - since >= wait
    };
    if !passed(
        standing.renewed_at.unwrap_or(standing.created_at),
        MARK_RENEW_AFTER,
    ) || standing
        .last_issued
        .is_some_and(|last| !passed(last, MARK_ISSUE_PAUSE))
    {
        return Ok(MarkIssue::NotDue);
    }
    let id: SessionId = parse_id(&standing.id)?;
    let outcome = if standing.unused >= MARK_ISSUE_LIMIT {
        crate::session_store::revoke_session(&mut transaction, id).await?;
        MarkIssue::Ended(id)
    } else {
        sqlx::query(
            "INSERT INTO session_marks (token_sha256, session_id, issued_at) VALUES (?, ?, ?)",
        )
        .bind(fresh)
        .bind(&standing.id)
        .bind(now)
        .execute(&mut *transaction)
        .await
        .context("hand out a session mark")?;
        MarkIssue::Issued
    };
    transaction.commit().await.context("commit mark issue")?;
    Ok(outcome)
}

/// Puts the handed-out mark `used` in force; the old one and every other one handed out are spent.
/// Does nothing when `used` is not waiting to be used any more.
pub(crate) async fn take_into_use(connection: &mut SqliteConnection, used: &str) -> Result<bool> {
    write_through(connection, true).await?;
    let outcome = take_into_use_durably(connection, used).await;
    write_through(connection, false).await?;
    outcome
}

async fn take_into_use_durably(connection: &mut SqliteConnection, used: &str) -> Result<bool> {
    let now = Timestamp::now();
    let mut transaction = connection.begin().await.context("begin mark use")?;
    let session = sqlx::query_as::<_, (String, String)>(
        "SELECT sessions.id, sessions.token_sha256 FROM session_marks \
         JOIN sessions ON sessions.id = session_marks.session_id \
         WHERE session_marks.token_sha256 = ? AND spent_at IS NULL AND revoked_at IS NULL",
    )
    .bind(used)
    .fetch_optional(&mut *transaction)
    .await
    .context("read the session mark")?;
    let Some((id, old)) = session else {
        return Ok(false);
    };
    sqlx::query("DELETE FROM session_marks WHERE token_sha256 = ? OR spent_at < ?")
        .bind(used)
        .bind(now - KEPT)
        .execute(&mut *transaction)
        .await
        .context("clear used session marks")?;
    sqlx::query("UPDATE session_marks SET spent_at = ? WHERE session_id = ? AND spent_at IS NULL")
        .bind(now)
        .bind(&id)
        .execute(&mut *transaction)
        .await
        .context("spend the other session marks")?;
    sqlx::query(
        "INSERT INTO session_marks (token_sha256, session_id, issued_at, spent_at) \
         VALUES (?, ?, ?, ?)",
    )
    .bind(old)
    .bind(&id)
    .bind(now)
    .bind(now)
    .execute(&mut *transaction)
    .await
    .context("spend the old session mark")?;
    sqlx::query("UPDATE sessions SET token_sha256 = ?, renewed_at = ? WHERE id = ?")
        .bind(used)
        .bind(now)
        .bind(&id)
        .execute(&mut *transaction)
        .await
        .context("put the session mark in force")?;
    rd_core::failpoint!("sessions.before_mark_committed", || {
        anyhow::anyhow!("crash point: before a session mark committed")
    });
    transaction.commit().await.context("commit mark use")?;
    Ok(true)
}

/// Ends one session, written through. Returns whether this call was the one that ended it.
pub(crate) async fn end_session(connection: &mut SqliteConnection, id: SessionId) -> Result<bool> {
    write_through(connection, true).await?;
    let outcome = crate::session_store::revoke_session(connection, id).await;
    write_through(connection, false).await?;
    outcome
}

/// Ends every session but `keep`, synced to disk like [`end_session`]: signing out everywhere else
/// is what somebody does who found a stranger in the list.
pub(crate) async fn end_others(
    connection: &mut SqliteConnection,
    keep: Option<rd_core::SessionId>,
) -> Result<u64> {
    write_through(connection, true).await?;
    let outcome = crate::session_store::revoke_other_sessions(connection, keep).await;
    write_through(connection, false).await?;
    outcome
}

/// Stores `password_hash` under `key` and ends every session, both or neither. Returns how many
/// ended.
///
/// A stop between the two used to leave the new password beside the sessions the old one opened,
/// and one that stays signed in would have outlived the change for good.
pub(crate) async fn change_password(
    connection: &mut SqliteConnection,
    key: &str,
    password_hash: &str,
) -> Result<u64> {
    write_through(connection, true).await?;
    let outcome = change_password_durably(connection, key, password_hash).await;
    write_through(connection, false).await?;
    outcome
}

async fn change_password_durably(
    connection: &mut SqliteConnection,
    key: &str,
    password_hash: &str,
) -> Result<u64> {
    let mut transaction = connection.begin().await.context("begin password change")?;
    sqlx::query(
        "INSERT INTO settings (key, value_json, updated_at) VALUES (?, ?, ?) \
         ON CONFLICT(key) DO UPDATE SET value_json = excluded.value_json, \
         updated_at = excluded.updated_at",
    )
    .bind(key)
    .bind(serde_json::to_string(password_hash)?)
    .bind(Timestamp::now())
    .execute(&mut *transaction)
    .await
    .context("store the password")?;
    rd_core::failpoint!("sessions.before_password_change_committed", || {
        anyhow::anyhow!("crash point: before a password change committed")
    });
    let ended = crate::session_store::revoke_all(&mut transaction).await?;
    transaction
        .commit()
        .await
        .context("commit password change")?;
    Ok(ended)
}

/// Makes every session that stays signed in an ordinary one, for good.
pub(crate) async fn end_staying(connection: &mut SqliteConnection) -> Result<u64> {
    let result = sqlx::query("UPDATE sessions SET stays = 0 WHERE stays = 1")
        .execute(connection)
        .await
        .context("apply the session limits to every session")?;
    Ok(result.rows_affected())
}

#[cfg(test)]
#[path = "session_marks_tests.rs"]
mod tests;
