//! The working directory every external tool starts in (RD-1101-16, audit S21).
//!
//! A tool started without one inherits the service's, and yt-dlp reads a `yt-dlp.conf` from
//! its working directory when no `-P` names another: whoever could put a file wherever the
//! service happened to be started handed every download options of their choosing - an
//! `--exec`, a proxy, an output path. The tools now start in a directory of their own instead:
//! created by the service in the temporary directory, under a name nobody can guess and, on Unix,
//! `0700` from its creation. Nothing writes into it; every tool is given absolute paths for what
//! it writes.
//!
//! An empty directory nobody touches is what a system's cleaning of the temporary directory
//! removes, after ten days with systemd's defaults, and no tool started any more until the
//! service did (RD-1620-16). It is looked at before every start and made again when it is gone.
//! Its name is no secret by then, so whatever else is found under it - a link, a directory of
//! another account - is left alone and the tools get a directory under a new name.
//!
//! The configuration a tool reads from its own folders - the home and `XDG_CONFIG_HOME` files
//! [`rd_files::TOOL_VARIABLES`] keeps reachable on purpose - is untouched: that is the
//! operator's, set up for the account the service runs as, and a download that works from a
//! shell keeps working from the service.

use std::{
    fs::DirBuilder,
    path::{Path, PathBuf},
    sync::{Mutex, PoisonError},
};

use tokio::process::Command;

static DIRECTORY: Mutex<Option<OwnDirectory>> = Mutex::new(None);

/// A directory this process made for the tools.
struct OwnDirectory {
    path: PathBuf,
    /// The account it was made as.
    #[cfg(unix)]
    owner: u32,
}

impl OwnDirectory {
    /// Makes the directory at `path`. `create`, not `create_all`: whatever is there already is a
    /// failure, never a place to start the tools in.
    fn make(path: PathBuf) -> std::io::Result<Self> {
        private_builder().create(&path)?;
        #[cfg(unix)]
        let owner = std::os::unix::fs::MetadataExt::uid(&std::fs::symlink_metadata(&path)?);
        Ok(Self {
            path,
            #[cfg(unix)]
            owner,
        })
    }

    /// Whether the directory itself is still there: not a link, and nobody else's.
    fn is_there(&self) -> bool {
        std::fs::symlink_metadata(&self.path)
            .is_ok_and(|metadata| metadata.is_dir() && self.is_private(&metadata))
    }

    #[cfg(unix)]
    fn is_private(&self, metadata: &std::fs::Metadata) -> bool {
        use std::os::unix::fs::MetadataExt as _;
        metadata.uid() == self.owner && metadata.mode() & 0o077 == 0
    }

    #[cfg(not(unix))]
    fn is_private(&self, _metadata: &std::fs::Metadata) -> bool {
        true
    }
}

/// Starts `command` in the tools' own directory, unless its caller chose one.
///
/// A program named by a relative path with folders in it keeps the service's directory too:
/// where it is looked up from once the directory changes differs between platforms, and the
/// tool must be the one that was configured.
pub(crate) fn isolate(command: &mut Command) {
    let planned = command.as_std();
    if planned.get_current_dir().is_some()
        || relative_with_folders(Path::new(planned.get_program()))
    {
        return;
    }
    if let Some(directory) = directory() {
        command.current_dir(directory);
    }
}

/// The tools' directory, made on the first call and again whenever it is gone.
fn directory() -> Option<PathBuf> {
    let mut held = DIRECTORY.lock().unwrap_or_else(PoisonError::into_inner);
    let usable = match held.take() {
        Some(own) if own.is_there() => Some(own),
        // The same name if nothing took it meanwhile.
        Some(own) => OwnDirectory::make(own.path).ok().or_else(create),
        None => create(),
    };
    *held = usable;
    held.as_ref().map(|own| own.path.clone())
}

fn relative_with_folders(program: &Path) -> bool {
    program.is_relative() && program.components().count() > 1
}

/// A directory under a new name, or `None` when it cannot be made; the tools then start where
/// they always did, which is a finding's worth of risk and no reason to stop every download.
fn create() -> Option<OwnDirectory> {
    let path = std::env::temp_dir().join(format!("rdownloader-tools-{}", uuid::Uuid::now_v7()));
    match OwnDirectory::make(path.clone()) {
        Ok(own) => Some(own),
        Err(error) => {
            tracing::warn!(
                %error,
                path = %path.display(),
                "the external tools have no working directory of their own and start in the service's"
            );
            None
        }
    }
}

#[cfg(unix)]
fn private_builder() -> DirBuilder {
    use std::os::unix::fs::DirBuilderExt as _;
    let mut builder = DirBuilder::new();
    builder.mode(0o700);
    builder
}

#[cfg(not(unix))]
fn private_builder() -> DirBuilder {
    DirBuilder::new()
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::relative_with_folders;

    #[test]
    fn only_a_relative_path_with_folders_keeps_the_services_directory() {
        assert!(relative_with_folders(Path::new("vendor/yt-dlp")));
        assert!(relative_with_folders(Path::new("./yt-dlp")));
        assert!(!relative_with_folders(Path::new("yt-dlp")));
        assert!(!relative_with_folders(&std::env::temp_dir().join("yt-dlp")));
    }

    /// The finding: a tool ran in the service's working directory, where yt-dlp finds a
    /// `yt-dlp.conf` anyone who could write there had left.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_tool_starts_in_an_empty_directory_of_its_own() {
        use std::os::unix::fs::PermissionsExt as _;

        let mut command = tokio::process::Command::new("/bin/sh");
        command.args(["-c", "pwd"]);
        let output = crate::run_to_output(&mut command, std::time::Duration::from_secs(10))
            .await
            .expect("in time")
            .expect("runs");
        let directory =
            std::path::PathBuf::from(String::from_utf8(output.stdout).expect("a path").trim_end());

        assert_ne!(
            resolved(&directory),
            resolved(&std::env::current_dir().expect("current directory"))
        );
        assert!(resolved(&directory).starts_with(resolved(&std::env::temp_dir())));
        assert_eq!(
            std::fs::read_dir(&directory).expect("readable").count(),
            0,
            "nothing in it for a tool to read"
        );
        let mode = std::fs::metadata(&directory)
            .expect("metadata")
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o700);
    }

    /// Where a tool started now runs, by its own account.
    #[cfg(unix)]
    async fn start_a_tool() -> std::path::PathBuf {
        let mut command = tokio::process::Command::new("/bin/sh");
        command.args(["-c", "pwd -P"]);
        let output = crate::run_to_output(&mut command, std::time::Duration::from_secs(10))
            .await
            .expect("in time")
            .expect("the tool starts");
        String::from_utf8(output.stdout)
            .expect("a path")
            .trim_end()
            .into()
    }

    /// RD-1620-16: the system's cleaning of the temporary directory takes the empty directory
    /// away under a service that runs for weeks, and no tool started after that.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_directory_the_system_removed_is_made_again() {
        use std::os::unix::fs::PermissionsExt as _;

        let first = start_a_tool().await;
        std::fs::remove_dir(&first).expect("removed");
        let second = start_a_tool().await;
        let metadata = std::fs::symlink_metadata(&second).expect("metadata");
        assert!(metadata.is_dir());
        assert_eq!(metadata.permissions().mode() & 0o777, 0o700);

        // Something else took the name meanwhile: it is neither used nor touched.
        let elsewhere = tempfile::tempdir().expect("temporary directory");
        std::fs::remove_dir(&second).expect("removed");
        std::os::unix::fs::symlink(elsewhere.path(), &second).expect("link");
        let third = start_a_tool().await;
        assert_ne!(third, resolved(elsewhere.path()));
        assert_ne!(third, second);
        assert!(resolved(&third).starts_with(resolved(&std::env::temp_dir())));
        assert!(
            std::fs::symlink_metadata(&second)
                .expect("still there")
                .is_symlink()
        );
        std::fs::remove_file(&second).expect("removed");
    }

    /// A caller that chose a directory keeps it.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_directory_the_caller_chose_is_kept() {
        let chosen = tempfile::tempdir().expect("temporary directory");
        let mut command = tokio::process::Command::new("/bin/sh");
        command.args(["-c", "pwd"]).current_dir(chosen.path());
        let output = crate::run_to_output(&mut command, std::time::Duration::from_secs(10))
            .await
            .expect("in time")
            .expect("runs");
        let directory = String::from_utf8(output.stdout).expect("a path");
        assert_eq!(
            resolved(Path::new(directory.trim_end())),
            resolved(chosen.path())
        );
    }

    /// `pwd` prints the resolved path; a temporary directory behind a symlink (macOS) would
    /// otherwise compare unequal to itself.
    #[cfg(unix)]
    fn resolved(path: &Path) -> std::path::PathBuf {
        std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
    }
}
