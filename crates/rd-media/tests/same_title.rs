//! Two videos of one title in one folder are two files (RD-1620-12), against the
//! `fake-yt-dlp-existing.sh` fixture (no real yt-dlp needed).

#![cfg(unix)]

use std::{path::PathBuf, sync::Arc, time::Duration};

use rd_core::{
    DownloadFile, DownloadId, DownloadKind, DownloadPackage, DownloadState, MediaKind,
    MediaSettings, PackageId,
};
use rd_db::{Database, NewDownload, NewPackage};
use rd_media::MediaRunner;
use rd_scheduler::{ExternalRunner, RunOutcome};
use tokio::sync::RwLock;
use tokio_util::sync::CancellationToken;

const FIRST: &str = "https://video.example/watch?v=one";
const SECOND: &str = "https://video.example/watch?v=two";

struct Harness {
    temp: tempfile::TempDir,
    database: Database,
    package: DownloadPackage,
    secrets: rd_secrets::SecretStore,
    template: Option<String>,
    /// The fixture that stands for yt-dlp.
    tool: &'static str,
}

impl Harness {
    async fn open() -> Self {
        let temp = tempfile::tempdir().expect("tempdir");
        let database = Database::open(temp.path().join("media.sqlite"))
            .await
            .expect("database");
        let package = database
            .create_package(NewPackage {
                id: PackageId::new(),
                name: "list".to_owned(),
                destination: temp.path().join("list").to_string_lossy().into_owned(),
                category_id: None,
                priority: Some(rd_core::DownloadPriority::Normal),
                postprocess_level: None,
                script: None,
                enrichment: Vec::new(),
            })
            .await
            .expect("package");
        std::fs::create_dir_all(&package.destination).expect("folder");
        let secrets = rd_secrets::SecretStore::open(temp.path().join("secrets"))
            .await
            .expect("secret store");
        Self {
            temp,
            database,
            package,
            secrets,
            template: None,
            tool: "fake-yt-dlp-existing",
        }
    }

    /// A queued video called `Trailer` from `page`.
    async fn trailer(&self, page: &str) -> DownloadId {
        self.titled(page, "Trailer").await
    }

    /// A queued video called `title` from `page`.
    async fn titled(&self, page: &str, title: &str) -> DownloadId {
        let selection = rd_core::MediaSelection {
            page_url: page.parse().expect("url"),
            variant_id: "best".to_owned(),
            format: "b".to_owned(),
            kind: MediaKind::Video,
            ext: "mp4".to_owned(),
            title: title.to_owned(),
            contract_version: rd_core::MEDIA_CONTRACT_VERSION,
            criteria: None,
            resolved: None,
        };
        self.database
            .create_download(NewDownload {
                id: DownloadId::new(),
                package_id: self.package.id,
                source: selection.page_url.clone(),
                file_name: format!("{title}.mp4"),
                total_bytes: None,
                expected_checksum: None,
                account_id: None,
                proxy_profile_id: None,
                auth_profile: rd_core::AuthProfileSelection::Auto,
                initial_state: DownloadState::Queued,
                kind: DownloadKind::Media,
                media: Some(selection),
                replay: None,
                remote_credential_id: None,
                mirror_group: None,
                enrichment: Vec::new(),
                secret_fragment: None,
            })
            .await
            .expect("download")
            .id
    }

    fn mode(&self, mode: &str) {
        std::fs::write(self.temp.path().join("mode"), mode).expect("mode");
    }

    fn path(&self, name: &str) -> PathBuf {
        PathBuf::from(&self.package.destination).join(name)
    }

    fn content(&self, name: &str) -> String {
        std::fs::read_to_string(self.path(name)).unwrap_or_default()
    }

    async fn row(&self, id: DownloadId) -> DownloadFile {
        self.database
            .get_download(id)
            .await
            .expect("get")
            .expect("exists")
    }

    fn runner(&self) -> MediaRunner {
        let fixture = |name: &str| {
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join(format!("tests/fixtures/{name}.sh"))
                .to_string_lossy()
                .into_owned()
        };
        MediaRunner::new(
            self.database.clone(),
            self.secrets.clone(),
            Arc::new(RwLock::new(MediaSettings {
                media_ytdlp_executable: Some(fixture(self.tool)),
                media_ffmpeg_executable: Some(fixture("fake-yt-dlp")),
                media_output_template: self.template.clone(),
                ..MediaSettings::default()
            })),
        )
    }

    /// One run over the stored row, as the queue starts it; the name of the finished file.
    async fn run(&self, id: DownloadId) -> String {
        let outcome = self
            .runner()
            .run(
                &self.row(id).await,
                &self.package,
                CancellationToken::new(),
                limits(),
            )
            .await
            .expect("run");
        match outcome {
            RunOutcome::Completed { final_name } => final_name,
            other => panic!("unexpected outcome {other:?}"),
        }
    }

    /// Runs the row until `part` is there and its progress is stored, then drops the run as a
    /// crash does.
    async fn crash_at(&self, id: DownloadId, part: &str) {
        self.mode("hang");
        let runner = self.runner();
        let (file, package) = (self.row(id).await, self.package.clone());
        let run = tokio::spawn(async move {
            runner
                .run(&file, &package, CancellationToken::new(), limits())
                .await
        });
        let mut waited = Duration::ZERO;
        while self.content(part).is_empty() || self.row(id).await.committed_bytes.get() == 0 {
            assert!(waited < Duration::from_secs(20), "{part} was not begun");
            assert!(!run.is_finished(), "the download ended by itself");
            tokio::time::sleep(Duration::from_millis(20)).await;
            waited += Duration::from_millis(20);
        }
        run.abort();
        assert!(run.await.expect_err("aborted").is_cancelled());
        self.mode("done");
    }

    async fn complete(&self, id: DownloadId, final_name: &str) {
        for state in [
            DownloadState::Resolving,
            DownloadState::Downloading,
            DownloadState::Verifying,
        ] {
            self.database
                .transition_download(id, state)
                .await
                .expect("transition");
        }
        self.database
            .complete_download(id, final_name.to_owned(), None)
            .await
            .expect("complete");
    }
}

fn limits() -> rd_scheduler::RunLimits {
    rd_scheduler::RunLimits {
        max_parallel_requests: 1,
        bandwidth: rd_limits::ScopedLimiter::unlimited(),
        address_policy: None,
    }
}

fn whole(page: &str) -> String {
    format!("first half of {page}\nsecond half of {page}\n")
}

#[tokio::test]
async fn the_second_video_of_a_title_is_downloaded_under_a_name_of_its_own() {
    let harness = Harness::open().await;
    let (first, second) = (harness.trailer(FIRST).await, harness.trailer(SECOND).await);
    assert_eq!(harness.run(first).await, "Trailer.mp4");
    harness.complete(first, "Trailer.mp4").await;
    assert_eq!(harness.run(second).await, "Trailer (1).mp4");

    assert_eq!(harness.content("Trailer.mp4"), whole(FIRST));
    assert_eq!(harness.content("Trailer (1).mp4"), whole(SECOND));
    assert_eq!(harness.row(second).await.file_name, "Trailer (1).mp4");
}

#[tokio::test]
async fn two_videos_of_a_title_at_once_do_not_share_a_file() {
    let harness = Harness::open().await;
    let (first, second) = (harness.trailer(FIRST).await, harness.trailer(SECOND).await);
    harness.mode("slow");
    let (one, two) = tokio::join!(harness.run(first), harness.run(second));

    let mut names = [one.clone(), two.clone()];
    names.sort();
    assert_eq!(names, ["Trailer (1).mp4", "Trailer.mp4"]);
    assert_eq!(harness.content(&one), whole(FIRST));
    assert_eq!(harness.content(&two), whole(SECOND));
}

#[tokio::test]
async fn an_interrupted_download_comes_back_to_its_name_and_its_part() {
    let harness = Harness::open().await;
    let (first, second) = (harness.trailer(FIRST).await, harness.trailer(SECOND).await);
    harness.crash_at(first, "Trailer.mp4.part").await;
    // The first one's `.part` is enough to keep the second off its name.
    harness.crash_at(second, "Trailer (1).mp4.part").await;

    assert_eq!(harness.run(second).await, "Trailer (1).mp4");
    assert_eq!(harness.run(first).await, "Trailer.mp4");
    // Continued, not begun anew: each half is there once.
    assert_eq!(harness.content("Trailer.mp4"), whole(FIRST));
    assert_eq!(harness.content("Trailer (1).mp4"), whole(SECOND));
}

/// The crash came after the last byte and before the row was finished: the file is its own.
#[tokio::test]
async fn a_file_that_was_finished_before_the_crash_is_adopted() {
    let harness = Harness::open().await;
    let first = harness.trailer(FIRST).await;
    assert_eq!(harness.run(first).await, "Trailer.mp4");
    assert_eq!(harness.run(first).await, "Trailer.mp4");
    assert!(!harness.path("Trailer (1).mp4").exists());
}

#[tokio::test]
async fn a_completed_download_that_is_reset_is_fetched_again() {
    let harness = Harness::open().await;
    let first = harness.trailer(FIRST).await;
    assert_eq!(harness.run(first).await, "Trailer.mp4");
    harness.complete(first, "Trailer.mp4").await;

    // The file went with the reset: the name is used again, whatever subtitles stayed behind.
    std::fs::remove_file(harness.path("Trailer.mp4")).expect("remove");
    std::fs::write(harness.path("Trailer.en.vtt"), "WEBVTT").expect("subtitles");
    harness.database.reset_download(first).await.expect("reset");
    assert_eq!(harness.run(first).await, "Trailer.mp4");
    harness.complete(first, "Trailer.mp4").await;

    // The file was kept: the new copy lands beside it.
    harness.database.reset_download(first).await.expect("reset");
    assert_eq!(harness.run(first).await, "Trailer (1).mp4");
    assert_eq!(harness.content("Trailer.mp4"), whole(FIRST));
    assert_eq!(harness.content("Trailer (1).mp4"), whole(FIRST));
}

/// The template leads to the same name for both, whatever the rows are called.
#[tokio::test]
async fn an_output_template_gives_each_video_its_own_name_too() {
    let mut harness = Harness::open().await;
    harness.template = Some("{title} HD".to_owned());
    let (first, second) = (harness.trailer(FIRST).await, harness.trailer(SECOND).await);
    assert_eq!(harness.run(first).await, "Trailer HD.mp4");
    harness.crash_at(second, "Trailer HD (1).mp4.part").await;
    assert_eq!(harness.run(second).await, "Trailer HD (1).mp4");
    assert_eq!(harness.content("Trailer HD.mp4"), whole(FIRST));
    assert_eq!(harness.content("Trailer HD (1).mp4"), whole(SECOND));
}

/// A name a person gave the waiting row since is a new wish.
#[tokio::test]
async fn a_download_renamed_by_hand_takes_the_new_name() {
    let harness = Harness::open().await;
    let first = harness.trailer(FIRST).await;
    harness.crash_at(first, "Trailer.mp4.part").await;
    harness
        .database
        .rename_download(first, "Teaser.mp4".to_owned())
        .await
        .expect("rename");
    assert_eq!(harness.run(first).await, "Teaser.mp4");
    assert_eq!(harness.content("Teaser.mp4"), whole(FIRST));
}

/// A download that finishes in the same folder has the turn there from asking whether its name
/// is free to taking it; yt-dlp's name is chosen before or after, not in between (RD-1630-04).
#[tokio::test]
async fn a_video_takes_its_name_when_nobody_is_putting_a_file_there() {
    let harness = Harness::open().await;
    let first = harness.trailer(FIRST).await;
    let scheduler = rd_scheduler::SchedulerHandle::start(
        harness.database.clone(),
        rd_scheduler::SchedulerConfig {
            max_active_files: 0,
            ..rd_scheduler::SchedulerConfig::for_directory(harness.temp.path().join("downloads"))
        },
        harness.secrets.clone(),
        None,
        Vec::new(),
    )
    .await
    .expect("scheduler");
    let runner = harness.runner();
    runner.attach(&scheduler);
    harness.mode("slow");

    let turn = scheduler
        .folder_turn(PathBuf::from(&harness.package.destination).as_path())
        .await;
    let running = tokio::spawn({
        let (file, package) = (harness.row(first).await, harness.package.clone());
        async move {
            runner
                .run(&file, &package, CancellationToken::new(), limits())
                .await
        }
    });
    // Long enough to take the name, too short to finish: that is when it went wrong.
    for _ in 0..20 {
        let claimed = harness.database.claimed_media_output(first).await;
        if claimed.expect("claim").is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    std::fs::write(harness.path("Trailer.mp4"), "the finished download").expect("file");
    drop(turn);
    let RunOutcome::Completed { final_name } = running.await.expect("task").expect("run") else {
        panic!("the video was not completed");
    };
    assert_eq!(harness.content("Trailer.mp4"), "the finished download");
    assert_eq!(harness.content(&final_name), whole(FIRST));
    scheduler.shutdown().await.expect("shutdown");
}

/// RD-1670-06: a title is a name and nothing else. yt-dlp replaces variables in the path it is
/// given; the file keeps the title's own characters and stays where the queue looks for it.
#[tokio::test]
async fn a_title_that_names_a_variable_is_kept_as_it_is() {
    let mut harness = Harness::open().await;
    harness.tool = "fake-yt-dlp-expanding";
    for title in ["Cost $PATH", "Cost ${PATH} 50%", "Only 5$"] {
        let id = harness.titled(FIRST, title).await;
        let name = format!("{title}.mp4");
        assert_eq!(harness.run(id).await, name);
        assert_eq!(harness.content(&name), "video");
    }
}
