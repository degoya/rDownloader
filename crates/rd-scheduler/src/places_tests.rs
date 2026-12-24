//! Finished files that go into one folder at the same moment, and a question a stop settled
//! (RD-1620-24).

use std::path::{Path, PathBuf};

use rd_core::{
    CollisionDecision, CollisionPhase, DownloadFile, DownloadId, DownloadKind, DownloadState,
};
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

/// Takes a row to `Downloading` and puts its complete `.part` into staging.
async fn fetched(
    database: &rd_db::Database,
    file: &DownloadFile,
    folder: &Path,
    content: &str,
) -> (StorageRoot, PathBuf) {
    for state in [DownloadState::Resolving, DownloadState::Downloading] {
        database
            .transition_download(file.id, state)
            .await
            .expect("transition");
    }
    let root = StorageRoot::download_destination(folder)
        .await
        .expect("root");
    let part = rd_files::part_path(&root, file.id).await.expect("part");
    tokio::fs::write(&part, content).await.expect("part file");
    (root, part)
}

/// Whoever hears that a file is finished may move the package or remove its folder at once: the
/// staging folder is gone by then, not a moment later (RD-1660-08).
#[tokio::test]
async fn a_promoted_file_is_finished_only_once_its_staging_folder_is_gone() {
    let temporary = tempfile::tempdir().expect("tempdir");
    let database = open(temporary.path()).await;
    let scheduler = start(temporary.path(), &database, 0).await;
    let (files, folder) = twins(&scheduler, &database, temporary.path(), 1).await;
    let (_, part) = fetched(&database, &files[0], &folder, "the download").await;
    database
        .transition_download(files[0].id, DownloadState::Verifying)
        .await
        .expect("transition");
    // The step alone, without what its caller does after it.
    crate::finish::promote(&scheduler, &files[0], &part, &folder.join("twin.bin"), None)
        .await
        .expect("promote");
    let row = row(&database, files[0].id).await;
    assert_eq!(row.state, DownloadState::Completed);
    let staging = part.parent().expect("staging");
    assert!(!staging.exists(), "finished, and its staging folder stands");
}

/// The same for a file that was there already and is taken instead of being fetched.
#[tokio::test]
async fn an_adopted_file_leaves_no_staging_folder() {
    let temporary = tempfile::tempdir().expect("tempdir");
    let database = open(temporary.path()).await;
    let scheduler = start(temporary.path(), &database, 0).await;
    let (files, folder) = twins(&scheduler, &database, temporary.path(), 1).await;
    database
        .set_package_collision_policy(files[0].package_id, Some(rd_core::CollisionPolicy::Compare))
        .await
        .expect("policy");
    let there = folder.join("twin.bin");
    tokio::fs::write(&there, b"finished").await.expect("file");
    let digest = rd_files::compute_checksum(&there, rd_core::ChecksumAlgorithm::Sha256)
        .await
        .expect("digest");
    let root = StorageRoot::download_destination(&folder)
        .await
        .expect("root");
    let part = rd_files::part_path(&root, files[0].id).await.expect("part");
    database
        .transition_download(files[0].id, DownloadState::Resolving)
        .await
        .expect("transition");
    let mut file = row(&database, files[0].id).await;
    file.expected_checksum = Some(rd_core::ExpectedChecksum {
        algorithm: digest.algorithm,
        value: digest.value,
    });
    let place = crate::collision::before_transfer(&scheduler, &file, &folder, &part, None)
        .await
        .expect("decision");
    assert!(place.is_break(), "the file is there");
    assert_eq!(
        row(&database, file.id).await.state,
        DownloadState::Completed
    );
    let staging = part.parent().expect("staging");
    assert!(!staging.exists(), "finished, and its staging folder stands");
}

/// A video of the same package that yt-dlp is writing to `output`, without its extension.
async fn video(database: &rd_db::Database, file: &DownloadFile, output: &str) -> DownloadId {
    let page: url::Url = "https://video.example/watch".parse().expect("url");
    let id = database
        .create_download(rd_db::NewDownload {
            id: DownloadId::new(),
            package_id: file.package_id,
            source: page.clone(),
            file_name: format!("{output}.mp4"),
            total_bytes: None,
            expected_checksum: None,
            account_id: None,
            proxy_profile_id: None,
            auth_profile: rd_core::AuthProfileSelection::Auto,
            initial_state: DownloadState::Paused,
            kind: DownloadKind::Media,
            media: Some(rd_core::MediaSelection {
                page_url: page,
                variant_id: "best".to_owned(),
                format: "b".to_owned(),
                kind: rd_core::MediaKind::Video,
                ext: "mp4".to_owned(),
                title: output.to_owned(),
                contract_version: rd_core::MEDIA_CONTRACT_VERSION,
                criteria: None,
                resolved: None,
            }),
            replay: None,
            remote_credential_id: None,
            mirror_group: None,
            enrichment: Vec::new(),
            secret_fragment: None,
        })
        .await
        .expect("video")
        .id;
    let claimed = database
        .claim_media_output(id, output.to_owned(), format!("{output}.mp4"))
        .await;
    assert!(claimed.expect("claim"), "the name is free");
    id
}

/// yt-dlp puts its file under the name it took at its start, over whatever is there by then
/// (RD-1630-04): a download that finishes in between goes beside it.
#[tokio::test]
async fn a_name_yt_dlp_is_writing_to_is_taken() {
    let temporary = tempfile::tempdir().expect("tempdir");
    let database = open(temporary.path()).await;
    let scheduler = start(temporary.path(), &database, 0).await;
    let (files, folder) = twins(&scheduler, &database, temporary.path(), 1).await;
    video(&database, &files[0], "Twin").await;
    let (root, part) = fetched(&database, &files[0], &folder, "the download").await;
    let staging = root.path().join(".rdownloader");
    let target = root.path().join("twin.bin");
    crate::worker::finish_download(&scheduler, &files[0], &root, &staging, &part, target)
        .await
        .expect("finish");
    // What yt-dlp does at its end; the container is its own choice.
    tokio::fs::write(folder.join("video.part"), "the video")
        .await
        .expect("video");
    tokio::fs::rename(folder.join("video.part"), folder.join("twin.bin"))
        .await
        .expect("yt-dlp's rename");
    let row = row(&database, files[0].id).await;
    assert_eq!(row.state, DownloadState::Completed);
    let kept = tokio::fs::read_to_string(folder.join(&row.file_name)).await;
    assert_eq!(kept.expect("file"), "the download", "overwritten");
}

/// A package move asks whether a name is free and then takes it, like a file that finishes:
/// both wait for their turn at the folder (RD-1630-04).
#[tokio::test]
async fn a_package_move_waits_for_its_turn_at_the_folder() {
    let temporary = tempfile::tempdir().expect("tempdir");
    let database = open(temporary.path()).await;
    let scheduler = start(temporary.path(), &database, 0).await;
    let (files, folder) = twins(&scheduler, &database, temporary.path(), 1).await;
    let (_, part) = fetched(&database, &files[0], &folder, "the moved file").await;
    tokio::fs::rename(&part, folder.join("twin.bin"))
        .await
        .expect("finished");
    database
        .transition_download(files[0].id, DownloadState::Verifying)
        .await
        .expect("transition");
    database
        .complete_download(files[0].id, "twin.bin".to_owned(), None)
        .await
        .expect("complete");
    // Its post-processing is over; before that a move would wait for it.
    database
        .set_package_state(
            files[0].package_id,
            rd_core::PackageState::Completed,
            None,
            None,
            None,
        )
        .await
        .expect("package state");
    let to = temporary.path().join("films");
    tokio::fs::create_dir_all(&to).await.expect("folder");
    database
        .rename_package_directory(
            files[0].package_id,
            "release".to_owned(),
            to.to_string_lossy().into_owned(),
        )
        .await
        .expect("rename");

    // Another download is just putting its file there: it found the name free.
    let turn = scheduler.folder_turn(&to).await;
    let moving = tokio::spawn({
        let (scheduler, package) = (scheduler.clone(), files[0].package_id);
        async move { scheduler.relocate_package(package).await }
    });
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    tokio::fs::write(folder.join("other.part"), "the finished file")
        .await
        .expect("other");
    tokio::fs::rename(folder.join("other.part"), to.join("twin.bin"))
        .await
        .expect("its rename");
    drop(turn);
    moving.await.expect("task").expect("move");
    let row = row(&database, files[0].id).await;
    let kept = tokio::fs::read_to_string(to.join(&row.file_name)).await;
    assert_eq!(kept.expect("file"), "the moved file", "overwritten");
    let other = tokio::fs::read_to_string(to.join("twin.bin")).await;
    assert_eq!(other.expect("file"), "the finished file");
}

/// The same name rule for a file a package move brings.
#[tokio::test]
async fn a_package_move_leaves_the_name_yt_dlp_is_writing_to() {
    let temporary = tempfile::tempdir().expect("tempdir");
    let database = open(temporary.path()).await;
    let scheduler = start(temporary.path(), &database, 0).await;
    let (files, folder) = twins(&scheduler, &database, temporary.path(), 1).await;
    // Another package of the same name, which shares the folder.
    let (others, shared) = twins(&scheduler, &database, temporary.path(), 1).await;
    assert_eq!(shared, folder);
    video(&database, &others[0], "twin").await;
    let from = temporary.path().join("former");
    tokio::fs::create_dir_all(&from).await.expect("folder");
    // Neither a row's payload nor the video's: what an archive left, for one.
    tokio::fs::write(from.join("twin.mkv"), "the leftover")
        .await
        .expect("leftover");
    database
        .switch_package_destination(
            files[0].package_id,
            folder.to_string_lossy().into_owned(),
            from.to_string_lossy().into_owned(),
        )
        .await
        .expect("switch");
    database
        .rename_package_directory(
            files[0].package_id,
            "release".to_owned(),
            folder.to_string_lossy().into_owned(),
        )
        .await
        .expect("rename");
    scheduler
        .relocate_package(files[0].package_id)
        .await
        .expect("move");
    assert!(!folder.join("twin.mkv").exists(), "yt-dlp would replace it");
    let kept = tokio::fs::read_to_string(folder.join("twin (1).mkv")).await;
    assert_eq!(kept.expect("file"), "the leftover");
}
