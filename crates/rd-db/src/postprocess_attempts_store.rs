//! How many post-processing runs of a package in a row began and did not end (RD-1620-06). See
//! `migrations/0158_package_postprocess_attempts.sql`.
//!
//! One update per change, so a stop leaves the count before it or the one after. No event:
//! nothing shows the number, and the package state says what came of it.

use anyhow::Result;
use rd_core::PackageId;
use sqlx::SqliteConnection;

use crate::{Database, commands::PackagesCommand, writer};

/// What happens to the count.
#[derive(Clone, Copy, Debug)]
pub(crate) enum AttemptChange {
    /// A run begins; a `fresh` one starts the count over.
    Begin { fresh: bool },
    /// The run was stopped on purpose, which says nothing about the package.
    Withdraw,
    /// A run ended.
    Clear,
}

impl Database {
    /// Records that a run begins and answers how many have now begun without an end, this one
    /// included. A `fresh` run, one a person asked for, counts from one. 0 when there is no
    /// such package.
    pub async fn begin_postprocess_attempt(&self, id: PackageId, fresh: bool) -> Result<u32> {
        self.change_postprocess_attempts(id, AttemptChange::Begin { fresh })
            .await
    }

    /// Takes the last begun run back out of the count; answers what is left.
    pub async fn withdraw_postprocess_attempt(&self, id: PackageId) -> Result<u32> {
        self.change_postprocess_attempts(id, AttemptChange::Withdraw)
            .await
    }

    /// Starts the count over: a run came to its end.
    pub async fn clear_postprocess_attempts(&self, id: PackageId) -> Result<()> {
        self.change_postprocess_attempts(id, AttemptChange::Clear)
            .await
            .map(|_| ())
    }

    async fn change_postprocess_attempts(
        &self,
        id: PackageId,
        change: AttemptChange,
    ) -> Result<u32> {
        writer::request(&self.writer, |reply| {
            PackagesCommand::ChangePostprocessAttempts { id, change, reply }
        })
        .await
    }
}

/// The writer half: applies one change and answers the count after it.
pub(crate) async fn change(
    connection: &mut SqliteConnection,
    id: PackageId,
    change: AttemptChange,
) -> Result<u32> {
    let statement = match change {
        AttemptChange::Begin { fresh: true } => {
            "UPDATE packages SET postprocess_attempts = 1 WHERE id = ?"
        }
        AttemptChange::Begin { fresh: false } => {
            "UPDATE packages SET postprocess_attempts = postprocess_attempts + 1 WHERE id = ?"
        }
        AttemptChange::Withdraw => {
            "UPDATE packages SET postprocess_attempts = MAX(postprocess_attempts - 1, 0) \
             WHERE id = ?"
        }
        AttemptChange::Clear => "UPDATE packages SET postprocess_attempts = 0 WHERE id = ?",
    };
    sqlx::query(statement)
        .bind(id.to_string())
        .execute(&mut *connection)
        .await?;
    let count =
        sqlx::query_scalar::<_, i64>("SELECT postprocess_attempts FROM packages WHERE id = ?")
            .bind(id.to_string())
            .fetch_optional(connection)
            .await?;
    Ok(u32::try_from(count.unwrap_or_default())?)
}

#[cfg(test)]
mod tests {
    use rd_core::{DownloadPriority, PackageId};

    use crate::{Database, NewPackage};

    #[tokio::test]
    async fn the_count_survives_a_reopen_and_each_change_does_its_part() {
        let directory = tempfile::tempdir().expect("tempdir");
        let path = directory.path().join("attempts.sqlite3");
        let database = Database::open(&path).await.expect("database");
        let id = PackageId::new();
        database
            .create_package(NewPackage {
                id,
                name: "Release".to_owned(),
                destination: directory
                    .path()
                    .join("Release")
                    .to_string_lossy()
                    .into_owned(),
                category_id: None,
                priority: Some(DownloadPriority::default()),
                postprocess_level: None,
                script: None,
                enrichment: Vec::new(),
            })
            .await
            .expect("package");

        for expected in 1..=2 {
            let count = database.begin_postprocess_attempt(id, false).await;
            assert_eq!(count.expect("begin"), expected);
        }
        database.close().await.expect("close");
        let database = Database::open(&path).await.expect("reopen");

        let count = database.begin_postprocess_attempt(id, false).await;
        assert_eq!(count.expect("begin"), 3, "the count is on disk");
        let count = database.withdraw_postprocess_attempt(id).await;
        assert_eq!(count.expect("withdraw"), 2, "one run, not all of them");
        let count = database.begin_postprocess_attempt(id, true).await;
        assert_eq!(count.expect("fresh"), 1);
        database
            .clear_postprocess_attempts(id)
            .await
            .expect("clear");
        let count = database.withdraw_postprocess_attempt(id).await;
        assert_eq!(count.expect("withdraw"), 0, "never below nothing");

        let missing = database
            .begin_postprocess_attempt(PackageId::new(), false)
            .await;
        assert_eq!(missing.expect("no such package"), 0);
    }
}
