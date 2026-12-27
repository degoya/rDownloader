use rd_core::ChunkId;

use super::Chunks;
use crate::ChunkSpec;

fn chunk(index: u64, loaded: u64) -> ChunkSpec {
    ChunkSpec {
        id: ChunkId::new(),
        start: index * 10,
        end: Some(index * 10 + 10),
        committed: index * 10 + loaded,
    }
}

fn starts(chunk: Option<ChunkSpec>) -> Option<u64> {
    chunk.map(|chunk| chunk.start)
}

#[test]
fn further_connections_begin_where_the_running_ones_come_last() {
    let chunks = Chunks::new((0..8).map(|index| chunk(index, 0)).collect());
    let first = chunks.take().expect("chunk");
    assert_eq!(first.start, 0);
    assert_eq!(chunks.row_end(&first), Some(80));
    assert_eq!(
        starts(chunks.take()),
        Some(40),
        "the middle of what is left"
    );
    assert_eq!(chunks.row_end(&first), Some(40));
    assert_eq!(starts(chunks.take()), Some(20));
}

#[test]
fn a_connection_goes_on_only_with_what_its_answer_holds_and_nobody_took() {
    let chunks = Chunks::new(vec![chunk(0, 5), chunk(1, 0), chunk(2, 0), chunk(3, 4)]);
    let first = chunks.take().expect("chunk");
    let reach = chunks.row_end(&first);
    assert_eq!(reach, Some(30), "not into a chunk that has bytes already");
    let second = chunks.take_next(&first, reach).expect("the next one");
    assert_eq!(second.start, 10);
    assert!(chunks.take_next(&second, Some(20)).is_none());
    assert_eq!(starts(chunks.take()), Some(30), "nobody comes there");
    assert_eq!(starts(chunks.take()), Some(20));
    assert!(chunks.take().is_none());
}

#[test]
fn a_refused_chunk_is_left_again_in_its_place() {
    let chunks = Chunks::new(vec![chunk(0, 0), chunk(1, 0)]);
    let first = chunks.take().expect("chunk");
    chunks.put_back(first);
    assert_eq!(chunks.len(), 2);
    assert_eq!(starts(chunks.take()), Some(0));
}
