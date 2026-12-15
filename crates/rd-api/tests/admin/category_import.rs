//! Categories taken over from SABnzbd or NZBGet (RD-1590-04) and a category's default priority:
//! preview and takeover through the routes, on fixtures written here. A server's password in
//! the same file must never come back.

use crate::common;

use std::io::{Cursor, Write};

use axum::http::StatusCode;
use base64::{Engine, engine::general_purpose::STANDARD};
use common::{get_json, post_json, put_json, test_router};
use serde_json::{Value, json};

const CANARY: &str = "canary-Ct9w-never-shown";
const PREVIEW: &str = "/api/v1/category-import/preview";
const IMPORT: &str = "/api/v1/category-import";

fn sabnzbd_ini(complete: &str) -> String {
    format!(
        "__version__ = 19\n\
         [misc]\n\
         complete_dir = {complete}\n\
         [servers]\n\
         [[news.example.org]]\n\
         host = news.example.org\n\
         username = alice\n\
         password = {CANARY}\n\
         [categories]\n\
         [[*]]\n\
         name = *\n\
         pp = 3\n\
         dir = \"\"\n\
         [[films]]\n\
         name = films\n\
         pp = 1\n\
         dir = films\n\
         priority = 1\n\
         script = notify.py\n\
         [[series]]\n\
         name = series\n\
         pp = 2\n\
         dir = /somewhere/else/series\n\
         priority = -1\n\
         [[elsewhere]]\n\
         name = elsewhere\n\
         dir = /somewhere/else/other\n"
    )
}

fn body(bytes: &[u8], choices: Option<Value>) -> Value {
    let mut body = json!({ "content": STANDARD.encode(bytes), "file_name": "sabnzbd.ini" });
    if let Some(choices) = choices {
        body["choices"] = Value::String(choices.to_string());
    }
    body
}

fn assert_no_canary(answer: &Value) {
    let text = answer.to_string();
    assert!(!text.contains(CANARY), "{text}");
}

async fn created(router: &axum::Router, uri: &str, body: Value) -> Value {
    let (status, answer) = post_json(router, uri, body).await;
    assert_eq!(status, StatusCode::CREATED, "{uri}: {answer}");
    answer
}

/// A storage root over `media` and a category "Series" on it.
async fn setup(router: &axum::Router, media: &std::path::Path) -> (Value, Value) {
    std::fs::create_dir_all(media).expect("media");
    let root = created(
        router,
        "/api/v1/storage-roots",
        json!({ "name": "Main", "path": media.to_string_lossy(), "is_default": true }),
    )
    .await;
    let series = created(
        router,
        "/api/v1/categories",
        json!({
            "name": "Series",
            "color": "#336699",
            "storage_root_id": root["id"],
            "relative_path": "tv",
            "is_default": false,
        }),
    )
    .await;
    (root, series)
}

fn by_key<'a>(categories: &'a Value, key: &str) -> &'a Value {
    categories
        .as_array()
        .expect("categories")
        .iter()
        .find(|category| category["key"] == key)
        .unwrap_or_else(|| panic!("{key} in {categories}"))
}

#[tokio::test]
async fn preview_then_takeover_creates_merges_and_skips() {
    let directory = tempfile::tempdir().expect("tempdir");
    let router = test_router(directory.path()).await;
    let media = directory.path().join("media");
    let (root, series) = setup(&router, &media).await;
    // The root as stored, which may be the canonical spelling of the temporary directory.
    let complete = std::path::Path::new(root["path"].as_str().expect("path")).join("complete");
    let ini = sabnzbd_ini(&complete.to_string_lossy());

    let (status, preview) = post_json(&router, PREVIEW, body(ini.as_bytes(), None)).await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    assert_no_canary(&preview);
    assert_eq!(preview["format"], "sabnzbd");
    let categories = &preview["categories"];
    assert_eq!(categories.as_array().expect("list").len(), 4);
    assert_eq!(by_key(categories, "*")["status"], "default_suggestion");

    let films = by_key(categories, "films");
    assert_eq!(films["status"], "ready");
    assert_eq!(films["storage_root_id"], root["id"]);
    assert_eq!(films["relative_path"], "complete/films");
    assert_eq!(films["postprocess_level"], "repair");
    assert_eq!(films["default_priority"], "high");
    assert_eq!(films["script"], "notify.py");
    assert_eq!(films["selected"], true);

    let conflict = by_key(categories, "series");
    assert_eq!(conflict["status"], "conflict");
    assert_eq!(conflict["selected"], false);
    assert_eq!(conflict["existing"]["id"], series["id"]);

    let outside = by_key(categories, "elsewhere");
    assert_eq!(outside["status"], "outside");
    assert_eq!(outside["on_storage_root"], false);
    assert_eq!(outside["relative_path"], "elsewhere");

    // A conflict created anew is refused; merged, it keeps its folder (the file's lies on no
    // root here) and takes the file's post-processing and priority. The outside one goes where
    // the person said.
    let choices = json!({ "categories": [
        { "key": "films" },
        { "key": "series", "action": "create" },
        { "key": "series", "action": "merge" },
        { "key": "elsewhere", "relative_path": "chosen/other" },
        { "key": "*" },
        { "key": "missing" },
    ]});
    let (status, outcome) = post_json(&router, IMPORT, body(ini.as_bytes(), Some(choices))).await;
    assert_eq!(status, StatusCode::OK, "{outcome}");
    assert_no_canary(&outcome);
    let created = outcome["created"].as_array().expect("created");
    let names: Vec<&str> = created.iter().filter_map(|c| c["name"].as_str()).collect();
    assert_eq!(names, ["films", "elsewhere"]);
    assert_eq!(created[0]["relative_path"], "complete/films");
    assert_eq!(created[0]["postprocess_level"], "repair");
    assert_eq!(created[0]["default_priority"], "high");
    // Scripts are named, never taken over.
    assert_eq!(created[0]["script"], Value::Null);
    assert_eq!(created[1]["relative_path"], "chosen/other");
    // The second choice of the same key is not taken over again.
    let refused: Vec<(String, String)> = outcome["refused"]
        .as_array()
        .expect("refused")
        .iter()
        .map(|r| {
            (
                r["key"].as_str().unwrap_or_default().to_owned(),
                r["code"].as_str().unwrap_or_default().to_owned(),
            )
        })
        .collect();
    assert_eq!(
        refused,
        [
            ("series".to_owned(), "category.name_taken".to_owned()),
            (
                "*".to_owned(),
                "category_import.default_not_created".to_owned()
            ),
            (
                "missing".to_owned(),
                "category_import.category_unknown".to_owned()
            ),
        ]
    );
    assert!(outcome["merged"].as_array().expect("merged").is_empty());

    // Merged on its own call: the folder stays, the rest is the file's.
    let merge = json!({ "categories": [{ "key": "series", "action": "merge" }] });
    let (status, outcome) = post_json(&router, IMPORT, body(ini.as_bytes(), Some(merge))).await;
    assert_eq!(status, StatusCode::OK, "{outcome}");
    let merged = &outcome["merged"][0];
    assert_eq!(merged["id"], series["id"]);
    assert_eq!(merged["name"], "Series");
    assert_eq!(merged["relative_path"], "tv");
    assert_eq!(merged["postprocess_level"], "unpack");
    assert_eq!(merged["default_priority"], "low");

    // A second preview sees the created ones as conflicts.
    let (_, again) = post_json(&router, PREVIEW, body(ini.as_bytes(), None)).await;
    assert_eq!(by_key(&again["categories"], "films")["status"], "conflict");
}

#[tokio::test]
async fn a_backup_and_nzbget_are_read_and_bad_choices_refused() {
    let directory = tempfile::tempdir().expect("tempdir");
    let router = test_router(directory.path()).await;
    let media = directory.path().join("media");
    let (root, _) = setup(&router, &media).await;
    let media = std::path::PathBuf::from(root["path"].as_str().expect("path"));
    let ini = sabnzbd_ini(&media.join("complete").to_string_lossy());

    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    writer
        .start_file("sabnzbd.ini", zip::write::SimpleFileOptions::default())
        .expect("member");
    writer.write_all(ini.as_bytes()).expect("content");
    let backup = writer.finish().expect("finish").into_inner();
    let (status, preview) = post_json(&router, PREVIEW, body(&backup, None)).await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    assert_eq!(preview["categories"].as_array().expect("list").len(), 4);

    let conf = format!(
        "MainDir={media}\nDestDir=${{MainDir}}/dst\nServer1.Host=news.example.org\n\
         Server1.Password={CANARY}\nCategory1.Name=Movies\nCategory1.Unpack=no\n\
         Category3.Name=Books\nCategory3.DestDir=/far/away\nCategory3.Aliases=ebook*\n",
        media = media.to_string_lossy()
    );
    let (status, preview) = post_json(&router, PREVIEW, body(conf.as_bytes(), None)).await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    assert_no_canary(&preview);
    assert_eq!(preview["format"], "nzbget");
    let movies = by_key(&preview["categories"], "Category1");
    assert_eq!(movies["relative_path"], "dst/Movies");
    assert_eq!(movies["postprocess_level"], "repair");
    let books = by_key(&preview["categories"], "Category3");
    assert_eq!(books["status"], "outside");
    assert_eq!(books["ignored"], json!(["Aliases"]));

    let choices = json!({ "categories": [{ "key": "Category1" }] });
    let (status, outcome) = post_json(&router, IMPORT, body(conf.as_bytes(), Some(choices))).await;
    assert_eq!(status, StatusCode::OK, "{outcome}");
    assert_eq!(outcome["created"][0]["name"], "Movies");

    let (status, refused) = post_json(&router, IMPORT, body(conf.as_bytes(), None)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
    assert_eq!(refused["code"], "import.choices_invalid");
    let wrong = json!({ "keys": ["Category1"] });
    let (status, refused) = post_json(&router, IMPORT, body(conf.as_bytes(), Some(wrong))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
    assert_eq!(refused["code"], "import.choices_invalid");
}

#[tokio::test]
async fn a_category_default_priority_is_set_listed_and_removed() {
    let directory = tempfile::tempdir().expect("tempdir");
    let router = test_router(directory.path()).await;
    let (_, series) = setup(&router, &directory.path().join("media")).await;
    let uri = format!(
        "/api/v1/categories/{}/default-priority",
        series["id"].as_str().expect("id")
    );
    assert_eq!(series["default_priority"], Value::Null);

    let (status, stored) = put_json(&router, &uri, json!({ "default_priority": "high" })).await;
    assert_eq!(status, StatusCode::OK, "{stored}");
    assert_eq!(stored["default_priority"], "high");
    let (_, listed) = get_json(&router, "/api/v1/categories").await;
    let listed = listed
        .as_array()
        .expect("list")
        .iter()
        .find(|category| category["id"] == series["id"])
        .cloned()
        .expect("listed");
    assert_eq!(listed["default_priority"], "high");

    let (status, refused) = put_json(&router, &uri, json!({ "default_priority": "forced" })).await;
    assert!(status.is_client_error(), "{status}: {refused}");
    let (status, _) = put_json(&router, &uri, json!({ "default_priority": null })).await;
    assert_eq!(status, StatusCode::OK);
    let missing = "/api/v1/categories/019d0000-0000-7000-8000-000000000001/default-priority";
    let (status, refused) = put_json(&router, missing, json!({ "default_priority": "low" })).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{refused}");
    assert_eq!(refused["code"], "category.not_found");
}

/// The routing bundle carries the default priority, and an import of it sets it again.
#[tokio::test]
async fn the_routing_bundle_carries_the_default_priority() {
    let source = tempfile::tempdir().expect("tempdir");
    let router = test_router(source.path()).await;
    let (_, series) = setup(&router, &source.path().join("media")).await;
    let uri = format!(
        "/api/v1/categories/{}/default-priority",
        series["id"].as_str().expect("id")
    );
    let (status, _) = put_json(&router, &uri, json!({ "default_priority": "low" })).await;
    assert_eq!(status, StatusCode::OK);
    let (status, bundle) = get_json(&router, "/api/v1/routing/export?part=categories").await;
    assert_eq!(status, StatusCode::OK, "{bundle}");
    let carried = bundle["categories"]
        .as_array()
        .expect("categories")
        .iter()
        .find(|category| category["name"] == "Series")
        .cloned()
        .expect("Series in the bundle");
    assert_eq!(carried["default_priority"], "low");

    let target = tempfile::tempdir().expect("tempdir");
    let other = test_router(target.path()).await;
    std::fs::create_dir_all(target.path().join("media")).expect("media");
    created(
        &other,
        "/api/v1/storage-roots",
        json!({ "name": "Main", "path": target.path().join("media").to_string_lossy(), "is_default": true }),
    )
    .await;
    let (status, summary) = post_json(&other, "/api/v1/routing/import", bundle).await;
    assert_eq!(status, StatusCode::OK, "{summary}");
    let (_, listed) = get_json(&other, "/api/v1/categories").await;
    let imported = listed
        .as_array()
        .expect("list")
        .iter()
        .find(|category| category["name"] == "Series")
        .cloned()
        .expect("imported");
    assert_eq!(imported["default_priority"], "low");
}
