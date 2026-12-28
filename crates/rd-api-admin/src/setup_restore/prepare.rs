//! What the restore of a new installation does to the checked copy beyond any other restore, and how
//! it is undone when it goes no further.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use rd_api_core::auth::{WIZARD_COMPLETED_SETTING, password_into_copy};
use rd_backup::manifest::DATABASE_PART;
use rd_db::copy_references;

use super::PATH_DEADLINE;
use crate::restore_dto::{RestoreMappingRequest, RestoreReportResponse};
use crate::restore_service::{Checked, Reach};
use crate::{ApiError, AppState, restore_checks};

/// The copy has a password and nobody signed in, the assistant is finished, and the storage
/// locations are there. `made` gets the folders that were not there before.
pub(super) async fn prepare(
    checked: &mut Checked,
    new_password: Option<&str>,
    made: &mut Vec<PathBuf>,
) -> Result<(), ApiError> {
    let copy = checked.work.join(DATABASE_PART);
    password_into_copy(&copy, new_password).await?;
    copy_references::drop_sessions(&copy).await?;
    copy_references::set_setting(&copy, WIZARD_COMPLETED_SETTING, &true.into()).await?;
    make_folders(&mut checked.report, made).await
}

/// Refuses a folder on another computer: Windows would sign in there with the service's account, and
/// nobody who has not signed in may make it do so.
pub(super) fn require_this_machine(mappings: &[RestoreMappingRequest]) -> Result<(), ApiError> {
    match mappings
        .iter()
        .find(|mapping| !Reach::ThisMachine.allows(&mapping.path))
    {
        None => Ok(()),
        Some(mapping) => Err(ApiError::unprocessable(
            "backup.setup_folder_elsewhere",
            "Choose a folder on this machine; one on another computer can be set up after signing in",
        )
        .with_param("path", &mapping.path)),
    }
}

/// Removes what a refused restore made: its credentials and its work folder.
pub(super) async fn give_up(state: &AppState, checked: &Checked) {
    restore_checks::forget_minted(state, &checked.minted).await;
    if let Err(error) = tokio::fs::remove_dir_all(&checked.work).await {
        tracing::warn!(%error, "a refused restore's work folder could not be removed");
    }
}

/// Removes the folders a restore made that went no further, the deepest first and only while they
/// are empty.
pub(super) async fn remove_made(made: &[PathBuf]) {
    for folder in made.iter().rev() {
        if let Err(error) = tokio::fs::remove_dir(folder).await {
            tracing::debug!(%error, folder = %folder.display(), "a folder of a refused restore stays");
        }
    }
}

/// Makes the folders the storage locations land in. One the person named has to be possible; one
/// that kept its path from the backup stays named in the report when it is not.
async fn make_folders(
    report: &mut RestoreReportResponse,
    made: &mut Vec<PathBuf>,
) -> Result<(), ApiError> {
    // One on another computer stays as it is: nobody has signed in yet.
    for root in report
        .roots
        .iter_mut()
        .filter(|root| !root.exists_here && !root.not_checked)
    {
        let folder = match &root.mapped_to {
            Some(mapped) => PathBuf::from(mapped),
            None if root.native => PathBuf::from(&root.path),
            None => continue,
        };
        match make_in_time(&folder, made).await {
            Ok(()) => root.exists_here = true,
            Err(error) => {
                // Why goes into the log only: nobody has signed in yet.
                tracing::warn!(%error, folder = %folder.display(), "a storage location of the backup could not be made");
                if root.mapped_to.is_some() {
                    return Err(ApiError::unprocessable(
                        "backup.setup_folder_failed",
                        "The folder could not be made",
                    )
                    .with_param("path", folder.display()));
                }
            }
        }
    }
    if report
        .roots
        .iter()
        .all(|root| root.exists_here || root.not_checked)
    {
        report
            .problems
            .retain(|problem| problem.code != "backup.restore_root_missing");
    }
    Ok(())
}

/// The folders one call made, and whether nobody waits for it any more.
#[derive(Default)]
struct Making {
    made: Vec<PathBuf>,
    given_up: bool,
}

/// [`make_folder`] on a thread, for as long as [`PATH_DEADLINE`]. A folder the disk makes only after
/// that is taken back by the thread itself.
async fn make_in_time(folder: &Path, made: &mut Vec<PathBuf>) -> std::io::Result<()> {
    let making = Arc::new(Mutex::new(Making::default()));
    let thread = {
        let (folder, making) = (folder.to_path_buf(), Arc::clone(&making));
        tokio::task::spawn_blocking(move || make_folder(&folder, &making))
    };
    let result = tokio::time::timeout(PATH_DEADLINE, thread).await;
    let mut making = making.lock().unwrap_or_else(PoisonError::into_inner);
    making.given_up = true;
    made.append(&mut making.made);
    match result {
        Ok(Ok(result)) => result,
        Ok(Err(error)) => Err(std::io::Error::other(error)),
        Err(_) => Err(std::io::ErrorKind::TimedOut.into()),
    }
}

/// Makes `folder` and what is missing above it, one by one, so each can be taken back.
fn make_folder(folder: &Path, making: &Mutex<Making>) -> std::io::Result<()> {
    let missing: Vec<&Path> = folder
        .ancestors()
        .take_while(|above| std::fs::metadata(above).is_err())
        .collect();
    for next in missing.into_iter().rev() {
        match std::fs::create_dir(next) {
            Ok(()) => {
                let mut making = making.lock().unwrap_or_else(PoisonError::into_inner);
                if making.given_up {
                    std::fs::remove_dir(next)?;
                    return Err(std::io::ErrorKind::TimedOut.into());
                }
                making.made.push(next.to_path_buf());
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    if std::fs::metadata(folder)?.is_dir() {
        return Ok(());
    }
    Err(std::io::ErrorKind::NotADirectory.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_made_after_the_deadline_is_taken_back() {
        let directory = std::env::temp_dir().join(uuid::Uuid::now_v7().to_string());
        let wanted = directory.join("a").join("b");
        let making = Mutex::new(Making::default());
        make_folder(&wanted, &making).expect("in time");
        assert_eq!(
            making.lock().expect("lock").made,
            [directory.clone(), directory.join("a"), wanted]
        );

        let late = directory.join("late").join("b");
        let given_up = Mutex::new(Making {
            given_up: true,
            ..Making::default()
        });
        make_folder(&late, &given_up).expect_err("nobody waits");
        assert!(!directory.join("late").exists());
        std::fs::remove_dir_all(&directory).expect("clean up");
    }
}
