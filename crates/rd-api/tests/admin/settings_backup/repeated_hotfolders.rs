//! A bundle with one folder under two spellings (RD-1720-03): the import takes the first entry
//! and names the others, as the preview does before it. Creating a second one is refused
//! (`hotfolders`), so only a bundle still brings such a pair.

use std::path::Path;

use axum::http::StatusCode;
use serde_json::{Value, json};

use super::{export, import, seed_all};
use crate::common::{Harness, post_json_strict, test_harness};

/// The seeded entry again, under its own id and name and with another path.
fn another(bundle: &Value, name: &str, path: &Path) -> Value {
    let mut entry = bundle["hotfolders"][0].clone();
    entry["id"] = json!(rd_core::HotFolderId::new());
    entry["name"] = json!(name);
    entry["path"] = json!(path.display().to_string());
    entry
}

fn add(bundle: &mut Value, entry: Value) {
    bundle["hotfolders"]
        .as_array_mut()
        .expect("hot folders")
        .push(entry);
}

async fn preview(harness: &Harness, bundle: &Value) -> Value {
    let (status, answer) = post_json_strict(
        &harness.router,
        "/api/v1/settings/import/preview",
        json!({ "bundle": bundle }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    answer["hotfolders_left_out"].clone()
}

async fn names(harness: &Harness) -> Vec<String> {
    let folders = harness.database.list_hotfolders().await;
    let mut names: Vec<_> = folders
        .expect("hot folders")
        .into_iter()
        .map(|folder| folder.name)
        .collect();
    names.sort();
    names
}

#[tokio::test]
async fn an_import_watches_a_folder_once_and_names_the_entries_it_left_out() {
    let directory = tempfile::tempdir().expect("tempdir");
    let base = directory.path();
    let harness = test_harness(base).await;
    let seeded = seed_all(&harness, base).await;
    let mut bundle = export(&harness.router, false).await;

    // `seed_all` watches `<dir>/watch`. The same text, and the way round by another folder.
    let spellings = [
        ("Same", base.join("watch")),
        ("Round", base.join("elsewhere").join("..").join("watch")),
    ];
    #[cfg(unix)]
    let linked = {
        std::os::unix::fs::symlink(base, base.join("link")).expect("link");
        Some(("Linked", base.join("link").join("watch")))
    };
    #[cfg(not(unix))]
    let linked = None;
    let mut left_out = Vec::new();
    for (name, path) in spellings.into_iter().chain(linked) {
        let entry = another(&bundle, name, &path);
        left_out.push(json!({ "name": name, "path": entry["path"] }));
        add(&mut bundle, entry);
    }
    let other = another(&bundle, "Other", &base.join("other"));
    add(&mut bundle, other);

    assert_eq!(preview(&harness, &bundle).await, json!(left_out));
    assert_eq!(
        names(&harness).await,
        ["Incoming"],
        "a preview changes nothing"
    );

    let (status, summary) = import(&harness.router, bundle, None).await;
    assert_eq!(status, StatusCode::OK, "{summary}");
    assert_eq!(summary["hotfolders_left_out"], json!(left_out));
    assert_eq!(summary["hotfolders"], 2, "{summary}");
    assert_eq!(names(&harness).await, ["Incoming", "Other"]);
    let folders = harness.database.list_hotfolders().await.expect("folders");
    assert!(
        folders
            .iter()
            .any(|folder| folder.id == seeded.hotfolder_id),
        "the first entry of the folder is the one that stays"
    );
}

/// The path of a capture agent's folder is one of the agent's machine, so it is no spelling of a
/// folder here, nor of another agent's.
#[tokio::test]
async fn the_folders_of_capture_agents_are_not_compared() {
    let directory = tempfile::tempdir().expect("tempdir");
    let base = directory.path();
    let harness = test_harness(base).await;
    seed_all(&harness, base).await;
    let mut bundle = export(&harness.router, false).await;
    for name in ["Desk", "Laptop"] {
        let mut entry = another(&bundle, name, &base.join("watch"));
        entry["executor"] = json!(rd_core::HotFolderExecutor::CaptureAgent {
            agent_id: rd_core::CaptureAgentId::new(),
        });
        add(&mut bundle, entry);
    }

    assert_eq!(preview(&harness, &bundle).await, json!([]));
    let (status, summary) = import(&harness.router, bundle, None).await;
    assert_eq!(status, StatusCode::OK, "{summary}");
    assert_eq!(summary["hotfolders_left_out"], json!([]));
    assert_eq!(names(&harness).await, ["Desk", "Incoming", "Laptop"]);
}

#[tokio::test]
async fn a_bundle_without_repeated_folders_is_imported_whole() {
    let directory = tempfile::tempdir().expect("tempdir");
    let base = directory.path();
    let harness = test_harness(base).await;
    seed_all(&harness, base).await;
    let mut bundle = export(&harness.router, false).await;
    // A folder below a watched one is another folder.
    let below = another(&bundle, "Below", &base.join("watch").join("below"));
    add(&mut bundle, below);

    assert_eq!(preview(&harness, &bundle).await, json!([]));
    let (status, summary) = import(&harness.router, bundle.clone(), None).await;
    assert_eq!(status, StatusCode::OK, "{summary}");
    assert_eq!(summary["hotfolders_left_out"], json!([]));
    assert_eq!(summary["hotfolders"], 2, "{summary}");
    // The import switched the sign-in on, as the bundle's settings say.
    harness.state.access.auth.set_disabled(true);
    let again = export(&harness.router, false).await;
    let by_name = |bundle: &Value| {
        let mut entries = bundle["hotfolders"].as_array().expect("entries").clone();
        entries.sort_by_key(|entry| entry["name"].to_string());
        entries
    };
    assert_eq!(by_name(&again), by_name(&bundle));
}
