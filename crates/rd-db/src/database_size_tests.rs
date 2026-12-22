//! What a reader connection says about the file's shape after another connection rewrote it
//! (RD-1620-03).

use sqlx::{Connection as _, SqliteConnection};
use tempfile::TempDir;

use super::file_shape;
use crate::Database;

/// SQLite answers `PRAGMA auto_vacuum` from what the connection remembers of the file header, and
/// refreshes that only when the connection starts to read. A reader opened before the rewrite and
/// idle since then kept saying "not incremental": red on the public CI whenever the pool handed
/// out a second reader for that one statement.
#[tokio::test]
async fn a_reader_idle_since_before_a_rewrite_says_incremental_after_it() {
    let directory = TempDir::new().expect("tempdir");
    let path = directory.path().join("older.sqlite");
    let mut older = SqliteConnection::connect(&format!("sqlite://{}?mode=rwc", path.display()))
        .await
        .expect("create");
    sqlx::query("CREATE TABLE placeholder (id INTEGER PRIMARY KEY)")
        .execute(&mut older)
        .await
        .expect("table");
    older.close().await.expect("close");

    let database = Database::open(&path).await.expect("database");
    let mut first = database.readers.acquire().await.expect("first reader");
    let mut second = database.readers.acquire().await.expect("second reader");
    for reader in [&mut first, &mut second] {
        assert!(!file_shape(reader).await.expect("before").incremental);
    }
    database.rewrite().await.expect("rewrite");

    // The cause, on the first reader: the bare pragma still answers what it remembers.
    let remembered: i64 = sqlx::query_scalar("PRAGMA auto_vacuum")
        .fetch_one(&mut *first)
        .await
        .expect("pragma");
    assert_eq!(remembered, 0, "SQLite refreshes it by itself now");
    for reader in [&mut first, &mut second] {
        assert!(file_shape(reader).await.expect("after").incremental);
    }
}
