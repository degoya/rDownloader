//! A multipart upload the service no longer knows (RD-1620-17): the next run looks for the
//! finished object and otherwise sends the file anew, at once.

use object_store::{GetOptions, ObjectStore, path::Path};
use rd_core::{SignedDuration, Timestamp};
use rd_db::ObjectUpload as UploadRecord;
use rd_extract::UploadReport;

use super::{Harness, MIB, lock, package_file, payload, upload};

const KEY: &str = "Release_ One_/big.bin";
/// Three parts of 16 MiB.
const SIZE: usize = 40 * MIB;

fn files() -> Vec<String> {
    vec!["big.bin".to_owned()]
}

async fn stored(harness: &Harness) -> Vec<u8> {
    harness
        .memory
        .get_opts(&Path::from(KEY), GetOptions::default())
        .await
        .expect("object")
        .bytes()
        .await
        .expect("bytes")
        .to_vec()
}

/// Leaves the record of an upload the service has forgotten since: with some of its parts, or
/// with every one of them when `whole`.
async fn interrupted(harness: &Harness, directory: &std::path::Path, whole: bool) -> UploadRecord {
    *lock(&harness.parts.fail_part) = Some(if whole { 2 } else { 1 });
    let report = upload(harness, directory, &files()).await;
    assert!(matches!(report, UploadReport::Failed { .. }), "{report:?}");
    let mut record = records(harness).await.remove(0);
    if whole {
        let last = rd_db::ObjectUploadPart {
            part_number: 2,
            content_id: "\"etag-2\"".to_owned(),
            size: 8 * MIB as u64,
        };
        harness
            .database
            .record_object_upload_part(record.id.clone(), last.clone())
            .await
            .expect("part");
        record.parts.push(last);
    }
    // What a lifecycle rule does, and what a completion does.
    lock(&harness.parts.uploads).clear();
    lock(&harness.parts.sent).clear();
    record
}

async fn records(harness: &Harness) -> Vec<UploadRecord> {
    harness
        .database
        .object_uploads(None, None)
        .await
        .expect("records")
}

#[tokio::test]
async fn a_forgotten_upload_begins_again_in_the_same_run() {
    let harness = Harness::start().await;
    let directory = package_file(&harness, "big.bin", SIZE).await;
    interrupted(&harness, &directory, false).await;

    let harness = harness.restart().await;
    let report = upload(&harness, &directory, &files()).await;

    assert_eq!(report, UploadReport::Verified { files: files() });
    assert_eq!(*lock(&harness.parts.sent), vec![0, 1, 2]);
    assert!(stored(&harness).await == payload(SIZE));
    assert!(records(&harness).await.is_empty());
}

#[tokio::test]
async fn an_upload_completed_before_its_answer_arrived_is_not_sent_again() {
    let harness = Harness::start().await;
    let directory = package_file(&harness, "big.bin", SIZE).await;
    interrupted(&harness, &directory, true).await;
    harness.put(KEY, payload(SIZE)).await;

    let harness = harness.restart().await;
    let report = upload(&harness, &directory, &files()).await;

    assert_eq!(report, UploadReport::Verified { files: files() });
    assert!(lock(&harness.parts.sent).is_empty());
    assert!(records(&harness).await.is_empty());
}

#[tokio::test]
async fn an_object_of_another_size_is_replaced() {
    let harness = Harness::start().await;
    let directory = package_file(&harness, "big.bin", SIZE).await;
    interrupted(&harness, &directory, true).await;
    harness.put(KEY, payload(SIZE - 1)).await;

    let report = upload(&harness, &directory, &files()).await;

    assert_eq!(report, UploadReport::Verified { files: files() });
    assert_eq!(*lock(&harness.parts.sent), vec![0, 1, 2]);
    assert!(stored(&harness).await == payload(SIZE));
}

/// An object of the same length that was there before the upload began is not its result.
#[tokio::test]
async fn an_older_object_of_the_same_size_is_replaced() {
    let harness = Harness::start().await;
    let directory = package_file(&harness, "big.bin", SIZE).await;
    harness.put(KEY, vec![0; SIZE]).await;
    let mut record = interrupted(&harness, &directory, true).await;
    // The same record, begun an hour after the object was put there.
    harness
        .database
        .forget_object_uploads(Some(record.id.clone()), None)
        .await
        .expect("forget");
    record.created_at = Timestamp::now().saturating_add(SignedDuration::from_secs(3600));
    let parts = std::mem::take(&mut record.parts);
    let id = record.id.clone();
    harness
        .database
        .begin_object_upload(record)
        .await
        .expect("record");
    for part in parts {
        harness
            .database
            .record_object_upload_part(id.clone(), part)
            .await
            .expect("part");
    }

    let report = upload(&harness, &directory, &files()).await;

    assert_eq!(report, UploadReport::Verified { files: files() });
    assert_eq!(*lock(&harness.parts.sent), vec![0, 1, 2]);
    assert!(stored(&harness).await == payload(SIZE));
}
