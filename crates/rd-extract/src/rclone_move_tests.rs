//! RD-1650-05: the rules of `upload_shared_tests` for rclone, which deletes by itself.

use std::{os::unix::fs::PermissionsExt as _, path::Path, sync::Arc, time::Duration};

use crate::{
    ExtractionService,
    upload_shared_tests::{
        FAILURES, Failing, KEPT_STEP_FAILED, Moving, OWN, UNFINISHED, add_package, assert_kept_for,
        write,
    },
    upload_step_tests::config,
};

/// A stand-in for rclone that writes down its arguments and deletes for `move` as rclone does:
/// the files named on its standard input, or the whole folder when it is given no list.
const DELETES_LIKE_RCLONE: &str = r#"#!/bin/sh
here=$(dirname "$0")
[ "$1" = lsjson ] && { echo '[]'; exit 0; }
echo "$*" >> "$here/calls.txt"
verb=$1
listed=no
while [ "$1" != "--" ]; do
    [ "$1" = "--files-from-raw" ] && listed=yes
    shift
done
folder=${2:?}
if [ "$verb" = copy ] && [ -e "$here/hold" ]; then
    : > "$here/copying"
    while [ -e "$here/hold" ]; do sleep 0.05; done
fi
[ "$verb" = move ] || exit 0
if [ "$listed" = yes ]; then
    while IFS= read -r file; do
        echo "$file" >> "$here/moved.txt"
        rm "${folder:?}/${file:?}"
    done
else
    find "${folder:?}" -mindepth 1 -delete
fi
"#;

async fn moving_with_rclone() -> Moving {
    Moving::new(|temp| {
        let tool = temp.join("rclone");
        std::fs::write(&tool, DELETES_LIKE_RCLONE).expect("fake rclone");
        std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        serde_json::json!({
            "upload_enabled": true,
            "upload_remote": "nas:films",
            "upload_mode": "move",
            "rclone_executable": tool.to_string_lossy(),
        })
    })
    .await
}

fn service(moving: &Moving) -> ExtractionService {
    ExtractionService::start(moving.database.clone(), config(moving.temp.path()))
}

fn lines(file: &Path) -> Vec<String> {
    std::fs::read_to_string(file)
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect()
}

#[tokio::test]
async fn rclone_moves_the_files_of_the_package_and_nothing_unfinished() {
    let moving = moving_with_rclone().await;
    write(&moving.folder(), &UNFINISHED);
    std::fs::create_dir(moving.folder().join("Empty before")).expect("folder");
    let step = moving.run(service(&moving)).await;
    moving.assert_there(&UNFINISHED);
    moving.assert_own_gone();
    assert!(
        !moving.folder().join("Empty before").exists(),
        "empty folders go with the package"
    );
    assert_eq!(step.code, None);
    assert_eq!(lines(&moving.temp.path().join("moved.txt")), OWN);
    // The first call copies the folder and is told what to leave out.
    let calls = lines(&moving.temp.path().join("calls.txt"));
    assert_eq!(calls.len(), 2, "{calls:?}");
    assert!(calls[0].starts_with("copy "), "{calls:?}");
    assert!(
        calls[0].contains("--exclude *.[pP][aA][rR][tT] "),
        "{calls:?}"
    );
}

#[tokio::test]
async fn rclone_only_copies_from_a_folder_with_another_package() {
    let moving = moving_with_rclone().await;
    write(&moving.folder(), &UNFINISHED);
    write(&moving.folder(), &["other.mkv"]);
    add_package(&moving.database, "other", &moving.folder()).await;
    let step = moving.run(service(&moving)).await;
    moving.assert_there(&["other.mkv"]);
    moving.assert_there(&OWN);
    moving.assert_there(&UNFINISHED);
    assert_kept_for(&step, "other");
    let calls = lines(&moving.temp.path().join("calls.txt"));
    assert_eq!(calls.len(), 1, "{calls:?}");
    assert!(calls[0].starts_with("copy "), "{calls:?}");
}

#[tokio::test]
async fn rclone_deletes_nothing_when_a_package_comes_during_the_upload() {
    let moving = moving_with_rclone().await;
    let hold = moving.temp.path().join("hold");
    std::fs::write(&hold, b"").expect("hold");
    let arrival = async {
        let copying = moving.temp.path().join("copying");
        tokio::time::timeout(Duration::from_secs(8), async {
            while !copying.exists() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("rclone copies before it moves");
        add_package(&moving.database, "newcomer", &moving.folder()).await;
        write(&moving.folder(), &["new.mkv"]);
        std::fs::remove_file(&hold).expect("go on");
    };
    let (step, ()) = tokio::join!(moving.run(service(&moving)), arrival);
    moving.assert_there(&["new.mkv"]);
    moving.assert_there(&OWN);
    assert_kept_for(&step, "newcomer");
}

#[tokio::test]
async fn rclone_still_moves_a_package_alone_in_its_folder() {
    let moving = moving_with_rclone().await;
    moving.run(service(&moving)).await;
    let left = std::fs::read_dir(moving.folder()).expect("list").count();
    assert_eq!(left, 0, "the folder is empty and stays, as before");
}

#[tokio::test]
async fn rclone_only_copies_a_package_that_failed_a_check_or_its_unpack() {
    for (file, content, code) in FAILURES {
        let moving = moving_with_rclone().await;
        moving.add_file(file, content).await;
        let step = moving
            .run_to(service(&moving), rd_core::PackageState::Failed)
            .await;
        assert_eq!(step.code.as_deref(), Some(code), "{step:?}");
        moving.assert_there(&OWN);
        moving.assert_there(&[file]);
        assert!(!moving.temp.path().join("moved.txt").exists());
    }
}

#[tokio::test]
async fn rclone_only_copies_a_package_a_plugin_step_failed_for() {
    let moving = moving_with_rclone().await;
    moving.add_step().await;
    let service = ExtractionService::start_with_plugins(
        moving.database.clone(),
        config(moving.temp.path()),
        Some(Arc::new(Failing)),
        None,
        None,
    );
    let step = moving.run_to(service, rd_core::PackageState::Failed).await;
    assert_eq!(step.code.as_deref(), Some(KEPT_STEP_FAILED), "{step:?}");
    moving.assert_there(&OWN);
    let calls = lines(&moving.temp.path().join("calls.txt"));
    assert_eq!(calls.len(), 1, "{calls:?}");
    assert!(calls[0].starts_with("copy "), "{calls:?}");
}
