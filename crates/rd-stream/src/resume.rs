//! Going on with a recording a crash or a power loss interrupted (RD-1620-09).
//!
//! A recording cannot be fetched again, so what an earlier run left on disk is counted in
//! before anything new is written: its parts stay the recording's own, in order, and the next
//! part gets a number neither the stored history nor the folder has used. The history alone is
//! not enough for that. It names the part that was open when the service died, not how much of
//! it reached the disk, and the last write may not have reached the database at all.

use std::{
    collections::{BTreeMap, HashSet},
    fs::Metadata,
    io::Read as _,
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard, PoisonError},
};

use rd_core::{RecordingSegment, RecordingState, SegmentEnd, Timestamp};

use crate::segments::{SEGMENT_EXTENSION, next_name};

/// How much of an earlier part is looked at to tell a recording from a file whose length
/// survived a power loss and whose content did not.
const CONTENT_SAMPLE: u64 = 64 * 1024;

/// Highest part number read off a file name; anything above it is not a part of ours.
const MAX_PART_NUMBER: u32 = 999_999;

/// What the earlier runs of a recording left.
#[derive(Debug)]
pub(crate) struct Earlier {
    /// The parts that go into the finished recording, in order; empty for a first run.
    pub(crate) state: RecordingState,
    /// The first number no earlier part has.
    pub(crate) next_index: u32,
}

/// Counts in what earlier runs of this recording left in `directory`.
///
/// `recorded_before` says the queue row already holds bytes. Together with a part the history
/// has as open it tells an interrupted recording from a first run, or one that was reset: those
/// start with an empty history and only keep off the numbers that are taken.
///
/// A part that is missing or holds nothing is left out of the history, so that it cannot spoil
/// the joining of the others; its number stays used.
pub(crate) fn take_stock(
    directory: &Path,
    stem: &str,
    stored: Option<RecordingState>,
    recorded_before: bool,
) -> Earlier {
    let stored = stored.unwrap_or_default();
    let has_open = stored
        .segments
        .iter()
        .any(|segment| segment.reason == SegmentEnd::Open);
    let known = stored
        .segments
        .iter()
        .map(|segment| segment.index)
        .max()
        .unwrap_or(0);
    let on_disk = parts_on_disk(directory, stem);
    let last = on_disk.keys().next_back().copied().unwrap_or(0).max(known);

    let mut state = RecordingState::default();
    if has_open || recorded_before {
        state.reconnects = stored.reconnects;
        state.segments = stored.segments;
        if !has_open {
            // The part that was being written is not in the history: it never got there.
            let unlisted = on_disk
                .into_iter()
                .filter(|(index, _)| *index > known)
                .map(|(index, file_name)| open_segment(index, file_name, None));
            state.segments.extend(unlisted);
        }
        state.segments.sort_by_key(|segment| segment.index);
        let mut interrupted = 0_u32;
        state.segments.retain_mut(|segment| {
            let was_open = segment.reason == SegmentEnd::Open;
            let kept = settle(directory, segment);
            interrupted += u32::from(kept && was_open);
            kept
        });
        state.reconnects = state.reconnects.saturating_add(interrupted);
    }
    Earlier {
        state,
        next_index: last + 1,
    }
}

/// A part streamlink is writing, as the history has it until the part ends.
pub(crate) fn open_segment(
    index: u32,
    file_name: String,
    started_at: Option<Timestamp>,
) -> RecordingSegment {
    RecordingSegment {
        index,
        file_name,
        bytes: 0,
        started_at: started_at.unwrap_or_default(),
        ended_at: None,
        reason: SegmentEnd::Open,
    }
}

/// Brings one part of the history up to what is on disk; `false` when nothing usable is there.
fn settle(directory: &Path, segment: &mut RecordingSegment) -> bool {
    let path = directory.join(&segment.file_name);
    let Some(metadata) = recorded(&path) else {
        tracing::warn!(
            part = %segment.file_name,
            "an earlier part of the recording is missing or empty and is left out"
        );
        return false;
    };
    segment.bytes = metadata.len();
    if segment.reason == SegmentEnd::Open {
        let ended = modified(&metadata);
        // A part that was found on disk alone has no known start.
        if segment.started_at == Timestamp::default() {
            segment.started_at = ended;
        }
        segment.ended_at = Some(ended);
        segment.reason = SegmentEnd::Disconnect;
    }
    true
}

/// The file at `path` when it holds a recording. An empty one is removed, as the empty file of
/// a failed attempt always is.
fn recorded(path: &Path) -> Option<Metadata> {
    let metadata = std::fs::symlink_metadata(path)
        .ok()
        .filter(Metadata::is_file)?;
    if metadata.len() == 0 {
        let _ = std::fs::remove_file(path);
        return None;
    }
    let mut sample = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take(CONTENT_SAMPLE)
        .read_to_end(&mut sample)
        .ok()?;
    sample.iter().any(|byte| *byte != 0).then_some(metadata)
}

fn modified(metadata: &Metadata) -> Timestamp {
    metadata
        .modified()
        .ok()
        .and_then(|time| jiff::Timestamp::try_from(time).ok())
        .map_or_else(Timestamp::now, Timestamp::from)
}

/// Every entry of `directory` named like a part of `stem`, by number.
fn parts_on_disk(directory: &Path, stem: &str) -> BTreeMap<u32, String> {
    let entries = match std::fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) => {
            // Nothing is overwritten for it: `free_part` looks at each name again.
            tracing::warn!(%error, "the recording's folder could not be listed");
            return BTreeMap::new();
        }
    };
    entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            Some((part_number(&name, stem)?, name))
        })
        .collect()
}

/// The number in `name` when it is exactly the name the recorder gives that part of `stem`.
fn part_number(name: &str, stem: &str) -> Option<u32> {
    let index = name
        .strip_prefix(stem)?
        .strip_prefix(".part")?
        .strip_suffix(SEGMENT_EXTENSION)?
        .strip_suffix('.')?
        .parse::<u32>()
        .ok()?;
    ((1..=MAX_PART_NUMBER).contains(&index) && next_name(stem, index) == name).then_some(index)
}

/// The parts being written right now. Two channels of one name that go live in the same second
/// share folder and stem, and a part has no file yet when the other recording looks for it.
static BEING_WRITTEN: Mutex<Option<HashSet<PathBuf>>> = Mutex::new(None);

fn being_written() -> MutexGuard<'static, Option<HashSet<PathBuf>>> {
    BEING_WRITTEN.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A part's name, this recording's alone until the value is dropped.
#[derive(Debug)]
pub(crate) struct PartName {
    pub(crate) index: u32,
    pub(crate) file_name: String,
    pub(crate) path: PathBuf,
}

impl Drop for PartName {
    fn drop(&mut self) {
        if let Some(paths) = being_written().as_mut() {
            paths.remove(&self.path);
        }
    }
}

/// The first part from number `from` on whose name nothing has, a dangling link included.
pub(crate) fn free_part(directory: &Path, stem: &str, from: u32) -> PartName {
    let mut index = from.max(1);
    loop {
        let file_name = next_name(stem, index);
        let path = directory.join(&file_name);
        let claimed = being_written().get_or_insert_default().insert(path.clone());
        if claimed {
            let part = PartName {
                index,
                file_name,
                path,
            };
            // Looked at after the claim: a recording that let go of the name has left its file.
            if std::fs::symlink_metadata(&part.path).is_err() {
                return part;
            }
        }
        index += 1;
    }
}

#[cfg(test)]
#[path = "resume_tests.rs"]
mod tests;
