//! What an installation decided about plugin keys and packages, read beside the running service
//! (RD-1650-21).
//!
//! `rdownloader plugin install` judges a package as the service does at its start, but it is no
//! second service: it opens the database read-only, migrates nothing and creates nothing.

use std::{path::Path, time::Duration};

use anyhow::{Context, Result};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePool, SqlitePoolOptions};

use crate::{
    PluginDigestRevocation, PluginTrustedKey, PluginWithdrawnKey, plugin_keys_store,
    plugin_repositories_store, plugin_revocations_store,
};

/// The confirmed keys, the withdrawn packages and the withdrawn keys of one installation.
#[derive(Clone, Debug, Default)]
pub struct StoredPluginTrust {
    pub trusted_keys: Vec<PluginTrustedKey>,
    pub withdrawn_digests: Vec<PluginDigestRevocation>,
    pub withdrawn_keys: Vec<PluginWithdrawnKey>,
}

/// Reads the plugin trust stored in the database at `path`; empty when there is no such file.
///
/// # Errors
///
/// When the file is there and cannot be read, or was written before one of the tables existed:
/// a withdrawal that cannot be read is not taken for none.
pub async fn read_plugin_trust(path: &Path) -> Result<StoredPluginTrust> {
    if !tokio::fs::try_exists(path)
        .await
        .with_context(|| format!("look for {}", path.display()))?
    {
        return Ok(StoredPluginTrust::default());
    }
    let options = SqliteConnectOptions::new()
        .filename(path)
        .read_only(true)
        .create_if_missing(false)
        .busy_timeout(Duration::from_secs(5));
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await
        .with_context(|| format!("open {}", path.display()))?;
    let trust = read(&pool).await;
    pool.close().await;
    trust.with_context(|| {
        format!(
            "read the confirmed and withdrawn plugin keys from {}",
            path.display()
        )
    })
}

async fn read(pool: &SqlitePool) -> Result<StoredPluginTrust> {
    Ok(StoredPluginTrust {
        trusted_keys: plugin_keys_store::list_plugin_trusted_keys(pool).await?,
        withdrawn_digests: plugin_revocations_store::list_plugin_digest_revocations(pool).await?,
        withdrawn_keys: plugin_repositories_store::list_plugin_withdrawn_keys(pool).await?,
    })
}
