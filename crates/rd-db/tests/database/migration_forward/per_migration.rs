//! Single migrations, each measured on a row written by the schema right before it.
//!
//! Only migrations the older kept release did not ship yet (RD-1280-23): a migration both
//! baselines in [`super::BASELINES`] already carry upgrades nothing any more, and its test goes
//! when the release that makes it so drops the older baseline. `baselines.rs` reads the schema
//! each test here starts from and holds it at or above the older baseline's number, so a test
//! left behind fails there with its number. The tests of `0090` to `0134` (RD-120-37 to
//! RD-1230-03) went with the baselines of 0.6.0 to 1.5.0, that of `0156` (RD-1600-08) with the
//! baseline of 1.59.1, that of `0159` (RD-1620-16) with that of 1.61.0.
//!
//! A test here starts from an empty database at the schema right before its migration
//! (`super::schema_at`) rather than from the release fixture: each asserts one table, and the
//! fixture's own rows in it would only blur the count.

use sqlx::Connection;

use super::{connect, schema_at};

/// `0160` (RD-1630-07): a link listed before the column counts as grouped, so a regroup may still
/// move it.
#[tokio::test]
async fn a_link_listed_before_counts_as_grouped() {
    let directory = tempfile::tempdir().expect("tempdir");
    let path = schema_at(directory.path(), 159).await.expect("schema");
    let mut connection = connect(&path).await.expect("connect");
    for statement in [
        "INSERT INTO collector_batches (id, source, created_at) \
         VALUES ('batch', 'manual', '2026-12-01T00:00:00Z')",
        "INSERT INTO link_candidates (id, batch_id, url, state, created_at) VALUES \
         ('link', 'batch', 'https://files.example/a', 'online', '2026-12-01T00:00:00Z')",
    ] {
        sqlx::query(statement)
            .execute(&mut connection)
            .await
            .expect("row");
    }
    connection.close().await.expect("close");
    let database = rd_db::Database::open(&path).await.expect("upgrade");
    drop(database);
    let mut connection = connect(&path).await.expect("connect");
    let set_by: Vec<Option<String>> =
        sqlx::query_scalar("SELECT package_set_by FROM link_candidates")
            .fetch_all(&mut connection)
            .await
            .expect("links");
    assert_eq!(set_by, [None]);
}
