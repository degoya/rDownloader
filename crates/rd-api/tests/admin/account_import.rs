//! RD-1590-01: provider accounts taken over from another program's account file.
//!
//! Every file here is written by the test from made-up JSON -- dummy users, a canary for every
//! password -- and sealed the way the program seals it. The canary must reach `rd-secrets` and
//! nothing else: no preview, no refusal, no log line, no byte of the database.

use crate::common;

use std::io::Write;
use std::sync::{Arc, Mutex};

use axum::{
    Router,
    body::Body,
    http::{StatusCode, header},
};
use base64::Engine;
use common::{Upload, get_json, import, post_json, request_to, send, test_harness};
use rd_api_admin::account_import::{ACCOUNT_FILE_NAME, seal_account_file};
use rd_provider_registry::{
    CredentialKind, DynamicProvider, ProviderKind, ProviderSource, ProviderSpec, SecretFilledBy,
    SecretSlot, TransferAuth, replace_dynamic,
};
use secrecy::ExposeSecret;
use serde_json::{Value, json};

const CANARY: &str = "rd-1590-01-canary-6d1e8b2f0a";
const PREVIEW: &str = "/api/v1/accounts/import/preview";
const IMPORT: &str = "/api/v1/accounts/import";

fn provider(slug: &str, kind: ProviderKind, credentials: CredentialKind) -> DynamicProvider {
    DynamicProvider {
        plugin_id: format!("plugin-{slug}"),
        spec: ProviderSpec {
            slug: slug.to_owned(),
            display_name: format!("Test {slug}"),
            kind,
            credentials,
            username_required: credentials == CredentialKind::UsernamePassword,
            transfer_auth: TransferAuth::None,
            secrets: if credentials == CredentialKind::NoneRequired {
                Vec::new()
            } else {
                vec![SecretSlot {
                    reference: format!("{slug}_secret"),
                    domains: vec![format!("api.{slug}.example.invalid")],
                    mode: None,
                    filled_by: SecretFilledBy::Person,
                    requests_per_second: None,
                }]
            },
            request_domains: vec![format!("{slug}.example.invalid")],
            session_token: None,
            cookie_scope: None,
            match_hosts: if kind == ProviderKind::Multihoster {
                vec!["*".to_owned()]
            } else {
                vec![format!("{slug}.example.invalid")]
            },
            host_aliases: Vec::new(),
            source: ProviderSource::Plugin,
            plugin_id: Some(format!("plugin-{slug}")),
            plugin_version: Some("1.0.0".to_owned()),
        },
    }
}

fn install_providers() {
    let refused = replace_dynamic(vec![
        provider(
            "rapidgator",
            ProviderKind::Hoster,
            CredentialKind::UsernamePassword,
        ),
        provider("torbox", ProviderKind::Hoster, CredentialKind::ApiKey),
        provider(
            "realdebrid",
            ProviderKind::Multihoster,
            CredentialKind::ApiKey,
        ),
        provider(
            "mediafire",
            ProviderKind::Hoster,
            CredentialKind::NoneRequired,
        ),
    ]);
    assert!(refused.is_empty(), "{refused:?}");
}

/// The file, in its sorted order: mediafire.com 0, rapidgator.net 1-3, real-debrid.com 4,
/// torbox.app 5, unknown.example.invalid 6.
fn account_file() -> Vec<u8> {
    let plain = json!({
        "rapidgator.net": [
            {
                "hoster": "rapidgator.net", "user": "user1@example.invalid", "password": CANARY,
                "enabled": true, "properties": { "cookies": CANARY }, "trafficLeft": 5
            },
            { "hoster": "rapidgator.net", "user": "user2@example.invalid", "password": CANARY, "enabled": false },
            { "hoster": "rapidgator.net", "user": "USER1@example.invalid", "password": CANARY, "enabled": true }
        ],
        "real-debrid.com": [{ "hoster": "real-debrid.com", "user": "user3@example.invalid", "password": null }],
        "torbox.app": [{ "hoster": "torbox.app", "user": "", "password": CANARY, "enabled": true }],
        "mediafire.com": [{ "hoster": "mediafire.com", "user": "", "password": "" }],
        "unknown.example.invalid": [{ "user": "user4@example.invalid", "password": CANARY }]
    });
    seal_account_file(plain.to_string().as_bytes())
}

fn base64(bytes: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

fn zip_of(members: &[(&str, &[u8])]) -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, content) in members {
        writer
            .start_file(*name, zip::write::SimpleFileOptions::default())
            .expect("member");
        writer.write_all(content).expect("content");
    }
    writer.finish().expect("finish").into_inner()
}

/// Every log line the service writes while the test runs, at every level.
#[derive(Clone, Default)]
struct Logs(Arc<Mutex<Vec<u8>>>);

impl Write for Logs {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().expect("logs").extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Logs {
    fn listen(&self) -> tracing::subscriber::DefaultGuard {
        let logs = self.clone();
        tracing::subscriber::set_default(
            tracing_subscriber::fmt()
                .with_max_level(tracing::Level::TRACE)
                .with_writer(move || logs.clone())
                .finish(),
        )
    }

    fn text(&self) -> String {
        String::from_utf8_lossy(&self.0.lock().expect("logs")).into_owned()
    }
}

async fn preview(router: &Router, bytes: &[u8], file_name: &str) -> (StatusCode, Value) {
    post_json(
        router,
        PREVIEW,
        json!({ "content": base64(bytes), "file_name": file_name }),
    )
    .await
}

fn statuses(answer: &Value) -> Vec<(String, String, bool)> {
    answer["entries"]
        .as_array()
        .expect("entries")
        .iter()
        .map(|entry| {
            (
                entry["host"].as_str().expect("host").to_owned(),
                entry["status"].as_str().expect("status").to_owned(),
                entry["selected"].as_bool().expect("selected"),
            )
        })
        .collect()
}

/// Every byte of the database and its journal.
fn database_bytes(path: &std::path::Path) -> Vec<u8> {
    let name = path
        .file_name()
        .expect("name")
        .to_string_lossy()
        .into_owned();
    let mut bytes = Vec::new();
    for entry in std::fs::read_dir(path.parent().expect("directory")).expect("listing") {
        let entry = entry.expect("entry");
        if entry.file_name().to_string_lossy().starts_with(&name) {
            bytes.extend(std::fs::read(entry.path()).unwrap_or_default());
        }
    }
    bytes
}

fn holds(haystack: &[u8], needle: &str) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle.as_bytes())
}

#[tokio::test]
async fn the_preview_names_every_account_and_the_import_takes_over_only_the_chosen_ones() {
    let logs = Logs::default();
    let _guard = logs.listen();
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = test_harness(directory.path()).await;
    // After the harness, whose plugin loading replaces the provider table.
    install_providers();
    let router = &harness.router;
    harness
        .database
        .create_account(rd_db::NewAccount {
            provider: "rapidgator".to_owned(),
            label: "already here".to_owned(),
            username: Some("User2@Example.invalid".to_owned()),
            credential_mode: None,
            secret_ref: None,
            cookie_ref: None,
            proxy_profile_id: None,
            enabled: true,
        })
        .await
        .expect("account");
    let file = account_file();

    let (status, answer) = preview(router, &file, "accounts.ejs").await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert!(!answer.to_string().contains(CANARY), "{answer}");
    let expected = [
        ("mediafire.com", "no_account_needed", false),
        ("rapidgator.net", "importable", true),
        ("rapidgator.net", "duplicate", false),
        ("rapidgator.net", "duplicate", false),
        ("real-debrid.com", "needs_sign_in", false),
        ("torbox.app", "importable", true),
        ("unknown.example.invalid", "no_provider", false),
    ]
    .map(|(host, status, selected)| (host.to_owned(), status.to_owned(), selected));
    assert_eq!(statuses(&answer), expected, "{answer}");
    assert_eq!(answer["entries"][1]["username"], "user1@example.invalid");
    assert_eq!(answer["entries"][1]["provider"], "rapidgator");
    assert_eq!(answer["entries"][2]["enabled"], false);

    // The same file as a browser uploads it, and inside a backup of the program's folder.
    let (status, uploaded) = import(
        router,
        Upload {
            uri: PREVIEW,
            file_name: "accounts.ejs",
            part_type: "application/octet-stream",
        },
        &file,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{uploaded}");
    assert_eq!(statuses(&uploaded), expected);
    let inside = format!("cfg/{ACCOUNT_FILE_NAME}");
    let backup = zip_of(&[
        ("cfg/BackupErrors.txt", &b"none"[..]),
        (inside.as_str(), file.as_slice()),
    ]);
    let (status, from_backup) = preview(router, &backup, "settings.jd2backup").await;
    assert_eq!(status, StatusCode::OK, "{from_backup}");
    assert_eq!(statuses(&from_backup), expected);

    // An entry the file does not hold refuses the whole selection, before anything is created.
    let (status, refused) = post_json(
        router,
        IMPORT,
        json!({ "content": base64(&file), "entries": [1, 99] }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
    assert_eq!(refused["code"], "account_import.entry_unknown");
    let (_, accounts) = get_json(router, "/api/v1/accounts").await;
    assert_eq!(accounts.as_array().expect("list").len(), 1);

    // The chosen ones only; the in-file duplicate of a created one and a sign-in are skipped.
    let (status, imported) = post_json(
        router,
        IMPORT,
        json!({ "content": base64(&file), "entries": [1, 5, 3, 4, 1] }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{imported}");
    assert!(!imported.to_string().contains(CANARY), "{imported}");
    let outcomes: Vec<(u64, &str, &str)> = imported["results"]
        .as_array()
        .expect("results")
        .iter()
        .map(|result| {
            (
                result["entry"].as_u64().expect("entry"),
                result["outcome"].as_str().expect("outcome"),
                result["status"].as_str().expect("status"),
            )
        })
        .collect();
    assert_eq!(
        outcomes,
        [
            (1, "created", "importable"),
            (5, "created", "importable"),
            (3, "skipped", "duplicate"),
            (4, "skipped", "needs_sign_in"),
        ]
    );
    let (_, accounts) = get_json(router, "/api/v1/accounts").await;
    let accounts = accounts.as_array().expect("list").clone();
    assert_eq!(accounts.len(), 3, "{accounts:?}");
    for result in &imported["results"].as_array().expect("results")[..2] {
        let id: rd_core::AccountId = result["account_id"]
            .as_str()
            .expect("id")
            .parse()
            .expect("an account id");
        let account = accounts
            .iter()
            .find(|account| account["id"] == id.to_string())
            .expect("listed");
        assert_eq!(account["has_secret"], true, "{account}");
        assert_eq!(account["has_cookies"], false, "{account}");
        let (secret, _) = harness
            .database
            .account_secret_refs(id)
            .await
            .expect("refs")
            .expect("the account");
        let stored = harness
            .secrets
            .get(&secret.expect("a secret reference"))
            .await
            .expect("in the vault");
        assert_eq!(stored.expose_secret(), CANARY);
    }

    // The same file again creates nothing twice.
    let (status, again) = post_json(
        router,
        IMPORT,
        json!({ "content": base64(&file), "entries": [1, 5] }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{again}");
    assert_eq!(again["results"][0]["outcome"], "skipped");
    assert_eq!(again["results"][0]["status"], "duplicate");
    assert_eq!(again["results"][1]["status"], "duplicate");
    let (_, accounts) = get_json(router, "/api/v1/accounts").await;
    assert_eq!(accounts.as_array().expect("list").len(), 3);

    assert!(
        !holds(&database_bytes(&harness.database_path), CANARY),
        "the password reached the database"
    );
    assert!(
        !logs.text().contains(CANARY),
        "the password reached a log line"
    );
}

#[tokio::test]
async fn the_import_takes_a_multipart_upload_with_its_selection() {
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = test_harness(directory.path()).await;
    // After the harness, whose plugin loading replaces the provider table.
    install_providers();
    let boundary = "rdimportboundary";
    let mut body = Vec::new();
    for (name, value) in [("entries", "[5]"), ("check", "false")] {
        body.extend_from_slice(
            format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n"
            )
            .as_bytes(),
        );
    }
    body.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"accounts.ejs\"\r\nContent-Type: application/octet-stream\r\n\r\n"
        )
        .as_bytes(),
    );
    body.extend_from_slice(&account_file());
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    let (status, answer) = send(
        &harness.router,
        request_to("POST", IMPORT)
            .header(
                header::CONTENT_TYPE,
                format!("multipart/form-data; boundary={boundary}"),
            )
            .body(Body::from(body))
            .expect("request"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["results"][0]["outcome"], "created", "{answer}");
    let (_, accounts) = get_json(&harness.router, "/api/v1/accounts").await;
    assert_eq!(accounts[0]["provider"], "torbox", "{accounts}");
}

#[tokio::test]
async fn a_damaged_or_unsafe_file_is_refused_with_its_reason_and_without_its_content() {
    let logs = Logs::default();
    let _guard = logs.listen();
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = test_harness(directory.path()).await;
    // After the harness, whose plugin loading replaces the provider table.
    install_providers();
    let router = &harness.router;
    let file = account_file();
    let mut padding = file.clone();
    // CBC: a byte flipped in the last block but one flips the same byte of the last plain
    // block, here its padding length, which then names more than a block.
    let at = padding.len() - 17;
    padding[at] ^= 0x5a;
    let shape = seal_account_file(
        format!("{{\"rapidgator.net\": [{{\"user\": \"{CANARY}\", \"password\": 7}}]}}").as_bytes(),
    );
    let inside = format!("cfg/{ACCOUNT_FILE_NAME}");
    let escaping = format!("../cfg/{ACCOUNT_FILE_NAME}");
    let bomb = vec![0_u8; 5 * 1024 * 1024];
    for (what, bytes, name, codes) in [
        (
            "cut off",
            file[..file.len() - 5].to_vec(),
            "a.ejs",
            &["account_import.length_invalid"][..],
        ),
        (
            "bad padding",
            padding,
            "a.ejs",
            &["account_import.padding_invalid"][..],
        ),
        (
            "not JSON",
            seal_account_file(b"<xml>no</xml>"),
            "a.ejs",
            &["account_import.not_json"][..],
        ),
        (
            "another shape",
            shape,
            "a.ejs",
            &["account_import.shape_invalid"][..],
        ),
        (
            "too large",
            vec![7_u8; 4 * 1024 * 1024 + 16],
            "a.ejs",
            &["account_import.too_large"][..],
        ),
        (
            "a backup without the file",
            zip_of(&[("cfg/other.json", &b"{}"[..])]),
            "b.jd2backup",
            &["import.entry_missing"][..],
        ),
        (
            "a backup leaving its folder",
            zip_of(&[(escaping.as_str(), file.as_slice())]),
            "b.jd2backup",
            &["import.unsafe_name"][..],
        ),
        (
            "a bomb",
            zip_of(&[(inside.as_str(), bomb.as_slice())]),
            "b.jd2backup",
            &["import.bomb", "import.too_large"][..],
        ),
    ] {
        let (status, answer) = preview(router, &bytes, name).await;
        assert!(status.is_client_error(), "{what}: {status} {answer}");
        let code = answer["code"].as_str().unwrap_or_default();
        assert!(codes.contains(&code), "{what}: {answer}");
        assert!(!answer.to_string().contains(CANARY), "{what}: {answer}");
        let (status, answer) = post_json(
            router,
            IMPORT,
            json!({ "content": base64(&bytes), "file_name": name, "entries": [0] }),
        )
        .await;
        assert!(status.is_client_error(), "{what}: {status} {answer}");
        assert!(
            codes.contains(&answer["code"].as_str().unwrap_or_default()),
            "{what}: {answer}"
        );
    }
    let (_, accounts) = get_json(router, "/api/v1/accounts").await;
    assert_eq!(accounts, json!([]));
    assert!(!logs.text().contains(CANARY), "the file reached a log line");
}
