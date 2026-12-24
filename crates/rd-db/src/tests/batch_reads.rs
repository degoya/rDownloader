//! The reads that name one batch or a few packages say what the whole lists say (RD-1650-16).

use std::collections::HashSet;

use rd_core::{BatchId, DownloadPriority, DownloadState, LinkCandidateState, PackageId};

use super::{download_batches::package, mirrors::mirror_batch, temp_database};

#[tokio::test]
async fn one_batch_reads_as_the_lists_have_it() {
    let directory = tempfile::tempdir().expect("tempdir");
    let database = temp_database(directory.path()).await;
    let mut batches = Vec::new();
    for host in ["one", "two"] {
        let urls = [1, 2, 3].map(|number| format!("https://{host}.example/{number}"));
        let urls: Vec<&str> = urls.iter().map(String::as_str).collect();
        let (batch, packages, _) = database
            .add_collector_batch(crate::NewCollectorBatch {
                source_label: Some(host.to_owned()),
                ..mirror_batch(&urls, Vec::new(), Vec::new())
            })
            .await
            .expect("batch");
        batches.push((batch, packages[0].id));
    }
    // A link that is on its way to the queue is still open and still in both reads.
    let (_, claimed) = batches[0];
    database
        .claim_package_for_enqueue(claimed, None)
        .await
        .expect("claim");

    let listed = database.list_collector_batches().await.expect("batches");
    let links = database.list_candidates().await.expect("links");
    assert!(
        links
            .iter()
            .any(|link| link.state == LinkCandidateState::Resolving)
    );
    for (batch, _) in &batches {
        let read = database
            .collector_batch(batch.id)
            .await
            .expect("read")
            .expect("the batch");
        let whole = listed
            .iter()
            .find(|listed| listed.id == batch.id)
            .expect("listed");
        assert_eq!(
            (read.source, &read.source_label, read.created_at),
            (whole.source, &whole.source_label, whole.created_at)
        );
        let expected: Vec<_> = links
            .iter()
            .filter(|link| link.batch_id == batch.id)
            .map(|link| (link.id, link.package_id))
            .collect();
        assert_eq!(expected.len(), 3);
        let read: Vec<_> = database
            .batch_candidates(batch.id)
            .await
            .expect("links")
            .iter()
            .map(|link| (link.id, link.package_id))
            .collect();
        assert_eq!(read, expected);
    }
    let gone = database.collector_batch(BatchId::new()).await;
    assert!(gone.expect("read").is_none());
}

#[tokio::test]
async fn the_packages_with_a_finished_file_among_the_named_ones() {
    let directory = tempfile::tempdir().expect("tempdir");
    let database = temp_database(directory.path()).await;
    let mut packages = Vec::new();
    for (name, finished) in [("half", 1), ("open", 0), ("whole", 2), ("not asked", 2)] {
        let (id, rows) = package(
            &database,
            directory.path(),
            name,
            DownloadPriority::Normal,
            2,
        )
        .await;
        for row in &rows[..finished] {
            for state in [
                DownloadState::Resolving,
                DownloadState::Downloading,
                DownloadState::Verifying,
                DownloadState::Completed,
            ] {
                database
                    .transition_download(*row, state)
                    .await
                    .expect("transition");
            }
        }
        packages.push(id);
    }

    let asked = [packages[0], packages[1], packages[2], PackageId::new()];
    assert_eq!(
        database
            .packages_with_completed(&asked)
            .await
            .expect("packages"),
        HashSet::from([packages[0], packages[2]])
    );
    assert!(
        database
            .packages_with_completed(&[])
            .await
            .expect("packages")
            .is_empty()
    );
}
