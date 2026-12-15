//! Usenet servers taken over from SABnzbd or NZBGet (RD-1590-02): preview and takeover through
//! the routes, on fixtures written here. A canary password must never come back — not in the
//! preview, not in the takeover's answer, not in a refusal.

use crate::common;

use std::io::{Cursor, Write};

use axum::http::StatusCode;
use base64::{Engine, engine::general_purpose::STANDARD};
use common::{get_json, post_json, test_router};
use serde_json::{Value, json};

const CANARY: &str = "canary-Qm4r-never-shown";
const PREVIEW: &str = "/api/v1/usenet/server-import/preview";
const IMPORT: &str = "/api/v1/usenet/server-import";

fn sabnzbd_ini() -> String {
    format!(
        "__version__ = 19\n\
         [servers]\n\
         [[fill.example.net]]\n\
         host = fill.example.net\n\
         port = 119\n\
         username = bob\n\
         password = \"!!!encoded!!!6123 962\"\n\
         connections = 4\n\
         ssl = 0\n\
         priority = 7\n\
         [[news.example.org]]\n\
         displayname = Main block\n\
         host = news.example.org\n\
         port = 563\n\
         username = alice\n\
         password = {CANARY}\n\
         connections = 20\n\
         ssl = 1\n\
         ssl_verify = 0\n\
         priority = 0\n\
         quota = 2G\n\
         [[broken.example.com]]\n\
         host = broken.example.com\n\
         username = carol\n\
         password = !!!encoded!!!{CANARY}\n"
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

#[tokio::test]
async fn the_preview_shows_every_server_without_a_password() {
    let directory = tempfile::tempdir().expect("tempdir");
    let router = test_router(directory.path()).await;
    let (status, preview) = post_json(&router, PREVIEW, body(sabnzbd_ini().as_bytes(), None)).await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    assert_no_canary(&preview);
    assert_eq!(preview["format"], "sabnzbd");
    let servers = preview["servers"].as_array().expect("servers");
    assert_eq!(servers.len(), 3);

    let fill = &servers[0];
    assert_eq!(fill["status"], "ready");
    // Rank 7 after the two of rank 0, compacted.
    assert_eq!(fill["priority"], 2);
    assert_eq!(fill["has_password"], true);
    assert_eq!(fill["selected"], true);

    let main = &servers[1];
    assert_eq!(main["name"], "Main block");
    assert_eq!(main["priority"], 0);
    assert_eq!(main["quota_bytes"], 2_u64 * 1024 * 1024 * 1024);
    let hints: Vec<&str> = main["hints"]
        .as_array()
        .expect("hints")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert!(
        hints.contains(&"usenet_import.tls_verify_relaxed"),
        "{hints:?}"
    );
    assert!(
        hints.contains(&"usenet_import.quota_without_reset"),
        "{hints:?}"
    );

    let broken = &servers[2];
    assert_eq!(broken["status"], "refused");
    assert_eq!(broken["reason"], "usenet_import.password_undecodable");
    assert_eq!(broken["selected"], false);
}

#[tokio::test]
async fn the_takeover_creates_the_chosen_servers_with_quota_and_secret() {
    let directory = tempfile::tempdir().expect("tempdir");
    let router = test_router(directory.path()).await;
    let choices = json!({ "keys": ["news.example.org", "fill.example.net", "broken.example.com", "nowhere"] });
    let (status, outcome) = post_json(
        &router,
        IMPORT,
        body(sabnzbd_ini().as_bytes(), Some(choices)),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{outcome}");
    assert_no_canary(&outcome);
    let created = outcome["created"].as_array().expect("created");
    assert_eq!(created.len(), 2, "{outcome}");
    let refused: Vec<(&str, &str)> = outcome["refused"]
        .as_array()
        .expect("refused")
        .iter()
        .map(|entry| {
            (
                entry["key"].as_str().unwrap_or_default(),
                entry["code"].as_str().unwrap_or_default(),
            )
        })
        .collect();
    assert!(
        refused.contains(&("nowhere", "usenet_import.server_unknown")),
        "{refused:?}"
    );
    assert!(
        refused.contains(&("broken.example.com", "usenet_import.password_undecodable")),
        "{refused:?}"
    );

    let (_, servers) = get_json(&router, "/api/v1/usenet/servers").await;
    assert_no_canary(&servers);
    let main = servers
        .as_array()
        .expect("servers")
        .iter()
        .find(|server| server["host"] == "news.example.org")
        .expect("main server");
    assert_eq!(main["has_password"], true);
    assert_eq!(main["tls"], true);
    assert_eq!(main["max_connections"], 20);
    assert_eq!(main["priority"], 0);
    assert_eq!(main["quota"]["action"], "pause");
    assert_eq!(main["quota"]["limit_bytes"], 2_u64 * 1024 * 1024 * 1024);
    assert_eq!(main["quota"]["used_bytes"], 0);
    assert_eq!(main["quota"]["reset_on"], Value::Null);

    // The same file again: both are here now.
    let (_, preview) = post_json(&router, PREVIEW, body(sabnzbd_ini().as_bytes(), None)).await;
    assert_eq!(preview["servers"][0]["status"], "exists");
    assert_eq!(preview["servers"][1]["status"], "exists");
}

#[tokio::test]
async fn nzbget_servers_are_taken_over_in_level_order() {
    let directory = tempfile::tempdir().expect("tempdir");
    let router = test_router(directory.path()).await;
    let conf = format!(
        "# written for a test\nMainDir=/data\n\
         Server1.Name=Fallback\nServer1.Level=1\nServer1.Host=fallback.example.org\n\
         Server1.Username=dave\nServer1.Password={CANARY}\nServer1.Connections=2\n\
         Server3.Name=Primary\nServer3.Level=0\nServer3.Host=primary.example.org\n\
         Server3.Encryption=yes\nServer3.Port=563\nServer3.Connections=0\n"
    );
    let choices = json!({ "keys": ["Server1", "Server3"] });
    let (status, outcome) = post_json(&router, IMPORT, body(conf.as_bytes(), Some(choices))).await;
    assert_eq!(status, StatusCode::OK, "{outcome}");
    assert_no_canary(&outcome);
    let created = outcome["created"].as_array().expect("created");
    let by_name = |name: &str| {
        created
            .iter()
            .find(|server| server["name"] == name)
            .unwrap_or_else(|| panic!("{name} in {outcome}"))
            .clone()
    };
    assert_eq!(by_name("Primary")["priority"], 0);
    // `0` connections is "off" there: switched off here, with one connection.
    assert_eq!(by_name("Primary")["enabled"], false);
    assert_eq!(by_name("Fallback")["priority"], 1);
    assert_eq!(by_name("Fallback")["has_password"], true);
}

fn archive(members: &[(&str, &[u8])]) -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, content) in members {
        writer
            .start_file(*name, zip::write::SimpleFileOptions::default())
            .expect("member");
        writer.write_all(content).expect("content");
    }
    writer.finish().expect("finish").into_inner()
}

#[tokio::test]
async fn a_backup_is_read_and_a_hostile_file_is_refused_with_its_code() {
    let directory = tempfile::tempdir().expect("tempdir");
    let router = test_router(directory.path()).await;
    let ini = sabnzbd_ini();
    let backup = archive(&[("sabnzbd.ini", ini.as_bytes())]);
    let (status, preview) = post_json(&router, PREVIEW, body(&backup, None)).await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    assert_eq!(preview["servers"].as_array().map(Vec::len), Some(3));

    let climbing = archive(&[("../sabnzbd.ini", ini.as_bytes())]);
    let without_ini = archive(&[("notes.txt", b"x")]);
    let too_large = "#".repeat(1024 * 1024 + 1);
    let cases: [(&[u8], StatusCode, &str); 4] = [
        (&climbing, StatusCode::BAD_REQUEST, "import.unsafe_name"),
        (
            &without_ini,
            StatusCode::BAD_REQUEST,
            "import.entry_missing",
        ),
        (
            too_large.as_bytes(),
            StatusCode::PAYLOAD_TOO_LARGE,
            "import.too_large",
        ),
        (
            b"\xFF\xFE not text",
            StatusCode::BAD_REQUEST,
            "import.not_utf8",
        ),
    ];
    for (bytes, expected, code) in cases {
        let (status, refused) = post_json(&router, PREVIEW, body(bytes, None)).await;
        assert_eq!(status, expected, "{refused}");
        assert_eq!(refused["code"], code, "{refused}");
        assert_no_canary(&refused);
    }

    let (status, refused) = post_json(&router, IMPORT, body(ini.as_bytes(), None)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
    assert_eq!(refused["code"], "import.choices_invalid");
}
