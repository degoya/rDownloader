//! The user's own scripts and the archive password list through the REST surface (RD-1650-19): a
//! full backup takes them from where the settings say they are, the preview counts them, and a
//! restore puts them into the data directory, whatever folder the backup's machine used.

use std::path::Path;

use axum::http::StatusCode;
use rd_backup::restore::cutover::{self, Cutover, Layout};
use serde_json::{Value, json};

use crate::common;
use crate::full_restore::{PASSPHRASE, backed_up};

const LIST_CANARY: &str = "rd1650-19-password-list-canary";

fn contains(haystack: &[u8], needle: &str) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle.as_bytes())
}

fn write(path: &Path, content: &str) {
    std::fs::create_dir_all(path.parent().expect("parent")).expect("folder");
    std::fs::write(path, content).expect("file");
}

fn problem<'a>(report: &'a Value, code: &str) -> Option<&'a Value> {
    report["problems"]
        .as_array()
        .expect("problems")
        .iter()
        .find(|problem| problem["code"] == code)
}

#[tokio::test]
async fn scripts_and_the_password_list_come_back_on_another_machine() {
    let origin = tempfile::tempdir().expect("tempdir");
    let source = common::test_harness(origin.path()).await;
    // Neither lies at its default place.
    let scripts = origin.path().join("somewhere/scripts");
    let list = origin.path().join("somewhere/words.txt");
    write(&scripts.join("notify.sh"), "echo backed up");
    write(&scripts.join("lib/helper.py"), "print()");
    write(&list, LIST_CANARY);
    let (status, body) = common::patch_json(
        &source.router,
        "/api/v1/settings",
        // As the harness has it: a settings change applies the stored login switch.
        json!({
            "admin_login_disabled": true,
            "scripts_directory": scripts.display().to_string(),
            "passwords_file": list.display().to_string(),
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (_, archive, _) = backed_up(&source, origin.path()).await;
    let raw = std::fs::read(&archive).expect("archive");
    assert!(!contains(&raw, LIST_CANARY), "the list is readable");

    let elsewhere = tempfile::tempdir().expect("tempdir");
    let target = common::test_harness(elsewhere.path()).await;
    let layout = Layout::new(target.database.path());
    write(&layout.data().join("scripts/mine.sh"), "echo mine");
    let request = json!({
        "source": { "path": archive.display().to_string() },
        "passphrase": PASSPHRASE,
    });

    // The preview names them with their count, and not a word of what is in them.
    let (status, preview) = common::post_json(
        &target.router,
        "/api/v1/backups/restore/preview",
        request.clone(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    let count = |kind: &str| {
        preview["parts"]
            .as_array()
            .expect("parts")
            .iter()
            .find(|part| part["kind"] == kind)
            .map(|part| part["count"].clone())
    };
    assert_eq!(count("script"), Some(json!(2)));
    assert_eq!(count("password_list"), Some(json!(1)));
    assert_eq!(preview["left_out"], json!([]));
    assert!(!preview.to_string().contains(LIST_CANARY));

    let (status, report) = common::post_json(
        &target.router,
        "/api/v1/backups/restore/test",
        request.clone(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{report}");
    assert_eq!(report["ok"], true, "{report}");
    assert_eq!(report["counts"]["scripts"], 2);
    assert_eq!(report["counts"]["password_list"], true);
    // What it says it will do: the folders the settings named are not used, what is here is kept.
    let moved = problem(&report, "backup.restore_user_files_moved").expect("moved");
    assert_eq!(
        (&moved["severity"], &moved["count"]),
        (&json!("warning"), &json!(2))
    );
    let kept = problem(&report, "backup.restore_user_files_kept").expect("kept");
    assert_eq!(kept["count"], 1, "{kept}");
    assert_eq!(
        std::fs::read_to_string(layout.data().join("scripts/mine.sh")).expect("mine"),
        "echo mine",
        "a test restore changes nothing"
    );

    let (status, body) =
        common::post_json(&target.router, "/api/v1/backups/restore", request).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    target.database.close().await.expect("close the database");
    drop(target);
    let outcome = cutover::apply_pending(&layout).expect("start");
    assert!(matches!(outcome, Cutover::Switched(_)), "{outcome:?}");
    let target = common::test_harness(elsewhere.path()).await;
    cutover::finish(&layout).expect("finish");

    let (status, settings) = common::get_json(&target.router, "/api/v1/settings").await;
    assert_eq!(status, StatusCode::OK, "{settings}");
    assert_eq!(settings["scripts_directory"], Value::Null);
    assert_eq!(settings["passwords_file"], Value::Null);
    let data = layout.data();
    for (name, content) in [
        ("scripts/notify.sh", "echo backed up"),
        ("scripts/lib/helper.py", "print()"),
        ("passwords.txt", LIST_CANARY),
    ] {
        assert_eq!(
            std::fs::read_to_string(data.join(name)).expect(name),
            content
        );
    }
    let kept = std::fs::read_dir(data)
        .expect("data")
        .map(|entry| entry.expect("entry").path())
        .find(|path| {
            path.file_name().is_some_and(|name| {
                name.to_string_lossy()
                    .starts_with("scripts-before-restore-")
            })
        })
        .expect("the earlier scripts are kept");
    assert_eq!(
        std::fs::read_to_string(kept.join("mine.sh")).expect("mine"),
        "echo mine"
    );
}

/// A backup without either -- one of an earlier version among them -- says that it leaves what is
/// here alone, and does.
#[tokio::test]
async fn a_backup_without_scripts_says_that_the_ones_here_stay() {
    let origin = tempfile::tempdir().expect("tempdir");
    let source = common::test_harness(origin.path()).await;
    let (_, archive, _) = backed_up(&source, origin.path()).await;

    let elsewhere = tempfile::tempdir().expect("tempdir");
    let target = common::test_harness(elsewhere.path()).await;
    let layout = Layout::new(target.database.path());
    write(&layout.data().join("scripts/mine.sh"), "echo mine");
    let request = json!({
        "source": { "path": archive.display().to_string() },
        "passphrase": PASSPHRASE,
    });
    let (status, body) =
        common::post_json(&target.router, "/api/v1/backups/restore", request).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    let absent = problem(&body["report"], "backup.restore_user_files_absent").expect("absent");
    assert_eq!(absent["count"], 1, "{absent}");
    target.database.close().await.expect("close the database");
    drop(target);
    cutover::apply_pending(&layout).expect("start");
    cutover::finish(&layout).expect("finish");
    assert_eq!(
        std::fs::read_to_string(layout.data().join("scripts/mine.sh")).expect("mine"),
        "echo mine"
    );
}

/// What could not go into the backup stands in the run's row and in the preview.
#[cfg(unix)]
#[tokio::test]
async fn a_script_that_is_a_link_is_named_as_left_out() {
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = common::test_harness(directory.path()).await;
    let scripts = directory.path().join("scripts");
    write(&scripts.join("plain.sh"), "echo");
    std::os::unix::fs::symlink("/etc/passwd", scripts.join("link.sh")).expect("link");
    let (run_id, _, _) = backed_up(&harness, directory.path()).await;
    let run = harness
        .database
        .backup_run(&run_id)
        .await
        .expect("read")
        .expect("run");
    assert_eq!(run.error_code.as_deref(), Some("backup.scripts_left_out"));
    let (status, preview) = common::post_json(
        &harness.router,
        "/api/v1/backups/restore/preview",
        json!({ "source": { "run_id": run_id }, "passphrase": PASSPHRASE }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    assert_eq!(
        preview["left_out"],
        json!([{ "code": "backup.scripts_left_out", "count": 1 }])
    );
}
