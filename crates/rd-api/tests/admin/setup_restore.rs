//! RD-1720-06: a full backup restored into an installation nobody set up, by somebody who cannot
//! have signed in. The way is open exactly as long as the first password can be set, one attempt
//! at a time, the passphrase is guessed behind the sign-in limiter, and whatever stops before the
//! end leaves the installation as fresh as it was.

use std::path::{Path, PathBuf};

use axum::body::Body;
use axum::http::{StatusCode, header};
use rd_backup::restore::cutover::{self, Cutover, Layout};
use serde_json::{Value, json};

use crate::common::{self, Harness};
use crate::full_restore::{PASSPHRASE, backed_up};

const HEADER: &str = "x-setup-restore";
pub(crate) const PASSWORD: &str = "password-from-the-backup";
pub(crate) const OPEN: &str = "/api/v1/setup/restore";

/// A backup of an installation that is set up and in use.
async fn backup(place: &Path) -> PathBuf {
    let old = common::auth_harness(&place.join("old")).await;
    common::sign_in(&old.router, PASSWORD).await;
    // For the routes the fixture walks; the stored switch stays as it is.
    old.state.access.auth.set_disabled(true);
    let (_, archive, _) = backed_up(&old, &place.join("old")).await;
    archive
}

pub(crate) async fn fresh(place: &Path) -> Harness {
    std::fs::create_dir_all(place.join("new")).expect("folder");
    common::auth_harness(&place.join("new")).await
}

pub(crate) async fn send(
    router: &axum::Router,
    uri: &str,
    attempt: &str,
    body: Value,
) -> (StatusCode, Value) {
    let request = common::request_to("POST", uri)
        .header(header::CONTENT_TYPE, "application/json")
        .header(HEADER, attempt)
        .body(Body::from(body.to_string()))
        .expect("request");
    common::send(router, request).await
}

async fn chunk(
    router: &axum::Router,
    attempt: &str,
    offset: usize,
    data: &[u8],
) -> (StatusCode, Value) {
    let request = common::request_to("PUT", &format!("{OPEN}/upload?offset={offset}"))
        .header(header::CONTENT_TYPE, "application/octet-stream")
        .header(HEADER, attempt)
        .body(Body::from(data.to_vec()))
        .expect("request");
    common::send(router, request).await
}

pub(crate) async fn opened(router: &axum::Router, size: Option<usize>) -> String {
    let (status, body) = common::post_json(router, OPEN, json!({ "upload_size": size })).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    body["attempt"].as_str().expect("attempt").to_owned()
}

/// Nothing of the installation changed: no password, no restore waiting, no file left, an empty
/// vault.
pub(crate) async fn assert_untouched(harness: &Harness) {
    let layout = Layout::new(&harness.database_path);
    assert!(cutover::read_marker(&layout).expect("marker").is_none());
    for folder in [layout.work(), layout.uploads()] {
        let left = std::fs::read_dir(&folder).map_or(0, Iterator::count);
        assert_eq!(left, 0, "{} is not empty", folder.display());
    }
    let references = harness.secrets.stored_references().await.expect("vault");
    assert!(references.is_empty(), "{references:?}");
    let (_, status) = common::get_json(&harness.router, "/api/v1/auth/status").await;
    assert_eq!(status["setup_required"], true, "{status}");
    assert_eq!(status["restore_offered"], true, "{status}");
}

#[tokio::test]
async fn an_uploaded_backup_sets_a_fresh_installation_up() {
    let place = tempfile::tempdir().expect("tempdir");
    std::fs::create_dir_all(place.path().join("old")).expect("folder");
    let archive = std::fs::read(backup(place.path()).await).expect("archive");
    let new = fresh(place.path()).await;
    let router = &new.router;
    assert_untouched(&new).await;

    let attempt = opened(router, Some(archive.len())).await;
    let half = archive.len() / 2;
    assert_eq!(
        chunk(router, &attempt, 0, &archive[..half]).await.0,
        StatusCode::OK
    );
    let (status, body) = chunk(router, &attempt, 0, &archive[..half]).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    let (status, body) = chunk(router, &attempt, half, &archive[half..]).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["size"], archive.len());

    // Not before the archive was read to its end.
    let start = json!({ "passphrase": PASSPHRASE });
    let (status, body) = send(router, &format!("{OPEN}/start"), &attempt, start.clone()).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "backup.setup_preview_first");
    let (status, body) = send(router, &format!("{OPEN}/preview"), &attempt, start).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(
        body["suggested_storage_path"]
            .as_str()
            .is_some_and(|path| !path.is_empty())
    );
    let root = body["preview"]["storage_roots"][0].clone();
    assert_eq!(root["exists_here"], false, "{root}");

    let landing = place.path().join("new").join("downloads-here");
    let (status, done) = send(
        router,
        &format!("{OPEN}/start"),
        &attempt,
        json!({
            "passphrase": PASSPHRASE,
            "mappings": [{ "storage_root_id": root["id"], "path": landing.display().to_string() }],
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{done}");
    assert_ne!(done["state"], "refused", "{done}");
    assert!(landing.is_dir(), "the storage location was not made");
    assert!(new.state.runtime.restart.restarting(), "no restart");

    // Until the service has started again nobody sets a first password over it.
    let (status, body) = common::post_json(
        router,
        "/api/v1/auth/setup",
        json!({ "password": "somebody-else-was-faster" }),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "auth.setup_restoring");
    let (status, _) = common::post_json(router, OPEN, json!({})).await;
    assert_eq!(status, StatusCode::CONFLICT);

    let layout = Layout::new(&new.database_path).with_plugins(&place.path().join("new/plugins"));
    new.database.close().await.expect("close");
    drop(new);
    let outcome = cutover::apply_pending(&layout).expect("start");
    assert!(matches!(outcome, Cutover::Switched(_)), "{outcome:?}");
    let new = fresh(place.path()).await;
    let (_, status) = common::get_json(&new.router, "/api/v1/auth/status").await;
    assert_eq!(status["setup_required"], false, "{status}");
    assert_eq!(status["restore_offered"], false, "{status}");
    let cookie = common::sign_in(&new.router, PASSWORD).await;
    let (_, setup) = common::get_with_cookie(&new.router, "/api/v1/setup/status", &cookie).await;
    assert_eq!(setup["wizard_completed"], true, "{setup}");

    // And the way is closed.
    let (status, body) = common::post_json(&new.router, OPEN, json!({})).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "auth.setup_completed");
}

#[tokio::test]
async fn every_step_is_closed_once_the_installation_is_set_up() {
    let place = tempfile::tempdir().expect("tempdir");
    let harness = common::auth_harness(place.path()).await;
    let attempt = opened(&harness.router, Some(4)).await;
    // The first password comes from elsewhere, in the middle of the attempt.
    common::sign_in(&harness.router, PASSWORD).await;
    let body = json!({ "passphrase": PASSPHRASE });
    for uri in [
        OPEN.to_owned(),
        format!("{OPEN}/preview"),
        format!("{OPEN}/start"),
    ] {
        let (status, answer) = send(&harness.router, &uri, &attempt, body.clone()).await;
        assert_eq!(status, StatusCode::CONFLICT, "{uri}: {answer}");
        assert_eq!(answer["code"], "auth.setup_completed", "{uri}");
    }
    let (status, answer) = chunk(&harness.router, &attempt, 0, b"rest").await;
    assert_eq!(status, StatusCode::CONFLICT, "{answer}");
    assert_eq!(answer["code"], "auth.setup_completed");
}

/// A password that was reset on an installation in use opens the setup again, but not this way:
/// it would replace what the installation holds.
#[tokio::test]
async fn an_installation_with_a_storage_location_is_not_offered_a_restore() {
    let place = tempfile::tempdir().expect("tempdir");
    let harness = common::auth_harness(place.path()).await;
    harness
        .database
        .create_storage_root(
            rd_core::StorageRootId::new(),
            rd_db::NewStorageRoot {
                name: "Main".to_owned(),
                path: place.path().join("root").display().to_string(),
                is_default: true,
                minimum_free_bytes: None,
            },
        )
        .await
        .expect("root");
    let (_, status) = common::get_json(&harness.router, "/api/v1/auth/status").await;
    assert_eq!(status["setup_required"], true, "{status}");
    assert_eq!(status["restore_offered"], false, "{status}");
    let (status, _) = common::post_json(&harness.router, OPEN, json!({})).await;
    assert_eq!(status, StatusCode::CONFLICT);
}

#[tokio::test]
async fn a_second_attempt_ends_the_first_with_its_upload() {
    let place = tempfile::tempdir().expect("tempdir");
    let harness = common::auth_harness(place.path()).await;
    let router = &harness.router;
    let first = opened(router, Some(8)).await;
    assert_eq!(chunk(router, &first, 0, b"half").await.0, StatusCode::OK);
    let second = opened(router, Some(8)).await;
    assert_ne!(first, second);
    let (status, body) = chunk(router, &first, 4, b"rest").await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "backup.setup_attempt_over");
    // The second starts at nothing: the first one's bytes are not its own.
    let (status, body) = chunk(router, &second, 0, b"mine").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["size"], 4);

    let request = common::request_to("DELETE", OPEN)
        .header(HEADER, &second)
        .body(Body::empty())
        .expect("request");
    let (status, _) = common::send(router, request).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_untouched(&harness).await;
}

#[tokio::test]
async fn the_passphrase_is_guessed_behind_the_sign_in_limiter() {
    let place = tempfile::tempdir().expect("tempdir");
    std::fs::create_dir_all(place.path().join("old")).expect("folder");
    let archive = backup(place.path()).await;
    let new = fresh(place.path()).await;
    let attempt = opened(&new.router, None).await;
    let mut refused = None;
    for _ in 0..10 {
        let (status, body) = send(
            &new.router,
            &format!("{OPEN}/preview"),
            &attempt,
            json!({ "path": archive.display().to_string(), "passphrase": "a wrong guess" }),
        )
        .await;
        if status == StatusCode::TOO_MANY_REQUESTS {
            refused = Some(body);
            break;
        }
        assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
        assert_eq!(body["code"], "backup.restore_passphrase_wrong");
    }
    let refused = refused.expect("guessing was never slowed down");
    assert_eq!(refused["code"], "auth.too_many_attempts");
    assert_untouched(&new).await;
}

/// Before anybody signed in, a path must not tell what is where on the machine.
#[tokio::test]
async fn every_unusable_path_gets_the_same_answer() {
    let place = tempfile::tempdir().expect("tempdir");
    let harness = common::auth_harness(place.path()).await;
    let file = place.path().join("notes.txt");
    std::fs::write(&file, "not a backup").expect("file");
    let attempt = opened(&harness.router, None).await;
    let mut answers = Vec::new();
    for path in [
        file.display().to_string(),
        place.path().display().to_string(),
        place.path().join("nothing").display().to_string(),
        "relative/file".to_owned(),
    ] {
        answers.push(
            send(
                &harness.router,
                &format!("{OPEN}/preview"),
                &attempt,
                json!({ "path": path, "passphrase": PASSPHRASE }),
            )
            .await,
        );
    }
    assert_eq!(answers[0].0, StatusCode::BAD_REQUEST);
    assert_eq!(answers[0].1["code"], "backup.setup_archive_unusable");
    for answer in &answers {
        assert_eq!(answer.0, answers[0].0);
        assert_eq!(answer.1["code"], answers[0].1["code"]);
        assert_eq!(answer.1["error"], answers[0].1["error"]);
    }
    // Nor by what is asked first.
    for path in [file.clone(), place.path().join("nothing")] {
        let (_, answer) = send(
            &harness.router,
            &format!("{OPEN}/preview"),
            &attempt,
            json!({ "path": path.display().to_string(), "passphrase": "" }),
        )
        .await;
        assert_eq!(answer["code"], "backup.restore_passphrase_required");
    }
    assert_untouched(&harness).await;
}

/// A folder that cannot be made ends the restore before anything is staged, credentials included.
#[tokio::test]
async fn a_restore_that_fails_leaves_the_installation_fresh() {
    let place = tempfile::tempdir().expect("tempdir");
    std::fs::create_dir_all(place.path().join("old")).expect("folder");
    let archive = backup(place.path()).await;
    let new = fresh(place.path()).await;
    let attempt = opened(&new.router, None).await;
    let (status, preview) = send(
        &new.router,
        &format!("{OPEN}/preview"),
        &attempt,
        json!({ "path": archive.display().to_string(), "passphrase": PASSPHRASE }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    let blocked = place.path().join("a-file");
    std::fs::write(&blocked, "").expect("file");
    let (status, body) = send(
        &new.router,
        &format!("{OPEN}/start"),
        &attempt,
        json!({
            "passphrase": PASSPHRASE,
            "mappings": [{
                "storage_root_id": preview["preview"]["storage_roots"][0]["id"],
                "path": blocked.join("below").display().to_string(),
            }],
        }),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["code"], "backup.setup_folder_failed", "{body}");
    assert!(!new.state.runtime.restart.restarting());
    assert_untouched(&new).await;
    // The turn was given back: the first password can be set.
    common::sign_in(&new.router, PASSWORD).await;
}

/// A folder made on the way to one that cannot be made goes again.
#[cfg(unix)]
#[tokio::test]
async fn folders_made_for_nothing_are_removed() {
    let place = tempfile::tempdir().expect("tempdir");
    std::fs::create_dir_all(place.path().join("old")).expect("folder");
    let archive = backup(place.path()).await;
    let new = fresh(place.path()).await;
    let attempt = opened(&new.router, None).await;
    let source = json!({ "path": archive.display().to_string(), "passphrase": PASSPHRASE });
    let (_, preview) = send(&new.router, &format!("{OPEN}/preview"), &attempt, source).await;
    // The last name is longer than a file system takes.
    let too_long = "n".repeat(300);
    let (status, body) = send(
        &new.router,
        &format!("{OPEN}/start"),
        &attempt,
        json!({
            "passphrase": PASSPHRASE,
            "mappings": [{
                "storage_root_id": preview["preview"]["storage_roots"][0]["id"],
                "path": place.path().join("made").join("too").join(too_long).display().to_string(),
            }],
        }),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert!(
        !body["error"]
            .as_str()
            .unwrap_or_default()
            .contains("os error"),
        "{body}"
    );
    assert!(!place.path().join("made").exists());
    assert_untouched(&new).await;
}

/// The archive of an installation that never had a password: whoever restores it chooses one, or
/// the first visitor after the restart would.
#[tokio::test]
async fn a_backup_without_a_password_takes_one_before_it_starts() {
    let place = tempfile::tempdir().expect("tempdir");
    std::fs::create_dir_all(place.path().join("old")).expect("folder");
    let old = common::test_harness(&place.path().join("old")).await;
    let (_, archive, _) = backed_up(&old, &place.path().join("old")).await;
    let new = fresh(place.path()).await;
    let attempt = opened(&new.router, None).await;
    let source = json!({ "path": archive.display().to_string(), "passphrase": PASSPHRASE });
    let (status, preview) = send(&new.router, &format!("{OPEN}/preview"), &attempt, source).await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    let mappings = json!([{
        "storage_root_id": preview["preview"]["storage_roots"][0]["id"],
        "path": place.path().join("landing").display().to_string(),
    }]);
    let start = format!("{OPEN}/start");
    for (password, code) in [
        (Value::Null, "backup.setup_password_needed"),
        (json!("short"), "auth.password_too_short"),
    ] {
        let (status, body) = send(
            &new.router,
            &start,
            &attempt,
            json!({ "passphrase": PASSPHRASE, "mappings": mappings, "new_password": password }),
        )
        .await;
        assert!(status.is_client_error(), "{body}");
        assert_eq!(body["code"], code, "{body}");
        assert_untouched(&new).await;
    }
    let (status, body) = send(
        &new.router,
        &start,
        &attempt,
        json!({ "passphrase": PASSPHRASE, "mappings": mappings, "new_password": PASSWORD }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["state"], "restarting", "{body}");

    let layout = Layout::new(&new.database_path).with_plugins(&place.path().join("new/plugins"));
    new.database.close().await.expect("close");
    drop(new);
    cutover::apply_pending(&layout).expect("start");
    let new = fresh(place.path()).await;
    let (_, status) = common::get_json(&new.router, "/api/v1/auth/status").await;
    assert_eq!(status["setup_required"], false, "{status}");
    common::sign_in(&new.router, PASSWORD).await;
}

/// An archive exchanged after somebody looked at it is not the one they agreed to.
#[tokio::test]
async fn an_archive_changed_since_the_preview_is_looked_at_again() {
    let place = tempfile::tempdir().expect("tempdir");
    std::fs::create_dir_all(place.path().join("old")).expect("folder");
    let archive = backup(place.path()).await;
    let new = fresh(place.path()).await;
    let attempt = opened(&new.router, None).await;
    let source = json!({ "path": archive.display().to_string(), "passphrase": PASSPHRASE });
    let (status, _) = send(&new.router, &format!("{OPEN}/preview"), &attempt, source).await;
    assert_eq!(status, StatusCode::OK);
    std::fs::write(&archive, "something else").expect("exchange");
    let (status, body) = send(
        &new.router,
        &format!("{OPEN}/start"),
        &attempt,
        json!({ "passphrase": PASSPHRASE }),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "backup.setup_preview_first");
    assert_untouched(&new).await;
}
