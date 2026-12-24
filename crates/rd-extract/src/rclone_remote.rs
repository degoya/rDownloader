//! rclone as a plain file store: one file up, a rename, a listing, one file down, one delete
//! (RD-160-02).
//!
//! The full backup's rclone destination is built on this, and it runs rclone the way the upload
//! step does ([`crate::rclone_job`]): the same lookup (the configured path, the vendor folder,
//! `PATH`), the upload limit as `--bwlimit` in bytes, every flag before a `--` and the paths
//! after it, so a remote or a file beginning with `-` is never read as a flag. Unlike the step
//! it works on single files in one remote folder — `copyto`, `moveto`, `lsjson`, `deletefile` —
//! because an archive is one file and the folder may hold anything else.

use std::{
    ffi::OsString,
    path::{Path, PathBuf},
};

use rd_core::{ChecksumAlgorithm, ExpectedChecksum};
use rd_files::NoConsoleWindow as _;
use rd_tools::Keep;

use crate::rclone_job::bwlimit;

/// How many trailing lines of rclone's output a failure keeps.
const TAIL_LINES: usize = 20;

/// How long a call that moves no file data — a listing, a rename, a delete — may take.
///
/// The copies have no such limit: an archive of many gigabytes over a slow line takes as long
/// as it takes, and the backup that asked stops them by dropping the call, which ends rclone and
/// whatever it started (`rd_tools::run_captured`, RD-1560-05). A
/// listing that has not answered in ten minutes is a hung remote, and before this it held the
/// backup run for good (audit 1.9.1, INTAKE-05).
const METADATA_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10 * 60);

/// The most rclone may print on standard output: an `lsjson` answer without MIME types and
/// times is about a hundred bytes a file, so this is a folder of well over a hundred thousand
/// files. More fails the listing instead of growing the service with it (RD-1560-05).
const ANSWER_LIMIT: usize = 16 * 1024 * 1024;

/// Why an rclone call did not do what it was asked.
#[derive(Debug)]
pub enum RcloneFailure {
    /// No rclone binary was found in the settings, the vendor folder or `PATH`.
    Missing,
    /// rclone reported the file or the folder as not there (exit status 3 or 4).
    NotFound,
    /// rclone could not be started.
    Spawn(String),
    /// Any other exit, with the last lines rclone wrote.
    Failed { status: Option<i32>, output: String },
    /// `lsjson` answered with something that is not its JSON.
    Unreadable(String),
}

impl std::fmt::Display for RcloneFailure {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Missing => {
                formatter.write_str("rclone not found (settings, vendor folder or PATH)")
            }
            Self::NotFound => formatter.write_str("rclone found no such file or folder"),
            Self::Spawn(error) => write!(formatter, "rclone could not be started: {error}"),
            Self::Failed { status, output } => write!(
                formatter,
                "rclone exit status {}\n{output}",
                status.unwrap_or(-1)
            ),
            Self::Unreadable(error) => {
                write!(formatter, "rclone lsjson answered unreadably: {error}")
            }
        }
    }
}

impl std::error::Error for RcloneFailure {}

/// One file directly in the remote folder.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RcloneEntry {
    pub name: String,
    pub size: u64,
}

/// One folder of an rclone remote, `remote:path`.
#[derive(Clone, Debug)]
pub struct RcloneRemote {
    tool: PathBuf,
    remote: String,
    /// The upload limit in bytes per second when the remote was opened; `None` = unlimited.
    bwlimit: Option<u64>,
}

impl RcloneRemote {
    /// A remote folder served by the rclone binary at `tool`.
    #[must_use]
    pub fn new(tool: PathBuf, remote: &str, bwlimit: Option<u64>) -> Self {
        Self {
            tool,
            remote: remote.trim().to_owned(),
            bwlimit,
        }
    }

    /// Finds rclone the way the upload step does and opens `remote` with it.
    ///
    /// # Errors
    ///
    /// [`RcloneFailure::Missing`] when there is no rclone to run.
    pub fn locate(
        executable: Option<&str>,
        vendor_directory: Option<&str>,
        remote: &str,
        bwlimit: Option<u64>,
    ) -> Result<Self, RcloneFailure> {
        let tool = rd_core::locate_tool(executable, vendor_directory, "rclone")
            .ok_or(RcloneFailure::Missing)?;
        Ok(Self::new(tool.path, remote, bwlimit))
    }

    /// `remote:path` as configured.
    #[must_use]
    pub fn remote(&self) -> &str {
        &self.remote
    }

    /// The remote path of `name` in the folder. A remote that ends in its colon (`gdrive:`) is
    /// its root, where a slash would name a different place on some backends.
    #[must_use]
    pub fn path_of(&self, name: &str) -> String {
        if self.remote.ends_with(':') {
            format!("{}{name}", self.remote)
        } else {
            format!("{}/{name}", self.remote.trim_end_matches('/'))
        }
    }

    /// Copies the local file to `name` in the folder.
    ///
    /// # Errors
    ///
    /// When rclone is not there or does not succeed.
    pub async fn upload(&self, local: &Path, name: &str) -> Result<(), RcloneFailure> {
        let arguments = self.arguments(
            "copyto",
            true,
            &[local.as_os_str().to_owned(), self.path_of(name).into()],
        );
        self.run(arguments, None).await.map(drop)
    }

    /// Renames `from` to `to` inside the folder.
    ///
    /// # Errors
    ///
    /// When rclone is not there or does not succeed.
    pub async fn rename(&self, from: &str, to: &str) -> Result<(), RcloneFailure> {
        let arguments = self.arguments(
            "moveto",
            false,
            &[self.path_of(from).into(), self.path_of(to).into()],
        );
        self.run(arguments, Some(METADATA_TIMEOUT)).await.map(drop)
    }

    /// Copies `name` from the folder to the local path.
    ///
    /// # Errors
    ///
    /// [`RcloneFailure::NotFound`] when there is no such file.
    pub async fn download(&self, name: &str, local: &Path) -> Result<(), RcloneFailure> {
        let arguments = self.arguments(
            "copyto",
            false,
            &[self.path_of(name).into(), local.as_os_str().to_owned()],
        );
        self.run(arguments, None).await.map(drop)
    }

    /// Deletes `name` from the folder.
    ///
    /// # Errors
    ///
    /// [`RcloneFailure::NotFound`] when there is no such file.
    pub async fn delete(&self, name: &str) -> Result<(), RcloneFailure> {
        let arguments = self.arguments("deletefile", false, &[self.path_of(name).into()]);
        self.run(arguments, Some(METADATA_TIMEOUT)).await.map(drop)
    }

    /// The files directly in the folder; a folder that does not exist yet is empty.
    ///
    /// # Errors
    ///
    /// When rclone is not there, does not succeed or answers with something unreadable.
    pub async fn list(&self) -> Result<Vec<RcloneEntry>, RcloneFailure> {
        let arguments = self.arguments("lsjson", false, &[self.remote.clone().into()]);
        match self.run(arguments, Some(METADATA_TIMEOUT)).await {
            Ok(stdout) => parse_lsjson(&stdout),
            Err(RcloneFailure::NotFound) => Ok(Vec::new()),
            Err(other) => Err(other),
        }
    }

    /// The names of the folders directly in the folder; one that does not exist yet has none.
    ///
    /// # Errors
    ///
    /// When rclone is not there, does not succeed or answers with something unreadable. An entry
    /// without a name is unreadable: a folder nobody was told of would count as free.
    pub async fn folders(&self) -> Result<Vec<String>, RcloneFailure> {
        let arguments = [
            "lsjson",
            "--dirs-only",
            "--no-mimetype",
            "--no-modtime",
            "--",
            &self.remote,
        ];
        let arguments = arguments.map(OsString::from).to_vec();
        match self.run(arguments, Some(METADATA_TIMEOUT)).await {
            Ok(stdout) => parse_folders(&stdout),
            Err(RcloneFailure::NotFound) => Ok(Vec::new()),
            Err(other) => Err(other),
        }
    }

    /// The checksums the remote gives for `name`, of the kinds rDownloader computes itself;
    /// empty when the backend keeps none of them.
    ///
    /// # Errors
    ///
    /// [`RcloneFailure::NotFound`] when there is no such file.
    pub async fn checksums(&self, name: &str) -> Result<Vec<ExpectedChecksum>, RcloneFailure> {
        let mut arguments = self.arguments("lsjson", false, &[self.path_of(name).into()]);
        arguments.insert(1, "--hash".into());
        let stdout = self.run(arguments, Some(METADATA_TIMEOUT)).await?;
        parse_checksums(&stdout, name)
    }

    /// The arguments of one call: the verb, its flags, `--`, the paths.
    fn arguments(&self, verb: &str, upload: bool, paths: &[OsString]) -> Vec<OsString> {
        let mut arguments: Vec<OsString> = vec![verb.into()];
        if verb == "lsjson" {
            arguments.extend(["--files-only", "--no-mimetype", "--no-modtime"].map(OsString::from));
        }
        if upload && let Some(rate) = bwlimit(self.bwlimit) {
            arguments.push("--bwlimit".into());
            arguments.push(rate.into());
        }
        arguments.push("--".into());
        arguments.extend(paths.iter().cloned());
        arguments
    }

    /// The rclone invocation for `arguments`: the allowlist plus what rclone reads for itself
    /// (security review 2026-09-28, finding 7), the same as the upload in `rclone_job`.
    fn command(&self, arguments: Vec<OsString>) -> tokio::process::Command {
        let mut command = tokio::process::Command::new(&self.tool);
        command.args(arguments).no_console_window();
        rd_postprocess::restrict_environment(&mut command, rd_postprocess::RCLONE_VARIABLES);
        command
    }

    /// Runs rclone and returns what it wrote to standard output; `limit` bounds a call that
    /// moves no file data.
    ///
    /// Both pipes are drained together, so rclone never blocks on a full one; a limit that runs
    /// out, or a dropped call, ends rclone and whatever it started.
    async fn run(
        &self,
        arguments: Vec<OsString>,
        limit: Option<std::time::Duration>,
    ) -> Result<Vec<u8>, RcloneFailure> {
        let mut command = self.command(arguments);
        let output = rd_tools::run_captured(&mut command, Keep::Whole(ANSWER_LIMIT), limit)
            .await
            .map_err(|_| RcloneFailure::Failed {
                status: None,
                output: format!(
                    "rclone timed out after {} seconds",
                    limit.map_or(0, |limit| limit.as_secs())
                ),
            })?
            .map_err(|error| {
                if error.kind() == std::io::ErrorKind::FileTooLarge {
                    RcloneFailure::Unreadable(error.to_string())
                } else {
                    RcloneFailure::Spawn(error.to_string())
                }
            })?;
        match output.status.code() {
            Some(0) => Ok(output.stdout),
            // rclone's exit statuses: 3 is a directory, 4 a file that is not there.
            Some(3 | 4) => Err(RcloneFailure::NotFound),
            status => Err(RcloneFailure::Failed {
                status,
                // Without the slash at the end, which rclone does not always repeat.
                output: rd_core::redact_remote_in(
                    &tail(&output.stderr),
                    self.remote.trim_end_matches('/'),
                ),
            }),
        }
    }
}

/// The last lines of rclone's diagnostics.
fn tail(stderr: &[u8]) -> String {
    let text = String::from_utf8_lossy(stderr);
    let lines: Vec<&str> = text.lines().collect();
    lines[lines.len().saturating_sub(TAIL_LINES)..].join("\n")
}

/// The checksums of the file `name` in an `lsjson --hash` answer.
fn parse_checksums(stdout: &[u8], name: &str) -> Result<Vec<ExpectedChecksum>, RcloneFailure> {
    let entries: Vec<serde_json::Value> = serde_json::from_slice(stdout)
        .map_err(|error| RcloneFailure::Unreadable(error.to_string()))?;
    let entry = entries
        .iter()
        .find(|entry| entry.get("Name").and_then(serde_json::Value::as_str) == Some(name))
        .ok_or(RcloneFailure::NotFound)?;
    let Some(hashes) = entry.get("Hashes").and_then(serde_json::Value::as_object) else {
        return Ok(Vec::new());
    };
    Ok(hashes
        .iter()
        .filter_map(|(kind, value)| {
            // Older rclone versions write `SHA-1` and `MD5`, current ones `sha1` and `md5`.
            let algorithm = match kind.to_ascii_lowercase().replace('-', "").as_str() {
                "sha256" => ChecksumAlgorithm::Sha256,
                "sha1" => ChecksumAlgorithm::Sha1,
                "md5" => ChecksumAlgorithm::Md5,
                _ => return None,
            };
            let value = value.as_str().filter(|value| !value.is_empty())?;
            Some(ExpectedChecksum {
                algorithm,
                value: value.to_ascii_lowercase(),
            })
        })
        .collect())
}

/// The files of an `lsjson` answer.
pub(crate) fn parse_lsjson(stdout: &[u8]) -> Result<Vec<RcloneEntry>, RcloneFailure> {
    let entries: Vec<serde_json::Value> = serde_json::from_slice(stdout)
        .map_err(|error| RcloneFailure::Unreadable(error.to_string()))?;
    Ok(entries
        .into_iter()
        .filter(|entry| {
            !entry
                .get("IsDir")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false)
        })
        .filter_map(|entry| {
            Some(RcloneEntry {
                name: entry.get("Name")?.as_str()?.to_owned(),
                size: entry
                    .get("Size")
                    .and_then(serde_json::Value::as_u64)
                    .unwrap_or(0),
            })
        })
        .collect())
}

/// The names in an `lsjson --dirs-only` answer.
fn parse_folders(stdout: &[u8]) -> Result<Vec<String>, RcloneFailure> {
    let entries: Vec<serde_json::Value> = serde_json::from_slice(stdout)
        .map_err(|error| RcloneFailure::Unreadable(error.to_string()))?;
    entries
        .iter()
        .map(|entry| {
            let name = entry.get("Name").and_then(serde_json::Value::as_str);
            name.map(str::to_owned)
                .ok_or_else(|| RcloneFailure::Unreadable("a folder without a name".to_owned()))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use rd_core::ChecksumAlgorithm;

    use super::{
        RcloneEntry, RcloneFailure, RcloneRemote, parse_checksums, parse_folders, parse_lsjson,
    };

    fn strings(arguments: &[std::ffi::OsString]) -> Vec<String> {
        arguments
            .iter()
            .map(|argument| argument.to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn a_name_joins_the_folder_and_a_bare_remote_is_its_root() {
        let folder = RcloneRemote::new(PathBuf::from("rclone"), "nas:backups/", None);
        assert_eq!(folder.path_of("a.rdbackup"), "nas:backups/a.rdbackup");
        let root = RcloneRemote::new(PathBuf::from("rclone"), "gdrive:", None);
        assert_eq!(root.path_of("a.rdbackup"), "gdrive:a.rdbackup");
    }

    #[test]
    fn only_the_upload_carries_the_limit_and_every_path_follows_the_separator() {
        let remote = RcloneRemote::new(PathBuf::from("rclone"), "-odd:folder", Some(2_000_000));
        let upload = strings(&remote.arguments(
            "copyto",
            true,
            &[
                Path::new("-staged").as_os_str().to_owned(),
                remote.path_of("a.rdbackup").into(),
            ],
        ));
        assert_eq!(
            upload,
            [
                "copyto",
                "--bwlimit",
                "2000000B",
                "--",
                "-staged",
                "-odd:folder/a.rdbackup"
            ]
        );
        let delete = strings(&remote.arguments("deletefile", false, &[remote.path_of("a").into()]));
        assert_eq!(delete, ["deletefile", "--", "-odd:folder/a"]);
        let list = strings(&remote.arguments("lsjson", false, &[remote.remote().into()]));
        assert_eq!(
            list,
            [
                "lsjson",
                "--files-only",
                "--no-mimetype",
                "--no-modtime",
                "--",
                "-odd:folder"
            ]
        );
    }

    #[test]
    fn a_listing_keeps_the_files_and_refuses_what_is_not_json() {
        let listed = parse_lsjson(
            br#"[{"Path":"a.rdbackup","Name":"a.rdbackup","Size":42,"IsDir":false},
                 {"Path":"sub","Name":"sub","Size":-1,"IsDir":true}]"#,
        )
        .expect("listing");
        assert_eq!(
            listed,
            vec![RcloneEntry {
                name: "a.rdbackup".to_owned(),
                size: 42
            }]
        );
        assert!(parse_lsjson(b"Failed to lsjson").is_err());
    }

    #[test]
    fn folders_are_all_named_or_the_answer_is_refused() {
        let answer = br#"[{"Path":"Release","Name":"Release","Size":-1,"IsDir":true}]"#;
        assert_eq!(parse_folders(answer).expect("folders"), ["Release"]);
        assert!(parse_folders(b"[\n]\n").expect("none").is_empty());
        for unreadable in [&b""[..], b"[{\"IsDir\":true}]", b"{}"] {
            assert!(parse_folders(unreadable).is_err());
        }
    }

    #[test]
    fn a_file_s_checksums_are_the_ones_that_can_be_compared() {
        let answer = br#"[{"Name":"a.rdbackup","Size":4,"IsDir":false,
            "Hashes":{"SHA-1":"ABCD","md5":"12ef","quickxor":"zz","sha256":""}}]"#;
        let mut found = parse_checksums(answer, "a.rdbackup").expect("checksums");
        found.sort_by(|left, right| left.value.cmp(&right.value));
        assert_eq!(
            found
                .iter()
                .map(|checksum| (checksum.algorithm, checksum.value.as_str()))
                .collect::<Vec<_>>(),
            [
                (ChecksumAlgorithm::Md5, "12ef"),
                (ChecksumAlgorithm::Sha1, "abcd")
            ]
        );
        let without = br#"[{"Name":"a.rdbackup","Size":4,"IsDir":false}]"#;
        assert!(
            parse_checksums(without, "a.rdbackup")
                .expect("none")
                .is_empty()
        );
        assert!(matches!(
            parse_checksums(b"[]", "a.rdbackup"),
            Err(RcloneFailure::NotFound)
        ));
    }
}
