//! RD-1620-08 — the move of a package and the download of its files, on the same file at once.
//!
//! After a restart both begin by themselves: the start carries on the recorded move while the
//! queue starts the file, whose row already names the new folder.

use std::{path::Path, path::PathBuf, sync::atomic::Ordering, time::Duration};

use rd_core::{DownloadFile, DownloadState};

use crate::{
    SchedulerHandle,
    common::row,
    pattern_server::{
        HALF, PatternServer, SIZE, assert_intact, half_loaded, package, scheduler, until,
    },
};

struct Fixture {
    scheduler: SchedulerHandle,
    database: rd_db::Database,
    server: PatternServer,
    file: DownloadFile,
    old: PathBuf,
    new: PathBuf,
}

/// A paused file, half loaded in `old`, whose package was pointed at `new`: the move is on
/// record and nothing of it has happened, which is what a restart finds.
async fn half_loaded_and_moving(directory: &Path) -> Fixture {
    let (scheduler, database) = scheduler(directory).await;
    let server = PatternServer::start().await;
    let (files, old) = package(&scheduler, directory, &[server.link("release.bin")]).await;
    let file = files.into_iter().next().expect("one file");
    half_loaded(&database, &file, &old, &server.payload).await;
    let new = directory.join("films").join("release");
    database
        .update_packages(
            vec![file.package_id],
            rd_db::PackageChange {
                category: Some(rd_db::CategoryAssignment {
                    category_id: None,
                    destinations: std::collections::HashMap::from([(
                        file.package_id,
                        new.to_string_lossy().into_owned(),
                    )]),
                }),
                ..Default::default()
            },
        )
        .await
        .expect("category change");
    Fixture {
        scheduler,
        database,
        server,
        file,
        old,
        new,
    }
}

fn part_in(folder: &Path, file: &DownloadFile) -> PathBuf {
    folder
        .join(".rdownloader")
        .join(format!("{}.part", file.id))
}

/// Polls `condition` until it holds.
async fn eventually(what: &str, mut condition: impl AsyncFnMut() -> bool) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    while !condition().await {
        assert!(tokio::time::Instant::now() < deadline, "never: {what}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// The move has chosen the file and not touched it yet; the queue looks for work.
#[tokio::test]
async fn a_file_a_move_has_chosen_is_not_started_before_it_arrived() {
    let directory = tempfile::tempdir().expect("temp");
    let Fixture {
        scheduler,
        database,
        server,
        file,
        new,
        ..
    } = half_loaded_and_moving(directory.path()).await;
    // A transfer that did start stands still with its partial file open.
    server.stall_at.store(HALF, Ordering::SeqCst);
    let gate = scheduler.move_gate.arm(file.id);
    let moving = tokio::spawn({
        let (scheduler, package) = (scheduler.clone(), file.package_id);
        async move { scheduler.relocate_package(package).await }
    });
    gate.reached().await;

    scheduler.resume(file.id).await.expect("resume");
    scheduler.schedule_runnable().await.expect("dispatch");
    let started = scheduler.active.lock().await.tokens.contains_key(&file.id);
    if started {
        let part = part_in(&new, &file);
        eventually("the partial file is opened", async || part.exists()).await;
    }
    gate.open();
    moving.await.expect("joined").expect("the move");
    server.stall_at.store(u64::MAX, Ordering::SeqCst);

    until(&database, file.id, DownloadState::Completed).await;
    assert_intact(&server, &new.join("release.bin")).await;
    assert_eq!(server.starts(), [HALF], "the progress was not kept");
}

/// The other order: the queue starts the file before the move comes to it, and it is stopped
/// again further on than it was. The move that follows must not bring the older state back.
#[tokio::test]
async fn a_move_that_follows_a_start_does_not_bring_the_older_part_file_back() {
    let directory = tempfile::tempdir().expect("temp");
    let Fixture {
        scheduler,
        database,
        server,
        file,
        old,
        new,
    } = half_loaded_and_moving(directory.path()).await;
    let further = SIZE / 4 * 3;
    server.stall_at.store(further as u64, Ordering::SeqCst);

    scheduler.resume(file.id).await.expect("resume");
    let part = part_in(&new, &file);
    eventually("three quarters are written", async || {
        tokio::fs::read(&part)
            .await
            .is_ok_and(|bytes| bytes.get(further - 1).is_some_and(|byte| *byte != 0))
    })
    .await;
    scheduler.pause(file.id).await.expect("pause");
    until(&database, file.id, DownloadState::Paused).await;
    // The end of the attempt asks for the move.
    eventually("the move is done", async || {
        database
            .package_previous_destination(file.package_id)
            .await
            .expect("previous destination")
            .is_none()
    })
    .await;
    assert!(!old.exists(), "the old folder stayed behind");
    assert_eq!(
        row(&database, file.id).await.committed_bytes.get(),
        further as u64
    );

    server.stall_at.store(u64::MAX, Ordering::SeqCst);
    scheduler.resume(file.id).await.expect("resume");
    until(&database, file.id, DownloadState::Completed).await;
    assert_intact(&server, &new.join("release.bin")).await;
    assert_eq!(
        server.starts(),
        [HALF, further as u64],
        "the progress was not kept"
    );
}

/// A real restart, where the start's own move and the queue begin side by side: whichever comes
/// to the file first, it is whole and nothing of it was fetched twice.
#[tokio::test]
async fn a_restart_with_a_move_on_record_continues_the_file_whoever_comes_first() {
    let directory = tempfile::tempdir().expect("temp");
    let Fixture {
        scheduler,
        database,
        server,
        file,
        old,
        new,
    } = half_loaded_and_moving(directory.path()).await;
    scheduler.shutdown().await.expect("shutdown");
    drop(scheduler);
    database
        .transition_download(file.id, DownloadState::Queued)
        .await
        .expect("queued");

    let _restarted = crate::common::start(directory.path(), &database, 3).await;

    until(&database, file.id, DownloadState::Completed).await;
    assert_intact(&server, &new.join("release.bin")).await;
    assert_eq!(server.starts(), [HALF], "the progress was not kept");
    assert!(!part_in(&old, &file).exists(), "the original stayed behind");
}

/// Pause, resume and cancel answer while the move has the file, and a reset waits for it: then
/// it finds the data where the move put it.
#[tokio::test]
async fn the_controls_of_a_file_that_is_being_moved_do_not_lock_up() {
    let directory = tempfile::tempdir().expect("temp");
    let Fixture {
        scheduler,
        database,
        file,
        new,
        ..
    } = half_loaded_and_moving(directory.path()).await;
    let gate = scheduler.move_gate.arm(file.id);
    let moving = tokio::spawn({
        let (scheduler, package) = (scheduler.clone(), file.package_id);
        async move { scheduler.relocate_package(package).await }
    });
    gate.reached().await;

    let removal = tokio::time::timeout(Duration::from_secs(20), async {
        scheduler.resume(file.id).await.expect("resume");
        scheduler.pause(file.id).await.expect("pause");
        scheduler.resume(file.id).await.expect("resume");
        scheduler.cancel(file.id).await.expect("cancel");
        assert!(
            scheduler.active.lock().await.moving.contains(&file.id),
            "one of them ended the move's hold"
        );
        let mut removal = std::pin::pin!(scheduler.remove(file.id));
        tokio::select! {
            biased;
            ended = &mut removal => panic!("the removal did not wait: {ended:?}"),
            () = tokio::time::sleep(Duration::from_millis(200)) => {}
        }
        gate.open();
        removal.await
    })
    .await
    .expect("nothing waits for good");
    removal.expect("removed");
    moving.await.expect("joined").expect("the move");

    assert!(
        database
            .get_download(file.id)
            .await
            .expect("read")
            .is_none()
    );
    assert!(!part_in(&new, &file).exists(), "data no row knows");
    assert!(!scheduler.active.lock().await.moving.contains(&file.id));
}

/// The other way round: a reset or removal has the file, and the move waits for its end.
#[tokio::test]
async fn a_move_waits_for_a_file_somebody_else_holds() {
    let directory = tempfile::tempdir().expect("temp");
    let Fixture {
        scheduler,
        file,
        old,
        new,
        ..
    } = half_loaded_and_moving(directory.path()).await;
    scheduler.hold(file.id, "refused").await.expect("held");
    let mut moving = std::pin::pin!(scheduler.relocate_package(file.package_id));
    tokio::select! {
        biased;
        ended = &mut moving => panic!("the move did not wait: {ended:?}"),
        () = tokio::time::sleep(Duration::from_millis(200)) => {}
    }
    assert!(part_in(&old, &file).exists(), "moved under the holder");
    scheduler.let_go(file.id).await;
    tokio::time::timeout(Duration::from_secs(20), moving)
        .await
        .expect("the move went on")
        .expect("the move");
    assert!(part_in(&new, &file).exists());
}

/// A caller that goes away does not end the move, nor the hold before the move is through.
#[tokio::test]
async fn a_move_whose_caller_went_away_keeps_its_hold_and_ends() {
    let directory = tempfile::tempdir().expect("temp");
    let Fixture {
        scheduler,
        file,
        new,
        ..
    } = half_loaded_and_moving(directory.path()).await;
    let gate = scheduler.move_gate.arm(file.id);
    let caller = tokio::spawn({
        let (scheduler, package) = (scheduler.clone(), file.package_id);
        async move { scheduler.relocate_package(package).await }
    });
    gate.reached().await;
    caller.abort();
    assert!(caller.await.expect_err("aborted").is_cancelled());
    assert!(scheduler.active.lock().await.untouchable(&file.id));

    gate.open();
    eventually("the hold ended", async || {
        !scheduler.active.lock().await.untouchable(&file.id)
    })
    .await;
    assert!(part_in(&new, &file).exists(), "the move did not end");
}

/// A move that cannot work lets go of the file: it loads, from zero, in the new folder.
#[tokio::test]
async fn a_move_that_fails_does_not_keep_the_file_from_loading() {
    let directory = tempfile::tempdir().expect("temp");
    let Fixture {
        scheduler,
        database,
        server,
        file,
        old,
        new,
    } = half_loaded_and_moving(directory.path()).await;
    // A folder under the old partial file's name, and something in its place in the new folder:
    // the move has to delete the old one and cannot, on every system.
    let part = part_in(&old, &file);
    tokio::fs::remove_file(&part).await.expect("remove");
    tokio::fs::create_dir_all(part.join("kept"))
        .await
        .expect("folder");
    tokio::fs::create_dir_all(part_in(&new, &file).parent().expect("staging"))
        .await
        .expect("staging");
    tokio::fs::write(part_in(&new, &file), b"in the way")
        .await
        .expect("target");
    scheduler
        .relocate_package(file.package_id)
        .await
        .expect("the pass itself");
    assert!(part.exists(), "the move was meant to fail");
    // It is tried again now and then, and lets go each time (RD-1640-06).
    eventually("the move lets go of the file", async || {
        !scheduler.active.lock().await.untouchable(&file.id)
    })
    .await;

    scheduler.resume(file.id).await.expect("resume");
    until(&database, file.id, DownloadState::Completed).await;
    assert_intact(&server, &new.join("release.bin")).await;
}
