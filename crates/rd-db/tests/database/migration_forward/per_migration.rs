//! Single migrations, each measured on a row written by the schema right before it.
//!
//! Only migrations the older kept release did not ship yet (RD-1280-23): a migration both
//! baselines in [`super::BASELINES`] already carry upgrades nothing any more, and its test goes
//! when the release that makes it so drops the older baseline. `baselines.rs` reads the schema
//! each test here starts from and holds it at or above the older baseline's number, so a test
//! left behind fails there with its number. The tests of `0090` to `0134` (RD-120-37 to
//! RD-1230-03) went with the baselines of 0.6.0 to 1.5.0, that of `0156` (RD-1600-08) with the
//! baseline of 1.59.1, that of `0159` (RD-1620-16) with that of 1.61.0, that of `0160`
//! (RD-1630-07) with that of 1.62.0.
//!
//! A test here starts from an empty database at the schema right before its migration
//! (`super::schema_at`) rather than from the release fixture: each asserts one table, and the
//! fixture's own rows in it would only blur the count.

use sqlx::Connection;

use super::{connect, connect_read, schema_at};

/// `0165` (RD-1660-04): a subscription from before the column keeps reaching into the own
/// network, whether it queues by itself or collects for review.
#[tokio::test]
async fn a_subscription_from_before_the_choice_stays_allowed() {
    let directory = tempfile::tempdir().expect("tempdir");
    let path = schema_at(directory.path(), 164).await.expect("schema");
    let mut connection = connect(&path).await.expect("connect");
    for mode in ["review", "auto_queue"] {
        sqlx::query(
            "INSERT INTO subscriptions (id, name, url, kind, mode, interval_seconds, created_at, updated_at) \
             VALUES (?, ?, 'https://source.example/feed.xml', 'feed', ?, 3600, \
             '2026-12-01T00:00:00Z', '2026-12-01T00:00:00Z')",
        )
        .bind(rd_core::SubscriptionId::new().to_string())
        .bind(mode)
        .bind(mode)
        .execute(&mut connection)
        .await
        .expect("row");
    }
    connection.close().await.expect("close");
    let database = rd_db::Database::open(&path).await.expect("upgrade");
    drop(database);
    let mut connection = connect_read(&path).await.expect("connect");
    let allowed: Vec<i64> = sqlx::query_scalar("SELECT allow_local_network FROM subscriptions")
        .fetch_all(&mut connection)
        .await
        .expect("subscriptions");
    assert_eq!(allowed, [1, 1]);
}
