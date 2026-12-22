//! The limits a PAR2 set is held against before the library reads it (RD-1620-06), and that
//! genuine sets keep well inside them.
//!
//! The sets here describe files that are not on disk wherever a set is meant to be refused:
//! verification then has nothing to read, so a build without the limits answers "not enough
//! blocks" at once and the assertion says so.

use std::{io::Cursor, path::Path};

use md5::{Digest, Md5};
use rust_par2::{Par2File, Par2FileSet, gf, matrix::par2_input_constants};

use crate::par2::{Par2Error, Par2Report, verify_and_repair};
use crate::par2_limits::{
    MAX_BLOCKS, MAX_PACKET_BYTES, MAX_REPAIR_BLOCKS, MAX_SLICE_BYTES, check_packets, check_repair,
    check_set,
};

const SET_ID: [u8; 16] = *b"RDLIMITSSET00001";
const MAIN: &[u8; 16] = b"PAR 2.0\0Main\0\0\0\0";
const FILE: &[u8; 16] = b"PAR 2.0\0FileDesc";
const CHECKSUMS: &[u8; 16] = b"PAR 2.0\0IFSC\0\0\0\0";
const RECOVERY: &[u8; 16] = b"PAR 2.0\0RecvSlic";
const CREATOR: &[u8; 16] = b"PAR 2.0\0Creator\0";

/// One packet with its true length and checksum.
fn packet(kind: &[u8; 16], body: &[u8]) -> Vec<u8> {
    let mut data = SET_ID.to_vec();
    data.extend_from_slice(kind);
    data.extend_from_slice(body);
    let mut packet = b"PAR2\0PKT".to_vec();
    packet.extend_from_slice(&(32 + data.len() as u64).to_le_bytes());
    packet.extend_from_slice(&Md5::digest(&data));
    packet.extend_from_slice(&data);
    packet
}

/// A packet header that claims `length`, with nothing behind it.
fn header_claiming(length: u64) -> Vec<u8> {
    let mut header = packet(RECOVERY, &[]);
    header[8..16].copy_from_slice(&length.to_le_bytes());
    header
}

fn main_packet(slice_size: u64, files: &[[u8; 16]]) -> Vec<u8> {
    let mut body = slice_size.to_le_bytes().to_vec();
    body.extend_from_slice(&u32::try_from(files.len()).expect("files").to_le_bytes());
    body.extend(files.iter().flatten());
    packet(MAIN, &body)
}

fn file_packet(id: [u8; 16], name: &str, size: u64, hash: [u8; 16]) -> Vec<u8> {
    let mut body = id.to_vec();
    body.extend_from_slice(&hash);
    body.extend_from_slice(&[0; 16]);
    body.extend_from_slice(&size.to_le_bytes());
    body.extend_from_slice(name.as_bytes());
    body.resize(body.len().next_multiple_of(4), 0);
    packet(FILE, &body)
}

/// An index that describes one file nobody wrote.
fn index_of_a_missing_file(slice_size: u64, size: u64) -> Vec<u8> {
    let id = [3; 16];
    let mut index = main_packet(slice_size, &[id]);
    index.extend(file_packet(id, "missing.bin", size, [1; 16]));
    index
}

/// Runs the wrapper over `index` in a folder that also holds `beside`.
async fn verify(index: &[u8], beside: &[(&str, &[u8])]) -> Result<Par2Report, Par2Error> {
    let temp = tempfile::tempdir().expect("tempdir");
    let path = temp.path().join("release.par2");
    std::fs::write(&path, index).expect("index");
    for (name, bytes) in beside {
        std::fs::write(temp.path().join(name), bytes).expect("file");
    }
    verify_and_repair(path, temp.path().to_owned()).await
}

fn assert_refused(result: Result<Par2Report, Par2Error>, reason: &str) {
    match result {
        Err(Par2Error::LimitsExceeded(message)) => {
            assert!(message.contains(reason), "{message}");
        }
        other => panic!("the limits were not asked: {other:?}"),
    }
}

#[tokio::test]
async fn a_slice_size_over_the_limit_is_refused_before_the_verification() {
    for slice_size in [1 << 46, MAX_SLICE_BYTES + 4, 0, 1001] {
        assert_refused(
            verify(&index_of_a_missing_file(slice_size, 1000), &[]).await,
            "slice size",
        );
    }
}

#[tokio::test]
async fn a_block_count_over_the_limit_is_refused_before_the_verification() {
    for size in [(1 << 34) - 8, (MAX_BLOCKS + 1) * 4] {
        assert_refused(
            verify(&index_of_a_missing_file(4, size), &[]).await,
            "blocks",
        );
    }
}

/// Every step of the walk goes forward, and a length no packet has ends it with a refusal. The
/// second packet here claims the length that, taken as signed, leads back to the first.
#[test]
fn a_packet_length_that_does_not_lead_forward_is_refused() {
    let mut file = packet(CREATOR, b"test");
    let back = u64::MAX - file.len() as u64 + 1;
    assert_eq!(back % 4, 0);
    file.extend(header_claiming(back));
    file.extend([0; 64]);
    let size = file.len() as u64;
    let refused = check_packets(Cursor::new(file), size).expect_err("the length is refused");
    assert!(refused.0.contains("packet"), "{refused:?}");

    for length in [1 << 62, MAX_PACKET_BYTES + 4] {
        let file = header_claiming(length);
        let size = file.len() as u64;
        assert!(check_packets(Cursor::new(file), size).is_err(), "{length}");
    }
}

/// The library reads every `.par2` file of the folder when it counts the recovery blocks, so
/// each of them is walked, whatever its name says about the set.
#[tokio::test]
async fn the_packets_of_every_par2_file_in_the_folder_are_checked() {
    let index = index_of_a_missing_file(4, 12);
    for name in ["release.vol000+01.par2", "other.PAR2"] {
        assert_refused(
            verify(&index, &[(name, &header_claiming(1 << 62))]).await,
            name,
        );
    }
    let untouched = verify(&index, &[("notes.txt", &header_claiming(1 << 62))]).await;
    assert!(
        matches!(
            untouched,
            Err(Par2Error::NotEnoughBlocks {
                needed: 3,
                available: 0
            })
        ),
        "{untouched:?}"
    );
}

/// What a volume with missing articles looks like is passed over, as the library does: a hole
/// before a packet, a length of zero, a packet cut short.
#[test]
fn a_volume_with_holes_is_read_and_not_refused() {
    let mut file = vec![0; 5000];
    file.extend(packet(CREATOR, b"test"));
    file.extend(header_claiming(0));
    file.extend(header_claiming(66));
    file.extend(b"PAR2\0PK");
    file.extend(packet(CREATOR, b"test"));
    file.extend(header_claiming(MAX_PACKET_BYTES));
    let size = file.len() as u64;
    assert_eq!(check_packets(Cursor::new(file.clone()), size), Ok(()));
    // The walk got as far as the last packet: one byte more in its length is over the limit.
    let last = file.len() - 64;
    file[last + 8..last + 16].copy_from_slice(&(MAX_PACKET_BYTES + 4).to_le_bytes());
    assert!(check_packets(Cursor::new(file), size).is_err());
    for cut in 0..80 {
        let file = [packet(CREATOR, b"test"), packet(CREATOR, b"test")].concat();
        let file = file[..file.len().min(cut)].to_vec();
        assert_eq!(check_packets(Cursor::new(file), cut as u64), Ok(()));
    }
}

/// A set of `files` files of `size` bytes each.
fn figures(slice_size: u64, files: u8, size: u64) -> Par2FileSet {
    let ids: Vec<[u8; 16]> = (0..files).map(|index| [index; 16]).collect();
    Par2FileSet {
        recovery_set_id: SET_ID,
        slice_size,
        file_order: ids.clone(),
        files: ids
            .into_iter()
            .map(|file_id| {
                let file = Par2File {
                    file_id,
                    hash: [0; 16],
                    hash_16k: [0; 16],
                    size,
                    filename: format!("{}.bin", file_id[0]),
                    slices: Vec::new(),
                };
                (file_id, file)
            })
            .collect(),
        recovery_block_count: 0,
        creator: None,
    }
}

#[test]
fn the_figures_of_large_genuine_sets_keep_the_limits() {
    const MIB: u64 = 1024 * 1024;
    const GIB: u64 = 1024 * MIB;
    for (what, set) in [
        ("50 GiB in 2000 blocks", figures(26 * MIB, 50, GIB)),
        ("200 GiB in 2000 blocks", figures(104 * MIB, 100, 2 * GIB)),
        ("the most blocks", figures(4 * MIB, 128, GIB)),
        ("the largest slice", figures(MAX_SLICE_BYTES, 200, GIB)),
        ("one small file", figures(4, 1, 1)),
        ("an empty file", figures(4, 1, 0)),
    ] {
        assert_eq!(check_set(&set), Ok(()), "{what}");
    }
    assert!(
        check_set(&figures(4 * MIB, 128, GIB + 1)).is_err(),
        "one block more than the format allows"
    );
    let mut listed_twice = figures(4, 2, 4);
    listed_twice.file_order[1] = listed_twice.file_order[0];
    assert!(check_set(&listed_twice).is_err());
    // A size that no sum can hold is over the limit like any other.
    assert!(check_set(&figures(4, 3, u64::MAX)).is_err());

    assert_eq!(check_repair(MAX_REPAIR_BLOCKS), Ok(()));
    assert!(check_repair(MAX_REPAIR_BLOCKS + 1).is_err());
}

/// A whole genuine set: one file in four blocks and two recovery blocks for it.
struct GenuineSet {
    payload: Vec<u8>,
    index: Vec<u8>,
    volume: Vec<u8>,
}

const SLICE: usize = 64;

fn genuine_set() -> GenuineSet {
    let id = [9; 16];
    let payload: Vec<u8> = (0..230_u32).map(|value| (value * 7 % 251) as u8).collect();
    let blocks: Vec<Vec<u8>> = payload
        .chunks(SLICE)
        .map(|chunk| {
            let mut block = chunk.to_vec();
            block.resize(SLICE, 0);
            block
        })
        .collect();
    let mut checksums = id.to_vec();
    for block in &blocks {
        checksums.extend_from_slice(&Md5::digest(block));
        checksums.extend_from_slice(&[0; 4]);
    }
    let mut index = main_packet(SLICE as u64, &[id]);
    index.extend(file_packet(
        id,
        "payload.bin",
        payload.len() as u64,
        Md5::digest(&payload).into(),
    ));
    index.extend(packet(CHECKSUMS, &checksums));

    let constants = par2_input_constants(blocks.len());
    // A volume repeats the packets of the index, and is only counted when it does.
    let mut volume = index.clone();
    for exponent in 0..2_u32 {
        let mut words = [0_u16; SLICE / 2];
        for (block, constant) in blocks.iter().zip(&constants) {
            let factor = gf::pow(*constant, exponent);
            for (word, bytes) in words.iter_mut().zip(block.chunks(2)) {
                *word ^= gf::mul(factor, u16::from_le_bytes([bytes[0], bytes[1]]));
            }
        }
        let mut body = exponent.to_le_bytes().to_vec();
        body.extend(words.iter().flat_map(|word| word.to_le_bytes()));
        volume.extend(packet(RECOVERY, &body));
    }
    GenuineSet {
        payload,
        index,
        volume,
    }
}

async fn verify_payload(set: &GenuineSet, payload: Option<&[u8]>, directory: &Path) -> Par2Report {
    let index = directory.join("release.par2");
    std::fs::write(&index, &set.index).expect("index");
    std::fs::write(directory.join("release.vol000+02.par2"), &set.volume).expect("volume");
    if let Some(payload) = payload {
        std::fs::write(directory.join("payload.bin"), payload).expect("payload");
    }
    verify_and_repair(index, directory.to_owned())
        .await
        .expect("a genuine set is verified")
}

#[tokio::test]
async fn a_genuine_set_is_still_verified_and_repaired() {
    let set = genuine_set();
    let temp = tempfile::tempdir().expect("tempdir");
    let intact = verify_payload(&set, Some(&set.payload), temp.path()).await;
    assert_eq!(
        (intact.intact_files, intact.repaired, intact.blocks_needed),
        (1, false, 0)
    );
    assert_eq!(intact.blocks_available, 2);

    // Two of its four blocks damaged, which is what the two recovery blocks can rebuild.
    let mut damaged = set.payload.clone();
    damaged[10] ^= 0xff;
    damaged[200] ^= 0xff;
    let temp = tempfile::tempdir().expect("tempdir");
    let report = verify_payload(&set, Some(&damaged), temp.path()).await;
    assert_eq!(
        (report.damaged_files, report.repaired, report.blocks_needed),
        (1, true, 2)
    );
    let repaired = std::fs::read(temp.path().join("payload.bin")).expect("payload");
    assert_eq!(repaired, set.payload);
}
