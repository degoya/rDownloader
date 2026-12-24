//! `rdownloader plugin keygen` and the keys `rdownloader plugin install` trusts (RD-1650-21).

use std::{
    path::Path,
    process::{Command, Output},
};

const EMPTY_COMPONENT: &[u8] = b"\0asm\x0d\0\x01\0";

/// Runs `rdownloader plugin …` with its database and plugin folder in `home`.
fn plugin(home: &Path, arguments: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_rdownloader"))
        .arg("plugin")
        .args(arguments)
        .env(
            "RDOWNLOADER_DATABASE",
            home.join("data/rdownloader.sqlite3"),
        )
        .env("RDOWNLOADER_PLUGIN_ROOT", home.join("plugins"))
        .output()
        .expect("run the program")
}

fn text(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

/// The rest of the line of `output` that starts with `label`.
fn value(output: &Output, label: &str) -> String {
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .find_map(|line| line.strip_prefix(label))
        .unwrap_or_else(|| panic!("no {label:?} in {}", text(output)))
        .trim()
        .to_owned()
}

/// A package of a fixture plugin, signed by `key` under `key_id`; its path as text.
fn package(home: &Path, key: &rd_plugin_host::GeneratedKey, key_id: &str) -> String {
    let manifest = format!(
        r#"manifest_version = 3
plugin_type = "resolver"
api_version = "0.12.0"
id = "019d0000-0000-7000-8000-0000016502a1"
name = "Key fixture"
version = "1.0.0"
key_id = "{key_id}"
public_key = "{public_key}"
max_concurrent_downloads = 1

[capabilities.net_http]
domains = ["example.test"]

[metadata]
description = "A package whose key is confirmed or not"
author = "Fixture Author"

[provider]
slug = "keyfixture"
kind = "hoster"
credentials = "api_key"
"#,
        public_key = key.public_base64,
    );
    let bytes = rd_plugin_host::package_plugin(
        manifest.as_bytes(),
        EMPTY_COMPONENT,
        &[],
        Some(&key.signing_key),
    )
    .expect("package");
    let path = home.join("fixture.rdplug");
    std::fs::write(&path, bytes).expect("write the package");
    path.to_str().expect("a UTF-8 path").to_owned()
}

/// A key confirmed on this installation signs an installable package until it is revoked, also
/// while the service holds the database open.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_confirmed_key_installs_until_it_is_revoked() {
    let home = tempfile::tempdir().expect("temporary directory");
    let home = home.path();
    let key = rd_plugin_host::generate_signing_key();
    let package = package(home, &key, "fixture-author-v1");
    // The service's own handle, open throughout.
    let service = rd_db::Database::open(home.join("data/rdownloader.sqlite3"))
        .await
        .expect("database");

    let unknown = plugin(home, &["install", &package]);
    assert!(!unknown.status.success(), "{}", text(&unknown));
    assert!(
        text(&unknown).contains("untrusted key"),
        "{}",
        text(&unknown)
    );

    let trusted = plugin(
        home,
        &["keys", "trust", "--from-package", &package, "--yes"],
    );
    assert!(trusted.status.success(), "{}", text(&trusted));
    let installed = plugin(home, &["install", &package]);
    assert!(installed.status.success(), "{}", text(&installed));

    let revoked = plugin(home, &["keys", "revoke", "fixture-author-v1"]);
    assert!(revoked.status.success(), "{}", text(&revoked));
    let refused = plugin(home, &["install", &package]);
    assert!(!refused.status.success(), "{}", text(&refused));
    assert!(
        text(&refused).contains("untrusted key"),
        "{}",
        text(&refused)
    );
    drop(service);
}

/// What was withdrawn here is refused at the install as at the next start, whoever's key is
/// trusted.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_withdrawn_key_does_not_install() {
    let home = tempfile::tempdir().expect("temporary directory");
    let home = home.path();
    let key = rd_plugin_host::generate_signing_key();
    let package = package(home, &key, "fixture-author-v1");
    let trust = format!("fixture-author-v1={}", key.public_base64);
    let service = rd_db::Database::open(home.join("data/rdownloader.sqlite3"))
        .await
        .expect("database");
    service
        .withdraw_plugin_key(rd_db::PluginWithdrawnKey {
            fingerprint: rd_sign::key_fingerprint(&key.signing_key.verifying_key()),
            key_id: "fixture-author-v1".to_owned(),
            repository_id: "official".to_owned(),
            withdrawn_at: "2026-12-23T00:00:00Z".to_owned(),
        })
        .await
        .expect("withdraw");
    drop(service);

    let refused = plugin(home, &["install", &package, "--trusted-key", &trust]);
    assert!(!refused.status.success(), "{}", text(&refused));
}

/// Without a database nothing is confirmed, and asking creates none.
#[test]
fn an_install_without_a_database_trusts_no_key_and_creates_none() {
    let home = tempfile::tempdir().expect("temporary directory");
    let home = home.path();
    let key = rd_plugin_host::generate_signing_key();
    let package = package(home, &key, "fixture-author-v1");
    let refused = plugin(home, &["install", &package]);
    assert!(!refused.status.success(), "{}", text(&refused));
    assert!(
        text(&refused).contains("untrusted key"),
        "{}",
        text(&refused)
    );
    assert!(!home.join("data").exists(), "a database was created");
}

/// The printed id is the new key's own, and what is printed for `--trusted-key` works there.
#[test]
fn keygen_prints_the_id_of_the_key_it_made() {
    let home = tempfile::tempdir().expect("temporary directory");
    let home = home.path();
    let output = home.join("keys");
    let made = plugin(
        home,
        &["keygen", "--output", output.to_str().expect("path")],
    );
    assert!(made.status.success(), "{}", text(&made));
    let key_id = value(&made, "key id:");
    let public = std::fs::read_to_string(output.join("rdownloader-plugin.pub")).expect("public");
    let fingerprint =
        rd_sign::key_fingerprint(&rd_sign::decode_public_key(&public).expect("public key"));
    assert_eq!(key_id, format!("plugin-{}", &fingerprint[..12]));
    assert_eq!(
        value(&made, "trust flag:"),
        format!("--trusted-key {key_id}={}", public.trim())
    );

    let pem = std::fs::read_to_string(output.join("rdownloader-plugin.key")).expect("private");
    let key = rd_plugin_host::GeneratedKey {
        signing_key: rd_plugin_host::load_signing_key_pem(&pem).expect("private key"),
        private_pem: pem,
        public_base64: public.trim().to_owned(),
    };
    let package = package(home, &key, &key_id);
    let flag = format!("{key_id}={}", public.trim());
    let installed = plugin(home, &["install", &package, "--trusted-key", &flag]);
    assert!(installed.status.success(), "{}", text(&installed));
}

/// No role hands out the id of a key this build carries.
#[test]
fn every_role_gets_an_id_of_its_own() {
    let home = tempfile::tempdir().expect("temporary directory");
    let output = home.path().join("keys");
    for role in ["plugin", "release", "tool-manifest", "repository"] {
        let made = plugin(
            home.path(),
            &[
                "keygen",
                "--role",
                role,
                "--output",
                output.to_str().expect("path"),
            ],
        );
        assert!(made.status.success(), "{}", text(&made));
        let key_id = value(&made, "key id:");
        assert!(key_id.starts_with(&format!("{role}-")), "{key_id}");
        assert!(
            rd_sign::EMBEDDED_KEYS
                .iter()
                .all(|key| key.key_id != key_id),
            "{key_id}"
        );
    }
}
