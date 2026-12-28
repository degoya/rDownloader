//! Changing and deleting a watched folder (audit 2026-11-25, TST-7). The poll interval has its
//! suite (`hotfolder_poll`), the unique names theirs (`unique_names`).

use crate::common;

use axum::http::StatusCode;
use common::{delete_json, get_json, post_json, put_json, test_router};
use serde_json::{Value, json};

fn folder(name: &str, path: &std::path::Path) -> Value {
    json!({
        "name": name,
        "executor": { "kind": "daemon" },
        "path": path.display().to_string(),
        "recursive": false,
        "category_id": null,
        "import_mode": "review",
        "processed_path": "processed",
        "failed_path": "failed",
        "enabled": false,
    })
}

async fn names(router: &axum::Router) -> Vec<String> {
    let (status, body) = get_json(router, "/api/v1/hotfolders").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body.as_array()
        .expect("a list")
        .iter()
        .map(|entry| entry["name"].as_str().expect("a name").to_owned())
        .collect()
}

#[tokio::test]
async fn a_folder_is_changed_and_deleted_by_its_id() {
    let directory = tempfile::tempdir().expect("tempdir");
    let router = test_router(directory.path()).await;
    let watched = directory.path().join("watched");
    let (status, created) = post_json(
        &router,
        "/api/v1/hotfolders",
        folder("inbox", &watched.join("first")),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let id = created["id"].as_str().expect("an id").to_owned();
    let uri = format!("/api/v1/hotfolders/{id}");

    let mut changed = folder("inbox renamed", &watched.join("second"));
    changed["recursive"] = json!(true);
    changed["import_mode"] = json!("enqueue");
    let (status, body) = put_json(&router, &uri, changed).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["id"], id.as_str(), "{body}");
    assert_eq!(body["recursive"], true, "{body}");
    assert_eq!(body["import_mode"], "enqueue", "{body}");
    assert_eq!(names(&router).await, ["inbox renamed"]);

    let (status, body) = delete_json(&router, &uri).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["code"], "hotfolder.deleted", "{body}");
    assert!(names(&router).await.is_empty());

    for (status, body) in [
        delete_json(&router, &uri).await,
        put_json(&router, &uri, folder("ghost", &watched.join("third"))).await,
    ] {
        assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
        assert_eq!(body["code"], "hotfolder.not_found", "{body}");
    }
}

/// #65: the example the form starts with is a folder this installation takes, and once it is
/// watched the next one is offered.
#[tokio::test]
async fn the_example_for_a_new_folder_is_one_that_works() {
    let directory = tempfile::tempdir().expect("tempdir");
    let router = test_router(directory.path()).await;
    let media = directory.path().join("media");
    std::fs::create_dir_all(&media).expect("media");
    let (status, body) = post_json(
        &router,
        "/api/v1/storage-roots",
        json!({ "name": "Media", "path": media.display().to_string(), "is_default": true }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    // As the service keeps it: the temporary folder of Windows may be given by its short name.
    let media = std::path::PathBuf::from(body["path"].as_str().expect("the root's path"));

    for expected in ["watch", "watch-2"] {
        let (status, body) = get_json(&router, "/api/v1/hotfolders/example").await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let path = std::path::PathBuf::from(body["path"].as_str().expect("an example"));
        assert_eq!(path, media.join(expected), "{body}");
        let (status, body) =
            post_json(&router, "/api/v1/hotfolders", folder(expected, &path)).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
}

/// A second way to `folder`: a link on Unix, other case on Windows, where the temporary folder may
/// carry a short name as well.
fn another_way_to(folder: &std::path::Path) -> std::path::PathBuf {
    #[cfg(unix)]
    {
        let link = folder.with_file_name("link");
        std::os::unix::fs::symlink(folder, &link).expect("link");
        link
    }
    #[cfg(not(unix))]
    {
        std::path::PathBuf::from(folder.display().to_string().to_uppercase())
    }
}

/// Two entries for one folder would both take the same file, so the second is refused however its
/// path is spelled, and the example does not offer a folder that is watched already.
#[tokio::test]
async fn a_folder_is_watched_once_however_its_path_is_spelled() {
    let directory = tempfile::tempdir().expect("tempdir");
    let router = test_router(directory.path()).await;
    let media = directory.path().join("media");
    std::fs::create_dir_all(&media).expect("media");
    let (status, root) = post_json(
        &router,
        "/api/v1/storage-roots",
        json!({ "name": "Media", "path": media.display().to_string(), "is_default": true }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{root}");
    let kept = std::path::PathBuf::from(root["path"].as_str().expect("the root's path"));
    let other = another_way_to(&media);

    let watched = folder("first", &other.join("watch"));
    let (status, first) = post_json(&router, "/api/v1/hotfolders", watched.clone()).await;
    assert_eq!(status, StatusCode::CREATED, "{first}");

    let (_, example) = get_json(&router, "/api/v1/hotfolders/example").await;
    let example = std::path::PathBuf::from(example["path"].as_str().expect("an example"));
    assert_eq!(example, kept.join("watch-2"));

    let spellings = [
        kept.join("watch"),
        media.join("watch"),
        media.join("elsewhere").join("..").join("watch"),
    ];
    for path in &spellings {
        let (status, body) = post_json(&router, "/api/v1/hotfolders", folder("second", path)).await;
        assert_eq!(status, StatusCode::CONFLICT, "{}: {body}", path.display());
        assert_eq!(body["code"], "hotfolder.name_or_path_taken", "{body}");
    }

    let (status, second) =
        post_json(&router, "/api/v1/hotfolders", folder("second", &example)).await;
    assert_eq!(status, StatusCode::CREATED, "{second}");
    let uri = |entry: &Value| format!("/api/v1/hotfolders/{}", entry["id"].as_str().expect("id"));
    let moved = folder("second", &spellings[0]);
    let (status, body) = put_json(&router, &uri(&second), moved).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    // An entry may change where it stays, and spell its own folder in another way.
    for path in [other.join("watch"), kept.join("watch")] {
        let (status, body) = put_json(&router, &uri(&first), folder("renamed", &path)).await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }
}

/// #65: a refused path is answered with one that works, whether it lies in the service's own
/// folders or cannot be created (in a container: a path nobody mounted).
#[tokio::test]
async fn a_refused_path_names_one_that_works() {
    let directory = tempfile::tempdir().expect("tempdir");
    let router = test_router(directory.path()).await;
    let media = directory.path().join("media");
    std::fs::create_dir_all(&media).expect("media");
    let (status, body) = post_json(
        &router,
        "/api/v1/storage-roots",
        json!({ "name": "Media", "path": media.display().to_string(), "is_default": true }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    // A file where the parent folder would have to be: nobody can create a folder below it.
    std::fs::write(directory.path().join("occupied"), "x").expect("file");

    for (path, code) in [
        ("scripts/watch", "hotfolder.protected_directory"),
        ("occupied/watch", "hotfolder.path_not_creatable"),
    ] {
        let refused = folder("inbox", &directory.path().join(path));
        let (status, body) = post_json(&router, "/api/v1/hotfolders", refused).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert_eq!(body["code"], code, "{body}");
        let example = body["params"]["example"].as_str().expect("an example");
        assert!(
            body["error"]
                .as_str()
                .is_some_and(|text| text.contains(example)),
            "{body}"
        );
        let working = folder(code, std::path::Path::new(example));
        let (status, body) = post_json(&router, "/api/v1/hotfolders", working).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
}

/// #66: the switch is off unless somebody turns it on, and a change that leaves it out of the
/// document turns it off, as `PUT` replaces the whole folder.
#[tokio::test]
async fn containers_start_only_where_somebody_switched_it_on() {
    let directory = tempfile::tempdir().expect("tempdir");
    let router = test_router(directory.path()).await;
    let path = directory.path().join("inbox");
    let (status, created) = post_json(&router, "/api/v1/hotfolders", folder("inbox", &path)).await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    assert_eq!(created["start_containers"], false, "{created}");

    let uri = format!("/api/v1/hotfolders/{}", created["id"].as_str().expect("id"));
    let mut on = folder("inbox", &path);
    on["start_containers"] = json!(true);
    let (status, body) = put_json(&router, &uri, on).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (_, body) = get_json(&router, &uri).await;
    assert_eq!(body["start_containers"], true, "{body}");
}
