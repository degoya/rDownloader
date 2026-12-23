//! Turning a remote SFTP directory into the reviewable [`RemoteListing`].
//!
//! SFTP reports file type and size in a defined structure, so unlike FTP there is no
//! listing dialect to guess at; the only judgement calls are how far to walk and which
//! entries are safe to store locally.
//!
//! A directory is read reply by reply and the reading stops at the bounds below, so none is held
//! in memory beyond them (RD-1630-05). russh-sftp's own `read_dir` collects all of it first.

use rd_core::{
    ByteCount, ListingLimit, MAX_REMOTE_ENTRIES, RemoteEntry, RemoteListing, Timestamp,
    is_safe_relative_path,
};
use rd_transfer_file::{DirectoryLister, ListedEntry};
use russh_sftp::client::{RawSftpSession, error::Error, rawsession::SftpResult};
use russh_sftp::protocol::{File, FileAttributes, SftpHandle, StatusCode};

/// The most entries read from one directory. A review ends at [`MAX_REMOTE_ENTRIES`], which stops
/// the reading first; this bounds a directory whose names are nothing usable.
const MAX_LISTING_ENTRIES: usize = 4 * MAX_REMOTE_ENTRIES;

/// The most bytes of names read from one directory: over 3 KiB for each entry a review holds.
const MAX_LISTING_BYTES: usize = 16 * 1024 * 1024;

/// Walks `root` recursively and returns everything below it, through the walk SFTP shares with
/// FTP (`rd_transfer_file::walk`): bounded on entry count and depth, breadth first.
pub(crate) async fn walk(sftp: &RawSftpSession, root: &str) -> anyhow::Result<RemoteListing> {
    let mut lister = SftpLister { sftp, cut: false };
    let (entries, truncated) = rd_transfer_file::walk(&mut lister, root, "sftp").await?;
    // Said even if the walk dropped so many of the entries read that it stayed below its bound.
    let truncated = truncated.or(lister.cut.then_some(ListingLimit::EntryCount));
    Ok(RemoteListing {
        root: root.to_owned(),
        single_file: false,
        entries,
        // SFTP reads from an explicit offset, so resume is always available.
        supports_resume: true,
        truncated,
    })
}

/// A directory whose listing exceeds the bounds before it named enough entries for a review.
#[derive(Debug)]
pub(crate) struct ListingTooLarge;

impl std::fmt::Display for ListingTooLarge {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("the SFTP listing exceeds the size a review can hold")
    }
}

impl std::error::Error for ListingTooLarge {}

/// One SFTP directory read.
struct SftpLister<'a> {
    sftp: &'a RawSftpSession,
    /// Whether a directory held more entries than were read.
    cut: bool,
}

impl DirectoryLister for SftpLister<'_> {
    async fn list(&mut self, absolute: &str) -> anyhow::Result<Option<Vec<ListedEntry>>> {
        let listed = match read(self.sftp, absolute).await {
            Ok(listed) => listed,
            // A directory that became unreadable mid-walk should not lose the entries
            // already collected from its siblings.
            Err(error) => {
                tracing::warn!(%error, "skipping unreadable SFTP directory");
                return Ok(None);
            }
        };
        match listed.end {
            ListingEnd::Whole => {}
            ListingEnd::Enough => self.cut = true,
            ListingEnd::TooLarge => return Err(ListingTooLarge.into()),
        }
        Ok(Some(listed.entries))
    }
}

/// The entries read from one directory.
struct Listed {
    entries: Vec<ListedEntry>,
    end: ListingEnd,
}

/// Why the reading of a directory ended.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ListingEnd {
    /// The server had no more to say.
    Whole,
    /// One entry more than a review holds was read; what follows would be dropped anyway.
    Enough,
    /// A bound on the listing itself was met first.
    TooLarge,
}

/// Opens, reads and closes the directory at `path`.
async fn read(sftp: &RawSftpSession, path: &str) -> SftpResult<Listed> {
    let handle = sftp.opendir(path).await?.handle;
    let listed = collect(sftp, &handle).await;
    // A server that stopped answering is not waited for a second time.
    if matches!(listed, Ok(_) | Err(Error::Status(_))) {
        let _ = sftp.close(handle).await;
    }
    listed
}

/// Takes the names of an open directory reply by reply, until it ends or a bound is met.
async fn collect(sftp: &RawSftpSession, handle: &SftpHandle) -> SftpResult<Listed> {
    let mut entries = Vec::new();
    let (mut seen, mut bytes) = (0_usize, 0_usize);
    // How many of them the review keeps: `.`, `..` and unsafe names are the walk's to drop.
    let mut usable = 0_usize;
    let end = 'reading: loop {
        let files = match sftp.readdir(handle.clone()).await {
            Ok(name) => name.files,
            Err(Error::Status(status)) if status.status_code == StatusCode::Eof => {
                break ListingEnd::Whole;
            }
            Err(error) => return Err(error),
        };
        // A reply names at least one entry; without one there is nothing to wait for.
        if files.is_empty() {
            break ListingEnd::Whole;
        }
        seen += files.len();
        for file in files {
            bytes += file.filename.len();
            usable += usize::from(is_safe_relative_path(&file.filename));
            entries.push(entry(file));
            if usable > MAX_REMOTE_ENTRIES {
                break 'reading ListingEnd::Enough;
            }
        }
        if seen >= MAX_LISTING_ENTRIES || bytes >= MAX_LISTING_BYTES {
            break ListingEnd::TooLarge;
        }
    };
    Ok(Listed { entries, end })
}

/// The entry a reply names.
fn entry(file: File) -> ListedEntry {
    let is_dir = file.attrs.is_dir();
    ListedEntry {
        name: file.filename,
        entry: RemoteEntry {
            path: String::new(),
            is_dir,
            size: (!is_dir).then(|| size_of(&file.attrs)).flatten(),
            modified: modified_at(&file.attrs),
            etag: None,
        },
        descend: is_dir && !file.attrs.is_symlink(),
    }
}

pub(crate) fn size_of(metadata: &FileAttributes) -> Option<ByteCount> {
    metadata.size.and_then(|size| ByteCount::new(size).ok())
}

pub(crate) fn modified_at(metadata: &FileAttributes) -> Option<Timestamp> {
    let modified = metadata.modified().ok()?;
    jiff::Timestamp::try_from(modified)
        .ok()
        .map(Timestamp::from_jiff)
}
