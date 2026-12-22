//! Single migrations, each measured on a row written by the schema right before it.
//!
//! Only migrations the older kept release did not ship yet (RD-1280-23): a migration both
//! baselines in [`super::BASELINES`] already carry upgrades nothing any more, and its test goes
//! when the release that makes it so drops the older baseline. `baselines.rs` reads the schema
//! each test here starts from and holds it at or above the older baseline's number, so a test
//! left behind fails there with its number. The tests of `0090` to `0134` (RD-120-37 to
//! RD-1230-03) went with the baselines of 0.6.0 to 1.5.0, that of `0156` (RD-1600-08) with the
//! baseline of 1.59.1.
//!
//! A test here starts from an empty database at the schema right before its migration
//! (`super::schema_at`) rather than from the release fixture: each asserts one table, and the
//! fixture's own rows in it would only blur the count.

use sqlx::Connection;

use super::{connect, schema_at};

/// The odometer after `0159` on a database whose downloads committed 300 bytes and whose last
/// budget sample is `sampled`.
async fn odometer_after_the_upgrade(sampled: Option<&str>) -> u64 {
    let directory = tempfile::tempdir().expect("tempdir");
    let path = schema_at(directory.path(), 158).await.expect("schema");
    let mut connection = connect(&path).await.expect("connect");
    if let Some(sampled) = sampled {
        sqlx::query(
            "INSERT INTO settings (key, value_json, updated_at) \
             VALUES ('bandwidth.total_baseline', ?, '2026-12-01T00:00:00Z')",
        )
        .bind(sampled)
        .execute(&mut connection)
        .await
        .expect("sample");
    }
    let package = rd_core::PackageId::new().to_string();
    for statement in [
        format!(
            "INSERT INTO packages (id, name, destination, state, created_at, updated_at) VALUES \
             ('{package}', 'p', 'd', 'queued', '2026-12-01T00:00:00Z', '2026-12-01T00:00:00Z')"
        ),
        format!(
            "INSERT INTO downloads (id, package_id, source_url, file_name, committed_bytes, state, \
             created_at, updated_at) VALUES ('{}', '{package}', 'https://files.example/a', 'a', \
             300, 'paused', '2026-12-01T00:00:00Z', '2026-12-01T00:00:00Z')",
            rd_core::DownloadId::new()
        ),
    ] {
        sqlx::query(sqlx::AssertSqlSafe(statement))
            .execute(&mut connection)
            .await
            .expect("row");
    }
    connection.close().await.expect("close");
    let database = rd_db::Database::open(&path).await.expect("upgrade");
    database.committed_bytes_total().await.expect("odometer")
}

/// `0159` (RD-1620-16): downloads removed since the last sample leave it above the sum of the rows.
/// The odometer goes on from the sample, so the running period neither loses the next bytes nor
/// is charged twice; in every other case it is the sum it always was.
#[tokio::test]
async fn the_odometer_goes_on_from_the_last_sample() {
    assert_eq!(odometer_after_the_upgrade(Some("1000")).await, 1000);
    assert_eq!(odometer_after_the_upgrade(Some("120")).await, 300);
    assert_eq!(odometer_after_the_upgrade(None).await, 300);
    assert_eq!(odometer_after_the_upgrade(Some("\"broken\"")).await, 300);
}
