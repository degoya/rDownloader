use std::path::Path;

use rd_core::{RecordingSegment, RecordingState, SegmentEnd, Timestamp};

use super::{free_part, open_segment, part_number, take_stock};

fn part(directory: &Path, index: u32, content: &[u8]) {
    let name = crate::segments::next_name("show", index);
    std::fs::write(directory.join(name), content).expect("part");
}

fn ended(index: u32, bytes: u64) -> RecordingSegment {
    RecordingSegment {
        bytes,
        started_at: Timestamp::now(),
        ended_at: Some(Timestamp::now()),
        reason: SegmentEnd::Split,
        ..open_segment(index, crate::segments::next_name("show", index), None)
    }
}

fn history(segments: Vec<RecordingSegment>) -> Option<RecordingState> {
    Some(RecordingState {
        segments,
        ..RecordingState::default()
    })
}

fn indexes(state: &RecordingState) -> Vec<u32> {
    state.segments.iter().map(|segment| segment.index).collect()
}

#[test]
fn a_first_run_starts_at_one_with_an_empty_history() {
    let temp = tempfile::tempdir().expect("tempdir");
    let earlier = take_stock(temp.path(), "show", None, false);
    assert_eq!(earlier.next_index, 1);
    assert!(earlier.state.segments.is_empty());
}

#[test]
fn the_open_part_is_closed_with_what_reached_the_disk() {
    let temp = tempfile::tempdir().expect("tempdir");
    part(temp.path(), 1, b"first");
    part(temp.path(), 2, b"second part");
    let stored = history(vec![
        ended(1, 5),
        open_segment(2, "show.part002.ts".to_owned(), Some(Timestamp::now())),
    ]);
    let earlier = take_stock(temp.path(), "show", stored, false);
    assert_eq!(earlier.next_index, 3);
    assert_eq!(indexes(&earlier.state), [1, 2]);
    let last = &earlier.state.segments[1];
    assert_eq!(last.bytes, 11);
    assert_eq!(last.reason, SegmentEnd::Disconnect);
    assert!(last.ended_at.is_some());
    assert_eq!(earlier.state.reconnects, 1);
}

/// The history never reached the database, or only a part of it did.
#[test]
fn parts_the_history_does_not_know_are_taken_from_the_folder() {
    let temp = tempfile::tempdir().expect("tempdir");
    for index in [10, 2, 1] {
        part(temp.path(), index, b"footage");
    }
    let earlier = take_stock(temp.path(), "show", None, true);
    assert_eq!(earlier.next_index, 11);
    assert_eq!(indexes(&earlier.state), [1, 2, 10]);

    let earlier = take_stock(temp.path(), "show", history(vec![ended(1, 7)]), true);
    assert_eq!(indexes(&earlier.state), [1, 2, 10]);
}

/// A damaged part is left out, keeps its number and costs none of the others.
#[test]
fn a_damaged_part_does_not_lose_the_others() {
    let temp = tempfile::tempdir().expect("tempdir");
    part(temp.path(), 1, b"first");
    part(temp.path(), 2, &[0; 4096]);
    let stored = history(vec![
        ended(1, 5),
        open_segment(2, "show.part002.ts".to_owned(), Some(Timestamp::now())),
    ]);
    let earlier = take_stock(temp.path(), "show", stored, true);
    assert_eq!(indexes(&earlier.state), [1]);
    assert_eq!(earlier.next_index, 3);
    assert!(temp.path().join("show.part002.ts").exists());

    // An empty file is what a failed attempt leaves; it goes, as it always did.
    part(temp.path(), 3, b"");
    let stored = history(vec![
        ended(1, 5),
        open_segment(3, "show.part003.ts".to_owned(), Some(Timestamp::now())),
    ]);
    let earlier = take_stock(temp.path(), "show", stored, true);
    assert_eq!(indexes(&earlier.state), [1]);
    assert_eq!(earlier.next_index, 4);
    assert!(!temp.path().join("show.part003.ts").exists());
}

/// A recording that never ran does not take another one's parts for its own, and one that was
/// reset does not go on with the history of the run before.
#[test]
fn a_first_run_adopts_nothing_and_keeps_off_the_taken_numbers() {
    let temp = tempfile::tempdir().expect("tempdir");
    part(temp.path(), 1, b"somebody else's");
    let earlier = take_stock(temp.path(), "show", None, false);
    assert!(earlier.state.segments.is_empty());
    assert_eq!(earlier.next_index, 2);

    let earlier = take_stock(
        temp.path(),
        "show",
        history(vec![ended(1, 5), ended(2, 5)]),
        false,
    );
    assert!(earlier.state.segments.is_empty());
    assert_eq!(earlier.next_index, 3);
}

#[test]
fn only_the_recorders_own_names_count_as_parts() {
    assert_eq!(part_number("show.part001.ts", "show"), Some(1));
    assert_eq!(part_number("show.part1234.ts", "show"), Some(1234));
    for name in [
        "show.part1.ts",
        "show.part000.ts",
        "show.part+01.ts",
        "show.part001.mkv",
        "show 2.part001.ts",
        "show.ts",
    ] {
        assert_eq!(part_number(name, "show"), None, "{name}");
    }
}

#[test]
fn a_part_name_is_given_out_once_until_it_is_let_go() {
    let temp = tempfile::tempdir().expect("tempdir");
    let first = free_part(temp.path(), "show", 1);
    let second = free_part(temp.path(), "show", 1);
    assert_eq!((first.index, second.index), (1, 2));
    drop(first);
    assert_eq!(free_part(temp.path(), "show", 1).index, 1);
    part(temp.path(), 1, b"footage");
    assert_eq!(free_part(temp.path(), "show", 1).index, 3);
    drop(second);
    assert_eq!(free_part(temp.path(), "show", 1).index, 2);
}
