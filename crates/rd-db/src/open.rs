//! Opening the database: the connection options, the migrations and the writer actor; the
//! vault, and the maintenance that keeps or closes the files.

use std::{
    path::Path,
    sync::{Arc, OnceLock},
    time::Duration,
};

use anyhow::{Context, Result};
use sqlx::{
    ConnectOptions, Connection, SqliteConnection,
    sqlite::{
        SqliteAutoVacuum, SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions,
        SqliteSynchronous,
    },
};
use tokio::sync::mpsc;
use tracing::log::LevelFilter;

use crate::{
    ConfigReplacement, Database, EventBus, MIGRATOR,
    commands::{MaintenanceCommand, WriterCommand},
    pre_migration,
    writer::{self, Writer},
};

/// Called while [`Database::open_reporting`] works on the file.
pub type OpenProgress = Arc<dyn Fn() + Send + Sync>;

/// How many steps of SQLite's virtual machine lie between two calls of an [`OpenProgress`]: few
/// enough that a slow disk, where every row costs a seek, gets through them in about a second.
const PROGRESS_STEPS: i32 = 1_000;

impl Database {
    /// Opens a database file, applies migrations and starts the writer actor.
    ///
    /// An existing database with pending migrations is copied to `<data>/pre-migration/` first,
    /// and put back from that copy when a migration fails ([`pre_migration`]); the start then
    /// fails with [`pre_migration::MigrationFailure`].
    pub async fn open(path: impl AsRef<Path>) -> Result<Self> {
        Self::open_with(path.as_ref(), &MIGRATOR).await
    }

    /// [`Database::open`], calling `progress` over and over while the copy before an upgrade is
    /// written and the migrations run (RD-1650-26): for an updater that has to tell a large
    /// database from a start that hangs. It runs on the database's thread and must not block.
    ///
    /// # Errors
    ///
    /// As [`Database::open`].
    pub async fn open_reporting(path: impl AsRef<Path>, progress: OpenProgress) -> Result<Self> {
        Self::open_with_progress(path.as_ref(), &MIGRATOR, Some(progress)).await
    }

    /// [`Database::open`] with the migrations given; a test hands in a chain with one that fails.
    pub(crate) async fn open_with(path: &Path, migrator: &sqlx::migrate::Migrator) -> Result<Self> {
        Self::open_with_progress(path, migrator, None).await
    }

    pub(crate) async fn open_with_progress(
        path: &Path,
        migrator: &sqlx::migrate::Migrator,
        progress: Option<OpenProgress>,
    ) -> Result<Self> {
        if let Some(parent) = path.parent() {
            tokio::fs::create_dir_all(parent)
                .await
                .with_context(|| format!("create database directory {}", parent.display()))?;
        }

        let options = SqliteConnectOptions::new()
            .filename(path)
            .create_if_missing(true)
            // The only place foreign keys are switched on: the `PRAGMA foreign_keys = ON` at the
            // top of migration 0001 runs inside the migration's transaction, where SQLite
            // ignores it. It stays there because an applied migration is never edited.
            .foreign_keys(true)
            .journal_mode(SqliteJournalMode::Wal)
            .synchronous(SqliteSynchronous::Normal)
            // What a row lets go of is overwritten with zeros rather than left in a free page
            // of the file, where a raw read of the database would still find it (RD-190-04).
            .pragma("secure_delete", "ON")
            .busy_timeout(Duration::from_secs(5))
            .log_statements(LevelFilter::Trace);

        // Free pages can be handed back to the file system a few at a time
        // (`PRAGMA incremental_vacuum`, RD-1240-35). A new file has it from its first table; an
        // older one, created without, takes it on with its next `VACUUM`. The writer alone sets
        // it: on a file that already has tables the pragma writes the header, and a reader
        // connection the pool opens later doing so commits under the writer's open snapshot,
        // which then fails with `SQLITE_BUSY_SNAPSHOT` (517).
        let writer_options = options.clone().auto_vacuum(SqliteAutoVacuum::Incremental);
        let mut writer_connection = SqliteConnection::connect_with(&writer_options)
            .await
            .context("open SQLite writer connection")?;
        let reporting = progress.is_some();
        if let Some(progress) = progress {
            writer_connection.lock_handle().await?.set_progress_handler(
                PROGRESS_STEPS,
                move || {
                    progress();
                    // `false` would interrupt the statement.
                    true
                },
            );
        }
        let mut writer_connection =
            pre_migration::migrate(writer_connection, path, migrator).await?;
        if reporting {
            writer_connection
                .lock_handle()
                .await?
                .remove_progress_handler();
        }

        let readers = SqlitePoolOptions::new()
            .max_connections(4)
            .min_connections(1)
            .connect_with(options)
            .await
            .context("open SQLite reader pool")?;

        let events = EventBus::new();
        let (command_tx, command_rx) = mpsc::channel(256);
        let writer = tokio::spawn(Writer::new(writer_connection, command_rx, events.clone()).run());
        // A command that panics is caught inside the writer; this only sees a panic outside
        // one. Either way, once the task is gone `is_writable` turns false for every clone.
        tokio::spawn(async move {
            if let Err(error) = writer.await
                && error.is_panic()
            {
                tracing::error!(
                    %error,
                    "the database writer stopped; nothing can be persisted until a restart"
                );
            }
        });

        Ok(Self {
            readers,
            writer: command_tx,
            events,
            vault: Arc::new(OnceLock::new()),
            path: Arc::new(path.to_path_buf()),
        })
    }

    /// Whether the writer is still there to take commands. False after [`Database::close`],
    /// and if the writer task ended any other way; a health check reports the service as not
    /// ready then, since nothing it does can be persisted.
    #[must_use]
    pub fn is_writable(&self) -> bool {
        !self.writer.is_closed()
    }

    /// The database file this facade opened.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Hands the database the vault it puts secret link fragments in (RD-110-38).
    ///
    /// Without it intake behaves exactly as it did before: a fragment is dropped, whatever
    /// the provider declared. That is the right degradation -- a key nothing can read back is
    /// worse than no key -- and it is what `rdownloader doctor` and the plugin CLI run with.
    pub fn install_secret_vault(&self, vault: rd_secrets::SecretStore) {
        let _ = self.vault.set(vault);
    }

    /// Installs a vault whose master key lives in a file beside it ([`rd_secrets::SecretStore::open`]),
    /// for a test or a tool that writes archive passwords without the service's vault. Never
    /// for `serve`: the service's master key is in the OS keyring, and a second key would not
    /// open what the first one wrote.
    #[cfg(any(test, feature = "test-support"))]
    pub async fn install_file_vault(&self, root: std::path::PathBuf) -> Result<()> {
        self.install_secret_vault(rd_secrets::SecretStore::open(root).await?);
        Ok(())
    }

    /// The installed vault, if there is one.
    #[must_use]
    pub fn secret_vault(&self) -> Option<&rd_secrets::SecretStore> {
        self.vault.get()
    }

    /// Removes vaulted material whose owning row is gone. Never fails an operation: the row
    /// is already deleted, and a secret that could not be removed is a warning, not a reason
    /// to report the deletion as failed.
    pub(crate) async fn forget_secrets(&self, references: Vec<String>) {
        let Some(vault) = self.vault.get() else {
            return;
        };
        for reference in references {
            if let Err(error) = vault.remove(&reference).await {
                tracing::warn!(%error, "a vaulted link fragment could not be removed");
            }
        }
    }

    /// Atomically replaces every server-side configuration table while preserving supplied ids.
    ///
    /// An account or stream channel whose id the bundle names again keeps its sign-in, remote
    /// jobs and recording schedules (DB-01), a subscription its archive, runs and priming
    /// (RA-DB-04); the sign-ins of accounts it no longer names leave the vault with them.
    pub async fn replace_config(&self, replacement: ConfigReplacement) -> Result<()> {
        let released = writer::request(&self.writer, |reply| MaintenanceCommand::ReplaceConfig {
            replacement,
            reply,
        })
        .await?;
        self.forget_secrets(released).await;
        // The archives of the subscriptions it no longer names went, and their archive
        // passwords with them (RD-190-04).
        self.sweep_archive_passwords().await;
        Ok(())
    }

    /// Resets interrupted active states to queued during startup recovery.
    pub async fn recover_interrupted(&self) -> Result<u64> {
        writer::request(&self.writer, |reply| {
            MaintenanceCommand::RecoverInterrupted { reply }
        })
        .await
    }

    /// Checkpoints the WAL after all writer commands already sent have completed.
    pub async fn checkpoint_wal(&self) -> Result<()> {
        writer::request(&self.writer, |reply| MaintenanceCommand::CheckpointWal {
            reply,
        })
        .await
    }

    /// Closes the read pool and the writer's connection, so the database files are free while
    /// clones of this handle still exist — on Windows a file another handle holds open cannot
    /// be moved. Every later call on any clone fails.
    ///
    /// # Errors
    ///
    /// When the writer is already gone or its connection does not close cleanly.
    pub async fn close(&self) -> Result<()> {
        self.readers.close().await;
        writer::request(&self.writer, |reply| WriterCommand::Close { reply }).await
    }
}
