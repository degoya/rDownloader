//! The credentials a full backup carries beside its settings bundle, by the reference the
//! database copy names them by (RD-1720-05): notification targets, remote logins, object storage,
//! sign-ins, link secrets, and whatever a later version keeps in the vault.
//!
//! Sealed under the backup key like the bundle's own, inside the sealed archive. What stays out is
//! `rd_db::copy_references::LEFT_OUT`, the second factor above all: neither its value nor its
//! reference gets here. A restore puts a value back under the reference it had, so nothing that
//! names it has to change: no JSON document, and no seal made over it (`rd_notify::seal_executable`).
//! Only where that reference is taken here by something else does the copy get a new one.

use std::collections::BTreeMap;
use std::path::Path;

use rd_backup::BackupKey;
use rd_db::copy_references;
use rd_db::restore_copy::{self, BUNDLED_SECRET_COLUMNS, CopyColumn, CopyUpdate};
use secrecy::ExposeSecret as _;
use serde::{Deserialize, Serialize};

use crate::restore_checks::Findings;
use crate::settings_backup_crypto::{
    EncryptedSecrets, decrypt_secrets_with_key, encrypt_secrets_with_key,
};
use crate::{ApiError, AppState};

/// The part as it lies in the archive.
#[derive(Deserialize, Serialize)]
pub(crate) struct CredentialsPart {
    /// Names of the accesses by kind, for the preview.
    #[serde(default)]
    pub(crate) names: BTreeMap<String, Vec<String>>,
    /// Whether signing in asked for a second factor; the factor itself is not here.
    #[serde(default)]
    pub(crate) second_factor: bool,
    /// Vault reference to value, sealed.
    secrets: EncryptedSecrets,
}

/// Seals the credentials of a copy out of this service's vault.
pub(crate) struct Sealer {
    state: AppState,
    key: BackupKey,
}

impl Sealer {
    pub(crate) fn new(state: &AppState, key: &BackupKey) -> anyhow::Result<Self> {
        Ok(Self {
            state: state.clone(),
            key: BackupKey::from_stored(key.key_bytes(), &key.salt())?,
        })
    }
}

#[async_trait::async_trait]
impl rd_backup::SealCredentials for Sealer {
    async fn seal(&self, copy: &Path) -> anyhow::Result<(Vec<u8>, u64)> {
        let mut values = BTreeMap::new();
        let mut unreadable = 0;
        for (reference, places) in copy_references::references(copy).await? {
            match self.state.secrets.get(&reference).await {
                Ok(value) => {
                    values.insert(reference, value.expose_secret().to_owned());
                }
                // Said by its place, never by its reference or value.
                Err(error) => {
                    unreadable += 1;
                    tracing::warn!(%error, ?places, "a credential could not be read for the backup");
                }
            }
        }
        let part = CredentialsPart {
            names: copy_references::access_names(copy).await?,
            second_factor: copy_references::has_second_factor(copy).await?,
            secrets: encrypt_secrets_with_key(&self.key, &values)
                .map_err(|error| anyhow::anyhow!("seal the credentials: {}", error.message()))?,
        };
        Ok((serde_json::to_vec_pretty(&part)?, unreadable))
    }
}

/// The values an unpacked archive carries, by reference; none for one made before 1.72.
pub(crate) async fn values_of(
    folder: &Path,
    key: &BackupKey,
) -> Result<BTreeMap<String, String>, ApiError> {
    let path = folder.join(rd_backup::manifest::CREDENTIALS_PART);
    let bytes = match tokio::fs::read(&path).await {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(BTreeMap::new()),
        Err(error) => return Err(anyhow::Error::from(error).into()),
    };
    let part: CredentialsPart = serde_json::from_slice(&bytes).map_err(|error| {
        ApiError::unprocessable("backup.restore_settings_unreadable", error.to_string())
    })?;
    decrypt_secrets_with_key(key, &part.secrets)
}

/// Gives every reference of the copy its value again, except those the settings bundle's columns
/// name, which `restore_checks::credentials` matches by row. With `mint` off it only counts.
pub(crate) async fn restore(
    state: &AppState,
    copy: &Path,
    values: &BTreeMap<String, String>,
    mint: bool,
    minted: &mut Vec<String>,
    findings: &mut Findings,
) -> Result<(), ApiError> {
    let taken: std::collections::BTreeSet<String> = state
        .secrets
        .stored_references()
        .await?
        .into_iter()
        .collect();
    let mut replacements = BTreeMap::new();
    let (mut missing, mut missing_count) = (Vec::new(), 0);
    for (reference, places) in copy_references::references(copy).await? {
        let bundled = |(table, column): &(String, String)| {
            BUNDLED_SECRET_COLUMNS
                .iter()
                .any(|known| known.table == table && known.column == column)
        };
        if places.iter().all(bundled) {
            continue;
        }
        let here = state.secrets.get(&reference).await;
        let Some(value) = values.get(&reference).filter(|value| !value.is_empty()) else {
            if here.is_err() {
                missing_count += 1;
                missing.extend(
                    places
                        .iter()
                        .map(|(table, column)| format!("{table}.{column}")),
                );
            }
            continue;
        };
        findings.restored_credentials += 1;
        if !mint || here.is_ok_and(|here| here.expose_secret() == value) {
            continue;
        }
        if taken.contains(&reference) {
            // Something else lies under it, or something this vault cannot open: not ours to
            // overwrite while the restore can still be taken back.
            let fresh = state.secrets.put_string(value.clone()).await?;
            minted.push(fresh.clone());
            replacements.insert(reference, fresh);
        } else {
            // Named before it is written, so whatever stops the restore takes it out again.
            minted.push(reference.clone());
            state
                .secrets
                .put_at(&reference, value.clone().into())
                .await?;
        }
    }
    missing.dedup();
    findings.warn("backup.restore_secret_unavailable", missing_count, missing);
    if !replacements.is_empty() {
        reseal_programs(copy, &replacements).await?;
        copy_references::replace(copy, &replacements).await?;
    }
    Ok(())
}

const TARGET_CONFIG: CopyColumn = CopyColumn {
    table: "notification_targets",
    column: "config_json",
    key: "id",
};
const TARGET_SECRET: CopyColumn = CopyColumn {
    table: "notification_targets",
    column: "secret_ref",
    key: "id",
};

/// Seals the program path of a target again whose reference changes: the seal is made over it, and
/// one that held must hold afterwards. One that did not stays broken.
async fn reseal_programs(
    copy: &Path,
    replacements: &BTreeMap<String, String>,
) -> Result<(), ApiError> {
    let mut cells = restore_copy::read_cells(copy, &[TARGET_CONFIG, TARGET_SECRET]).await?;
    let references = cells.pop().unwrap_or_default();
    let configs = cells.pop().unwrap_or_default();
    let mut updates = Vec::new();
    for cell in references {
        let Some(fresh) = replacements.get(&cell.value) else {
            continue;
        };
        let Some(mut config) = configs
            .iter()
            .find(|config| config.key == cell.key)
            .and_then(|config| serde_json::from_str::<serde_json::Value>(&config.value).ok())
        else {
            continue;
        };
        if rd_notify::reseal_executable(&mut config, &cell.value, fresh) {
            updates.push(CopyUpdate {
                column: TARGET_CONFIG,
                key: cell.key,
                value: Some(config.to_string()),
            });
        }
    }
    restore_copy::apply_updates(copy, &updates).await?;
    Ok(())
}
