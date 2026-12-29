//! RD-1720-05: a full backup restored on a fresh installation leaves it as the old one was. The
//! plugins with their switches, and every credential: also the ones the settings bundle does not
//! carry. A package goes through the check of an install first, and what does not pass stays out
//! and is named. The second factor is the one thing that does not come along.

use axum::http::StatusCode;
use rd_backup::restore::cutover::{self, Cutover, Layout};
use rd_db::copy_references::SECOND_FACTOR_LOST;
use secrecy::ExposeSecret as _;
use serde_json::{Value, json};

use crate::common::{self, Harness};
use crate::full_restore::{PASSPHRASE, backed_up};

const KEPT: &str = "019d0000-0000-7000-8000-000000172001";
const OFF: &str = "019d0000-0000-7000-8000-000000172002";
const STRANGER: &str = "019d0000-0000-7000-8000-000000172003";
const WITHDRAWN: &str = "019d0000-0000-7000-8000-000000172004";
const LOCAL: &str = "019d0000-0000-7000-8000-000000172005";
/// A plugin that came with the program and was removed on the old installation.
const REMOVED: &str = "019d0000-0000-7000-8000-000000172006";
const APPRISE: &str = "tgram://token-canary/chat";
const LOGIN: &str = "remote-login-canary";
const BUCKET: &str = "bucket-secret-canary";
const REFRESH: &str = "refresh-token-canary";
const FACTOR: &str = "second-factor-canary";
const CANARIES: [&str; 5] = [APPRISE, LOGIN, BUCKET, REFRESH, FACTOR];

struct Author {
    key: rd_plugin_host::GeneratedKey,
    id: &'static str,
}

fn author(id: &'static str) -> Author {
    Author {
        key: rd_plugin_host::generate_signing_key(),
        id,
    }
}

fn package(author: &Author, id: &str, name: &str) -> Vec<u8> {
    let slug = name.to_lowercase();
    let manifest = format!(
        r#"manifest_version = 3
plugin_type = "resolver"
api_version = "0.12.0"
id = "{id}"
name = "{name}"
version = "1.0.0"
key_id = "{key_id}"
public_key = "{public_key}"
max_concurrent_downloads = 1

[capabilities.net_http]
domains = ["{slug}.test"]

[metadata]
description = "A plugin of the restore test"
author = "Fixture Author"

[provider]
slug = "{slug}"
kind = "hoster"
credentials = "api_key"
"#,
        key_id = author.id,
        public_key = author.key.public_base64,
    );
    rd_plugin_host::package_plugin(
        manifest.as_bytes(),
        b"\0asm\x0d\0\x01\0",
        &[],
        Some(&author.key.signing_key),
    )
    .expect("package")
}

/// Installs a package whose author this installation trusts; for good, or only while it runs.
async fn install(harness: &Harness, author: &Author, id: &str, name: &str, for_good: bool) {
    let plugins = &harness.state.admin.plugins;
    plugins
        .verifier()
        .trust_key_base64(author.id.to_owned(), &author.key.public_base64)
        .expect("trust");
    if for_good {
        harness
            .database
            .trust_plugin_key(rd_db::NewPluginTrustedKey {
                key_id: author.id.to_owned(),
                public_key: author.key.public_base64.clone(),
                fingerprint: rd_plugin_host::key_fingerprint(
                    &author.key.signing_key.verifying_key(),
                ),
                plugin_name: Some(name.to_owned()),
            })
            .await
            .expect("keep the trust");
    }
    plugins
        .install_bytes(package(author, id, name))
        .await
        .expect("install");
}

async fn created(harness: &Harness, uri: &str, body: Value) -> Value {
    let (status, body) = common::post_json(&harness.router, uri, body).await;
    assert_eq!(status, StatusCode::CREATED, "{uri}: {body}");
    body
}

/// Every access the settings bundle does not carry, through the routes a person uses where there
/// is one that asks no outside service.
async fn give_accesses(harness: &Harness) {
    created(
        harness,
        "/api/v1/notifications/targets",
        json!({
            "name": "Phone",
            "kind": "apprise",
            "endpoint": "tgram",
            "config": { "executable": "/opt/apprise/bin/apprise" },
            "secret": APPRISE,
        }),
    )
    .await;
    created(
        harness,
        "/api/v1/remote-credentials",
        json!({
            "name": "NAS",
            "protocol": "sftp",
            "host": "nas.example",
            "port": 22,
            "username": "user",
            "auth_mode": "password",
            "secret": LOGIN,
        }),
    )
    .await;
    created(
        harness,
        "/api/v1/object-storage/profiles",
        json!({
            "name": "Archive",
            "provider": "s3",
            "endpoint": "https://minio.example",
            "region": "us-east-1",
            "bucket": "media-bucket",
            "credential_source": "static",
            "access_key_id": "AKIDEXAMPLE",
            "secret_access_key": BUCKET,
        }),
    )
    .await;
    let account = harness
        .database
        .create_account(rd_db::NewAccount {
            provider: "demo".to_owned(),
            label: "Demo".to_owned(),
            username: None,
            credential_mode: None,
            secret_ref: None,
            cookie_ref: None,
            proxy_profile_id: None,
            enabled: true,
        })
        .await
        .expect("account");
    let refresh = put(harness, REFRESH).await;
    harness
        .database
        .upsert_auth_flow(rd_db::UpsertAuthFlow {
            account_id: account.id,
            plugin_id: KEPT.to_owned(),
            state: rd_core::AuthFlowState::Authorized,
            verification_url: None,
            user_code: None,
            expires_at: None,
            next_poll_at: None,
            message: None,
            token_expires_at: None,
            refresh_ref: Some(refresh),
            access_ref: None,
            key_ref: None,
            callback_state: None,
            flow_state: None,
        })
        .await
        .expect("sign-in");
    let factor = rd_core::MfaCredentialId::new();
    harness
        .database
        .create_mfa_credential(
            factor,
            rd_core::MfaKind::Totp,
            "App".to_owned(),
            put(harness, FACTOR).await,
        )
        .await
        .expect("second factor");
    harness
        .database
        .confirm_mfa_credential(factor)
        .await
        .expect("confirm");
}

async fn put(harness: &Harness, value: &str) -> String {
    harness
        .secrets
        .put_string(value.to_owned())
        .await
        .expect("secret")
}

/// The values behind every reference the installation's database names.
async fn values(harness: &Harness) -> Vec<String> {
    let mut values = Vec::new();
    for reference in rd_db::copy_references::references(&harness.database_path)
        .await
        .expect("references")
        .keys()
    {
        if let Ok(value) = harness.secrets.get(reference).await {
            values.push(value.expose_secret().to_owned());
        }
    }
    values.sort();
    values
}

fn installed(directory: &std::path::Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(directory.join("plugins"))
        .into_iter()
        .flatten()
        .filter_map(|entry| Some(entry.ok()?.file_name().to_string_lossy().into_owned()))
        .collect();
    names.sort();
    names
}

fn problem<'a>(report: &'a Value, code: &str) -> &'a Value {
    report["problems"]
        .as_array()
        .expect("problems")
        .iter()
        .find(|problem| problem["code"] == code)
        .unwrap_or_else(|| panic!("no {code} in {report}"))
}

#[tokio::test]
async fn a_fresh_installation_is_the_old_one_after_the_restore() {
    let old_place = tempfile::tempdir().expect("tempdir");
    let old = common::test_harness(old_place.path()).await;
    let (trusted, stranger) = (author("trusted-v1"), author("stranger-v1"));
    install(&old, &trusted, KEPT, "Kept", true).await;
    install(&old, &trusted, OFF, "Off", true).await;
    install(&old, &trusted, WITHDRAWN, "Withdrawn", true).await;
    install(&old, &stranger, STRANGER, "Stranger", false).await;
    let (status, body) = common::patch_json(
        &old.router,
        "/api/v1/settings",
        json!({
            "disabled_plugins": [OFF, REMOVED],
            "interface_theme": "midnight",
            "interface_palette": "rose",
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    // Saving the settings switched the sign-in on, as they say.
    old.state.access.auth.set_disabled(true);
    give_accesses(&old).await;
    let (_, archive, _) = backed_up(&old, old_place.path()).await;
    let mut expected = values(&old).await;
    expected.retain(|value| value != FACTOR);
    assert!(
        expected.iter().any(|value| value == REFRESH),
        "{expected:?}"
    );

    // The fresh one has a plugin of its own and learned that one of the old ones was withdrawn.
    let place = tempfile::tempdir().expect("tempdir");
    let fresh = common::test_harness(place.path()).await;
    install(&fresh, &author("local-v1"), LOCAL, "Local", true).await;
    let digest = old
        .state
        .admin
        .plugins
        .installed_package_digest(WITHDRAWN, "1.0.0")
        .await
        .expect("digest")
        .expect("installed");
    fresh
        .database
        .revoke_plugin_digest(rd_db::NewPluginDigestRevocation {
            digest: rd_plugin_host::format_package_digest(&digest),
            plugin_id: None,
            plugin_name: None,
            version: None,
            reason: None,
        })
        .await
        .expect("withdraw");
    let source = json!({ "path": archive.display().to_string() });

    let (status, preview) = common::post_json(
        &fresh.router,
        "/api/v1/backups/restore/preview",
        json!({ "source": source, "passphrase": PASSPHRASE }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    assert_eq!(preview["plugins_included"], true);
    let listed: Vec<(&str, bool)> = preview["plugins"]
        .as_array()
        .expect("plugins")
        .iter()
        .map(|plugin| {
            (
                plugin["name"].as_str().expect("name"),
                plugin["enabled"].as_bool().expect("enabled"),
            )
        })
        .collect();
    assert_eq!(
        listed,
        [
            ("Kept", true),
            ("Off", false),
            ("Stranger", true),
            ("Withdrawn", true)
        ]
    );
    assert_eq!(
        preview["accesses"],
        json!([
            { "kind": "notification_target", "names": ["Phone"] },
            { "kind": "object_storage", "names": ["Archive"] },
            { "kind": "remote_credential", "names": ["NAS"] },
            { "kind": "sign_in", "names": ["Demo"] },
        ])
    );
    assert_eq!(preview["second_factor"], true);
    let shown = preview.to_string();
    for canary in CANARIES {
        assert!(!shown.contains(canary), "the preview shows {canary}");
    }

    let (status, staged) = common::post_json(
        &fresh.router,
        "/api/v1/backups/restore",
        json!({ "source": source, "passphrase": PASSPHRASE }),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{staged}");
    let report = &staged["report"];
    assert_eq!(report["counts"]["plugins"], 2, "{report}");
    assert_eq!(
        problem(report, "backup.restore_plugin_untrusted")["examples"],
        json!(["Stranger 1.0.0"])
    );
    assert_eq!(
        problem(report, "backup.restore_plugin_withdrawn")["examples"],
        json!(["Withdrawn 1.0.0"])
    );
    assert_eq!(
        problem(report, "backup.restore_mfa_unavailable")["count"],
        1
    );
    // Nothing of the running installation changed yet.
    assert_eq!(installed(place.path()), [LOCAL]);

    let layout = Layout::new(fresh.database.path()).with_plugins(&place.path().join("plugins"));
    fresh.database.close().await.expect("close");
    drop(fresh);
    let outcome = cutover::apply_pending(&layout).expect("start");
    assert!(matches!(outcome, Cutover::Switched(_)), "{outcome:?}");
    let restored = common::test_harness(place.path()).await;
    cutover::finish(&layout).expect("finish");

    assert_eq!(installed(place.path()), [KEPT, OFF]);
    let (_, settings) = common::get_json(&restored.router, "/api/v1/settings").await;
    assert_eq!(settings["disabled_plugins"], json!([OFF, REMOVED]));
    // The look every browser takes comes back with the rest (RD-1750-01).
    assert_eq!(settings["interface_theme"], "midnight");
    assert_eq!(settings["interface_palette"], "rose");
    let withdrawn = restored
        .database
        .list_plugin_digest_revocations()
        .await
        .expect("withdrawals");
    assert_eq!(withdrawn.len(), 1, "what was learned here is forgotten");
    // Every credential opens again, and the program path of the target is still an
    // administrator's.
    assert_eq!(values(&restored).await, expected);
    let target = &restored
        .database
        .list_notification_targets()
        .await
        .expect("targets")[0];
    let stored = (&target.config, target.secret_ref.as_deref());
    assert_eq!(
        rd_notify::check_executable(&target.config, Some(stored), false).ok(),
        Some(true),
        "the program path needs an administrator again: {}",
        target.config
    );
    // The second factor stayed behind: nobody is asked for one that cannot be answered.
    assert!(
        restored
            .database
            .list_mfa_credentials()
            .await
            .expect("factors")
            .is_empty()
    );
    assert_eq!(
        restored
            .database
            .get_setting(SECOND_FACTOR_LOST)
            .await
            .expect("note"),
        Some(json!(true))
    );
    let (_, status) = common::get_json(&restored.router, "/api/v1/setup/status").await;
    assert_eq!(status["second_factor_lost"], true, "{status}");
}

/// On the installation the backup was made on, everything it names is still there: nothing is
/// stored twice, and the second factor stays.
#[tokio::test]
async fn a_restore_on_the_same_installation_keeps_its_credentials_and_its_second_factor() {
    let place = tempfile::tempdir().expect("tempdir");
    let harness = common::test_harness(place.path()).await;
    give_accesses(&harness).await;
    let (run, _, _) = backed_up(&harness, place.path()).await;
    let before = harness.secrets.stored_references().await.expect("vault");

    let (status, staged) = common::post_json(
        &harness.router,
        "/api/v1/backups/restore",
        json!({ "source": { "run_id": run }, "passphrase": PASSPHRASE }),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{staged}");
    let copy = Layout::new(harness.database.path())
        .staged()
        .join(rd_backup::manifest::DATABASE_PART);
    assert!(
        rd_db::copy_references::has_second_factor(&copy)
            .await
            .expect("factors")
    );
    let after = harness.secrets.stored_references().await.expect("vault");
    let named = rd_db::copy_references::references(&copy)
        .await
        .expect("references");
    for column in ["notification_targets", "remote_credentials", "auth_flows"] {
        let reference = named
            .iter()
            .find(|(_, places)| places.iter().any(|(table, _)| table == column))
            .map(|(reference, _)| reference)
            .expect("reference");
        assert!(before.contains(reference), "{column} got a new reference");
    }
    let (status, _) = common::delete_json(&harness.router, "/api/v1/backups/restore").await;
    assert_eq!(status, StatusCode::OK);
    assert!(after.len() >= before.len());
    let left = harness.secrets.stored_references().await.expect("vault");
    assert_eq!(left.len(), before.len(), "a discarded restore left a value");
}
