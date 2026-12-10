//! The fixtures the database binary's modules share, each once (RD-1560-35). The crash binary
//! `archive_password_crash` takes this file too, by path, for the vault it opens and counts.
#![allow(
    dead_code,
    reason = "the crash binary that includes this file uses only the vault fixtures"
)]

use std::path::Path;

use rd_core::AccountId;
use rd_db::{Database, NewAccount};

/// The test database in `directory`, with its file vault in `secrets/` beside it.
pub(crate) async fn open(directory: &Path) -> Database {
    let database = rd_testkit::temp_database(directory).await;
    database
        .install_file_vault(directory.join("secrets"))
        .await
        .expect("vault");
    database
}

/// Encrypted entries in the vault, the master key not counted.
pub(crate) fn vault_entries(directory: &Path) -> usize {
    std::fs::read_dir(directory.join("secrets")).map_or(0, |entries| {
        entries
            .filter_map(Result::ok)
            .filter(|entry| entry.file_name().to_string_lossy().ends_with(".secret"))
            .count()
    })
}

/// A plain enabled account of the `demo` provider, without credentials.
pub(crate) async fn account(database: &Database) -> AccountId {
    database
        .create_account(NewAccount {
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
        .expect("account")
        .id
}
