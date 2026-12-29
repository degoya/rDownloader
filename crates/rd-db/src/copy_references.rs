//! Every vault reference a database copy names, wherever it stands, for the full backup and its
//! restore (RD-1720-05).
//!
//! The settings bundle inside an archive carries the credentials somebody wrote a line for. An
//! installation holds more: notification targets, remote logins, object storage, sign-ins, and
//! references inside JSON documents such as the settings. A full backup carries the value of every
//! reference its own copy names, found the way the sweep at start finds them (`crate::vault_sweep`),
//! so a column added later is in the backup without a list naming it.
//!
//! **What stays out is a list**: [`LEFT_OUT`], each column with its reason.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use anyhow::{Context, Result};
use sqlx::{Connection as _, SqliteConnection};

use crate::restore_copy::{open_read_only, open_writable};
use crate::vault_sweep::{each_reference, quoted};

/// The columns whose values no backup carries, and why.
pub const LEFT_OUT: &[(&str, &str, &str)] = &[
    (
        "mfa_credentials",
        "material_ref",
        "the second factor: with it, whoever has a backup and its passphrase could also sign in",
    ),
    (
        "backup_config",
        "key_ref",
        "the backup's own key: a restore derives it from the passphrase",
    ),
];

/// Each reference the copy names, with the `(table, column)` places that name it. A reference a
/// [`LEFT_OUT`] column names is not in it, wherever else it stands. Read-only.
///
/// # Errors
///
/// When the copy cannot be read.
pub async fn references(copy: &Path) -> Result<BTreeMap<String, BTreeSet<(String, String)>>> {
    let mut connection = open_read_only(copy).await?;
    let mut found: BTreeMap<String, BTreeSet<(String, String)>> = BTreeMap::new();
    let read = each_reference(&mut connection, |table, column, reference| {
        found
            .entry(reference)
            .or_default()
            .insert((table.to_owned(), column.to_owned()));
    })
    .await;
    crate::helpers::close_quietly(connection).await;
    read?;
    found.retain(|_, places| {
        !places.iter().any(|(table, column)| {
            LEFT_OUT
                .iter()
                .any(|(left_table, left_column, _)| table == left_table && column == left_column)
        })
    });
    Ok(found)
}

/// Puts another reference in the place of each key of `replacements`, in every text cell of the
/// copy, in one transaction.
///
/// # Errors
///
/// When a table cannot be read or written; nothing is changed then.
pub async fn replace(copy: &Path, replacements: &BTreeMap<String, String>) -> Result<()> {
    if replacements.is_empty() {
        return Ok(());
    }
    let mut connection = open_writable(copy).await?;
    let mut places = BTreeSet::new();
    each_reference(&mut connection, |table, column, reference| {
        if replacements.contains_key(&reference) {
            places.insert((table.to_owned(), column.to_owned(), reference));
        }
    })
    .await?;
    let mut transaction = connection.begin().await?;
    for (table, column, reference) in &places {
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "UPDATE {table} SET {column} = replace({column}, ?1, ?2) \
             WHERE typeof({column}) = 'text' AND instr({column}, ?1) > 0",
            table = quoted(table),
            column = quoted(column),
        )))
        .bind(reference)
        .bind(&replacements[reference])
        .execute(&mut *transaction)
        .await
        .with_context(|| format!("replace a reference in {table}.{column}"))?;
    }
    transaction.commit().await?;
    crate::helpers::close_quietly(connection).await;
    Ok(())
}

/// The names of the accesses a copy holds beside those of the settings bundle, by kind, for the
/// preview of a restore: what the person called them, never a value, host or user name.
///
/// # Errors
///
/// When a table cannot be read.
pub async fn access_names(copy: &Path) -> Result<BTreeMap<String, Vec<String>>> {
    const KINDS: [(&str, &str); 4] = [
        (
            "notification_target",
            "SELECT name FROM notification_targets ORDER BY name, id",
        ),
        (
            "remote_credential",
            "SELECT name FROM remote_credentials ORDER BY name, id",
        ),
        (
            "object_storage",
            "SELECT name FROM object_storage_profiles ORDER BY name, id",
        ),
        (
            "sign_in",
            "SELECT a.label FROM auth_flows f JOIN accounts a ON a.id = f.account_id \
             WHERE f.access_ref IS NOT NULL OR f.refresh_ref IS NOT NULL OR f.key_ref IS NOT NULL \
             ORDER BY a.label, a.id",
        ),
    ];
    let mut connection = open_read_only(copy).await?;
    let mut names = BTreeMap::new();
    for (kind, statement) in KINDS {
        let rows: Vec<String> = sqlx::query_scalar(statement)
            .fetch_all(&mut connection)
            .await
            .with_context(|| format!("read the names of {kind}"))?;
        if !rows.is_empty() {
            names.insert(kind.to_owned(), rows);
        }
    }
    crate::helpers::close_quietly(connection).await;
    Ok(names)
}

/// Whether signing in to the copy's installation asked for a second factor or took a passkey.
///
/// # Errors
///
/// When the table cannot be read.
pub async fn has_second_factor(copy: &Path) -> Result<bool> {
    let mut connection = open_read_only(copy).await?;
    let count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM mfa_credentials WHERE confirmed_at IS NOT NULL")
            .fetch_one(&mut connection)
            .await
            .context("count the second factors")?;
    crate::helpers::close_quietly(connection).await;
    Ok(count > 0)
}

/// The settings key that says a restore had to leave a second factor behind.
pub const SECOND_FACTOR_LOST: &str = "mfa.lost_in_restore";

/// Takes the second factors with these ids out of the copy, whose material is not there, and
/// notes it under [`SECOND_FACTOR_LOST`]. Without an authenticator app left the recovery codes
/// go too: they stand in for one.
///
/// # Errors
///
/// When the copy cannot be written.
pub async fn drop_second_factors(copy: &Path, ids: &[String]) -> Result<()> {
    if ids.is_empty() {
        return Ok(());
    }
    let mut connection = open_writable(copy).await?;
    let mut transaction = connection.begin().await?;
    let mut in_use = false;
    for id in ids {
        let confirmed: Option<Option<String>> =
            sqlx::query_scalar("DELETE FROM mfa_credentials WHERE id = ? RETURNING confirmed_at")
                .bind(id)
                .fetch_optional(&mut *transaction)
                .await
                .context("remove a second factor")?;
        in_use |= confirmed.flatten().is_some();
    }
    sqlx::query(
        "DELETE FROM mfa_recovery_codes \
         WHERE NOT EXISTS (SELECT 1 FROM mfa_credentials WHERE kind = 'totp')",
    )
    .execute(&mut *transaction)
    .await
    .context("remove the recovery codes")?;
    if in_use {
        write_setting(&mut transaction, SECOND_FACTOR_LOST, &true.into()).await?;
    }
    transaction.commit().await?;
    crate::helpers::close_quietly(connection).await;
    Ok(())
}

/// Whether the copy has the settings key `key`.
///
/// # Errors
///
/// When the copy cannot be read.
pub async fn has_setting(copy: &Path, key: &str) -> Result<bool> {
    let mut connection = open_read_only(copy).await?;
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM settings WHERE key = ?")
        .bind(key)
        .fetch_one(&mut connection)
        .await
        .with_context(|| format!("look for {key} in the copy"))?;
    crate::helpers::close_quietly(connection).await;
    Ok(count > 0)
}

/// Sets the settings key `key` of the copy.
///
/// # Errors
///
/// When the copy cannot be written.
pub async fn set_setting(copy: &Path, key: &str, value: &serde_json::Value) -> Result<()> {
    let mut connection = open_writable(copy).await?;
    write_setting(&mut connection, key, value).await?;
    crate::helpers::close_quietly(connection).await;
    Ok(())
}

/// Signs everybody out of the copy: a session of the backed-up installation is none here. The
/// notice of a copied session goes with them.
///
/// # Errors
///
/// When the copy cannot be written.
pub async fn drop_sessions(copy: &Path) -> Result<()> {
    let mut connection = open_writable(copy).await?;
    sqlx::query("DELETE FROM sessions")
        .execute(&mut connection)
        .await
        .context("remove the sessions of the copy")?;
    sqlx::query("DELETE FROM settings WHERE key = 'auth.copied_session'")
        .execute(&mut connection)
        .await
        .context("remove the session notice of the copy")?;
    crate::helpers::close_quietly(connection).await;
    Ok(())
}

/// Takes the plugin signing keys with these ids out of the copy.
///
/// # Errors
///
/// When the copy cannot be written.
pub async fn drop_trusted_keys(copy: &Path, ids: &[String]) -> Result<()> {
    if ids.is_empty() {
        return Ok(());
    }
    let mut connection = open_writable(copy).await?;
    for id in ids {
        sqlx::query("DELETE FROM plugin_trusted_keys WHERE key_id = ?")
            .bind(id)
            .execute(&mut connection)
            .await
            .context("remove a plugin signing key of the copy")?;
    }
    crate::helpers::close_quietly(connection).await;
    Ok(())
}

async fn write_setting(
    connection: &mut SqliteConnection,
    key: &str,
    value: &serde_json::Value,
) -> Result<()> {
    sqlx::query(
        "INSERT INTO settings (key, value_json, updated_at) VALUES (?, ?, ?) \
         ON CONFLICT(key) DO UPDATE SET value_json = excluded.value_json, \
         updated_at = excluded.updated_at",
    )
    .bind(key)
    .bind(value.to_string())
    .bind(rd_core::Timestamp::now().to_rfc3339())
    .execute(connection)
    .await
    .with_context(|| format!("set {key} in the copy"))?;
    Ok(())
}

/// Adds the plugin packages and signing keys withdrawn here to those the copy knows: a restore
/// must not bring back what this installation learned to refuse.
///
/// # Errors
///
/// When the copy cannot be written.
pub async fn keep_withdrawals(
    copy: &Path,
    digests: &[crate::PluginDigestRevocation],
    keys: &[crate::PluginWithdrawnKey],
) -> Result<()> {
    if digests.is_empty() && keys.is_empty() {
        return Ok(());
    }
    let mut connection = open_writable(copy).await?;
    let mut transaction = connection.begin().await?;
    for entry in digests {
        sqlx::query(
            "INSERT OR IGNORE INTO plugin_digest_revocations \
             (digest, plugin_id, plugin_name, version, reason, revoked_at) \
             VALUES (?, ?, ?, ?, ?, ?)",
        )
        .bind(&entry.digest)
        .bind(&entry.plugin_id)
        .bind(&entry.plugin_name)
        .bind(&entry.version)
        .bind(&entry.reason)
        .bind(&entry.revoked_at)
        .execute(&mut *transaction)
        .await
        .context("keep a withdrawn plugin package")?;
    }
    for key in keys {
        sqlx::query(
            "INSERT OR IGNORE INTO plugin_withdrawn_keys \
             (fingerprint, key_id, repository_id, withdrawn_at) VALUES (?, ?, ?, ?)",
        )
        .bind(&key.fingerprint)
        .bind(&key.key_id)
        .bind(&key.repository_id)
        .bind(&key.withdrawn_at)
        .execute(&mut *transaction)
        .await
        .context("keep a withdrawn plugin signing key")?;
        // As the withdrawal itself does: a withdrawn key is not a trusted one either.
        sqlx::query("DELETE FROM plugin_trusted_keys WHERE key_id = ? AND fingerprint = ?")
            .bind(&key.key_id)
            .bind(&key.fingerprint)
            .execute(&mut *transaction)
            .await
            .context("take back the trust in a withdrawn plugin signing key")?;
    }
    transaction.commit().await?;
    crate::helpers::close_quietly(connection).await;
    Ok(())
}
