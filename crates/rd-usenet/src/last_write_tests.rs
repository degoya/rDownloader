//! The last article of a file is on the disk before the file counts as assembled (RD-1650-03).
//!
//! tokio reports the error of a write with the next one, and after the last article there is no
//! next one. The file already has its full length when an article from its end arrived early, so
//! neither the length nor the checkpoints tell that the last write failed.

use std::{collections::HashMap, sync::Arc};

use rd_db::Database;
use rd_testkit::full_disk;
use tokio_util::sync::CancellationToken;

use crate::{
    NntpPool, NntpServerConfig,
    test_support::{
        FixtureTiming, SEGMENT_BYTES, import_single_file, multipart_article, payload, reload,
        run_limits, spawn_fixture,
    },
    worker::download_file,
};

/// Where the disk is full: far past everything the test's database writes.
const FULL_AT: u64 = 32 * 1024 * 1024;

#[tokio::test]
async fn a_file_whose_last_article_was_not_written_is_not_finished() {
    if full_disk::in_own_process(
        "last_write_tests::a_file_whose_last_article_was_not_written_is_not_finished",
    ) {
        return;
    }
    let directory = tempfile::tempdir().expect("temporary directory");
    let database = Database::open(directory.path().join("last.sqlite"))
        .await
        .expect("database");
    let last = payload(SEGMENT_BYTES, 1);
    let total = FULL_AT + SEGMENT_BYTES as u64;
    let segments = [
        ("part-1@example.test".to_owned(), FULL_AT),
        ("part-2@example.test".to_owned(), SEGMENT_BYTES as u64),
    ];
    let file = import_single_file(&database, "file.bin", &segments).await;
    let staging = directory.path().join("staging");
    let destination = directory.path().join("destination");
    tokio::fs::create_dir_all(&staging).await.expect("staging");
    tokio::fs::create_dir_all(&destination)
        .await
        .expect("destination");

    // The first segment, all zeros, is there and confirmed; the file has its full length.
    let part_path = staging.join(format!("{}.part", file.id));
    std::fs::File::create(&part_path)
        .and_then(|part| part.set_len(total))
        .expect("part file");
    let zeros = vec![0_u8; usize::try_from(FULL_AT).expect("segment length")];
    database
        .checkpoint_nzb_assembly_segments(
            file.id,
            "file.bin".to_owned(),
            total,
            vec![rd_db::AssembledSegment {
                segment_id: file.segments[0].id,
                part_begin: 1,
                part_end: FULL_AT,
                crc32: crc32fast::hash(&zeros),
                attempts: 0,
            }],
        )
        .await
        .expect("checkpoint");
    let file = reload(&database, &file).await;

    let articles = HashMap::from([(
        "part-2@example.test".to_owned(),
        Some(multipart_article("file.bin", 2, total, FULL_AT + 1, &last)),
    )]);
    let (address, log) = spawn_fixture(Arc::new(articles), FixtureTiming::default()).await;
    let pool = NntpPool::new(vec![NntpServerConfig {
        host: address.ip().to_string(),
        port: address.port(),
        tls: false,
        custom_ca_pem: Vec::new(),
        username: None,
        password: None,
        proxy: None,
        max_article_bytes: 64 * 1024,
        max_connections: 1,
    }])
    .expect("pool");

    full_disk::files_end_at(FULL_AT);
    let outcome = download_file(
        &database,
        &pool,
        &CancellationToken::new(),
        &file,
        &staging,
        &destination,
        &run_limits(),
    )
    .await;
    assert_eq!(log.requests(), ["part-2@example.test"]);
    let Err(error) = outcome else {
        panic!("the file counts as finished without its last article");
    };
    let kind = error
        .downcast_ref::<std::io::Error>()
        .map(std::io::Error::kind);
    assert_eq!(
        kind,
        Some(std::io::ErrorKind::FileTooLarge),
        "the disk's own error arrives: {error:#}"
    );
    assert!(part_path.exists(), "what was written stays for the retry");
    assert_eq!(
        std::fs::read_dir(&destination).expect("list").count(),
        0,
        "nothing reached the destination"
    );

    // The retry proves the ranges by checksum and asks for the lost article again.
    let file = reload(&database, &file).await;
    let resumed = crate::assembly_resume::prepare(&database, &file, &part_path)
        .await
        .expect("resume state");
    assert_eq!(resumed.written, [(1, FULL_AT)]);
    assert_eq!(resumed.remaining.len(), 1);
}
