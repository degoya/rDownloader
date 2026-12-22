//! Finished files that go into one folder at the same moment, and a question a stop settled
//! (RD-1620-24).

use std::path::{Path, PathBuf};

use rd_core::{CollisionDecision, CollisionPhase, DownloadFile, DownloadKind, DownloadState};
use rd_files::StorageRoot;

use crate::{
    PackageSpec, SchedulerHandle,
    common::{ftp_file, row, start},
};

async fn open(directory: &Path) -> rd_db::Database {
    rd_db::Database::open(directory.join("places.sqlite3"))
        .await
        .expect("database")
}

/// One package of `count` files that are all named `twin.bin`, and its folder.
async fn twins(
    scheduler: &SchedulerHandle,
    database: &rd_db::Database,
    directory: &Path,
    count: usize,
) -> (Vec<DownloadFile>, PathBuf) {
    let spec = PackageSpec {
        name: "release".to_owned(),
        destination: directory.join("storage"),
        category_id: None,
        priority: Some(rd_core::DownloadPriority::default()),
        password: None,
        start_paused: false,
        postprocess_level: None,
        script: None,
        enrichment: Vec::new(),
    };
    let files = (0..count)
        .map(|index| ftp_file(&format!("{index}.bin"), DownloadKind::Http))
        .collect();
    let (package, files) = scheduler
        .enqueue_package(spec, files)
        .await
        .expect("enqueue");
    let mut twins = Vec::new();
    for file in files {
        database
            .set_download_file_name(file.id, "twin.bin".to_owned())
            .await
            .expect("name");
        twins.push(row(database, file.id).await);
    }
    tokio::fs::create_dir_all(&package.destination)
        .await
        .expect("folder");
    (twins, PathBuf::from(package.destination))
}

/// Each finds the name free when it asks and takes it a moment later. Without a turn at the
/// folder two of them ask in between, and the second rename replaces the first one's file.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn files_of_one_name_that_finish_together_all_stay() {
    const COUNT: usize = 12;
    let temporary = tempfile::tempdir().expect("tempdir");
    let database = open(temporary.path()).await;
    // Admits nothing: the test runs the rows itself.
    let scheduler = start(temporary.path(), &database, 0).await;
    let (files, folder) = twins(&scheduler, &database, temporary.path(), COUNT).await;
    let mut finishing = tokio::task::JoinSet::new();
    let begin = std::sync::Arc::new(tokio::sync::Barrier::new(COUNT));
    for (index, file) in files.iter().enumerate() {
        for state in [DownloadState::Resolving, DownloadState::Downloading] {
            database
                .transition_download(file.id, state)
                .await
                .expect("transition");
        }
        let root = StorageRoot::download_destination(&folder)
            .await
            .expect("root");
        let part = rd_files::part_path(&root, file.id).await.expect("part");
        tokio::fs::write(&part, format!("content {index}"))
            .await
            .expect("part file");
        let (scheduler, file, begin) = (scheduler.clone(), file.clone(), begin.clone());
        finishing.spawn(async move {
            let staging = root.path().join(".rdownloader");
            let target = root.path().join(&file.file_name);
            begin.wait().await;
            crate::worker::finish_download(&scheduler, &file, &root, &staging, &part, target).await
        });
    }
    while let Some(finished) = finishing.join_next().await {
        finished.expect("task").expect("finish");
    }
    let mut names = std::collections::HashSet::new();
    for (index, file) in files.iter().enumerate() {
        let row = row(&database, file.id).await;
        assert_eq!(row.state, DownloadState::Completed);
        let written = tokio::fs::read_to_string(folder.join(&row.file_name)).await;
        assert_eq!(written.expect("file"), format!("content {index}"));
        assert!(names.insert(row.file_name), "two rows name one file");
    }
}

/// Stopped right behind an answered `overwrite`: the next attempt adopts the file, and the
/// question goes with it instead of staying in the list of open ones.
#[tokio::test]
async fn adopting_the_finished_file_settles_its_question() {
    let temporary = tempfile::tempdir().expect("tempdir");
    let database = open(temporary.path()).await;
    let scheduler = start(temporary.path(), &database, 0).await;
    let (files, folder) = twins(&scheduler, &database, temporary.path(), 1).await;
    let id = files[0].id;
    database
        .open_collision_prompt(rd_db::NewCollisionPrompt {
            download_id: id,
            target_name: "twin.bin".to_owned(),
            phase: CollisionPhase::AfterTransfer,
            existing_bytes: Some(1),
        })
        .await
        .expect("prompt");
    database
        .decide_collision_prompt(id, CollisionDecision::Overwrite)
        .await
        .expect("answer");
    tokio::fs::write(folder.join("twin.bin"), b"finished")
        .await
        .expect("file");
    database
        .set_download_progress(id, 8, Some(8))
        .await
        .expect("progress");
    database
        .transition_download(id, DownloadState::Resolving)
        .await
        .expect("transition");
    let place = scheduler
        .choose_place(&row(&database, id).await, &folder.to_string_lossy())
        .await
        .expect("place");
    assert!(place.is_break(), "the file is there");
    assert_eq!(row(&database, id).await.state, DownloadState::Completed);
    let prompt = database.collision_prompt(id).await.expect("read");
    assert!(prompt.is_none(), "the question is settled");
}
