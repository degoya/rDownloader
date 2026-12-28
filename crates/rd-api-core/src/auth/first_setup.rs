//! Whose turn it is to set an installation up (RD-1720-06).
//!
//! An installation nobody set up belongs to whoever reaches it first: they set the first
//! password, or they bring a backup back that has one. Only one of the two may happen, and a
//! restore takes minutes. It holds the turn meanwhile, and until the service has started again; a
//! first password is refused then, and a restore is refused once there is a password.

use super::*;

/// The settings key the finished setup assistant leaves.
pub const WIZARD_COMPLETED_SETTING: &str = "setup.wizard_completed";

/// Held by the restore of an installation nobody set up yet.
#[derive(Debug)]
#[must_use = "a turn dropped at once lets somebody else set the first password"]
pub struct FirstSetupTurn {
    _guard: tokio::sync::OwnedRwLockWriteGuard<()>,
}

/// Whether nobody has set anything up here: no password, no finished assistant and no storage
/// location. A password that was reset on an installation in use is not enough: what it holds
/// would be replaced.
pub async fn installation_untouched(state: &AppState) -> Result<bool, ApiError> {
    if admin_password_configured(&state.database).await? {
        return Ok(false);
    }
    let finished = state
        .database
        .get_setting(WIZARD_COMPLETED_SETTING)
        .await?
        .and_then(|value| value.as_bool())
        .unwrap_or(false);
    Ok(!finished && state.database.list_storage_roots().await?.is_empty())
}

/// Sees to it that a backup's database a new installation starts from has an administrator
/// password: its own, or else `chosen`. Without one the first visitor after the restart would set
/// it, over everything the backup brought.
///
/// # Errors
///
/// `422 backup.setup_password_needed` when neither is there, and the password policy's refusals.
pub async fn password_into_copy(
    copy: &std::path::Path,
    chosen: Option<&str>,
) -> Result<(), ApiError> {
    if rd_db::copy_references::has_setting(copy, PASSWORD_SETTING).await? {
        return Ok(());
    }
    let Some(password) = chosen else {
        return Err(ApiError::unprocessable(
            "backup.setup_password_needed",
            "The backup has no administrator password; choose one",
        ));
    };
    validate_password(password)?;
    let hash = hash_password(password).await?;
    rd_db::copy_references::set_setting(copy, PASSWORD_SETTING, &hash.into()).await?;
    Ok(())
}

impl AuthService {
    /// Takes the turn for a restore and only then looks whether the installation is untouched,
    /// so a first password set in between is seen.
    ///
    /// # Errors
    ///
    /// `409 auth.setup_restoring` while somebody else has it, `409 auth.setup_completed` when
    /// the installation is set up.
    pub async fn take_first_setup(&self, state: &AppState) -> Result<FirstSetupTurn, ApiError> {
        let guard = std::sync::Arc::clone(&self.first_setup)
            .try_write_owned()
            .map_err(|_| restoring())?;
        if !installation_untouched(state).await? {
            return Err(setup_completed());
        }
        Ok(FirstSetupTurn { _guard: guard })
    }

    /// Whether a restore has the turn right now.
    #[must_use]
    pub fn first_setup_taken(&self) -> bool {
        self.first_setup.try_read().is_err()
    }

    /// Held while the first password is stored; several may try at once, one of them lands.
    pub(super) fn password_setup(&self) -> Result<tokio::sync::RwLockReadGuard<'_, ()>, ApiError> {
        self.first_setup.try_read().map_err(|_| restoring())
    }
}

fn restoring() -> ApiError {
    ApiError::conflict(
        "auth.setup_restoring",
        "A backup is being restored into this installation",
    )
}
