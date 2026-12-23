//! RD-1620-17: a transformed file larger than one chunk's least size, behind a storage that
//! serves ranges, keeps its progress and finishes.
//!
//! The attempt is entered behind the resolver, because no installed plugin answers for this
//! machine; the probe, the plan, the transfer and the database are the ones a download runs with.

use std::{
    ops::ControlFlow,
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use rd_core::{
    CIPHER_AES_128_CTR, CipherSpec, ContentTransform, DownloadFile, DownloadState,
    INTEGRITY_CBC_MAC_CHAIN, IntegritySpec, TransformKey,
};
use rd_http::StreamTransform;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};
use tokio_util::sync::CancellationToken;

use super::super::transfer;
use crate::{FileSpec, PackageSpec, SchedulerHandle, common};

const MIB: usize = 1024 * 1024;
/// Above one chunk's least size, and halved it falls on no boundary of the provider's.
const SIZE: usize = 5 * MIB + 12_345;
const NONCE: [u8; 8] = [7; 8];

fn key() -> TransformKey {
    TransformKey::new((1..=16).collect())
}

fn plaintext() -> Vec<u8> {
    (0..SIZE)
        .map(|index| u8::try_from((index + index / 251) % 255 + 1).expect("a byte"))
        .collect()
}

fn computable(
    nonce: Vec<u8>,
    first_block: u64,
    integrity: Option<IntegritySpec>,
) -> StreamTransform {
    let description = ContentTransform {
        cipher: CipherSpec {
            algorithm: CIPHER_AES_128_CTR.to_owned(),
            key_reference: Some("vault://fixture".to_owned()),
            nonce,
            first_block,
        },
        integrity,
    };
    StreamTransform::new(description, &key()).expect("the fixture is computable")
}

/// One AES block: the keystream of the counter block `input`.
fn encrypt_block(input: [u8; 16]) -> [u8; 16] {
    let block = u64::from_be_bytes(input[8..].try_into().expect("eight bytes"));
    let mut output = [0_u8; 16];
    computable(input[..8].to_vec(), block, None).apply(0, &mut output);
    output
}

/// What the provider publishes for [`plaintext`], as a plugin describes it: no key reference.
fn description() -> ContentTransform {
    let mut integrity = IntegritySpec {
        algorithm: INTEGRITY_CBC_MAC_CHAIN.to_owned(),
        boundaries: (1..=5)
            .map(|index| (index * MIB) as u64)
            .chain([SIZE as u64])
            .collect(),
        iv: [NONCE, NONCE].concat(),
        expected: vec![0; 8],
    };
    let transform = computable(NONCE.to_vec(), 0, Some(integrity.clone()));
    let macs = transform
        .mac_walker(0)
        .expect("an integrity value")
        .feed(0, &plaintext())
        .expect("in order");
    assert_eq!(macs.len(), integrity.boundaries.len());
    let mut state = [0_u8; 16];
    for (_, mac) in macs {
        for (left, right) in state.iter_mut().zip(mac) {
            *left ^= right;
        }
        state = encrypt_block(state);
    }
    integrity.expected = [0, 1, 2, 3, 8, 9, 10, 11]
        .into_iter()
        .map(|index| state[index] ^ state[index + 4])
        .collect();
    ContentTransform {
        cipher: CipherSpec {
            algorithm: CIPHER_AES_128_CTR.to_owned(),
            key_reference: None,
            nonce: NONCE.to_vec(),
            first_block: 0,
        },
        integrity: Some(integrity),
    }
}

/// A storage that says it serves ranges, and does.
#[derive(Clone)]
struct Storage {
    port: u16,
    ciphertext: Arc<Vec<u8>>,
    /// A body stops at this offset for as long as it stands there.
    hold_at: Arc<AtomicU64>,
    /// Where the body of each `GET` began, in order.
    starts: Arc<Mutex<Vec<usize>>>,
}

impl Storage {
    async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let mut ciphertext = plaintext();
        computable(NONCE.to_vec(), 0, None).apply(0, &mut ciphertext);
        let storage = Self {
            port: listener.local_addr().expect("address").port(),
            ciphertext: Arc::new(ciphertext),
            hold_at: Arc::new(AtomicU64::new(u64::MAX)),
            starts: Arc::default(),
        };
        let serving = storage.clone();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let serving = serving.clone();
                tokio::spawn(async move { serving.answer(stream).await });
            }
        });
        storage
    }

    fn link(&self) -> url::Url {
        format!("http://127.0.0.1:{}/dl/token", self.port)
            .parse()
            .expect("url")
    }

    fn starts(&self) -> Vec<usize> {
        rd_testkit::lock(&self.starts).clone()
    }

    async fn answer(&self, mut stream: TcpStream) {
        let mut head = Vec::new();
        let mut byte = [0_u8; 1];
        while !head.ends_with(b"\r\n\r\n") {
            match stream.read(&mut byte).await {
                Ok(1) => head.push(byte[0]),
                _ => return,
            }
        }
        let head = String::from_utf8_lossy(&head).to_ascii_lowercase();
        let range = head
            .lines()
            .find_map(|line| line.strip_prefix("range: bytes="))
            .and_then(|value| value.trim().split_once('-'))
            .map(|(start, end)| {
                let end = end.parse().map_or(SIZE - 1, |end: usize| end.min(SIZE - 1));
                (start.parse::<usize>().expect("range start"), end)
            });
        let (start, end) = range.unwrap_or((0, SIZE - 1));
        let status = if range.is_some() {
            format!("HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {start}-{end}/{SIZE}\r\n")
        } else {
            "HTTP/1.1 200 OK\r\n".to_owned()
        };
        let header = format!(
            "{status}Content-Length: {}\r\nAccept-Ranges: bytes\r\n\
             Content-Type: application/octet-stream\r\nConnection: close\r\n\r\n",
            end + 1 - start
        );
        if stream.write_all(header.as_bytes()).await.is_err() || head.starts_with("head ") {
            return;
        }
        rd_testkit::lock(&self.starts).push(start);
        let mut position = start;
        while position <= end {
            let hold = self.hold_at.load(Ordering::SeqCst);
            if position as u64 >= hold {
                tokio::time::sleep(Duration::from_millis(5)).await;
                continue;
            }
            let next = (position + 16 * 1024)
                .min(end + 1)
                .min(usize::try_from(hold).unwrap_or(usize::MAX));
            if stream
                .write_all(&self.ciphertext[position..next])
                .await
                .is_err()
            {
                return;
            }
            position = next;
        }
    }
}

struct Fixture {
    scheduler: SchedulerHandle,
    database: rd_db::Database,
    storage: Storage,
    file: DownloadFile,
    folder: std::path::PathBuf,
}

/// One paused file behind the storage. The scheduler admits nothing by itself, so the attempts
/// are the test's.
async fn fixture(directory: &Path) -> Fixture {
    let database = rd_db::Database::open(directory.join("transform.sqlite3"))
        .await
        .expect("database");
    // The key of a transformed file is put away before anything is computed with it.
    database.install_secret_vault(
        rd_secrets::SecretStore::open(directory.join("vault"))
            .await
            .expect("vault"),
    );
    let scheduler = common::start(directory, &database, 0).await;
    scheduler.storage_recovery_finished().await;
    let storage = Storage::start().await;
    assert!(
        scheduler.chunk_budget(&storage.link()) > 1,
        "the file would be one chunk in any case"
    );
    let (_, files) = scheduler
        .enqueue_package(
            PackageSpec {
                name: "release".to_owned(),
                destination: directory.join("storage"),
                category_id: None,
                priority: Some(rd_core::DownloadPriority::default()),
                password: None,
                start_paused: true,
                postprocess_level: None,
                script: None,
                enrichment: Vec::new(),
            },
            vec![FileSpec {
                source: storage.link(),
                ..common::ftp_file("release.bin", rd_core::DownloadKind::Http)
            }],
        )
        .await
        .expect("enqueue");
    Fixture {
        scheduler,
        database,
        storage,
        file: files.into_iter().next().expect("one file"),
        folder: directory.join("storage").join("release"),
    }
}

impl Fixture {
    /// One attempt from the resolver's answer to its end.
    async fn attempt(&self, cancellation: CancellationToken) {
        let file = common::row(&self.database, self.file.id).await;
        let ControlFlow::Continue((source, connected)) = super::connect(
            &self.scheduler,
            &file,
            super::Address {
                url: self.storage.link(),
                headers: Vec::new(),
                from: super::AddressFrom::Resolver,
            },
            None,
            None,
            &cancellation,
        )
        .await
        .expect("connect") else {
            panic!("the attempt ended before its probe");
        };
        let ControlFlow::Continue(probed) = super::probe(
            &self.scheduler,
            &file,
            source,
            connected,
            true,
            &cancellation,
        )
        .await
        .expect("probe") else {
            panic!("the attempt ended at its probe");
        };
        transfer(
            &self.scheduler,
            &file,
            probed,
            None,
            Some((description(), key())),
            None,
            cancellation,
        )
        .await
        .expect("transfer");
    }

    /// An attempt whose body stops at `hold_at`, paused once `ready` says so.
    async fn paused_at(&self, hold_at: usize, ready: impl AsyncFn() -> bool) {
        self.storage.hold_at.store(hold_at as u64, Ordering::SeqCst);
        let cancellation = CancellationToken::new();
        let pause = async {
            let waited = tokio::time::timeout(Duration::from_secs(60), async {
                while !ready().await {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await;
            cancellation.cancel();
            waited.expect("the attempt never got as far as the pause");
        };
        tokio::join!(self.attempt(cancellation.clone()), pause);
        self.storage.hold_at.store(u64::MAX, Ordering::SeqCst);
        self.assert_state(DownloadState::Paused).await;
    }

    async fn finished_macs(&self) -> usize {
        self.database
            .transform_checkpoint(self.file.id)
            .await
            .expect("checkpoint")
            .1
            .len()
    }

    async fn assert_state(&self, wanted: DownloadState) {
        let row = common::row(&self.database, self.file.id).await;
        assert_eq!(row.state, wanted, "{:?}", row.last_error);
    }

    async fn assert_intact(&self) {
        self.assert_state(DownloadState::Completed).await;
        let bytes = tokio::fs::read(self.folder.join("release.bin"))
            .await
            .expect("the finished file");
        assert!(bytes == plaintext(), "the file is not the plaintext");
    }
}

#[tokio::test]
async fn a_transformed_file_of_several_chunks_completes_at_the_first_attempt() {
    let directory = tempfile::tempdir().expect("temp");
    let fixture = fixture(directory.path()).await;

    fixture.attempt(CancellationToken::new()).await;

    fixture.assert_intact().await;
    assert_eq!(fixture.storage.starts(), [0], "one connection, from zero");
}

#[tokio::test]
async fn a_paused_transformed_file_continues_behind_its_last_finished_chunk() {
    let directory = tempfile::tempdir().expect("temp");
    let fixture = fixture(directory.path()).await;

    // Beyond the first half, where a second planned chunk would begin, and inside a chunk of
    // the provider's.
    fixture
        .paused_at(3 * MIB + 300_000, async || {
            fixture.finished_macs().await >= 3
        })
        .await;
    // Continued from the last finished chunk and stopped again before the first pause's place.
    fixture
        .paused_at(3 * MIB + 100_000, async || {
            fixture.storage.starts().len() >= 2
        })
        .await;
    fixture.attempt(CancellationToken::new()).await;

    fixture.assert_intact().await;
    assert_eq!(fixture.storage.starts(), [0, 3 * MIB, 3 * MIB]);
}

/// What an attempt before this version left: several chunks, some of them begun.
#[tokio::test]
async fn a_transformed_file_planned_in_several_chunks_starts_over_as_one() {
    let directory = tempfile::tempdir().expect("temp");
    let fixture = fixture(directory.path()).await;
    let planned = rd_http::plan_chunks(Some(SIZE as u64), true, 2);
    assert_eq!(planned.len(), 2);
    fixture
        .database
        .prepare_transfer(
            fixture.file.id,
            Some(SIZE as u64),
            None,
            None,
            planned.iter().map(super::super::to_persisted).collect(),
        )
        .await
        .expect("plan");
    for chunk in &planned {
        fixture
            .database
            .checkpoint_chunk(chunk.id, chunk.start + 100_000)
            .await
            .expect("progress");
    }
    let staging = fixture.folder.join(".rdownloader");
    tokio::fs::create_dir_all(&staging).await.expect("staging");
    tokio::fs::write(
        staging.join(format!("{}.part", fixture.file.id)),
        vec![0_u8; SIZE],
    )
    .await
    .expect("part");

    fixture.attempt(CancellationToken::new()).await;

    fixture.assert_intact().await;
}
