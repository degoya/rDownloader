//! What a cleared history leaves behind (RD-1650-30): the hash of each cleared item's key, in
//! `subscription_cleared_items`.
//!
//! Clearing empties the archive, and the archive is what tells a poll that an item is not new. An
//! automatic subscription loaded everything its source still listed once more. So the clearing
//! keeps enough to recognise an item, and only that: hashed, because the key of an item without
//! an id is its address.
//!
//! It counts for a subscription that queues automatically at the time of the poll. One that is
//! reviewed offers a cleared item again, and the archive then holds it as before.
//!
//! An item is let go once its source has listed others, but not it, on
//! [`FORGET_AFTER_MISSED_DAYS`] different days. Days are counted, not time: a subscription that
//! was off, a source that failed, answered "not modified" or listed nothing says nothing about
//! an item, and one listing sets the count back.

use anyhow::Result;
use rd_core::{SignedDuration, SubscriptionId, Timestamp};
use sha2::{Digest, Sha256};
use sqlx::{SqliteConnection, SqlitePool};

/// Days on which the source did not list a cleared item before it is forgotten.
const FORGET_AFTER_MISSED_DAYS: i64 = 90;

/// How far apart two counted days are at least. Less than a day, so that a daily check that runs
/// a little early still counts.
const COUNTED_EVERY: SignedDuration = SignedDuration::from_hours(20);

/// Keys written with one statement.
const REMEMBER_BATCH: usize = 2_000;

/// 128 bits of the key's SHA-256, in hex.
fn key_hash(key: &str) -> String {
    hex::encode(&Sha256::digest(key.as_bytes())[..16])
}

/// Remembers every settled item of the subscription, the compacted ones among them. Called in the
/// transaction that deletes them, before it does.
pub(super) async fn remember(
    connection: &mut SqliteConnection,
    subscription_id: SubscriptionId,
    now: Timestamp,
) -> Result<()> {
    let keys: Vec<String> = sqlx::query_scalar(
        "SELECT item_key FROM subscription_items \
         WHERE subscription_id = ?1 AND state != 'pending' \
         UNION ALL SELECT item_key FROM subscription_item_keys WHERE subscription_id = ?1",
    )
    .bind(subscription_id.to_string())
    .fetch_all(&mut *connection)
    .await?;
    for batch in keys.chunks(REMEMBER_BATCH) {
        let hashes: Vec<String> = batch.iter().map(|key| key_hash(key)).collect();
        sqlx::query(
            "INSERT OR REPLACE INTO subscription_cleared_items \
             (subscription_id, key_hash, missed_days, counted_at) \
             SELECT ?1, value, 0, ?3 FROM json_each(?2)",
        )
        .bind(subscription_id.to_string())
        .bind(serde_json::to_string(&hashes)?)
        .bind(now)
        .execute(&mut *connection)
        .await?;
    }
    Ok(())
}

/// Whether polls of this subscription pass over what was cleared.
pub(super) async fn applies(
    connection: &mut SqliteConnection,
    subscription_id: SubscriptionId,
) -> Result<bool> {
    Ok(sqlx::query_scalar::<_, i64>(
        "SELECT EXISTS(SELECT 1 FROM subscriptions WHERE id = ? AND mode = 'auto_queue')",
    )
    .bind(subscription_id.to_string())
    .fetch_one(connection)
    .await?
        != 0)
}

/// Whether the subscription had an item under `key` before its history was cleared.
pub(super) async fn remembers(
    connection: &mut SqliteConnection,
    subscription_id: SubscriptionId,
    key: &str,
) -> Result<bool> {
    Ok(sqlx::query_scalar::<_, i64>(
        "SELECT EXISTS(SELECT 1 FROM subscription_cleared_items \
         WHERE subscription_id = ? AND key_hash = ?)",
    )
    .bind(subscription_id.to_string())
    .bind(key_hash(key))
    .fetch_one(connection)
    .await?
        != 0)
}

/// [`applies`] and [`remembers`] in one read, for a poll that asks about a single entry.
pub(super) async fn passes_over(
    pool: &SqlitePool,
    subscription_id: SubscriptionId,
    key: &str,
) -> Result<bool> {
    Ok(sqlx::query_scalar::<_, i64>(
        "SELECT EXISTS(SELECT 1 FROM subscription_cleared_items c \
         JOIN subscriptions s ON s.id = c.subscription_id \
         WHERE c.subscription_id = ? AND c.key_hash = ? AND s.mode = 'auto_queue')",
    )
    .bind(subscription_id.to_string())
    .bind(key_hash(key))
    .fetch_one(pool)
    .await?
        != 0)
}

/// Drops the memory of an item the archive holds again.
pub(super) async fn forget(
    connection: &mut SqliteConnection,
    subscription_id: SubscriptionId,
    key: &str,
) -> Result<()> {
    sqlx::query(
        "DELETE FROM subscription_cleared_items WHERE subscription_id = ? AND key_hash = ?",
    )
    .bind(subscription_id.to_string())
    .bind(key_hash(key))
    .execute(connection)
    .await?;
    Ok(())
}

/// Counts one poll's list: the cleared items in `listed` start over, the others are a day further
/// from being forgotten, and the ones missed for long enough go. An empty list counts for nothing.
pub(super) async fn count_listing(
    connection: &mut SqliteConnection,
    subscription_id: SubscriptionId,
    listed: &[String],
    now: Timestamp,
) -> Result<()> {
    if listed.is_empty() {
        return Ok(());
    }
    let due = now - COUNTED_EVERY;
    let any: i64 = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM subscription_cleared_items \
         WHERE subscription_id = ? AND (missed_days > 0 OR counted_at <= ?))",
    )
    .bind(subscription_id.to_string())
    .bind(due)
    .fetch_one(&mut *connection)
    .await?;
    if any == 0 {
        return Ok(());
    }
    let hashes: Vec<String> = listed.iter().map(|key| key_hash(key)).collect();
    // First the listed ones: marked as counted now, they are out of the next statement's reach.
    sqlx::query(
        "UPDATE subscription_cleared_items SET missed_days = 0, counted_at = ?1 \
         WHERE subscription_id = ?2 AND (missed_days > 0 OR counted_at <= ?3) \
           AND key_hash IN (SELECT value FROM json_each(?4))",
    )
    .bind(now)
    .bind(subscription_id.to_string())
    .bind(due)
    .bind(serde_json::to_string(&hashes)?)
    .execute(&mut *connection)
    .await?;
    let missed = sqlx::query(
        "UPDATE subscription_cleared_items SET missed_days = missed_days + 1, counted_at = ?1 \
         WHERE subscription_id = ?2 AND counted_at <= ?3",
    )
    .bind(now)
    .bind(subscription_id.to_string())
    .bind(due)
    .execute(&mut *connection)
    .await?
    .rows_affected();
    if missed > 0 {
        sqlx::query(
            "DELETE FROM subscription_cleared_items \
             WHERE subscription_id = ? AND missed_days >= ?",
        )
        .bind(subscription_id.to_string())
        .bind(FORGET_AFTER_MISSED_DAYS)
        .execute(connection)
        .await?;
    }
    Ok(())
}
