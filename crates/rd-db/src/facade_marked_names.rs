//! Database facade: a name that carries an archive password as a `{{password}}` marker is taken
//! apart before it is stored (RD-1640-03) — the name goes into the row, the password to the
//! package, in the vault like any other. A link in the LinkGrabber alone keeps its marker, until
//! its import or enqueue takes it apart ([`common_password`]).
//!
//! Every way a LinkGrabber package, a queued package's new name or an NZB import gets a name
//! passes this crate, so the rule is here and not at each route. A new *queue* package's
//! folder is named before its row is written; `rd_scheduler`'s enqueue applies the same functions
//! there. A password given for the package itself always wins over the one in a name.

use anyhow::Result;
use rd_core::{CandidateId, CollectorPackage, DownloadFile, DownloadId, LinkCandidate, PackageId};
use rd_files::{change_around_marker, split_file_name, split_magnet_name, split_package_name};
use url::Url;

use crate::{
    Database, NewNzbImport,
    archive_password::PasswordTable,
    collector_packages::MoveTarget,
    collector_store::NewCollectorBatch,
    commands::{CollectorCheckCommand, CollectorOrderCommand, DownloadsCommand},
    writer,
};

fn given(password: Option<&str>) -> bool {
    password.is_some_and(|value| !value.is_empty())
}

/// Takes the markers off the package names of a submission. A password on the package's name is
/// the submission's when none was given; one on a link's folder name is that link's, when neither
/// the submission nor the link has one.
///
/// The links' own names stay as they came ([`common_password`]).
pub(crate) fn split_batch_names(intake: &mut NewCollectorBatch) {
    if let Some(stated) = intake.package_name.take() {
        let (name, password) = split_package_name(&stated);
        intake.package_name = name;
        if password.is_some() && !given(intake.password.as_deref()) {
            intake.password = password;
        }
    }
    let for_all = given(intake.password.as_deref());
    for index in 0..intake.package_hints.len().min(intake.urls.len()) {
        let slot = &mut intake.package_hints[index];
        let Some(hint) = slot.take() else { continue };
        let (name, password) = split_package_name(&hint);
        *slot = name;
        if password.is_none() || for_all {
            continue;
        }
        if intake.passwords.len() <= index {
            intake.passwords.resize(intake.urls.len(), None);
        }
        let own = &mut intake.passwords[index];
        if !given(own.as_deref()) {
            *own = password;
        }
    }
}

/// Links' names as the grouping reads them, without their markers: a package named after its
/// links takes no password into its name.
pub(crate) fn unmarked<'a>(names: impl Iterator<Item = Option<&'a str>>) -> Vec<Option<String>> {
    names
        .map(|name| name.map(|name| split_file_name(name).0))
        .collect()
}

/// The password a LinkGrabber package gets from its links' own names `(name, address, provider)`:
/// the one that every link carries.
///
/// A link's marker stays on its name until the link is imported or queued, whatever its package
/// has. The links of a package may each name another password, a link may be moved, queued alone
/// or regrouped, and an NZB beside them may name its own inside; a password taken off the link
/// would then be another link's or nobody's. For the same reason an NZB's marker never becomes
/// its package's: the import reads it from the link (`rd_api_core::nzb_candidate`).
pub(crate) fn common_password<'a>(
    links: impl Iterator<Item = (Option<&'a str>, &'a Url, &'a str)>,
) -> Option<String> {
    let mut common: Option<String> = None;
    for (name, url, provider) in links {
        if provider == rd_core::NZB_PROVIDER {
            return None;
        }
        let password = name
            .and_then(|name| split_file_name(name).1)
            .or_else(|| split_magnet_name(url.as_str()).map(|(_, password)| password))?;
        if common.as_ref().is_some_and(|other| *other != password) {
            return None;
        }
        common = Some(password);
    }
    common
}

/// Takes the marker off a package's new name. Its password is set with it unless the same change
/// sets or clears one; a name that was nothing but a marker leaves the package's name alone.
pub(crate) fn split_changed_name(name: &mut Option<String>, password: &mut Option<Option<String>>) {
    let Some(stated) = name.take() else { return };
    let (clean, found) = split_package_name(&stated);
    *name = clean;
    if password.is_none() && found.is_some() {
        *password = Some(found);
    }
}

/// Takes the marker off an NZB import's name; a password given beside the name stays.
pub(crate) fn split_import_name(import: &mut NewNzbImport) {
    let (name, password) = split_file_name(&import.name);
    import.name = name;
    if password.is_some() && !given(import.password.as_deref()) {
        import.password = password;
    }
}

impl Database {
    /// Moves links into another package or into a new one named here.
    pub async fn move_candidates(
        &self,
        ids: Vec<CandidateId>,
        target: MoveTarget,
    ) -> Result<CollectorPackage> {
        let mut found = None;
        let target = match target {
            MoveTarget::New { name } => {
                let (clean, password) = split_package_name(&name);
                found = password;
                MoveTarget::New {
                    name: clean.unwrap_or_else(|| "package".to_owned()),
                }
            }
            existing => existing,
        };
        let mut package = writer::request(&self.writer, |reply| {
            CollectorOrderCommand::MoveCandidates { ids, target, reply }
        })
        .await?;
        // A package the move emptied is gone, and its password with it (RD-190-04).
        self.sweep_archive_passwords().await;
        if found.is_some() {
            let id = package.id.to_string();
            package.has_password = self
                .fill_archive_password(PasswordTable::CollectorPackages, id, found)
                .await;
        }
        self.reveal_archive_passwords(std::slice::from_mut(&mut package))
            .await;
        self.fill_queue_names(std::slice::from_mut(&mut package))
            .await;
        Ok(package)
    }

    /// Renames a link that is not being checked or queued; the name is made a portable file name,
    /// a marker in it kept as it was written.
    pub async fn set_candidate_file_name(
        &self,
        id: CandidateId,
        file_name: String,
    ) -> Result<LinkCandidate> {
        writer::request(&self.writer, |reply| {
            CollectorCheckCommand::SetCandidateFileName {
                id,
                file_name: change_around_marker(&file_name, rd_files::sanitize_file_name),
                reply,
            }
        })
        .await
    }

    /// Renames a file that is not active or finished; returns the updated row. The name is made a
    /// portable file name.
    pub async fn rename_download(&self, id: DownloadId, file_name: String) -> Result<DownloadFile> {
        let (file_name, password) = split_file_name(&file_name);
        let renamed = writer::request(&self.writer, |reply| DownloadsCommand::RenameDownload {
            id,
            file_name: rd_files::sanitize_file_name(&file_name),
            reply,
        })
        .await?;
        self.fill_package_password(renamed.package_id, password)
            .await;
        Ok(renamed)
    }

    /// Gives a queued package the password a file's name carried, when it has none of its own.
    /// Never fails: a vault that refuses costs the package the password, logged, not the caller's
    /// work.
    pub async fn fill_package_password(&self, id: PackageId, password: Option<String>) {
        self.fill_archive_password(PasswordTable::Packages, id.to_string(), password)
            .await;
    }

    /// Stores `password` where the row has none; answers whether the row has one now. One that
    /// gives way to another password is logged, without its value.
    async fn fill_archive_password(
        &self,
        table: PasswordTable,
        id: String,
        password: Option<String>,
    ) -> bool {
        if !given(password.as_deref()) {
            return false;
        }
        let stored = match self.archive_password(table, id.clone()).await {
            Ok(Some(kept)) => {
                if password.as_deref() != Some(kept.as_str()) {
                    tracing::warn!(table = table.name(), %id, "the archive password in a file's name is not used: its package has another one");
                }
                return true;
            }
            Ok(None) => {
                self.store_archive_passwords(table, vec![(id.clone(), password)])
                    .await
            }
            Err(error) => Err(error),
        };
        if let Err(error) = stored {
            tracing::warn!(%error, table = table.name(), %id, "the archive password of a name could not be put in the vault");
            return false;
        }
        true
    }
}
