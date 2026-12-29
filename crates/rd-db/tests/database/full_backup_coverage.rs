//! RD-1720-05: somebody decided about every table and every secret whether a full backup carries
//! it. The database goes in whole, so a table is carried by being there, and a credential by its
//! reference being found wherever it stands; what is decided here is that this is right for it.
//! A new table or a new column that may hold a secret turns these cases red until it has a line.

use std::collections::BTreeSet;

use rd_db::Database;
use rd_db::copy_references::LEFT_OUT;
use rd_db::restore_copy::{BUNDLED_SECRET_COLUMNS, UNBUNDLED_SECRET_COLUMNS};
use sqlx::Connection as _;

/// What the installation is and was told: a restore brings it back as it was.
const CARRIED: &[&str] = &[
    "accounts",
    "archive_password_sweep",
    "audit_records",
    "auth_flow_parts",
    "auth_flows",
    "auth_profiles",
    "automation_runs",
    "automation_versions",
    "automations",
    "backup_archives",
    "backup_config",
    "backup_destinations",
    "backup_run_destinations",
    "backup_runs",
    "backup_verifications",
    "bandwidth_budget_counters",
    "bandwidth_profiles",
    "bandwidth_windows",
    "capture_tokens",
    "categories",
    "category_rules",
    "chunks",
    "collector_batches",
    "collector_mirror_separations",
    "collector_packages",
    "collision_policies",
    "collision_prompts",
    "content_index",
    "download_history",
    "download_piece_hashes",
    "download_request_templates",
    "download_resolver_pins",
    "download_sources",
    "downloads",
    "events",
    "hoster_speed",
    "hotfolders",
    "indexers",
    "link_candidates",
    "link_filter_rules",
    "log_records",
    "notification_deliveries",
    "notification_notices",
    "notification_rules",
    "notification_targets",
    "nzb_files",
    "nzb_imports",
    "nzb_segments",
    "object_storage_profiles",
    "object_upload_parts",
    "object_uploads",
    "package_move_targets",
    "package_outputs",
    "package_speed_limits",
    "package_upload_folders",
    "packages",
    "plugin_digest_revocations",
    "plugin_executions",
    "plugin_repositories",
    "plugin_repository_installs",
    "plugin_transfers",
    "plugin_trusted_keys",
    "plugin_version_choices",
    "plugin_withdrawn_keys",
    "postprocess_steps",
    "proxy_profiles",
    "queue_stop_mark",
    "remote_credentials",
    "remote_jobs",
    "session_marks",
    "sessions",
    "settings",
    "site_rule_checks",
    "site_rule_switches",
    "site_rules",
    "ssh_known_hosts",
    "storage_operations",
    "storage_roots",
    "stream_channels",
    "stream_scheduled_runs",
    "stream_schedules",
    "subscription_cleared_items",
    "subscription_item_keys",
    "subscription_items",
    "subscription_runs",
    "subscriptions",
    "traffic_odometer",
    "transfer_stats",
    "transfer_totals",
    "transform_chunk_macs",
    "usenet_server_traffic",
    "usenet_servers",
    "web_push_keys",
    "web_push_subscriptions",
];

/// Tables whose rows come along and point at something that does not, each with what happens.
const CARRIED_WITHOUT_ITS_SUBJECT: &[(&str, &str)] = &[
    (
        "managed_tools",
        "the helper programs in `vendor/` are not in a backup: they are fetched again, and a row \
         without its file counts as not installed",
    ),
    (
        "tool_manifest_state",
        "how new the last tool list was: it keeps an older list from being accepted",
    ),
    (
        "mfa_credentials",
        "the second factor's material is not in a backup; the restore takes out a row whose \
         material is not on the machine and says so",
    ),
    (
        "mfa_recovery_codes",
        "digests only; they go with the last authenticator app",
    ),
];

/// Columns whose name sounds like a secret and that hold none, or only a digest of one.
const NO_SECRET: &[(&str, &str)] = &[
    ("accounts", "credential_mode"),
    ("auth_flows", "token_expires_at"),
    // The salt of the backup key; the archive's header has it in the clear as well.
    ("capture_tokens", "token_sha256"),
    ("object_storage_profiles", "credential_source"),
    ("session_marks", "token_sha256"),
    ("sessions", "token_sha256"),
    ("downloads", "remote_credential_id"),
    ("link_candidates", "remote_credential_id"),
    // The public half of a key somebody named.
    ("plugin_repositories", "public_key"),
    ("plugin_trusted_keys", "public_key"),
    ("web_push_keys", "public_key"),
    // Where archive passwords stood before they went into the vault (RD-190-04); the start
    // empties them, and what is left goes in with the encrypted copy.
    ("collector_packages", "password"),
    ("nzb_imports", "password"),
    ("packages", "password"),
    ("subscription_items", "password"),
];

const SOUNDS_SECRET: [&str; 6] = [
    "secret",
    "password",
    "token",
    "credential",
    "private",
    "public_key",
];

/// The columns of the current schema, by table.
async fn columns() -> Vec<(String, String)> {
    let directory = tempfile::tempdir().expect("tempdir");
    let path = directory.path().join("schema.sqlite");
    drop(Database::open(&path).await.expect("database"));
    let mut connection = sqlx::SqliteConnection::connect(&format!("sqlite://{}", path.display()))
        .await
        .expect("connect");
    sqlx::query_as(
        "SELECT m.name, p.name FROM sqlite_master m JOIN pragma_table_info(m.name) p \
         WHERE m.type = 'table' AND m.name NOT LIKE 'sqlite_%' AND m.name NOT LIKE '_sqlx_%'",
    )
    .fetch_all(&mut connection)
    .await
    .expect("schema")
}

#[tokio::test]
async fn every_table_is_decided() {
    let here: BTreeSet<String> = columns()
        .await
        .into_iter()
        .map(|(table, _)| table)
        .collect();
    let decided: BTreeSet<String> = CARRIED
        .iter()
        .copied()
        .chain(CARRIED_WITHOUT_ITS_SUBJECT.iter().map(|(table, _)| *table))
        .map(str::to_owned)
        .collect();
    let undecided: Vec<_> = here.difference(&decided).collect();
    assert!(
        undecided.is_empty(),
        "does a full backup bring these back as they were? Decide here: {undecided:?}"
    );
    let gone: Vec<_> = decided.difference(&here).collect();
    assert!(gone.is_empty(), "no such table any more: {gone:?}");
}

#[tokio::test]
async fn every_secret_is_carried_or_left_out_for_a_reason() {
    let here: BTreeSet<(String, String)> = columns()
        .await
        .into_iter()
        .filter(|(_, column)| {
            column.ends_with("_ref") || SOUNDS_SECRET.iter().any(|part| column.contains(part))
        })
        .collect();
    let left_out: Vec<(&str, &str)> = LEFT_OUT
        .iter()
        .map(|(table, column, reason)| {
            assert!(!reason.is_empty());
            (*table, *column)
        })
        .collect();
    let carried = BUNDLED_SECRET_COLUMNS
        .iter()
        .chain(UNBUNDLED_SECRET_COLUMNS)
        .map(|column| (column.table, column.column))
        .filter(|column| !left_out.contains(column));
    let decided: BTreeSet<(String, String)> = carried
        .chain(left_out.iter().copied())
        .chain(NO_SECRET.iter().copied())
        .map(|(table, column)| (table.to_owned(), column.to_owned()))
        .collect();
    let undecided: Vec<_> = here.difference(&decided).collect();
    assert!(
        undecided.is_empty(),
        "a credential the full backup carries, one it leaves out, or none? Name these in \
         restore_copy, copy_references::LEFT_OUT or here: {undecided:?}"
    );
    let gone: Vec<_> = decided.difference(&here).collect();
    assert!(gone.is_empty(), "no such column any more: {gone:?}");
}

/// What the two lists promise: a reference in every one of their columns is found in a copy, but
/// for the ones left out.
#[tokio::test]
async fn a_reference_left_out_is_not_found_wherever_else_it_stands() {
    let directory = tempfile::tempdir().expect("tempdir");
    let database = rd_testkit::temp_database(directory.path()).await;
    let vault = rd_secrets::SecretStore::open(directory.path().join("secrets"))
        .await
        .expect("vault");
    let factor = vault.put_string("factor".to_owned()).await.expect("put");
    let own = vault.put_string("own".to_owned()).await.expect("put");
    database
        .create_mfa_credential(
            rd_core::MfaCredentialId::new(),
            rd_core::MfaKind::Totp,
            "App".to_owned(),
            factor.clone(),
        )
        .await
        .expect("factor");
    database
        .set_setting(
            "somewhere".to_owned(),
            serde_json::json!({ "copied": factor, "nested": [{ "own": own }] }),
        )
        .await
        .expect("setting");
    let copy = directory.path().join("copy.sqlite3");
    database.snapshot_into(&copy).await.expect("copy");
    let found = rd_db::copy_references::references(&copy)
        .await
        .expect("references");
    let found: Vec<&str> = found.keys().map(String::as_str).collect();
    assert_eq!(found, [own.as_str()]);
}
