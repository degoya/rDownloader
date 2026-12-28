//! The plugin packages of an unpacked copy (RD-1720-05): judged as an install judges them, by the
//! trust the restored installation will have, and out of the restore when they do not pass.
//!
//! That trust is what is built into this program and given on its command line, and the keys the
//! backup confirmed; the keys confirmed only here go with the database they are in. Withdrawals add
//! up: what this installation learned to refuse stays refused, whatever the backup knew, and the
//! copy is told so, since every start judges the packages again.

use rd_db::{copy_references, snapshot};
use rd_plugin_host::{BackupPackage, BackupVerdict, PluginVerifier, judge_backup_packages};

use super::*;

/// Takes what does not pass out of `folder/plugins` and says why; answers with what is left.
pub(super) async fn settle(
    state: &AppState,
    folder: &Path,
    manifest: &rd_backup::Manifest,
    findings: &mut Findings,
) -> Result<usize, ApiError> {
    let copy = folder.join(DATABASE_PART);
    copy_references::keep_withdrawals(
        &copy,
        &state.database.list_plugin_digest_revocations().await?,
        &state.database.list_plugin_withdrawn_keys().await?,
    )
    .await?;
    if !manifest.plugins_included {
        findings.warn("backup.restore_plugins_absent", 1, Vec::new());
        return Ok(0);
    }
    let root = folder.join(rd_backup::manifest::PLUGINS_PREFIX);
    // There even when the backup had no plugin: that is what the switch puts in place then.
    tokio::fs::create_dir_all(&root)
        .await
        .map_err(anyhow::Error::from)?;
    let (verifier, taken) = verifier_of(state, &copy).await?;
    copy_references::drop_trusted_keys(&copy, &taken).await?;
    findings.warn("backup.restore_trust_refused", taken.len(), taken);
    let packages = {
        let root = root.clone();
        tokio::task::spawn_blocking(move || judge_backup_packages(&root, &verifier))
            .await
            .map_err(anyhow::Error::from)??
    };
    let mut kept = 0;
    for package in &packages {
        match package.verdict {
            BackupVerdict::Accepted => kept += 1,
            // Not loaded by any start; it only shows that the plugin was installed.
            BackupVerdict::Incompatible => {}
            _ => {
                let folder = root.join(&package.folder);
                tokio::fs::remove_dir_all(&folder)
                    .await
                    .map_err(anyhow::Error::from)?;
                // The plugin's own folder too, unless another version of it is there.
                if let Some(plugin) = folder.parent()
                    && let Err(error) = tokio::fs::remove_dir(plugin).await
                {
                    tracing::debug!(%error, "another version of a refused plugin stays");
                }
            }
        }
    }
    for (verdict, code) in [
        (
            BackupVerdict::Incompatible,
            "backup.restore_plugin_incompatible",
        ),
        (BackupVerdict::Untrusted, "backup.restore_plugin_untrusted"),
        (BackupVerdict::Withdrawn, "backup.restore_plugin_withdrawn"),
        (BackupVerdict::Invalid, "backup.restore_plugin_invalid"),
    ] {
        let named: Vec<String> = packages
            .iter()
            .filter(|package| package.verdict == verdict)
            .map(|BackupPackage { name, version, .. }| format!("{name} {version}"))
            .collect();
        findings.warn(code, named.len(), named);
    }
    Ok(kept)
}

/// The verifier the start over the restored copy will have, and the ids under which the copy trusts
/// another key than this program does: those keys do not count.
async fn verifier_of(
    state: &AppState,
    copy: &Path,
) -> Result<(PluginVerifier, Vec<String>), ApiError> {
    let verifier = state.admin.plugins.verifier().detached()?;
    for key in state.database.list_plugin_trusted_keys().await? {
        // One that cannot be read was never added.
        if let Err(error) = verifier.revoke_key_base64(&key.key_id, &key.public_key) {
            tracing::debug!(%error, "a stored plugin signing key is unreadable");
        }
    }
    let tables = snapshot::read_tables(
        copy,
        &[
            "plugin_trusted_keys",
            "plugin_digest_revocations",
            "plugin_withdrawn_keys",
        ],
    )
    .await?;
    let texts = |table: &str, column: &str| -> Vec<String> {
        tables
            .get(table)
            .into_iter()
            .flatten()
            .filter_map(|row| row[column].as_str().map(str::to_owned))
            .collect()
    };
    let mut taken = Vec::new();
    for (id, key) in texts("plugin_trusted_keys", "key_id")
        .into_iter()
        .zip(texts("plugin_trusted_keys", "public_key"))
    {
        // The start skips a key it cannot read as well; its packages are then untrusted.
        match verifier.add_key_base64(id.clone(), &key) {
            Ok(true) => {}
            Ok(false) => taken.push(id),
            Err(error) => {
                tracing::warn!(%error, "a plugin signing key of the backup is unreadable");
            }
        }
    }
    for digest in texts("plugin_digest_revocations", "digest") {
        verifier.revoke_package_digest(rd_plugin_host::parse_package_digest(&digest)?)?;
    }
    for fingerprint in texts("plugin_withdrawn_keys", "fingerprint") {
        verifier.withdraw_key(&fingerprint)?;
    }
    Ok((verifier, taken))
}
