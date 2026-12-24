#![cfg(unix)]
//! A backup that is at its rclone remote but was not confirmed there (RD-1650-19): the next
//! attempt recognises the archive it renamed itself and counts it as saved. A file that is not
//! that archive stays an error and stays as it is.
//!
//! rclone is a shell script that maps `stub:<path>` into a folder. What it does wrong is in the
//! control folder: the first listing after a rename fails, and `replace` and `sha256` say what
//! the remote holds and reports by then.

use std::{
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    time::Duration,
};

use rd_backup::{
    BackupDestination, DestinationError, RetryPolicy, deliver::Delivery, remote::RcloneDestination,
};
use rd_core::ChecksumAlgorithm;

const NAME: &str = "rdownloader-backup-0a1b2c3d-20260928T030000Z.rdbackup";
const ARCHIVE: &[u8] = b"the sealed archive";
/// As long as [`ARCHIVE`], and something else.
const FOREIGN: &[u8] = b"a stranger's bytes";

const QUICK: RetryPolicy = RetryPolicy {
    attempts: 3,
    first_delay: Duration::from_millis(1),
};

struct Remote {
    directory: tempfile::TempDir,
    destination: RcloneDestination,
}

impl Remote {
    fn new() -> Self {
        let directory = tempfile::tempdir().expect("temp");
        for folder in ["remote/backups", "control"] {
            std::fs::create_dir_all(directory.path().join(folder)).expect("folder");
        }
        std::fs::write(directory.path().join("staged.rdbackup"), ARCHIVE).expect("stage");
        let tool = stub_rclone(directory.path());
        Self {
            destination: RcloneDestination::new(rd_extract::RcloneRemote::new(
                tool,
                "stub:backups",
                None,
            )),
            directory,
        }
    }

    fn control(&self, name: &str) -> PathBuf {
        self.directory.path().join("control").join(name)
    }

    fn at_remote(&self) -> PathBuf {
        self.directory.path().join("remote/backups").join(NAME)
    }

    /// The names in the remote folder.
    fn names(&self) -> Vec<String> {
        std::fs::read_dir(self.directory.path().join("remote/backups"))
            .expect("remote")
            .map(|entry| {
                entry
                    .expect("entry")
                    .file_name()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect()
    }

    /// Makes the remote report `file`'s SHA-256 as the archive's.
    async fn report_digest_of(&self, file: &Path) {
        let digest = rd_files::compute_checksum(file, ChecksumAlgorithm::Sha256)
            .await
            .expect("digest");
        std::fs::write(self.control("sha256"), digest.value).expect("digest file");
    }

    async fn deliver(&self) -> Delivery {
        rd_backup::deliver::deliver(
            &self.destination,
            &self.directory.path().join("staged.rdbackup"),
            NAME,
            QUICK,
        )
        .await
    }

    fn assert_saved(&self, delivery: &Delivery, attempts: u32) {
        let stored = delivery.result.as_ref().expect("saved");
        assert_eq!(stored.location, format!("stub:backups/{NAME}"));
        assert_eq!(delivery.attempts, attempts);
        assert_eq!(std::fs::read(self.at_remote()).expect("archive"), ARCHIVE);
        assert_eq!(self.names(), [NAME], "one archive and nothing beside it");
    }

    fn assert_refused(&self, delivery: &Delivery, attempts: u32, content: &[u8]) {
        assert!(
            matches!(delivery.result, Err(DestinationError::NameTaken(_))),
            "{delivery:?}"
        );
        assert_eq!(delivery.attempts, attempts);
        assert_eq!(std::fs::read(self.at_remote()).expect("file"), content);
    }
}

fn stub_rclone(directory: &Path) -> PathBuf {
    let script = directory.join("rclone");
    let body = format!(
        r#"#!/bin/sh
root='{directory}/remote'
control='{directory}/control'
verb="$1"; shift
hash=''
while [ "$#" -gt 0 ] && [ "$1" != "--" ]; do [ "$1" = "--hash" ] && hash=1; shift; done
shift
map() {{ case "$1" in stub:*) printf '%s/%s' "$root" "${{1#stub:}}" ;; *) printf '%s' "$1" ;; esac; }}
entry() {{
  hashes=''
  if [ -n "$hash" ] && [ -f "$control/sha256" ]; then
    hashes=",\"Hashes\":{{\"sha256\":\"$(cat "$control/sha256")\"}}"
  fi
  printf '{{"Path":"%s","Name":"%s","Size":%s,"IsDir":false%s}}' \
    "$(basename "$1")" "$(basename "$1")" "$(wc -c < "$1" | tr -d ' ')" "$hashes"
}}
case "$verb" in
  copyto) cp "$(map "$1")" "$(map "$2")" ;;
  moveto) from=$(map "$1"); [ -f "$from" ] || exit 4
          mv "$from" "$(map "$2")"; touch "$control/renamed"
          if [ -f "$control/rename-unanswered" ]; then echo 'connection reset' >&2; exit 1; fi ;;
  deletefile) file=$(map "$1"); [ -f "$file" ] || exit 4; rm "$file" ;;
  lsjson) target=$(map "$1")
          if [ -f "$control/renamed" ] && [ ! -f "$control/failed" ]; then
            touch "$control/failed"
            [ -f "$control/replace" ] && cp "$control/replace" "$target/{NAME}"
            echo 'connection reset' >&2; exit 1
          fi
          if [ -f "$target" ]; then printf '['; entry "$target"; printf ']'; exit 0; fi
          [ -d "$target" ] || exit 3
          printf '['; sep=''
          for file in "$target"/*; do
            [ -f "$file" ] || continue
            printf '%s' "$sep"; entry "$file"; sep=','
          done
          printf ']' ;;
  *) echo "unknown verb $verb" >&2; exit 1 ;;
esac
"#,
        directory = directory.display()
    );
    std::fs::write(&script, body).expect("script");
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    script
}

#[tokio::test]
async fn an_archive_whose_check_went_unanswered_is_saved_by_the_next_attempt() {
    let remote = Remote::new();
    let delivery = remote.deliver().await;
    remote.assert_saved(&delivery, 2);
}

#[tokio::test]
async fn a_checksum_the_remote_gives_confirms_the_archive() {
    let remote = Remote::new();
    remote
        .report_digest_of(&remote.directory.path().join("staged.rdbackup"))
        .await;
    let delivery = remote.deliver().await;
    remote.assert_saved(&delivery, 2);
}

/// The rename happened and its answer was lost: the archive is there all the same.
#[tokio::test]
async fn an_archive_whose_rename_went_unanswered_is_saved_by_a_later_attempt() {
    let remote = Remote::new();
    std::fs::write(remote.control("rename-unanswered"), b"").expect("control");
    let delivery = remote.deliver().await;
    // The rename's lost answer, then the listing's, then the archive is found.
    remote.assert_saved(&delivery, 3);
}

/// Another file took the name in between. By its size or by the checksum the remote gives it is
/// not the archive, and it is neither counted, replaced nor deleted.
#[tokio::test]
async fn a_file_that_is_not_the_archive_stays_an_error() {
    let remote = Remote::new();
    std::fs::write(remote.control("replace"), b"shorter").expect("replace");
    let delivery = remote.deliver().await;
    remote.assert_refused(&delivery, 2, b"shorter");

    let remote = Remote::new();
    assert_eq!(FOREIGN.len(), ARCHIVE.len());
    std::fs::write(remote.control("replace"), FOREIGN).expect("replace");
    remote.report_digest_of(&remote.control("replace")).await;
    let delivery = remote.deliver().await;
    remote.assert_refused(&delivery, 2, FOREIGN);
}

/// A file that was there before the first attempt was never this run's, whatever its size.
#[tokio::test]
async fn a_file_that_was_there_first_is_refused_at_once() {
    let remote = Remote::new();
    std::fs::write(remote.at_remote(), FOREIGN).expect("foreign");
    let delivery = remote.deliver().await;
    remote.assert_refused(&delivery, 1, FOREIGN);
    assert_eq!(remote.destination.kind(), "rclone");
}
