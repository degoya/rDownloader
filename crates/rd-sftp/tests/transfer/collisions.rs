//! A name that is already taken in the package folder, through the queue (RD-1620-24).

use std::{sync::Arc, time::Duration};

use rd_core::{CollisionDecision, CollisionPolicy, DownloadFile, DownloadState};
use rd_scheduler::{RunOutcome, SchedulerConfig, SchedulerHandle};

use crate::{
    fixture_server::{Behaviour, RemoteFile},
    support::{Harness, payload},
};

/// What the person already has under the name.
const EXISTING: &[u8] = b"the file that was there before";

async fn start_queue(harness: &Harness) -> SchedulerHandle {
    let directory = harness.destination.parent().expect("scratch directory");
    let secrets = rd_secrets::SecretStore::open(directory.join("queue-secrets"))
        .await
        .expect("secrets");
    SchedulerHandle::start(
        harness.database.clone(),
        SchedulerConfig::for_directory(directory.join("fallback")),
        secrets,
        None,
        vec![Arc::new(harness.runner())],
    )
    .await
    .expect("queue")
}

/// The row once its attempt has ended: completed, failed or waiting for an answer.
async fn ended(harness: &Harness, file: &DownloadFile) -> DownloadFile {
    tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            let row = row(harness, file).await;
            if matches!(
                row.state,
                DownloadState::Completed | DownloadState::Failed | DownloadState::Blocked
            ) {
                return row;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the attempt ended")
}

/// Returns once the answered question is gone: the queue drops it right after the row says
/// completed, in a write of its own.
async fn settled(harness: &Harness, file: &DownloadFile) {
    tokio::time::timeout(Duration::from_secs(30), async {
        while harness
            .database
            .collision_prompt(file.id)
            .await
            .expect("prompt")
            .is_some()
        {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("answered and carried out");
}

async fn row(harness: &Harness, file: &DownloadFile) -> DownloadFile {
    harness
        .database
        .get_download(file.id)
        .await
        .expect("read")
        .expect("row")
}

/// Puts `body` on the server and queues it as `name` under `policy`.
async fn queue_file(
    harness: &Harness,
    name: &str,
    body: Vec<u8>,
    policy: CollisionPolicy,
) -> DownloadFile {
    let path = format!("/srv/{name}");
    harness.fixture.put(&path, RemoteFile::new(body));
    let file = harness.queue(&path, name).await;
    harness
        .database
        .set_package_collision_policy(file.package_id, Some(policy))
        .await
        .expect("policy");
    file
}

async fn put_existing(harness: &Harness, name: &str, content: &[u8]) {
    tokio::fs::create_dir_all(&harness.destination)
        .await
        .expect("folder");
    tokio::fs::write(harness.destination.join(name), content)
        .await
        .expect("existing file");
}

async fn content(harness: &Harness, name: &str) -> Vec<u8> {
    tokio::fs::read(harness.destination.join(name))
        .await
        .unwrap_or_else(|error| panic!("{name}: {error}"))
}

/// Every file of the folder, by name; the staging directory is left out.
fn names(harness: &Harness) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(&harness.destination)
        .expect("folder")
        .map(|entry| {
            entry
                .expect("entry")
                .file_name()
                .into_string()
                .expect("name")
        })
        .filter(|name| !name.starts_with('.'))
        .collect();
    names.sort();
    names
}

#[tokio::test(flavor = "multi_thread")]
async fn every_value_of_the_rule_does_what_it_names() {
    let harness = Harness::start().await;
    harness.allow_first_use_trust().await;
    let mut files = Vec::new();
    for policy in CollisionPolicy::ALL {
        let name = format!("{}.bin", policy.as_str());
        put_existing(&harness, &name, EXISTING).await;
        let file = queue_file(&harness, &name, payload(), policy).await;
        files.push((policy, file, name));
    }
    let queue = start_queue(&harness).await;
    for (policy, file, name) in files {
        let row = ended(&harness, &file).await;
        match policy {
            // The existing file differs, so `compare` files the new one beside it as well.
            CollisionPolicy::Rename | CollisionPolicy::Compare => {
                assert_eq!(row.state, DownloadState::Completed, "{policy:?}");
                assert_eq!(row.file_name, format!("{} (1).bin", policy.as_str()));
                assert_eq!(content(&harness, &row.file_name).await, payload());
                assert_eq!(content(&harness, &name).await, EXISTING, "{policy:?}");
            }
            CollisionPolicy::Skip => {
                assert_eq!(row.state, DownloadState::Failed);
                let code = row.last_error.and_then(|failure| failure.code);
                assert_eq!(code.as_deref(), Some(rd_core::CODE_COLLISION_SKIPPED));
                assert_eq!(content(&harness, &name).await, EXISTING);
            }
            CollisionPolicy::Overwrite => {
                assert_eq!(row.state, DownloadState::Completed);
                assert_eq!(row.file_name, name);
                assert_eq!(content(&harness, &name).await, payload());
                let audited = harness.database.count_audit_records().await;
                assert_eq!(
                    audited.expect("audit"),
                    1,
                    "no overwrite without its record"
                );
            }
            CollisionPolicy::Ask => {
                assert_eq!(row.state, DownloadState::Blocked);
                assert_eq!(row.committed_bytes.get(), 0, "asked before the first byte");
                assert_eq!(content(&harness, &name).await, EXISTING);
                let decided = harness
                    .database
                    .decide_collision_prompt(file.id, CollisionDecision::Overwrite)
                    .await;
                assert!(decided.expect("decision"), "the question is a row");
                queue.resume(file.id).await.expect("resume");
                let row = ended(&harness, &file).await;
                assert_eq!(row.state, DownloadState::Completed);
                assert_eq!(content(&harness, &name).await, payload());
                settled(&harness, &file).await;
            }
        }
    }
    queue.shutdown().await.expect("shutdown");
}

#[tokio::test(flavor = "multi_thread")]
async fn compare_keeps_an_identical_file_and_no_second_copy() {
    let harness = Harness::start().await;
    harness.allow_first_use_trust().await;
    put_existing(&harness, "same.bin", &payload()).await;
    let file = queue_file(&harness, "same.bin", payload(), CollisionPolicy::Compare).await;
    let queue = start_queue(&harness).await;
    let row = ended(&harness, &file).await;
    queue.shutdown().await.expect("shutdown");
    assert_eq!(row.state, DownloadState::Completed);
    assert_eq!(row.file_name, "same.bin");
    assert_eq!(names(&harness), ["same.bin"]);
}

/// The name is chosen once: a later attempt continues under it instead of counting on.
#[tokio::test(flavor = "multi_thread")]
async fn a_continued_transfer_keeps_the_name_it_was_given() {
    let harness = Harness::start().await;
    harness.allow_first_use_trust().await;
    let file = queue_file(&harness, "long.bin", payload(), CollisionPolicy::Rename).await;
    harness.fixture.set_behaviour(Behaviour {
        truncate_after: Some(50_000),
        ..Behaviour::default()
    });
    let stopped = harness.run(&file).await;
    assert!(matches!(stopped, RunOutcome::Failed(_)), "{stopped:?}");
    harness.fixture.set_behaviour(Behaviour::default());
    put_existing(&harness, "long.bin", EXISTING).await;
    harness
        .database
        .set_download_file_name(file.id, "long (1).bin".to_owned())
        .await
        .expect("the name of the first attempt");
    let queue = start_queue(&harness).await;
    let row = ended(&harness, &file).await;
    queue.shutdown().await.expect("shutdown");
    assert_eq!(row.state, DownloadState::Completed);
    assert_eq!(names(&harness), ["long (1).bin", "long.bin"]);
    assert_eq!(content(&harness, "long (1).bin").await, payload());
    assert_eq!(content(&harness, "long.bin").await, EXISTING);
}

/// Stopped between the rename and its record: the file is this download's own, whatever the
/// rule says about a stranger's. The server no longer has it, so nothing is fetched again.
#[tokio::test(flavor = "multi_thread")]
async fn a_finished_file_left_without_its_record_is_adopted_under_every_rule() {
    let harness = Harness::start().await;
    harness.allow_first_use_trust().await;
    let mut files = Vec::new();
    for policy in CollisionPolicy::ALL {
        let name = format!("{}.bin", policy.as_str());
        put_existing(&harness, &name, &payload()).await;
        let file = harness.queue("/srv/gone.bin", &name).await;
        let database = &harness.database;
        database
            .set_package_collision_policy(file.package_id, Some(policy))
            .await
            .expect("policy");
        let size = payload().len() as u64;
        database
            .prepare_transfer(file.id, Some(size), None, None, Vec::new())
            .await
            .expect("validators");
        database
            .set_download_progress(file.id, size, Some(size))
            .await
            .expect("progress");
        files.push((policy, file, name));
    }
    let queue = start_queue(&harness).await;
    for (policy, file, name) in files {
        let row = ended(&harness, &file).await;
        assert_eq!(row.state, DownloadState::Completed, "{policy:?}");
        assert_eq!(row.file_name, name, "{policy:?}");
    }
    queue.shutdown().await.expect("shutdown");
    assert_eq!(names(&harness).len(), CollisionPolicy::ALL.len());
}

/// Both run at once and neither finds the name taken at its start.
#[tokio::test(flavor = "multi_thread")]
async fn two_downloads_of_one_name_do_not_replace_each_other() {
    let harness = Harness::start().await;
    harness.allow_first_use_trust().await;
    let mut other = payload();
    other.reverse();
    let first = queue_file(&harness, "twin.bin", payload(), CollisionPolicy::Rename).await;
    let second = {
        let file = queue_file(
            &harness,
            "other.bin",
            other.clone(),
            CollisionPolicy::Rename,
        )
        .await;
        harness
            .database
            .set_download_file_name(file.id, "twin.bin".to_owned())
            .await
            .expect("name");
        file
    };
    let queue = start_queue(&harness).await;
    let (first, second) = (
        ended(&harness, &first).await,
        ended(&harness, &second).await,
    );
    queue.shutdown().await.expect("shutdown");
    assert_eq!(names(&harness), ["twin (1).bin", "twin.bin"]);
    assert_eq!(content(&harness, &first.file_name).await, payload());
    assert_eq!(content(&harness, &second.file_name).await, other);
}
