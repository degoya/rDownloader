//! RD-1670-03 — two files of one package share the staging folder, and the one that ends removes it
//! when it is empty. The other may be between creating the folder and opening its part file.

use std::ops::ControlFlow;

use rd_core::{ChunkId, DownloadState};

use super::phases::prepare_destination;
use crate::{
    finish::clear_staging,
    part_progress::note_plan,
    pattern_server::{file_spec, package_of},
};

#[tokio::test]
async fn a_file_begins_although_another_one_just_removed_the_staging_folder() {
    let directory = tempfile::tempdir().expect("temp");
    let database = rd_db::Database::open(directory.path().join("staging.sqlite3"))
        .await
        .expect("database");
    // Admits nothing: the test takes the worker's steps itself.
    let scheduler = crate::common::start(directory.path(), &database, 0).await;
    scheduler.storage_recovery_finished().await;
    let specs = ["one.bin", "two.bin"]
        .map(|name| {
            let link = format!("https://example.invalid/{name}");
            file_spec(name, &link.parse().expect("url"))
        })
        .to_vec();
    let (files, _folder) = package_of(&scheduler, directory.path(), specs).await;
    let (ending, beginning) = (&files[0], &files[1]);

    let ControlFlow::Continue(place) = prepare_destination(&scheduler, beginning, Some(4))
        .await
        .expect("destination")
    else {
        panic!("the attempt ended before it began");
    };
    database
        .prepare_transfer(
            beginning.id,
            Some(4),
            None,
            None,
            vec![rd_db::PersistedChunk {
                id: ChunkId::new(),
                start: 0,
                end: Some(4),
                committed: 0,
            }],
        )
        .await
        .expect("plan");
    // What the other file does once it lies in its final place.
    clear_staging(&place.staging.join(format!("{}.part", ending.id))).await;
    assert!(!place.staging.exists(), "the folder was not empty");

    note_plan(&scheduler, beginning, &place.part_path)
        .await
        .expect("the note");
    let part = rd_files::PartFile::open(place.part_path.clone(), Some(4))
        .await
        .expect("the part file");
    part.write_at(0, b"1234".to_vec()).await.expect("write");
    let part_path = part.close().await.expect("close");
    super::finish_download(
        &scheduler,
        beginning,
        &place.root,
        &place.staging,
        &part_path,
        place.final_path.clone(),
    )
    .await
    .expect("finish");
    let row = crate::common::row(&database, beginning.id).await;
    assert_eq!(row.state, DownloadState::Completed, "{:?}", row.last_error);
    assert!(!place.staging.exists());
}
