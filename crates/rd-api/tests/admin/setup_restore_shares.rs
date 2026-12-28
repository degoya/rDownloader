//! RD-1720-06: before anybody has signed in, a restore looks at the drives of this machine only. The
//! backup here names folders through this machine's own administrative share, which does answer: a
//! step that looked would find what is there, and one that made a folder would leave it behind.

use std::path::{Path, PathBuf};

use axum::http::StatusCode;
use serde_json::{Value, json};

use crate::common::{self, Harness};
use crate::full_restore::{PASSPHRASE, backed_up};
use crate::setup_restore::{OPEN, PASSWORD, assert_untouched, fresh, opened, send};

/// `path` on a drive, as another computer would name it.
fn shared(path: &Path) -> PathBuf {
    let text = path.display().to_string();
    let (drive, rest) = text.split_once(':').expect("a drive letter");
    PathBuf::from(format!(r"\\localhost\{drive}${rest}"))
}

struct Case {
    place: tempfile::TempDir,
    archive: PathBuf,
    new: Harness,
}

/// A backup whose storage locations and hot folder lie on a share: one that is there, one that is
/// not.
async fn case() -> Case {
    let place = tempfile::tempdir().expect("tempdir");
    std::fs::create_dir_all(place.path().join("old")).expect("folder");
    std::fs::create_dir_all(place.path().join("there")).expect("folder");
    let old = common::auth_harness(&place.path().join("old")).await;
    common::sign_in(&old.router, PASSWORD).await;
    old.state.access.auth.set_disabled(true);
    for name in ["there", "missing"] {
        old.database
            .create_storage_root(
                rd_core::StorageRootId::new(),
                rd_db::NewStorageRoot {
                    name: name.to_owned(),
                    path: shared(&place.path().join(name)).display().to_string(),
                    is_default: false,
                    minimum_free_bytes: None,
                },
            )
            .await
            .expect("storage location");
    }
    let watched = shared(&place.path().join("watched"));
    old.database
        .create_hotfolder(rd_db::NewHotFolder {
            name: "Watched".to_owned(),
            executor: rd_core::HotFolderExecutor::Daemon,
            path: watched.display().to_string(),
            recursive: false,
            category_id: None,
            import_mode: rd_core::ImportMode::Review,
            start_containers: false,
            processed_path: watched.join("processed").display().to_string(),
            failed_path: watched.join("failed").display().to_string(),
            enabled: true,
        })
        .await
        .expect("hot folder");
    let (_, archive, _) = backed_up(&old, &place.path().join("old")).await;
    let new = fresh(place.path()).await;
    Case {
        place,
        archive,
        new,
    }
}

async fn previewed(case: &Case) -> (String, Value) {
    let attempt = opened(&case.new.router, None).await;
    let (status, body) = send(
        &case.new.router,
        &format!("{OPEN}/preview"),
        &attempt,
        json!({ "path": case.archive.display().to_string(), "passphrase": PASSPHRASE }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    (attempt, body["preview"].clone())
}

fn root<'a>(roots: &'a Value, path: &Path) -> &'a Value {
    let path = path.display().to_string();
    roots
        .as_array()
        .expect("roots")
        .iter()
        .find(|root| root["path"] == path.as_str())
        .unwrap_or_else(|| panic!("no {path} in {roots}"))
}

#[tokio::test]
async fn folders_on_a_share_are_named_but_neither_looked_at_nor_made() {
    let case = case().await;
    let (attempt, preview) = previewed(&case).await;
    let roots = &preview["storage_roots"];
    for name in ["there", "missing"] {
        let root = root(roots, &shared(&case.place.path().join(name)));
        assert_eq!(root["not_checked"], true, "{root}");
        assert_eq!(root["exists_here"], false, "{root}");
    }
    let local = root(roots, &case.place.path().join("old").join("root"));
    assert_eq!(local["not_checked"], false, "{local}");

    let landing = case.place.path().join("new").join("downloads-here");
    let (status, done) = send(
        &case.new.router,
        &format!("{OPEN}/start"),
        &attempt,
        json!({
            "passphrase": PASSPHRASE,
            "mappings": [{ "storage_root_id": local["id"], "path": landing.display().to_string() }],
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{done}");
    assert_ne!(done["state"], "refused", "{done}");
    assert!(
        landing.is_dir(),
        "the location on this machine was not made"
    );
    for name in ["missing", "watched"] {
        assert!(!case.place.path().join(name).exists(), "{name} was made");
    }
    let report = &done["report"];
    let there = root(&report["roots"], &shared(&case.place.path().join("there")));
    assert_eq!(there["not_checked"], true, "{there}");
    assert_eq!(there["exists_here"], false, "{there}");
    let problems = report["problems"].as_array().expect("problems");
    let named = problems
        .iter()
        .find(|problem| problem["code"] == "backup.restore_path_not_checked")
        .unwrap_or_else(|| panic!("{report}"));
    assert_eq!(named["severity"], "warning", "{named}");
    assert_eq!(named["count"], 3, "{named}");
    let examples = named["examples"].to_string();
    for name in ["there", "missing", "watched"] {
        assert!(examples.contains(name), "{name} is not in {examples}");
    }
    assert!(
        problems
            .iter()
            .all(|problem| problem["code"] != "backup.restore_root_missing"),
        "{report}"
    );
}

#[tokio::test]
async fn a_storage_location_is_not_moved_to_a_share() {
    let case = case().await;
    let (attempt, preview) = previewed(&case).await;
    let id = &preview["storage_roots"][0]["id"];
    let wanted = case.place.path().join("wanted");
    let share = shared(&wanted).display().to_string();
    for path in [
        share.clone(),
        share.replace('\\', "/"),
        format!("  {share}"),
        format!(r"\\?\{}", wanted.display()),
    ] {
        let (status, body) = send(
            &case.new.router,
            &format!("{OPEN}/start"),
            &attempt,
            json!({
                "passphrase": PASSPHRASE,
                "mappings": [{ "storage_root_id": id, "path": path }],
            }),
        )
        .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{path}: {body}");
        assert_eq!(body["code"], "backup.setup_folder_elsewhere", "{path}");
    }
    assert!(!wanted.exists());
    assert_untouched(&case.new).await;
}

/// The archive itself is not read from a share either, with the answer every unusable path gets.
#[tokio::test]
async fn an_archive_on_a_share_is_not_read() {
    let case = case().await;
    let attempt = opened(&case.new.router, None).await;
    let (status, body) = send(
        &case.new.router,
        &format!("{OPEN}/preview"),
        &attempt,
        json!({ "path": shared(&case.archive).display().to_string(), "passphrase": PASSPHRASE }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["code"], "backup.setup_archive_unusable");
    assert_untouched(&case.new).await;
}

/// Somebody signed in may use a share: there the same folder is looked at, which also shows that
/// this machine's share answers and the tests above would notice a look.
#[tokio::test]
async fn a_signed_in_restore_still_looks_at_a_share() {
    let case = case().await;
    let cookie = common::sign_in(&case.new.router, PASSWORD).await;
    let (status, preview) = common::post_json_with_cookie(
        &case.new.router,
        "/api/v1/backups/restore/preview",
        &cookie,
        json!({
            "source": { "path": case.archive.display().to_string() },
            "passphrase": PASSPHRASE,
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    let there = root(
        &preview["storage_roots"],
        &shared(&case.place.path().join("there")),
    );
    assert_eq!(there["not_checked"], false, "{there}");
    assert_eq!(there["exists_here"], true, "{there}");
}
