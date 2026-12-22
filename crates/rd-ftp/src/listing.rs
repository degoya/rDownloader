//! Turning a remote directory into the reviewable [`RemoteListing`].
//!
//! `MLSD` is preferred because its output is machine-defined; `LIST` is the fallback and is
//! parsed with `suppaftp`'s POSIX and DOS line parsers. Servers disagree wildly about
//! `LIST` formatting, so a line that parses as neither is skipped rather than guessed at.
//!
//! The lines are parsed as they arrive and the reading stops at the bounds of
//! [`crate::deadline`], so no listing is held in memory beyond them (RD-1620-13).

use std::time::Duration;

use rd_core::{
    ByteCount, ListingLimit, MAX_REMOTE_ENTRIES, RemoteEntry, RemoteListing, Timestamp,
    is_safe_relative_path,
};
use rd_transfer_file::{DirectoryLister, ListedEntry};
use suppaftp::list::{File, ListParser};
use suppaftp::tokio::{ImplAsyncFtpStream, TokioTlsStream};
use suppaftp::{FtpError, FtpResult, Status};
use tokio::io::{AsyncRead, AsyncReadExt};

use crate::client::Connection;
use crate::deadline::{GOODBYE, MAX_LINE_BYTES, MAX_LISTING_BYTES, MAX_LISTING_LINES, within};

/// How much of a listing is asked for at a time.
const READ_BYTES: usize = 16 * 1024;

/// Walks `root` recursively and returns everything below it, through the walk FTP shares with
/// SFTP (`rd_transfer_file::walk`): bounded on entry count and depth, breadth first.
pub(crate) async fn walk(connection: &mut Connection, root: &str) -> anyhow::Result<RemoteListing> {
    let mut lister = FtpLister {
        connection,
        cut: false,
    };
    let (entries, truncated) = rd_transfer_file::walk(&mut lister, root, "ftp").await?;
    // Said even if the walk dropped so many of the entries read that it stayed below its bound.
    let truncated = truncated.or(lister.cut.then_some(ListingLimit::EntryCount));
    Ok(RemoteListing {
        root: root.to_owned(),
        single_file: false,
        entries,
        truncated,
        supports_resume: false,
    })
}

/// A directory whose listing exceeds the bounds before it named enough entries for a review.
#[derive(Debug)]
pub(crate) struct ListingTooLarge;

impl std::fmt::Display for ListingTooLarge {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("the FTP listing exceeds the size a review can hold")
    }
}

impl std::error::Error for ListingTooLarge {}

/// One FTP directory read: `MLSD` where the server has it, `LIST` otherwise.
struct FtpLister<'a> {
    connection: &'a mut Connection,
    /// Whether a directory held more entries than were read.
    cut: bool,
}

impl DirectoryLister for FtpLister<'_> {
    async fn list(&mut self, absolute: &str) -> anyhow::Result<Option<Vec<ListedEntry>>> {
        let listed = match self.connection.entries(absolute, Dialect::Mlsd).await {
            Ok(listed) => listed,
            // Not every server implements MLSD; LIST is the universal fallback.
            Err(_) => self.connection.entries(absolute, Dialect::List).await?,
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
pub(crate) struct Listed {
    entries: Vec<ListedEntry>,
    end: ListingEnd,
}

/// Why the reading of a listing ended.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ListingEnd {
    /// The server had no more to say.
    Whole,
    /// One entry more than a review holds was read; what follows would be dropped anyway.
    Enough,
    /// A bound on the listing itself was met first.
    TooLarge,
}

/// Lists `path` over a data connection of its own. The opening, every read and the closing
/// reply have `step` each.
pub(crate) async fn read<T>(
    stream: &mut ImplAsyncFtpStream<T>,
    path: &str,
    dialect: Dialect,
    step: Duration,
) -> FtpResult<Listed>
where
    T: TokioTlsStream + Send + Sync + 'static,
{
    let command = match dialect {
        Dialect::Mlsd => format!("MLSD {path}"),
        Dialect::List => format!("LIST {path}"),
    };
    let expected = [Status::AboutToSend, Status::AlreadyOpen];
    let (_, mut data) = within(step, stream.custom_data_command(command, &expected)).await?;
    let listed = collect(&mut data, dialect, step).await?;
    if listed.end == ListingEnd::Whole {
        within(step, data.finish()).await?;
    } else {
        // Closed in the middle of it: the server says so, or says nothing.
        let _ = within(GOODBYE.min(step), data.finish()).await;
    }
    Ok(listed)
}

/// Parses the lines of a listing as they arrive, until it ends or a bound is met.
async fn collect(
    data: &mut (impl AsyncRead + Unpin),
    dialect: Dialect,
    step: Duration,
) -> FtpResult<Listed> {
    let mut entries = Vec::new();
    let mut line = Vec::new();
    let (mut bytes, mut lines) = (0_usize, 0_usize);
    let mut buffer = vec![0_u8; READ_BYTES];
    // How many of them the review keeps: `.`, `..` and unsafe names are the walk's to drop.
    let mut usable = 0_usize;
    let end = 'reading: loop {
        let read = within(step, async {
            data.read(&mut buffer)
                .await
                .map_err(FtpError::ConnectionError)
        })
        .await?;
        if read == 0 {
            // The last line may come without its end.
            entries.extend(entry(&line, dialect));
            break ListingEnd::Whole;
        }
        bytes += read;
        for piece in buffer[..read].split_inclusive(|byte| *byte == b'\n') {
            line.extend_from_slice(piece);
            if line.len() > MAX_LINE_BYTES {
                break 'reading ListingEnd::TooLarge;
            }
            if !piece.ends_with(b"\n") {
                continue;
            }
            if let Some(entry) = entry(&line, dialect) {
                usable += usize::from(is_safe_relative_path(&entry.name));
                entries.push(entry);
            }
            line.clear();
            lines += 1;
            if usable > MAX_REMOTE_ENTRIES {
                break 'reading ListingEnd::Enough;
            }
            if lines >= MAX_LISTING_LINES {
                break 'reading ListingEnd::TooLarge;
            }
        }
        if bytes >= MAX_LISTING_BYTES {
            break ListingEnd::TooLarge;
        }
    };
    Ok(Listed { entries, end })
}

/// The entry a line names.
fn entry(line: &[u8], dialect: Dialect) -> Option<ListedEntry> {
    let file = parse(&String::from_utf8_lossy(line), dialect)?;
    let is_dir = file.is_directory();
    Some(ListedEntry {
        name: file.name().to_owned(),
        entry: RemoteEntry {
            path: String::new(),
            is_dir,
            size: (!is_dir)
                .then(|| ByteCount::new(file.size() as u64).ok())
                .flatten(),
            modified: modified_at(&file),
            etag: None,
        },
        descend: is_dir && !file.is_symlink(),
    })
}

/// Which command produced a batch of lines.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Dialect {
    /// `MLSD`, whose `facts; name` form is defined by RFC 3659.
    Mlsd,
    /// `LIST`, whose output is whatever the server's operating system prints.
    List,
}

/// Parses one listing line.
///
/// The parser is chosen by the command that produced the line rather than by trying all of
/// them: `ListParser::parse_mlsd` accepts a POSIX line and hands back the entire line as the
/// name, so a fallback chain silently produces entries named
/// `-rw-r--r-- 1 owner group 1234 Jan 10 12:00 movie.mkv`.
fn parse(line: &str, dialect: Dialect) -> Option<File> {
    let trimmed = line.trim_end_matches(['\r', '\n']);
    if trimmed.trim().is_empty() {
        return None;
    }
    match dialect {
        // Some servers answer MLSD with LIST-style output. `ListParser::parse_mlsd` would accept
        // that and hand back the whole line as the file name, so the RFC 3659 shape
        // (`fact=value;... SP pathname`) is checked before trusting it.
        Dialect::Mlsd if !has_mlsd_facts(trimmed) => ListParser::parse_posix(trimmed)
            .or_else(|_| ListParser::parse_dos(trimmed))
            .ok(),
        Dialect::Mlsd => ListParser::parse_mlsd(trimmed).ok(),
        // `ls` prefixes its output with a `total <blocks>` summary line that names no file.
        Dialect::List if trimmed.starts_with("total ") => None,
        Dialect::List => ListParser::parse_posix(trimmed)
            .or_else(|_| ListParser::parse_dos(trimmed))
            .ok(),
    }
}

/// Whether a line carries an RFC 3659 fact list before its path name.
fn has_mlsd_facts(line: &str) -> bool {
    let Some((facts, name)) = line.split_once(' ') else {
        return false;
    };
    !name.is_empty() && facts.ends_with(';') && facts.contains('=')
}

fn modified_at(file: &File) -> Option<Timestamp> {
    jiff::Timestamp::try_from(file.modified())
        .ok()
        .map(Timestamp::from_jiff)
}

#[cfg(test)]
mod tests {
    use super::{Dialect, parse};

    #[test]
    fn posix_and_dos_lines_both_parse() {
        let posix = parse(
            "-rw-r--r-- 1 owner group 1234 Jan 10 12:00 movie.mkv",
            Dialect::List,
        )
        .expect("posix");
        assert_eq!(posix.name(), "movie.mkv");
        assert!(posix.is_file());
        assert_eq!(posix.size(), 1234);

        let dos = parse(
            "01-10-26  12:00PM       <DIR>          extras",
            Dialect::List,
        )
        .expect("dos");
        assert_eq!(dos.name(), "extras");
        assert!(dos.is_directory());
    }

    #[test]
    fn an_mlsd_line_parses_with_its_facts() {
        let file = parse(
            "type=file;size=42;modify=20260110120000; movie.mkv",
            Dialect::Mlsd,
        )
        .expect("mlsd");
        assert_eq!(file.name(), "movie.mkv");
        assert_eq!(file.size(), 42);
        assert!(file.is_file());
    }

    #[test]
    fn a_posix_line_answered_to_mlsd_is_still_parsed_correctly() {
        // The bug this locks in: `ListParser::parse_mlsd` accepts a POSIX line and returns the
        // whole line as the name, so a server that answers MLSD with LIST output would
        // produce an entry called
        // `-rw-r--r-- 1 owner group 1234 Jan 10 12:00 movie.mkv`.
        let line = "-rw-r--r-- 1 owner group 1234 Jan 10 12:00 movie.mkv";
        let file = parse(line, Dialect::Mlsd).expect("falls back to the posix parser");
        assert_eq!(file.name(), "movie.mkv");
        assert_eq!(file.size(), 1234);
    }

    #[test]
    fn only_a_real_fact_list_is_treated_as_mlsd() {
        assert!(super::has_mlsd_facts("type=file;size=42; movie.mkv"));
        assert!(!super::has_mlsd_facts(
            "-rw-r--r-- 1 owner group 1234 Jan 10 12:00 movie.mkv"
        ));
        // Facts but no name, and a name but no facts, are both malformed.
        assert!(!super::has_mlsd_facts("type=file;size=42; "));
        assert!(!super::has_mlsd_facts("movie.mkv"));
    }

    #[test]
    fn an_unparseable_line_is_skipped_rather_than_guessed() {
        // `ls` prints this summary before the entries; it names no file.
        assert!(parse("total 12", Dialect::List).is_none());
        assert!(parse("", Dialect::List).is_none());
        assert!(parse("   ", Dialect::Mlsd).is_none());
    }
}
