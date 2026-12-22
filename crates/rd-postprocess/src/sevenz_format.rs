use std::{
    fs::File,
    io::{Read, Seek, Write},
    path::Path,
};

use anyhow::{Context, Result, bail};
use sevenz_rust2::{ArchiveEntry, Password};

use crate::{
    ArchiveLimits, ExtractionError, ExtractionReport, ProgressSender,
    archive::{enforce_limits, safe_relative, validate_tree},
    progress::{ExtractProgress, report as report_progress},
};

/// Extracts a 7z archive (single file or a `MultiVolumeReader`) into `staging`.
pub(crate) fn extract_seven_zip<R: Read + Seek>(
    reader: R,
    staging: &Path,
    limits: ArchiveLimits,
    password: Option<&str>,
    progress: Option<&ProgressSender>,
) -> Result<ExtractionReport, ExtractionError> {
    let mut report = ExtractionReport::default();
    let secret = password.map_or_else(Password::empty, Password::from);
    let result = sevenz_rust2::decompress_with_extract_fn_and_password(
        reader,
        staging,
        secret,
        // `_destination` is the path the library computed, and it is deliberately ignored:
        // `write_member` checks the name itself and writes under the name it checked. The two
        // agree today because `sevenz_rust2` derives the destination from the very same
        // `entry.name()` — a library that stops doing so would silently decouple the check from
        // the write, with nothing here failing to compile. The ZIP reader joins the checked name
        // itself for the same reason (`zip_format.rs`).
        |entry, reader, _destination| {
            write_member(entry, reader, staging, limits, &mut report, progress)
                .map(|()| true)
                .map_err(|error| {
                    sevenz_rust2::Error::from(std::io::Error::other(error.to_string()))
                })
        },
    );
    match result {
        Ok(()) => {
            validate_tree(staging, limits)?;
            Ok(report)
        }
        Err(error) => Err(map_error(error, password.is_some())),
    }
}

/// Writes one member below `staging`, under the name [`safe_relative`] accepted, and counts it
/// against `limits` before the first byte.
///
/// A function of its own so a test can hand it a name directly (RD-1620-19): `sevenz_rust2`
/// refuses an escaping name itself before it calls back (0.29's `safe_join`), so no archive
/// shows whether this check is there.
fn write_member(
    entry: &ArchiveEntry,
    reader: &mut dyn Read,
    staging: &Path,
    limits: ArchiveLimits,
    report: &mut ExtractionReport,
    progress: Option<&ProgressSender>,
) -> Result<()> {
    let relative = safe_relative(entry.name())?;
    if relative.as_os_str().is_empty() {
        return Ok(());
    }
    let output = staging.join(relative);
    if entry.is_directory() {
        std::fs::create_dir_all(&output)?;
        return Ok(());
    }
    report.files = report.files.saturating_add(1);
    report.uncompressed_bytes = report
        .uncompressed_bytes
        .checked_add(entry.size())
        .context("7z size overflow")?;
    enforce_limits(*report, limits)?;
    if let Some(parent) = output.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut target = File::create(&output)?;
    let copied = std::io::copy(
        &mut reader.take(entry.size().saturating_add(1)),
        &mut target,
    )?;
    if copied != entry.size() {
        bail!("7z member size changed during extraction");
    }
    target.flush()?;
    report_progress(
        progress,
        ExtractProgress {
            done_bytes: report.uncompressed_bytes,
            total_bytes: None,
            percent: None,
            current: Some(entry.name().to_owned()),
        },
    );
    Ok(())
}

/// `MaybeBadPassword` and a failed checksum are the in-process twins of what `7z` reports as
/// exit 2: an encrypted member that would not come out. Neither says whether the key or the data
/// was wrong, so neither is reported as a certainty any more (RD-107-11).
fn map_error(error: sevenz_rust2::Error, with_password: bool) -> ExtractionError {
    match error {
        sevenz_rust2::Error::PasswordRequired => ExtractionError::PasswordRequired,
        sevenz_rust2::Error::MaybeBadPassword(_) if !with_password => {
            ExtractionError::PasswordRequired
        }
        sevenz_rust2::Error::MaybeBadPassword(_) => ExtractionError::PasswordOrDataDamaged,
        // Without a password the reader would have raised `PasswordRequired` for an encrypted
        // member, so a checksum failure here is plain damage.
        sevenz_rust2::Error::ChecksumVerificationFailed if !with_password => {
            ExtractionError::DataDamaged
        }
        sevenz_rust2::Error::ChecksumVerificationFailed => ExtractionError::PasswordOrDataDamaged,
        other => ExtractionError::Other(anyhow::anyhow!("{other}")),
    }
}

#[cfg(test)]
mod tests {
    use std::{fs::File, path::Path};

    use sevenz_rust2::{ArchiveEntry, ArchiveWriter};

    use super::{extract_seven_zip, map_error, write_member};
    use crate::{ArchiveLimits, ExtractionError, ExtractionReport};

    const CONTENT: &[u8] = b"content";

    /// A 7z archive with one small member per name, taken as given: the writer checks none.
    fn archive_with(path: &Path, names: &[&str]) {
        let mut writer = ArchiveWriter::create(path).expect("create 7z");
        for name in names {
            writer
                .push_archive_entry(ArchiveEntry::new_file(name), Some(CONTENT))
                .expect("member");
        }
        writer.finish().expect("finish 7z");
    }

    /// A folder `outer/staging` in `temp`, so a name that leaves staging still lands in `temp`.
    fn staging_in(temp: &Path) -> std::path::PathBuf {
        let staging = temp.join("outer").join("staging");
        std::fs::create_dir_all(&staging).expect("staging");
        staging
    }

    /// The written path is the checked path, not whatever the library handed the callback.
    #[test]
    fn a_member_is_written_under_the_name_that_was_checked() {
        let temp = tempfile::tempdir().expect("temporary directory");
        let archive = temp.path().join("nested.7z");
        archive_with(&archive, &[r"sub\dir/./file.bin"]);
        let staging = staging_in(temp.path());

        let report = extract_seven_zip(
            File::open(&archive).expect("archive"),
            &staging,
            ArchiveLimits::default(),
            None,
            None,
        )
        .expect("an ordinary member");

        assert_eq!(report.files, 1);
        assert_eq!(
            std::fs::read(staging.join("sub").join("dir").join("file.bin")).expect("the member"),
            CONTENT
        );
    }

    /// A member whose name leads out of staging fails the unpack and is written nowhere
    /// (RD-1620-19). The library refuses it too, so this holds what comes out of both checks;
    /// the test below holds ours alone.
    #[test]
    fn an_archive_with_a_name_out_of_staging_writes_nothing_outside() {
        let temp = tempfile::tempdir().expect("temporary directory");
        let archive = temp.path().join("outside.7z");
        archive_with(&archive, &["../outside.txt"]);
        let staging = staging_in(temp.path());

        let refused = extract_seven_zip(
            File::open(&archive).expect("archive"),
            &staging,
            ArchiveLimits::default(),
            None,
            None,
        );

        assert!(refused.is_err(), "{refused:?}");
        assert!(!temp.path().join("outer").join("outside.txt").exists());
        assert_eq!(std::fs::read_dir(&staging).expect("staging").count(), 0);
    }

    /// Our own check, with the library's out of the way: every member goes through
    /// `write_member`, which refuses the name before it creates anything.
    #[test]
    fn a_name_out_of_staging_is_refused_before_anything_is_created() {
        let temp = tempfile::tempdir().expect("temporary directory");
        let staging = staging_in(temp.path());
        let absolute = temp.path().join("absolute.txt");
        for name in [
            "../outside.txt",
            r"..\outside.txt",
            "sub/../../outside.txt",
            absolute.to_str().expect("a UTF-8 path"),
        ] {
            let mut entry = ArchiveEntry::new_file(name);
            entry.size = CONTENT.len() as u64;
            let mut content = CONTENT;
            let mut report = ExtractionReport::default();
            let refused = write_member(
                &entry,
                &mut content,
                &staging,
                ArchiveLimits::default(),
                &mut report,
                None,
            )
            .expect_err("a name out of staging");
            assert!(
                refused.to_string().contains("escapes staging"),
                "{name}: {refused}"
            );
            assert_eq!(report, ExtractionReport::default(), "{name}");
        }
        assert!(!temp.path().join("outer").join("outside.txt").exists());
        assert!(!absolute.exists());
        assert_eq!(std::fs::read_dir(&staging).expect("staging").count(), 0);
    }

    #[test]
    fn an_encrypted_member_that_failed_is_never_a_certain_wrong_password() {
        // RD-107-11: the in-process reader is in exactly the position `7z` exit 2 is - it cannot
        // separate a wrong key from damaged bytes, so it must not claim it can.
        assert!(matches!(
            map_error(sevenz_rust2::Error::ChecksumVerificationFailed, true),
            ExtractionError::PasswordOrDataDamaged
        ));
        assert!(matches!(
            map_error(
                sevenz_rust2::Error::MaybeBadPassword(std::io::Error::other("bad")),
                true
            ),
            ExtractionError::PasswordOrDataDamaged
        ));
    }

    #[test]
    fn without_a_password_a_checksum_failure_is_plain_damage() {
        assert!(matches!(
            map_error(sevenz_rust2::Error::ChecksumVerificationFailed, false),
            ExtractionError::DataDamaged
        ));
        assert!(matches!(
            map_error(sevenz_rust2::Error::PasswordRequired, false),
            ExtractionError::PasswordRequired
        ));
    }
}
