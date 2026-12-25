//! A recording that a crash interrupted goes on behind its earlier parts (RD-1620-09), against
//! the `fake-streamlink.sh` fixture (no real streamlink needed); and a recording that never began
//! names the reason streamlink gave (RD-1630-07).

#![cfg(unix)]

use std::{path::PathBuf, sync::Arc, time::Duration};

use rd_core::{DownloadFile, DownloadKind, DownloadPackage, DownloadState, PackageId, SegmentEnd};
use rd_db::{Database, NewDownload, NewPackage};
use rd_scheduler::{ExternalRunner, RunOutcome};
use rd_stream::StreamRunner;
use tokio::sync::RwLock;
use tokio_util::sync::CancellationToken;

struct Studio {
    temp: tempfile::TempDir,
    database: Database,
    package: DownloadPackage,
    file: DownloadFile,
    /// What the recording and its folder are called.
    name: &'static str,
}

impl Studio {
    async fn open() -> Self {
        Self::called("show").await
    }

    /// A queued recording called `name` in a folder of that name.
    async fn called(name: &'static str) -> Self {
        let temp = tempfile::tempdir().expect("tempdir");
        let database = Database::open(temp.path().join("stream.sqlite"))
            .await
            .expect("database");
        let package = database
            .create_package(NewPackage {
                id: PackageId::new(),
                name: name.to_owned(),
                destination: temp.path().join(name).to_string_lossy().into_owned(),
                category_id: None,
                priority: Some(rd_core::DownloadPriority::Normal),
                postprocess_level: None,
                script: None,
                enrichment: Vec::new(),
            })
            .await
            .expect("package");
        let file = database
            .create_download(NewDownload {
                id: rd_core::DownloadId::new(),
                package_id: package.id,
                source: "https://live.example/channel".parse().expect("url"),
                file_name: format!("{name}.ts"),
                total_bytes: None,
                expected_checksum: None,
                account_id: None,
                proxy_profile_id: None,
                auth_profile: rd_core::AuthProfileSelection::Auto,
                initial_state: DownloadState::Queued,
                kind: DownloadKind::Record,
                media: None,
                replay: None,
                remote_credential_id: None,
                mirror_group: None,
                enrichment: Vec::new(),
                secret_fragment: None,
            })
            .await
            .expect("download");
        std::fs::create_dir_all(&package.destination).expect("folder");
        Self {
            temp,
            database,
            package,
            file,
            name,
        }
    }

    fn stream(&self, mode: &str, footage: &str) {
        std::fs::write(self.temp.path().join("mode"), mode).expect("mode");
        std::fs::write(self.temp.path().join("footage"), footage).expect("footage");
    }

    fn part(&self, index: u32) -> PathBuf {
        PathBuf::from(&self.package.destination).join(format!("{}.part{index:03}.ts", self.name))
    }

    fn footage(&self, index: u32) -> String {
        std::fs::read_to_string(self.part(index)).unwrap_or_default()
    }

    /// The row as the queue reads it at the next start.
    async fn row(&self) -> DownloadFile {
        self.database
            .get_download(self.file.id)
            .await
            .expect("get")
            .expect("exists")
    }

    /// One run of the recorder over the stored row.
    async fn run(&self) -> RunOutcome {
        let runner = self.runner();
        runner
            .run(
                &self.row().await,
                &self.package,
                CancellationToken::new(),
                limits(),
            )
            .await
            .expect("run")
    }

    /// Records until part `index` holds `footage`, then drops the run as a crash does: nothing
    /// after that moment is stored.
    async fn crash_while_recording(&self, index: u32, footage: &str) {
        let runner = self.runner();
        let (file, package) = (self.row().await, self.package.clone());
        let run = tokio::spawn(async move {
            runner
                .run(&file, &package, CancellationToken::new(), limits())
                .await
        });
        let mut waited = Duration::ZERO;
        while self.footage(index) != footage {
            assert!(waited < Duration::from_secs(20), "nothing was recorded");
            assert!(!run.is_finished(), "the recording ended by itself");
            tokio::time::sleep(Duration::from_millis(20)).await;
            waited += Duration::from_millis(20);
        }
        run.abort();
        assert!(run.await.expect_err("aborted").is_cancelled());
    }

    fn runner(&self) -> StreamRunner {
        let script = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/fake-streamlink.sh")
            .to_string_lossy()
            .into_owned();
        StreamRunner::new(
            self.database.clone(),
            Arc::new(RwLock::new(rd_core::StreamSettings {
                record_streamlink_executable: Some(script),
                ..rd_core::StreamSettings::default()
            })),
        )
    }

    async fn history(&self) -> Vec<(u32, u64, SegmentEnd)> {
        self.row()
            .await
            .recording
            .expect("a history")
            .segments
            .iter()
            .map(|segment| (segment.index, segment.bytes, segment.reason))
            .collect()
    }
}

fn limits() -> rd_scheduler::RunLimits {
    rd_scheduler::RunLimits {
        max_parallel_requests: 1,
        bandwidth: rd_limits::ScopedLimiter::unlimited(),
        address_policy: None,
    }
}

fn final_name(outcome: RunOutcome) -> String {
    match outcome {
        RunOutcome::Completed { final_name } => final_name,
        other => panic!("unexpected outcome {other:?}"),
    }
}

fn failure(outcome: RunOutcome) -> rd_core::Failure {
    match outcome {
        RunOutcome::Failed(failure) => failure,
        other => panic!("unexpected outcome {other:?}"),
    }
}

/// RD-1630-07: while it records to a file, streamlink says on standard output that a channel is
/// offline. Unread, the recording failed as "streamlink failed" and was retried as a tool error.
#[tokio::test]
async fn an_offline_channel_streamlink_names_on_stdout_is_not_live() {
    let studio = Studio::open().await;
    studio.stream("offline-stdout", "");
    let failure = failure(studio.run().await);
    assert_eq!(
        failure.code.as_deref(),
        Some("record.not_live"),
        "{failure:?}"
    );
}

/// RD-1630-07: an error nobody recognises is the file's reason in streamlink's own words, without
/// the token in the address it quotes and without the log lines around it.
#[tokio::test]
async fn an_error_streamlink_names_on_stdout_is_the_reason_of_the_file() {
    let studio = Studio::open().await;
    studio.stream("refused-stdout", "");
    let failure = failure(studio.run().await);
    assert_eq!(failure.code.as_deref(), Some("record.tool_failed"));
    assert!(
        failure.message.starts_with("error: Could not open stream"),
        "{}",
        failure.message
    );
    let shown = format!("{} {:?}", failure.message, failure.params);
    assert!(!shown.contains("s3cret"), "{shown}");
}

#[tokio::test]
async fn a_recording_a_crash_interrupted_keeps_its_parts_and_goes_on_in_a_new_one() {
    let studio = Studio::open().await;
    studio.stream("live", "first hours");
    studio.crash_while_recording(1, "first hours").await;

    studio.stream("ended", "the rest");
    assert_eq!(final_name(studio.run().await), "show.part001.ts");
    assert_eq!(studio.footage(1), "first hours", "the earlier part");
    assert_eq!(studio.footage(2), "the rest", "the new part");
    let outputs = std::fs::read_to_string(studio.temp.path().join("outputs")).expect("outputs");
    let given: Vec<PathBuf> = outputs.lines().map(PathBuf::from).collect();
    assert_eq!(given, [studio.part(1), studio.part(2)]);
}

#[tokio::test]
async fn every_part_of_a_twice_interrupted_recording_is_listed_in_order() {
    let studio = Studio::open().await;
    studio.stream("live", "first hours");
    studio.crash_while_recording(1, "first hours").await;
    studio.stream("live", "second");
    studio.crash_while_recording(2, "second").await;

    studio.stream("ended", "the end");
    assert_eq!(final_name(studio.run().await), "show.part001.ts");

    assert_eq!(studio.footage(1), "first hours");
    assert_eq!(studio.footage(2), "second");
    assert_eq!(studio.footage(3), "the end");
    assert_eq!(
        studio.history().await,
        [
            (1, 11, SegmentEnd::Disconnect),
            (2, 6, SegmentEnd::Disconnect),
            (3, 7, SegmentEnd::Finished),
        ]
    );
    assert_eq!(studio.row().await.committed_bytes.get(), 24);
}

/// The crash came before anything of the history was stored: the folder alone knows the parts.
#[tokio::test]
async fn parts_only_the_folder_knows_are_kept_and_listed() {
    let studio = Studio::open().await;
    std::fs::write(studio.part(1), "first").expect("part");
    std::fs::write(studio.part(2), "second").expect("part");
    studio
        .database
        .set_download_progress(studio.file.id, 11, None)
        .await
        .expect("progress");

    studio.stream("ended", "third");
    assert_eq!(final_name(studio.run().await), "show.part001.ts");
    assert_eq!(
        [studio.footage(1), studio.footage(2), studio.footage(3)],
        ["first", "second", "third"]
    );
    let parts: Vec<u32> = studio.history().await.iter().map(|part| part.0).collect();
    assert_eq!(parts, [1, 2, 3]);
}

/// The stream was over by the time the service came back: what was recorded is the recording.
#[tokio::test]
async fn a_stream_that_ended_meanwhile_completes_with_the_earlier_parts() {
    let studio = Studio::open().await;
    studio.stream("live", "all there is");
    studio.crash_while_recording(1, "all there is").await;

    studio.stream("offline", "");
    assert_eq!(final_name(studio.run().await), "show.part001.ts");
    assert_eq!(studio.footage(1), "all there is");
    assert_eq!(
        studio.history().await,
        [(1, 12, SegmentEnd::Disconnect)],
        "the attempt that recorded nothing is not a part"
    );
    assert!(!studio.part(2).exists());
}

/// Another recording's part under the name is neither overwritten nor taken over.
#[tokio::test]
async fn a_new_recording_leaves_a_part_that_is_not_its_own_alone() {
    let studio = Studio::open().await;
    std::fs::write(studio.part(1), "somebody else's").expect("part");
    studio.stream("ended", "mine");
    assert_eq!(final_name(studio.run().await), "show.part002.ts");
    assert_eq!(studio.footage(1), "somebody else's");
    assert_eq!(studio.footage(2), "mine");
    assert_eq!(studio.history().await, [(2, 4, SegmentEnd::Finished)]);
}

/// RD-1680-06: braces in a channel's name or in its folder's are part of the name, for the first
/// part as for the one an interrupted recording goes on in.
#[tokio::test]
async fn a_name_with_braces_is_kept_by_every_part() {
    for name in ["a {b} c", "open {", "close }", "{title}", "{{x}}"] {
        let studio = Studio::called(name).await;
        studio.stream("live", "first hours");
        studio.crash_while_recording(1, "first hours").await;

        studio.stream("ended", "the rest");
        assert_eq!(final_name(studio.run().await), format!("{name}.part001.ts"));
        assert_eq!(
            [studio.footage(1), studio.footage(2)],
            ["first hours", "the rest"],
            "{name}"
        );
    }
}
