//! The list page read in SQL, the removal of many rows in one transaction, and the event a new
//! row announces itself with (RD-1120-17); many rows paused and resumed in one transaction
//! (RD-1250-08).

use rd_core::{DownloadId, DownloadPriority, DownloadState, EventKind, PackageId};

use super::SELECTION;
use crate::{Database, NewDownload, NewPackage, StoreErrorKind, store_kind};

/// A package of `files` queued rows; answers their ids in queue order.
pub(super) async fn package(
    database: &Database,
    directory: &std::path::Path,
    name: &str,
    priority: DownloadPriority,
    files: usize,
) -> (PackageId, Vec<DownloadId>) {
    let package_id = PackageId::new();
    database
        .create_package(NewPackage {
            id: package_id,
            name: name.to_owned(),
            destination: directory.join(name).to_string_lossy().into_owned(),
            category_id: None,
            priority: Some(priority),
            postprocess_level: None,
            script: None,
            enrichment: Vec::new(),
        })
        .await
        .expect("package");
    let mut ids = Vec::with_capacity(files);
    for index in 0..files {
        let row = database
            .create_download(NewDownload {
                id: DownloadId::new(),
                package_id,
                source: format!("https://example.test/{name}/{index}.bin")
                    .parse()
                    .expect("URL"),
                file_name: format!("{index}.bin"),
                total_bytes: None,
                expected_checksum: None,
                account_id: None,
                proxy_profile_id: None,
                auth_profile: SELECTION,
                initial_state: DownloadState::Queued,
                kind: rd_core::DownloadKind::Http,
                media: None,
                remote_credential_id: None,
                replay: None,
                mirror_group: None,
                enrichment: Vec::new(),
                secret_fragment: None,
            })
            .await
            .expect("download");
        ids.push(row.id);
    }
    (package_id, ids)
}

fn ids(rows: &[rd_core::DownloadFile]) -> Vec<DownloadId> {
    rows.iter().map(|row| row.id).collect()
}

#[tokio::test]
async fn a_page_is_a_slice_of_the_whole_list_and_counts_all_of_it() {
    let directory = tempfile::tempdir().expect("tempdir");
    let database = crate::tests::temp_database(directory.path()).await;
    package(&database, directory.path(), "low", DownloadPriority::Low, 3).await;
    package(
        &database,
        directory.path(),
        "high",
        DownloadPriority::High,
        3,
    )
    .await;
    let whole = ids(&database.list_downloads().await.expect("list"));
    assert_eq!(whole.len(), 6);

    let (rows, total) = database.downloads_page(1, Some(3)).await.expect("page");
    assert_eq!(total, 6);
    assert_eq!(ids(&rows), whole[1..4]);
    let (rows, total) = database.downloads_page(4, None).await.expect("rest");
    assert_eq!(total, 6);
    assert_eq!(ids(&rows), whole[4..], "no limit is the rest of the list");
    let (rows, total) = database.downloads_page(6, Some(3)).await.expect("beyond");
    assert_eq!(total, 6);
    assert!(rows.is_empty(), "a page past the end is empty");
}

#[tokio::test]
async fn many_rows_go_in_one_answer_with_a_refusal_per_row() {
    let directory = tempfile::tempdir().expect("tempdir");
    let database = crate::tests::temp_database(directory.path()).await;
    let (kept_package, rows) = package(
        &database,
        directory.path(),
        "mixed",
        DownloadPriority::Normal,
        3,
    )
    .await;
    let (gone_package, last) = package(
        &database,
        directory.path(),
        "single",
        DownloadPriority::Normal,
        1,
    )
    .await;
    let working = rows[1];
    database
        .transition_download(working, DownloadState::Resolving)
        .await
        .expect("resolving");
    let mut events = database.subscribe();

    let unknown = DownloadId::new();
    let answers = database
        .delete_downloads(vec![rows[0], unknown, working, rows[2], last[0], rows[0]])
        .await
        .expect("one transaction");
    let kinds: Vec<_> = answers
        .iter()
        .map(|answer| answer.as_ref().err().and_then(store_kind))
        .collect();
    assert_eq!(
        kinds,
        [
            None,
            Some(StoreErrorKind::NotFound),
            Some(StoreErrorKind::WrongState),
            None,
            None,
            Some(StoreErrorKind::NotFound),
        ]
    );
    assert!(answers[0].is_ok() && answers[3].is_ok() && answers[4].is_ok());

    assert_eq!(
        ids(&database.list_downloads().await.expect("list")),
        [working]
    );
    assert!(
        database
            .get_package(kept_package)
            .await
            .expect("read")
            .is_some()
    );
    assert!(
        database
            .get_package(gone_package)
            .await
            .expect("read")
            .is_none(),
        "a package goes with its last file"
    );
    let removed: Vec<_> = std::iter::from_fn(|| events.try_recv().ok())
        .filter(|event| event.kind == EventKind::DownloadState && event.payload["removed"] == true)
        .collect();
    assert_eq!(removed.len(), 1, "one event for the batch");
    assert_eq!(removed[0].payload["count"], 3);
    assert_eq!(
        removed[0].payload["download_ids"],
        serde_json::json!([rows[0], rows[2], last[0]])
    );
    assert_eq!(
        removed[0].payload["package_ids"],
        serde_json::json!([kept_package]),
        "the package that is still there, and not the one that went"
    );
    assert_eq!(
        removed[0].payload["removed_package_ids"],
        serde_json::json!([gone_package])
    );
}

/// RD-1650-11: a mirror goes with its finished row, in its transaction and its event, unless the
/// finished one was refused or somebody took the mirror up in the meantime.
#[tokio::test]
async fn a_mirror_goes_only_with_its_finished_row_and_while_it_waits() {
    let directory = tempfile::tempdir().expect("tempdir");
    let database = crate::tests::temp_database(directory.path()).await;
    let normal = DownloadPriority::Normal;
    let (_, rows) = package(&database, directory.path(), "mirrors", normal, 5).await;
    let [finished, waits, taken_up, refused, stays] = rows[..] else {
        panic!("five rows");
    };
    for (id, state) in [
        (waits, DownloadState::Skipped),
        (taken_up, DownloadState::Paused),
        (refused, DownloadState::Resolving),
        (stays, DownloadState::Skipped),
    ] {
        database
            .transition_download(id, state)
            .await
            .expect("state");
    }
    let mut events = database.subscribe();

    let answers = database
        .delete_downloads_with_mirrors(
            vec![finished, refused],
            vec![(finished, waits), (finished, taken_up), (refused, stays)],
        )
        .await
        .expect("one transaction");

    assert!(answers[0].is_ok() && answers[1].is_err());
    assert_eq!(answers.len(), 2, "a mirror has no answer of its own");
    assert_eq!(
        ids(&database.list_downloads().await.expect("list")),
        [taken_up, refused, stays]
    );
    let removed: Vec<_> = std::iter::from_fn(|| events.try_recv().ok())
        .filter(|event| event.payload["removed"] == true)
        .collect();
    assert_eq!(removed.len(), 1);
    assert_eq!(removed[0].payload["count"], 2);
    assert_eq!(
        removed[0].payload["download_ids"],
        serde_json::json!([finished, waits])
    );
}

/// A package deleted with more files than an event names: whoever keeps a list of its own takes
/// the package out by its id, and all its files with it (RD-1640-07).
#[tokio::test]
async fn a_long_package_that_goes_is_named_in_its_one_event() {
    let directory = tempfile::tempdir().expect("tempdir");
    let database = crate::tests::temp_database(directory.path()).await;
    let normal = DownloadPriority::Normal;
    let (long, rows) = package(&database, directory.path(), "long", normal, 150).await;
    let (short, only) = package(&database, directory.path(), "short", normal, 1).await;
    let mut events = database.subscribe();
    let answers = database.delete_downloads(rows.clone()).await;
    assert!(answers.expect("batch").iter().all(Result::is_ok));
    database.delete_download(only[0]).await.expect("removed");

    let told: Vec<_> = std::iter::from_fn(|| events.try_recv().ok()).collect();
    assert_eq!(told.len(), 2, "one event a removal: {told:?}");
    assert!(told.iter().all(|e| e.kind == EventKind::DownloadState));
    let payload = &told[0].payload;
    assert_eq!(payload["removed"], true);
    assert_eq!(payload["count"], 150);
    assert_eq!(payload["download_ids"], serde_json::json!(rows[..100]));
    assert_eq!(payload["removed_package_ids"], serde_json::json!([long]));
    assert!(payload["package_ids"].is_null(), "{payload}");
    let payload = &told[1].payload;
    assert_eq!(payload["download_id"], serde_json::json!(only[0]));
    assert_eq!(payload["removed_package_ids"], serde_json::json!([short]));
    assert!(payload["package_ids"].is_null(), "{payload}");
}

/// The rows of one enqueue are announced together: one event however many there are, naming
/// the first hundred and the count, and no transition (RD-1120-17).
#[tokio::test]
async fn the_rows_of_one_enqueue_are_announced_with_one_event() {
    let directory = tempfile::tempdir().expect("tempdir");
    let database = crate::tests::temp_database(directory.path()).await;
    let mut events = database.subscribe();
    let (package_id, rows) = package(
        &database,
        directory.path(),
        "many",
        DownloadPriority::Normal,
        150,
    )
    .await;
    let created = |events: &mut tokio::sync::broadcast::Receiver<rd_core::EventEnvelope>| {
        std::iter::from_fn(|| events.try_recv().ok())
            .filter(|event| event.kind == EventKind::DownloadState)
            .collect::<Vec<_>>()
    };
    assert!(
        created(&mut events).is_empty(),
        "writing a row announces nothing yet"
    );

    database
        .announce_created_downloads(package_id, rows.clone())
        .await
        .expect("announce");
    let announced = created(&mut events);
    assert_eq!(announced.len(), 1, "one event for the whole enqueue");
    let payload = &announced[0].payload;
    assert_eq!(payload["package_id"], package_id.to_string());
    assert_eq!(payload["created"], true);
    assert_eq!(payload["count"], 150);
    assert_eq!(payload["download_ids"].as_array().map(Vec::len), Some(100));
    assert_eq!(payload["download_ids"][0], rows[0].to_string());
    assert!(payload.get("download_id").is_none(), "{payload}");
    assert!(payload.get("state").is_none(), "no transition: {payload}");

    // A single row is named like every other `download.state` event names its row.
    database
        .announce_created_downloads(package_id, vec![rows[0]])
        .await
        .expect("announce one");
    let announced = created(&mut events);
    assert_eq!(announced.len(), 1);
    assert_eq!(announced[0].payload["download_id"], rows[0].to_string());
    assert_eq!(announced[0].payload["count"], 1);
}

/// The `download.state` events with this `state`, as far as they have arrived.
fn moved_to(
    events: &mut tokio::sync::broadcast::Receiver<rd_core::EventEnvelope>,
    state: &str,
) -> Vec<rd_core::EventEnvelope> {
    std::iter::from_fn(|| events.try_recv().ok())
        .filter(|event| event.kind == EventKind::DownloadState && event.payload["state"] == state)
        .collect()
}

/// A pause and a resume of many rows are one transaction and one event each (RD-1250-08): the
/// pause leaves a row that does not wait as it is, either direction refuses a row that is gone,
/// and the resume queues a row that is queued already again, as the single resume does (a
/// transition to the state a row is in is allowed), and takes a failed one up again.
#[tokio::test]
async fn many_rows_are_paused_and_resumed_with_one_event_each() {
    let directory = tempfile::tempdir().expect("tempdir");
    let database = crate::tests::temp_database(directory.path()).await;
    let (_, rows) = package(
        &database,
        directory.path(),
        "pausing",
        DownloadPriority::Normal,
        4,
    )
    .await;
    for next in [DownloadState::Resolving, DownloadState::Failed] {
        database
            .transition_download(rows[3], next)
            .await
            .expect("failed row");
    }
    let mut events = database.subscribe();
    let unknown = DownloadId::new();

    let paused = database
        .pause_downloads(vec![rows[0], unknown, rows[1], rows[3], rows[0]])
        .await
        .expect("one transaction");
    assert!(matches!(paused[0], Ok(true)), "{paused:?}");
    assert_eq!(
        paused[1].as_ref().err().and_then(store_kind),
        Some(StoreErrorKind::NotFound)
    );
    assert!(matches!(paused[2], Ok(true)), "{paused:?}");
    assert!(matches!(paused[3], Ok(false)), "a failed row does not wait");
    assert!(
        matches!(paused[4], Ok(false)),
        "the second mention finds it paused"
    );
    let announced = moved_to(&mut events, "paused");
    assert_eq!(announced.len(), 1, "one event for the batch");
    assert_eq!(announced[0].payload["count"], 2);
    assert_eq!(
        announced[0].payload["download_ids"],
        serde_json::json!([rows[0], rows[1]])
    );
    assert!(announced[0].payload.get("previous").is_none());

    let resumed = database
        .resume_downloads(vec![rows[0], rows[1], rows[2], rows[3]])
        .await
        .expect("one transaction");
    assert!(
        resumed.iter().all(|answer| matches!(answer, Ok(true))),
        "{resumed:?}"
    );
    let announced = moved_to(&mut events, "queued");
    assert_eq!(announced.len(), 1, "one event for the batch");
    assert_eq!(announced[0].payload["count"], 4);
    for row in rows {
        let state = database
            .get_download(row)
            .await
            .expect("read")
            .expect("row")
            .state;
        assert_eq!(state, DownloadState::Queued, "{row}");
    }
}

/// Removing the files of a package together leaves what removing them one by one leaves
/// (RD-1640-07): the same package state, the same `package.state` events and the same history.
#[tokio::test]
async fn files_removed_together_leave_what_files_removed_singly_leave() {
    use DownloadState::{Cancelled, Completed, Downloading, Failed, Resolving, Verifying};
    let done: &[DownloadState] = &[Resolving, Downloading, Verifying, Completed];
    let failed: &[DownloadState] = &[Resolving, Failed];
    // What each file went through; the first one stays, the others are removed.
    let packages: [&[&[DownloadState]]; 4] = [
        &[failed, &[Cancelled], done],
        &[done, &[], &[Cancelled]],
        &[&[], failed, failed],
        &[&[Resolving, Downloading], done, &[]],
    ];
    let directory = tempfile::tempdir().expect("tempdir");
    for (index, files) in packages.into_iter().enumerate() {
        let mut left = Vec::new();
        for together in [false, true] {
            let folder = directory.path().join(format!("{index}-{together}"));
            std::fs::create_dir_all(&folder).expect("folder");
            let database = crate::tests::temp_database(&folder).await;
            let normal = DownloadPriority::Normal;
            let (package_id, rows) =
                package(&database, &folder, "release", normal, files.len()).await;
            for (row, states) in rows.iter().zip(files) {
                for state in *states {
                    database
                        .transition_download(*row, *state)
                        .await
                        .expect("transition");
                }
            }
            let mut events = database.subscribe();
            if together {
                let answers = database.delete_downloads(rows[1..].to_vec()).await;
                assert!(answers.expect("batch").iter().all(Result::is_ok));
            } else {
                for row in &rows[1..] {
                    database.delete_download(*row).await.expect("removed");
                }
            }
            let state = database
                .get_package(package_id)
                .await
                .expect("read")
                .expect("package")
                .state;
            let moves: Vec<_> = std::iter::from_fn(|| events.try_recv().ok())
                .filter(|event| event.kind == EventKind::PackageState)
                .map(|event| {
                    let part = |name: &str| event.payload[name].clone();
                    [part("previous"), part("state"), part("files")]
                })
                .collect();
            let history: Vec<_> = database
                .list_download_history(&crate::HistoryQuery::default())
                .await
                .expect("history")
                .entries
                .into_iter()
                .map(|entry| (entry.name, entry.outcome, entry.file_count))
                .collect();
            left.push((state, moves, history));
        }
        assert_eq!(left[0], left[1], "package {index}");
    }
}
