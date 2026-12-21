//! A subscription's priority may be unset (RD-1600-08): stored as not chosen, read back as
//! `None`, and an edit can set it or take it away again.

use rd_core::DownloadPriority;

use super::subscriptions::new_subscription;
use crate::Database;

#[tokio::test]
async fn an_unset_priority_stays_unset_and_a_chosen_normal_stays_chosen() {
    let directory = tempfile::tempdir().expect("tempdir");
    let database = Database::open(directory.path().join("priority.sqlite"))
        .await
        .expect("database");

    let unset = database
        .create_subscription(new_subscription("unset"))
        .await
        .expect("create");
    assert_eq!(unset.priority, None);
    let mut normal = new_subscription("normal");
    normal.priority = Some(DownloadPriority::Normal);
    let normal = database.create_subscription(normal).await.expect("create");
    assert_eq!(normal.priority, Some(DownloadPriority::Normal));

    let mut edit = new_subscription("unset");
    edit.priority = Some(DownloadPriority::High);
    let (edited, _) = database
        .update_subscription(unset.id, edit)
        .await
        .expect("update");
    assert_eq!(edited.priority, Some(DownloadPriority::High));
    let (cleared, _) = database
        .update_subscription(unset.id, new_subscription("unset"))
        .await
        .expect("update");
    assert_eq!(
        cleared.priority, None,
        "an edit takes the priority away again"
    );

    let listed = database.list_subscriptions().await.expect("list");
    let read = |id| {
        listed
            .iter()
            .find(|subscription| subscription.id == id)
            .map(|subscription| subscription.priority)
    };
    assert_eq!(read(unset.id), Some(None));
    assert_eq!(read(normal.id), Some(Some(DownloadPriority::Normal)));
}
