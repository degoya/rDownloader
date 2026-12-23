//! A name that is already taken in the package folder, through the queue (RD-1620-24).

use std::{collections::HashMap, path::PathBuf, sync::Arc, time::Duration};

use rd_core::{
    CollisionDecision, CollisionPolicy, DownloadFile, DownloadPackage, DownloadPriority,
    DownloadState, PackageState,
};
use rd_db::{Database, NewNzbFile, NewNzbImport, NewNzbSegment};
use rd_scheduler::SchedulerHandle;
use tokio_util::sync::CancellationToken;

use crate::{
    NntpPool, NntpServerConfig,
    test_support::{
        Articles, FixtureLog, FixtureTiming, article_set, completed, multipart_article, payload,
        run_limits, spawn_fixture,
    },
    worker::download_file,
    worker_tests::{server, start_scheduler_with, wait_for_files},
};

#[path = "collision_set_tests.rs"]
mod set;

/// What the person already has under the name.
const EXISTING: &[u8] = b"the file that was there before";

/// The ways an attempt can end here: completed, failed or waiting for an answer.
const ENDED: [DownloadState; 3] = [
    DownloadState::Completed,
    DownloadState::Failed,
    DownloadState::Blocked,
];

struct Queue {
    directory: tempfile::TempDir,
    database: Database,
    articles: HashMap<String, Option<Vec<u8>>>,
}

impl Queue {
    async fn start() -> Self {
        let directory = tempfile::tempdir().expect("temporary directory");
        let database = Database::open(directory.path().join("collisions.sqlite"))
            .await
            .expect("database");
        Self {
            directory,
            database,
            articles: HashMap::new(),
        }
    }

    /// The segments of a file of one article, which states `name`; nothing else does.
    fn article(&mut self, id: &str, name: &str, body: &[u8]) -> Vec<(String, u64)> {
        let size = body.len() as u64;
        let message_id = format!("{id}@example.test");
        self.articles.insert(
            message_id.clone(),
            Some(multipart_article(name, 1, size, 1, body)),
        );
        vec![(message_id, size)]
    }

    /// Queues one NZB with these files under `policy`; its folder is there.
    async fn package(
        &self,
        name: &str,
        policy: Option<CollisionPolicy>,
        files: Vec<Vec<(String, u64)>>,
    ) -> DownloadPackage {
        let files = files
            .into_iter()
            .enumerate()
            .map(|(index, segments)| NewNzbFile {
                subject: format!("post {index} of {name}"),
                poster: "fixture".to_owned(),
                groups: vec!["alt.binaries.test".to_owned()],
                segments: segments
                    .into_iter()
                    .zip(1..)
                    .map(|((message_id, bytes), number)| NewNzbSegment {
                        number,
                        bytes,
                        message_id,
                    })
                    .collect(),
            })
            .collect();
        let import = self
            .database
            .add_nzb_import(NewNzbImport {
                name: format!("{name}.nzb"),
                // One digest per import, or the second one is taken for the first again.
                sha256: format!(
                    "{:0>64}",
                    name.bytes().map(|b| format!("{b:02x}")).collect::<String>()
                ),
                category_id: None,
                source: rd_core::IngressSource::Manual,
                priority: None,
                import_mode: rd_core::ImportMode::Enqueue,
                source_path: None,
                password: None,
                announce_arrival: true,
                files,
            })
            .await
            .expect("NZB import");
        let output = self.directory.path().join("output");
        let package = self
            .database
            .enqueue_nzb_import(import.id, output, DownloadPriority::Normal, false)
            .await
            .expect("queued");
        tokio::fs::create_dir_all(&package.destination)
            .await
            .expect("folder");
        self.database
            .set_package_collision_policy(package.id, policy)
            .await
            .expect("policy");
        package
    }

    /// Serves the articles and starts the queue.
    async fn run(&self) -> (SchedulerHandle, Arc<FixtureLog>) {
        let log = self.serve(Arc::new(self.articles.clone())).await.1;
        let scheduler = start_scheduler_with(self.directory.path(), &self.database, 0).await;
        (scheduler, log)
    }

    async fn serve(&self, articles: Articles) -> (std::net::SocketAddr, Arc<FixtureLog>) {
        let (address, log) = spawn_fixture(articles, FixtureTiming::default()).await;
        self.database
            .create_usenet_server(server("fixture", address, 0))
            .await
            .expect("server");
        (address, log)
    }

    async fn ended(&self, package: &DownloadPackage) -> Vec<DownloadFile> {
        wait_for_files(&self.database, package.id, &ENDED).await
    }

    /// The package's one file as a process left it that stopped right after the rename: in
    /// the folder, its path and articles on record, its row still waiting.
    async fn assembled_without_its_record(
        &self,
        package: &DownloadPackage,
        address: std::net::SocketAddr,
    ) -> PathBuf {
        let import = package.nzb_import_id.expect("import");
        let file = self.database.list_nzb_files(import).await.expect("files");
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
        let staging = self.directory.path().join("earlier");
        tokio::fs::create_dir_all(&staging).await.expect("staging");
        let outcome = download_file(
            &self.database,
            &pool,
            &CancellationToken::new(),
            &file[0],
            &staging,
            &PathBuf::from(&package.destination),
            &run_limits(),
        )
        .await;
        completed(outcome).0
    }
}

async fn put_existing(package: &DownloadPackage, name: &str, content: &[u8]) {
    tokio::fs::write(PathBuf::from(&package.destination).join(name), content)
        .await
        .expect("existing file");
}

async fn content(package: &DownloadPackage, name: &str) -> Vec<u8> {
    tokio::fs::read(PathBuf::from(&package.destination).join(name))
        .await
        .unwrap_or_else(|error| panic!("{name}: {error}"))
}

/// Every file of the package's folder, by name; staging directories are left out.
fn names(package: &DownloadPackage) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(&package.destination)
        .expect("folder")
        .map(|entry| {
            entry
                .expect("entry")
                .file_name()
                .into_string()
                .expect("name")
        })
        .filter(|name| !name.starts_with('.'))
        .collect();
    names.sort();
    names
}

async fn answer(
    scheduler: &SchedulerHandle,
    queue: &Queue,
    id: rd_core::DownloadId,
    decision: CollisionDecision,
) {
    let decided = queue.database.decide_collision_prompt(id, decision).await;
    assert!(decided.expect("decision"), "there is no question");
    scheduler.resume(id).await.expect("resume");
}

#[tokio::test]
async fn every_value_of_the_rule_does_what_it_means_for_a_set() {
    let mut queue = Queue::start().await;
    let body = payload(3000, 7);
    let mut packages = Vec::new();
    for policy in CollisionPolicy::ALL {
        let word = policy.as_str();
        let segments = queue.article(word, &format!("{word}.bin"), &body);
        let package = queue.package(word, Some(policy), vec![segments]).await;
        put_existing(&package, &format!("{word}.bin"), EXISTING).await;
        packages.push((policy, package));
    }
    let (scheduler, log) = queue.run().await;
    for (policy, package) in packages {
        let name = format!("{}.bin", policy.as_str());
        let row = queue.ended(&package).await.remove(0);
        match policy {
            // `skip` must not leave a volume out of its set, so it compares: another file.
            CollisionPolicy::Rename | CollisionPolicy::Compare | CollisionPolicy::Skip => {
                assert_eq!(row.state, DownloadState::Completed, "{policy:?}");
                assert_eq!(row.file_name, format!("{} (1).bin", policy.as_str()));
                assert_eq!(content(&package, &row.file_name).await, body, "{policy:?}");
                assert_eq!(content(&package, &name).await, EXISTING, "{policy:?}");
            }
            CollisionPolicy::Overwrite => {
                assert_eq!(row.state, DownloadState::Completed);
                assert_eq!(row.file_name, name, "the set's names keep matching");
                assert_eq!(content(&package, &name).await, body);
                assert_eq!(names(&package), [name]);
                let audited = queue.database.count_audit_records().await;
                assert_eq!(
                    audited.expect("audit"),
                    1,
                    "no overwrite without its record"
                );
            }
            CollisionPolicy::Ask => {
                assert_eq!(row.state, DownloadState::Blocked);
                assert_eq!(row.file_name, name, "the name the articles stated");
                assert_eq!(content(&package, &name).await, EXISTING);
                let prompt = queue.database.collision_prompt(row.id).await.expect("read");
                assert_eq!(prompt.expect("prompt").target_name, name);
                answer(&scheduler, &queue, row.id, CollisionDecision::Overwrite).await;
                let row = queue.ended(&package).await.remove(0);
                assert_eq!(row.state, DownloadState::Completed);
                assert_eq!(content(&package, &name).await, body);
                assert_eq!(names(&package), [name]);
                let prompt = queue.database.collision_prompt(row.id).await.expect("read");
                assert!(prompt.is_none(), "answered and carried out");
            }
        }
    }
    scheduler.shutdown().await.expect("scheduler shutdown");
    let asked = log.requests().len();
    assert_eq!(
        asked,
        CollisionPolicy::ALL.len(),
        "the answer fetched the file again"
    );
}

/// No rule of its own on the package: the one of the settings counts.
#[tokio::test]
async fn the_rule_of_the_settings_reaches_an_nzb() {
    let mut queue = Queue::start().await;
    queue
        .database
        .set_setting(
            "service.settings".to_owned(),
            serde_json::json!({ "storage_collision_policy": "overwrite" }),
        )
        .await
        .expect("settings");
    let body = payload(3000, 7);
    let segments = queue.article("global", "movie.bin", &body);
    let package = queue.package("global", None, vec![segments]).await;
    put_existing(&package, "movie.bin", EXISTING).await;
    let (scheduler, _log) = queue.run().await;
    let row = queue.ended(&package).await.remove(0);
    scheduler.shutdown().await.expect("scheduler shutdown");
    assert_eq!(row.state, DownloadState::Completed);
    assert_eq!(names(&package), ["movie.bin"]);
    assert_eq!(content(&package, "movie.bin").await, body);
}

#[tokio::test]
async fn compare_and_skip_keep_an_identical_file_and_no_second_copy() {
    let mut queue = Queue::start().await;
    let body = payload(3000, 7);
    let mut packages = Vec::new();
    for policy in [CollisionPolicy::Compare, CollisionPolicy::Skip] {
        let segments = queue.article(policy.as_str(), "same.bin", &body);
        let package = queue
            .package(policy.as_str(), Some(policy), vec![segments])
            .await;
        put_existing(&package, "same.bin", &body).await;
        packages.push(package);
    }
    let (scheduler, _log) = queue.run().await;
    for package in packages {
        let row = queue.ended(&package).await.remove(0);
        assert_eq!(row.state, DownloadState::Completed);
        assert_eq!(row.file_name, "same.bin");
        assert_eq!(names(&package), ["same.bin"]);
    }
    scheduler.shutdown().await.expect("scheduler shutdown");
}

/// Two files of one set under one name, as an obfuscated post can have them: neither rule
/// lets one cost the other, and nobody is asked about it.
#[tokio::test]
async fn a_file_of_the_same_set_is_never_replaced() {
    let mut queue = Queue::start().await;
    let (first, second) = (payload(3000, 7), payload(3000, 90));
    let mut packages = Vec::new();
    for policy in CollisionPolicy::ALL {
        let word = policy.as_str();
        let files = vec![
            queue.article(&format!("{word}-1"), "twin.bin", &first),
            queue.article(&format!("{word}-2"), "twin.bin", &second),
        ];
        packages.push((policy, queue.package(word, Some(policy), files).await));
    }
    let (scheduler, _log) = queue.run().await;
    for (policy, package) in packages {
        let rows = queue.ended(&package).await;
        assert!(
            rows.iter().all(|row| row.state == DownloadState::Completed),
            "{policy:?}"
        );
        assert_eq!(names(&package), ["twin (1).bin", "twin.bin"], "{policy:?}");
        let mut contents = [
            content(&package, "twin.bin").await,
            content(&package, "twin (1).bin").await,
        ];
        contents.sort();
        let mut expected = [first.clone(), second.clone()];
        expected.sort();
        assert_eq!(contents, expected, "{policy:?}");
    }
    scheduler.shutdown().await.expect("scheduler shutdown");
}

/// Stopped between the rename and its record: the file is this download's own under every
/// rule, and no article of it is asked for again.
#[tokio::test]
async fn an_assembled_file_left_without_its_record_is_recognised_under_every_rule() {
    let mut queue = Queue::start().await;
    let body = payload(3000, 7);
    let mut packages = Vec::new();
    for policy in CollisionPolicy::ALL {
        let word = policy.as_str();
        let segments = queue.article(word, "movie.bin", &body);
        packages.push((
            policy,
            queue.package(word, Some(policy), vec![segments]).await,
        ));
    }
    let (address, log) = queue.serve(Arc::new(queue.articles.clone())).await;
    for (_, package) in &packages {
        queue.assembled_without_its_record(package, address).await;
    }
    let asked = log.requests().len();
    let scheduler = start_scheduler_with(queue.directory.path(), &queue.database, 0).await;
    for (policy, package) in packages {
        let row = queue.ended(&package).await.remove(0);
        assert_eq!(row.state, DownloadState::Completed, "{policy:?}");
        assert_eq!(names(&package), ["movie.bin"], "{policy:?}");
    }
    scheduler.shutdown().await.expect("scheduler shutdown");
    assert_eq!(log.requests().len(), asked, "fetched again");
}

/// The same for a file with a hole, which no checksum proves as a whole: it is taken back and
/// ends under its own name, instead of meeting itself as somebody else's file.
#[tokio::test]
async fn an_assembled_file_with_a_hole_does_not_collide_with_itself() {
    let queue = Queue::start().await;
    let set = article_set(3, &[2]);
    let policy = Some(CollisionPolicy::Overwrite);
    let package = queue
        .package("holes", policy, vec![set.segments.clone()])
        .await;
    let (address, log) = queue.serve(Arc::clone(&set.articles)).await;
    let path = queue.assembled_without_its_record(&package, address).await;
    assert!(path.ends_with("file.bin"));
    let scheduler = start_scheduler_with(queue.directory.path(), &queue.database, 0).await;
    queue.ended(&package).await;
    scheduler.shutdown().await.expect("scheduler shutdown");
    assert_eq!(names(&package), ["file.bin"]);
    assert_eq!(content(&package, "file.bin").await, set.expected);
    let audited = queue.database.count_audit_records().await.expect("audit");
    assert_eq!(audited, 0, "the file replaced itself");
    let asked = log.requests();
    let first = asked.iter().filter(|id| id.starts_with("part-1@")).count();
    assert_eq!(first, 1, "a confirmed article was fetched again");
}

/// A complete file that waits for an answer is no lost file: unpacking the rest without it
/// would fail. The answer lets the pipeline go, `skip` included, which is a person's to give.
#[tokio::test]
async fn post_processing_waits_for_the_answer() {
    let mut queue = Queue::start().await;
    let body = payload(3000, 7);
    let files = vec![
        queue.article("free", "free.bin", &body),
        queue.article("taken", "taken.bin", &body),
    ];
    let policy = Some(CollisionPolicy::Ask);
    let package = queue.package("asked", policy, files).await;
    put_existing(&package, "taken.bin", EXISTING).await;
    let extraction = rd_extract::ExtractionService::start(
        queue.database.clone(),
        rd_extract::ExtractionConfig {
            default_passwords_file: queue.directory.path().join("passwords.txt"),
            rar_timeout: Duration::from_secs(5),
            default_scripts_directory: queue.directory.path().join("scripts"),
            hold: rd_core::PostprocessHold::new(),
            quiet_hold: rd_core::PostprocessHold::new(),
            upload_limit: None,
        },
    );
    let (scheduler, _log) = queue.run().await;
    let rows = queue.ended(&package).await;
    let waiting = rows
        .iter()
        .find(|row| row.state == DownloadState::Blocked)
        .expect("one file waits");
    assert_eq!(rows.len(), 2);
    let state = || async {
        let row = queue.database.get_package(package.id).await;
        row.expect("read").expect("package").state
    };
    let ended = |state| matches!(state, PackageState::Completed | PackageState::Failed);
    // Nothing announces that something does not happen; the pipeline of so small a package
    // starts and ends well within this.
    tokio::time::sleep(Duration::from_millis(500)).await;
    let early = state().await;
    assert!(
        !ended(early) && early != PackageState::Postprocessing,
        "post-processed around a waiting file: {early:?}"
    );

    answer(&scheduler, &queue, waiting.id, CollisionDecision::Skip).await;
    tokio::time::timeout(Duration::from_secs(10), async {
        while !ended(state().await) {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("the answer let the pipeline go");
    extraction.shutdown().await;
    scheduler.shutdown().await.expect("scheduler shutdown");
    let row = queue.database.get_download(waiting.id).await;
    let failure = row.expect("read").expect("row").last_error;
    assert_eq!(
        failure.and_then(|failure| failure.code).as_deref(),
        Some(rd_core::CODE_COLLISION_SKIPPED)
    );
    assert_eq!(content(&package, "taken.bin").await, EXISTING);
}
