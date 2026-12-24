//! Which folder a package has at an upload destination (RD-1650-22). See
//! `migrations/0161_package_upload_folders.sql`.
//!
//! No event: the upload step names the folder.

use anyhow::Result;
use rd_core::PackageId;
use sqlx::{SqliteConnection, SqlitePool};

use crate::{Database, commands::PackagesCommand, writer};

impl Database {
    /// The folder recorded for the package at `place`, a destination by its name without a login.
    pub async fn package_upload_folder(
        &self,
        id: PackageId,
        place: &str,
    ) -> Result<Option<String>> {
        recorded(&self.readers, id, place).await
    }

    /// Records `folder` as the package's own at `place` and answers the folder the package has
    /// there, which is an earlier one when there is one. `None`: another package has `folder`.
    /// Names are compared as [`rd_files::folded_name`] writes them.
    ///
    /// # Errors
    ///
    /// Also when there is no such package.
    pub async fn claim_upload_folder(
        &self,
        id: PackageId,
        place: String,
        folder: String,
    ) -> Result<Option<String>> {
        writer::request(&self.writer, |reply| PackagesCommand::ClaimUploadFolder {
            id,
            place,
            folder,
            reply,
        })
        .await
    }
}

async fn recorded(pool: &SqlitePool, id: PackageId, place: &str) -> Result<Option<String>> {
    Ok(sqlx::query_scalar(RECORDED)
        .bind(id.to_string())
        .bind(place)
        .fetch_optional(pool)
        .await?)
}

const RECORDED: &str =
    "SELECT folder FROM package_upload_folders WHERE package_id = ? AND place = ?";

/// The writer half. Either unique key can refuse the row; whose folder it is then says the read.
pub(crate) async fn claim(
    connection: &mut SqliteConnection,
    id: PackageId,
    place: &str,
    folder: &str,
) -> Result<Option<String>> {
    sqlx::query(
        "INSERT INTO package_upload_folders (package_id, place, folder, folded) \
         VALUES (?, ?, ?, ?) ON CONFLICT DO NOTHING",
    )
    .bind(id.to_string())
    .bind(place)
    .bind(folder)
    .bind(rd_files::folded_name(folder))
    .execute(&mut *connection)
    .await?;
    Ok(sqlx::query_scalar(RECORDED)
        .bind(id.to_string())
        .bind(place)
        .fetch_optional(connection)
        .await?)
}

#[cfg(test)]
mod tests {
    use rd_core::{DownloadPriority, PackageId};

    use crate::{Database, NewPackage};

    async fn package(database: &Database) -> PackageId {
        let id = PackageId::new();
        database
            .create_package(NewPackage {
                id,
                name: "Release".to_owned(),
                destination: format!("/downloads/{id}"),
                category_id: None,
                priority: Some(DownloadPriority::default()),
                postprocess_level: None,
                script: None,
                enrichment: Vec::new(),
            })
            .await
            .expect("package");
        id
    }

    async fn claim(database: &Database, id: PackageId, folder: &str) -> Option<String> {
        database
            .claim_upload_folder(id, "nas:films".to_owned(), folder.to_owned())
            .await
            .expect("claim")
    }

    #[tokio::test]
    async fn a_folder_belongs_to_one_package_and_a_package_keeps_its_folder() {
        let directory = tempfile::tempdir().expect("tempdir");
        let path = directory.path().join("folders.sqlite3");
        let database = Database::open(&path).await.expect("database");
        let (first, second) = (package(&database).await, package(&database).await);

        assert_eq!(
            claim(&database, first, "Release").await.as_deref(),
            Some("Release")
        );
        assert_eq!(claim(&database, second, "RELEASE").await, None, "taken");
        assert_eq!(
            claim(&database, second, "Release (2)").await.as_deref(),
            Some("Release (2)")
        );
        // Another name for the first one changes nothing.
        assert_eq!(
            claim(&database, first, "Renamed").await.as_deref(),
            Some("Release")
        );
        // Another destination is another matter.
        let elsewhere = database
            .claim_upload_folder(second, "nas:series".to_owned(), "Release".to_owned())
            .await
            .expect("claim");
        assert_eq!(elsewhere.as_deref(), Some("Release"));

        database.close().await.expect("close");
        let database = Database::open(&path).await.expect("reopen");
        let recorded = |id| database.package_upload_folder(id, "nas:films");
        assert_eq!(
            recorded(second).await.expect("read").as_deref(),
            Some("Release (2)")
        );

        // A package that is gone holds no name; what it sent is found by the listing.
        assert!(database.delete_empty_package(first).await.expect("delete"));
        assert_eq!(recorded(first).await.expect("read"), None);
        let third = package(&database).await;
        assert_eq!(
            claim(&database, third, "Release").await.as_deref(),
            Some("Release")
        );
    }

    #[tokio::test]
    async fn no_folder_is_recorded_for_a_package_that_is_not_there() {
        let directory = tempfile::tempdir().expect("tempdir");
        let database = Database::open(directory.path().join("folders.sqlite3"))
            .await
            .expect("database");
        let claimed = database
            .claim_upload_folder(PackageId::new(), "nas:".to_owned(), "Release".to_owned())
            .await;
        assert!(claimed.is_err(), "{claimed:?}");
    }
}
