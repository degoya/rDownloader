//! Single migrations, each measured on a row written by the schema right before it.
//!
//! Only migrations the older kept release did not ship yet (RD-1280-23): a migration both
//! baselines in [`super::BASELINES`] already carry upgrades nothing any more, and its test goes
//! when the release that makes it so drops the older baseline. `baselines.rs` reads the schema
//! each test here starts from and holds it at or above the older baseline's number, so a test
//! left behind fails there with its number. The tests of `0090` to `0134` (RD-120-37 to
//! RD-1230-03) went with the baselines of 0.6.0 to 1.5.0.
//!
//! A test here starts from an empty database at the schema right before its migration
//! (`super::schema_at`) rather than from the release fixture: each asserts one table, and the
//! fixture's own rows in it would only blur the count.

/// `0156` (RD-1600-08): a subscription from before keeps its priority as one it chose, `normal`
/// included, because a picked `normal` is stored like the default one (owner, 2026-12-20: unset
/// only where that is certain). A subscription made afterwards without one has none.
#[tokio::test]
async fn subscriptions_from_before_0156_keep_their_priority_as_chosen() -> anyhow::Result<()> {
    let directory = tempfile::tempdir()?;
    let path = super::schema_at(directory.path(), 155).await?;
    let mut connection = super::connect(&path).await?;
    for (id, priority) in [
        ("019d0000-0000-7000-8000-000000160801", 0),
        ("019d0000-0000-7000-8000-000000160802", 1),
        ("019d0000-0000-7000-8000-000000160803", -1),
    ] {
        sqlx::query(
            "INSERT INTO subscriptions (id, name, url, kind, mode, priority, interval_seconds, \
             created_at, updated_at) \
             VALUES (?, ?, 'https://feeds.test/rss', 'feed', 'review', ?, 3600, \
             '2026-12-01T00:00:00Z', '2026-12-01T00:00:00Z')",
        )
        .bind(id)
        .bind(format!("subscription {priority}"))
        .bind(priority)
        .execute(&mut connection)
        .await?;
    }
    sqlx::Connection::close(connection).await?;

    let database = rd_db::Database::open(&path).await?;
    let mut priorities: Vec<_> = database
        .list_subscriptions()
        .await?
        .into_iter()
        .map(|subscription| (subscription.id.to_string(), subscription.priority))
        .collect();
    priorities.sort_by(|a, b| a.0.cmp(&b.0));
    use rd_core::DownloadPriority::{High, Low, Normal};
    assert_eq!(
        priorities,
        [
            (
                "019d0000-0000-7000-8000-000000160801".to_owned(),
                Some(Normal)
            ),
            (
                "019d0000-0000-7000-8000-000000160802".to_owned(),
                Some(High)
            ),
            ("019d0000-0000-7000-8000-000000160803".to_owned(), Some(Low)),
        ]
    );
    Ok(())
}
