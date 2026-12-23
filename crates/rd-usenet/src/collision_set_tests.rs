//! A set of which one name is taken in the package folder (RD-1630-04).

use rd_core::{CollisionPolicy, DownloadState};

use super::{EXISTING, Queue, content, names, put_existing};
use crate::test_support::payload;

/// One volume whose name is taken by somebody else's file: numbered alone, it would no longer
/// belong to its archive or its PAR2 set (RD-1630-04). Every value of the rule that files it
/// beside the other one takes the set as a whole.
#[tokio::test]
async fn a_set_keeps_its_names_when_one_of_them_is_taken() {
    let mut queue = Queue::start().await;
    let mut packages = Vec::new();
    for policy in [
        CollisionPolicy::Rename,
        CollisionPolicy::Compare,
        CollisionPolicy::Skip,
    ] {
        let word = policy.as_str();
        let volumes: Vec<(String, Vec<u8>)> = (1..=4)
            .map(|part| (format!("{word}.part{part}.rar"), payload(3000, part * 7)))
            .collect();
        let files = volumes
            .iter()
            .map(|(name, body)| queue.article(name, name, body))
            .collect();
        let package = queue.package(word, Some(policy), files).await;
        put_existing(&package, &volumes[1].0, EXISTING).await;
        put_existing(&package, "notes.txt", EXISTING).await;
        packages.push((policy, package, volumes));
    }
    let (scheduler, _log) = queue.run().await;
    for (policy, before, volumes) in packages {
        for row in queue.ended(&before).await {
            assert_eq!(row.state, DownloadState::Completed, "{policy:?}");
            assert!(
                volumes.iter().any(|(name, _)| *name == row.file_name),
                "{policy:?}: {} is no volume of the set",
                row.file_name
            );
        }
        let now = queue.database.get_package(before.id).await;
        let now = now.expect("read").expect("package");
        for (name, body) in &volumes {
            assert_eq!(content(&now, name).await, *body, "{policy:?}: {name}");
        }
        assert_eq!(names(&now).len(), volumes.len(), "{policy:?}");
        assert_eq!(content(&before, &volumes[1].0).await, EXISTING);
        assert_eq!(names(&before).len(), 2, "{policy:?}: only what was there");
    }
    scheduler.shutdown().await.expect("scheduler shutdown");
}
