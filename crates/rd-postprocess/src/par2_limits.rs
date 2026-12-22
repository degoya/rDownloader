//! What a PAR2 set may declare before `rust-par2` reads it (RD-1620-06).
//!
//! The library takes every number of a set as given: a packet's length is where it reads on, the
//! slice size is a buffer, the block count a list. So the numbers are held against limits first,
//! and a set outside them is an ordinary failed step that says which one.
//!
//! ## The limits, and the room they leave
//!
//! - [`MAX_BLOCKS`], 32768, is the format's own: a set has at most that many input blocks.
//! - [`MAX_SLICE_BYTES`], 128 MiB. The common creators cut a release into about 2000 blocks when
//!   nobody says otherwise, which this carries to 250 GiB; at 32768 blocks it is 4 TiB. It is
//!   also what bounds the memory: verification holds two slices per file it reads at once,
//!   and the repair reads 24 at a time.
//! - [`MAX_PACKET_BYTES`] is a recovery packet of the largest slice, the longest packet there is.
//!   The index packets stay far below it (the checksums of 32768 blocks are 640 KiB).
//! - [`MAX_REPAIR_BLOCKS`], 16384: the repair solves a square system over the damaged blocks,
//!   eight bytes per cell, so 2 GiB at this size. Half of the largest set there is.
//!
//! What a repair loads beyond that is the recovery data itself, as many bytes as lie on disk.
//!
//! ## What is read
//!
//! [`check_files`] walks the packets of the index and of every `.par2` file beside it, because
//! the library reads them all when it counts the recovery blocks, whatever set they belong to.
//! [`check_set`] holds the figures of the *parsed* index, so what is checked is exactly what the
//! verification and the repair go on to use; of the other files it uses only the count.

use std::{
    collections::HashSet,
    fs::File,
    io::{self, BufReader, Read, Seek},
    path::{Path, PathBuf},
};

/// The largest slice (block) a set may use.
pub(crate) const MAX_SLICE_BYTES: u64 = 128 * 1024 * 1024;
/// The most input blocks, and the most files, a set may describe.
pub(crate) const MAX_BLOCKS: u64 = 32_768;
/// The most damaged blocks a repair takes on.
pub(crate) const MAX_REPAIR_BLOCKS: u32 = 16_384;
/// The longest packet: header, exponent and one slice of recovery data.
pub(crate) const MAX_PACKET_BYTES: u64 = HEADER_BYTES + 4 + MAX_SLICE_BYTES;

const MAGIC: &[u8; 8] = b"PAR2\0PKT";
const HEADER_BYTES: u64 = 64;
/// The magic and the length: what the walk reads of a packet.
const PREFIX_BYTES: u64 = 16;

/// The limit a set does not keep, in words for the step's `detail`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct LimitExceeded(pub(crate) String);

/// Walks the packets of `index` and of every `.par2` file in `directory`.
///
/// A file that cannot be opened or read to its end is no refusal: the library gives up on it at
/// the same place, and says so for the index.
pub(crate) fn check_files(index: &Path, directory: &Path) -> Result<(), LimitExceeded> {
    for path in files_read(index, directory) {
        let Ok(file) = File::open(&path) else {
            continue;
        };
        let Ok(metadata) = file.metadata() else {
            continue;
        };
        if metadata.is_file() {
            check_packets(file, metadata.len()).map_err(|LimitExceeded(reason)| {
                let name = path.file_name().unwrap_or(path.as_os_str());
                LimitExceeded(format!("{}: {reason}", name.to_string_lossy()))
            })?;
        }
    }
    Ok(())
}

/// The files the library opens for `index`: itself, and by the library's own rule every
/// directory entry with the extension.
fn files_read(index: &Path, directory: &Path) -> Vec<PathBuf> {
    let mut files = vec![index.to_path_buf()];
    if let Ok(entries) = std::fs::read_dir(directory) {
        files.extend(entries.flatten().map(|entry| entry.path()).filter(|path| {
            path != index
                && path
                    .extension()
                    .is_some_and(|extension| extension.eq_ignore_ascii_case("par2"))
        }));
    }
    files
}

/// Walks the packets of one file the way the library does and refuses a length no packet has.
///
/// Every step goes forward, so the walk ends. A length below the header's or off the multiple
/// of four is passed over as the library passes over it, and a packet that ends behind the file
/// ends the walk: both are what a volume with missing articles looks like.
pub(crate) fn check_packets<R: Read + Seek>(
    reader: R,
    file_size: u64,
) -> Result<(), LimitExceeded> {
    let mut walk = Walk {
        reader: BufReader::new(reader),
        at: 0,
    };
    let mut position = 0;
    while position < file_size {
        let mut prefix = [0_u8; PREFIX_BYTES as usize];
        let Ok(read) = walk.read_at(position, &mut prefix) else {
            return Ok(());
        };
        if read < MAGIC.len() {
            return Ok(());
        }
        let (magic, length) = prefix.split_at(MAGIC.len());
        if magic != MAGIC {
            match walk.next_magic(position + MAGIC.len() as u64, file_size) {
                Ok(Some(next)) => position = next,
                Ok(None) | Err(_) => return Ok(()),
            }
            continue;
        }
        let Ok(length) = <[u8; 8]>::try_from(length) else {
            return Ok(());
        };
        if read < prefix.len() {
            return Ok(());
        }
        let length = u64::from_le_bytes(length);
        if length < HEADER_BYTES || !length.is_multiple_of(4) {
            position += PREFIX_BYTES;
            continue;
        }
        if length > MAX_PACKET_BYTES {
            return Err(LimitExceeded(format!(
                "a packet of {length} bytes is over the limit of {MAX_PACKET_BYTES}"
            )));
        }
        position += length;
    }
    Ok(())
}

/// A reader that is asked for places in a file rather than for the next bytes, and keeps its
/// buffer across short steps.
struct Walk<R> {
    reader: BufReader<R>,
    at: u64,
}

impl<R: Read + Seek> Walk<R> {
    /// Fills `buffer` from `position`, short only at the end of the file.
    fn read_at(&mut self, position: u64, buffer: &mut [u8]) -> io::Result<usize> {
        let step = i64::try_from(i128::from(position) - i128::from(self.at))
            .map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
        self.reader.seek_relative(step)?;
        self.at = position;
        let mut filled = 0;
        while filled < buffer.len() {
            match self.reader.read(&mut buffer[filled..]) {
                Ok(0) => break,
                Ok(read) => {
                    filled += read;
                    self.at += read as u64;
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => return Err(error),
            }
        }
        Ok(filled)
    }

    /// Where the next packet begins at or after `from`.
    fn next_magic(&mut self, mut from: u64, file_size: u64) -> io::Result<Option<u64>> {
        let mut chunk = [0_u8; 4096];
        while from < file_size {
            let read = self.read_at(from, &mut chunk)?;
            let found = chunk[..read]
                .windows(MAGIC.len())
                .position(|window| window == MAGIC);
            if let Some(offset) = found {
                return Ok(Some(from + offset as u64));
            }
            if read < chunk.len() {
                return Ok(None);
            }
            // The last bytes again: the magic may lie across two chunks.
            from += (read - (MAGIC.len() - 1)) as u64;
        }
        Ok(None)
    }
}

/// Holds the figures of a parsed index against the limits.
pub(crate) fn check_set(set: &rust_par2::Par2FileSet) -> Result<(), LimitExceeded> {
    let slice = set.slice_size;
    if slice == 0 || !slice.is_multiple_of(4) || slice > MAX_SLICE_BYTES {
        return Err(LimitExceeded(format!(
            "a slice size of {slice} bytes is not a multiple of four up to {MAX_SLICE_BYTES}"
        )));
    }
    let files = set.files.len().max(set.file_order.len());
    if files as u64 > MAX_BLOCKS {
        return Err(LimitExceeded(format!(
            "{files} files are over the limit of {MAX_BLOCKS}"
        )));
    }
    // The library numbers the blocks along this list, so a file named twice counts twice there.
    let listed: HashSet<_> = set.file_order.iter().collect();
    if listed.len() != set.file_order.len() {
        return Err(LimitExceeded("a file is listed more than once".to_owned()));
    }
    let blocks = set.files.values().fold(0_u64, |blocks, file| {
        blocks.saturating_add(file.size.div_ceil(slice))
    });
    if blocks > MAX_BLOCKS {
        return Err(LimitExceeded(format!(
            "{blocks} blocks are over the limit of {MAX_BLOCKS}"
        )));
    }
    Ok(())
}

/// Holds the size of a repair against its limit, once the verification has counted the damage.
pub(crate) fn check_repair(blocks_needed: u32) -> Result<(), LimitExceeded> {
    if blocks_needed > MAX_REPAIR_BLOCKS {
        return Err(LimitExceeded(format!(
            "a repair of {blocks_needed} blocks is over the limit of {MAX_REPAIR_BLOCKS}"
        )));
    }
    Ok(())
}
