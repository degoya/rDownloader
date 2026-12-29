//! RD-1540-01 — a file whose multihoster account ran into its limit for the hoster moves to the
//! next account that covers it, without spending an attempt; it waits only while every such
//! account is held, and a new file goes back to the first account once its hold ended.
//!
//! Against a real database with the catalogues seeded into the cache, so no resolver is asked.
//! The scheduler is shut down before anything is enqueued: its own passes would otherwise route
//! the files with the real clock beside the fixed one these tests hold.

use std::collections::HashMap;

use rd_core::{
    AccountId, AccountTrafficAction, DownloadFile, DownloadState, Failure, FailureKind,
    SignedDuration, Timestamp,
};

use super::RoutePass;
use crate::{FileSpec, PackageSpec, SchedulerConfig, SchedulerHandle, hoster_catalogue};

struct Fixture {
    directory: tempfile::TempDir,
    database: rd_db::Database,
    scheduler: SchedulerHandle,
}

impl Fixture {
    async fn new() -> Self {
        let directory = tempfile::tempdir().expect("tempdir");
        let database = rd_db::Database::open(directory.path().join("route.sqlite3"))
            .await
            .expect("database");
        let secrets = rd_secrets::SecretStore::open(directory.path().join("secrets"))
            .await
            .expect("secrets");
        let scheduler = SchedulerHandle::start(
            database.clone(),
            // One place, so a pass looks at the files at all (RD-1560-20: with every place
            // taken it reads none); the shut-down scheduler below starts none of them.
            SchedulerConfig {
                max_active_files: 1,
                ..SchedulerConfig::for_directory(directory.path().join("downloads"))
            },
            secrets,
            None,
            Vec::new(),
        )
        .await
        .expect("scheduler");
        scheduler.shutdown().await.expect("shutdown");
        Self {
            directory,
            database,
            scheduler,
        }
    }

    /// A multihoster account whose cached catalogue lists `hosters`.
    async fn account(&self, provider: &str, hosters: &[&str]) -> AccountId {
        let id = self
            .database
            .create_account(rd_db::NewAccount {
                provider: provider.to_owned(),
                label: format!("{provider} {}", AccountId::new()),
                username: None,
                credential_mode: None,
                secret_ref: None,
                cookie_ref: None,
                proxy_profile_id: None,
                enabled: true,
            })
            .await
            .expect("account")
            .id;
        let hosters: Vec<String> = hosters.iter().map(|hoster| (*hoster).to_owned()).collect();
        hoster_catalogue::remember(id, &hosters);
        id
    }

    /// One queued file of `link` through `account`.
    async fn file(&self, link: &str, account: AccountId) -> DownloadFile {
        let spec = PackageSpec {
            name: format!("package {}", rd_core::DownloadId::new()),
            destination: self.directory.path().join("storage"),
            category_id: None,
            priority: Some(rd_core::DownloadPriority::default()),
            password: None,
            start_paused: false,
            postprocess_level: None,
            script: None,
            enrichment: Vec::new(),
        };
        let files = vec![FileSpec {
            source: link.parse().expect("url"),
            file_name: "part1.rar".to_owned(),
            size: None,
            account_id: Some(account),
            proxy_profile_id: None,
            auth_profile: rd_core::AuthProfileSelection::Auto,
            kind: rd_core::DownloadKind::Http,
            media: None,
            remote_credential_id: None,
            replay: None,
            mirror_group: None,
            skipped: false,
            enrichment: Vec::new(),
            secret_fragment: None,
            source_set: None,
        }];
        let (_, files) = self
            .scheduler
            .enqueue_package(spec, files)
            .await
            .expect("enqueue");
        files.into_iter().next().expect("one file")
    }

    async fn row(&self, id: rd_core::DownloadId) -> DownloadFile {
        self.database
            .get_download(id)
            .await
            .expect("read")
            .expect("row")
    }

    /// The account `file` starts on at `now`, or `None` when it waits for one.
    async fn starts_on(&self, file: &DownloadFile, now: Timestamp) -> Option<AccountId> {
        let mut file = file.clone();
        let mut pass = RoutePass::default();
        let goes = self
            .scheduler
            .route_account(&mut file, now, &mut pass)
            .await
            .expect("route");
        goes.then_some(file.account_id).flatten()
    }
}

const RAPIDGATOR: &str = "https://rapidgator.net/file/0123456789abcdef/part1.rar.html";

fn limit_reached() -> Failure {
    Failure::coded(
        FailureKind::RateLimited {
            retry_after_seconds: Some(3600),
        },
        "realdebrid.limit_reached",
        "Real-Debrid's limit for this hoster is reached",
    )
}

fn host_unsupported() -> Failure {
    Failure::coded(
        FailureKind::Unsupported,
        "realdebrid.host_unsupported",
        "Real-Debrid does not serve this hoster",
    )
}

#[tokio::test]
async fn a_limit_moves_the_file_to_the_next_account_without_spending_an_attempt() {
    let fixture = Fixture::new().await;
    let first = fixture.account("realdebrid", &["rapidgator.net"]).await;
    let second = fixture.account("alldebrid", &["rapidgator.net"]).await;
    let file = fixture.file(RAPIDGATOR, first).await;

    crate::failures::record_error(&fixture.scheduler, &file, limit_reached())
        .await
        .expect("record");

    let moved = fixture.row(file.id).await;
    assert_eq!(moved.account_id, Some(second));
    assert_eq!(moved.state, DownloadState::Queued, "starts again at once");
    assert_eq!(moved.retry_count, 0, "no attempt spent");
    assert_eq!(
        fixture
            .database
            .retry_counters(file.id)
            .await
            .expect("counters")
            .unwrap_or_default()
            .limit_waits,
        0,
        "no limit wait spent either"
    );
    assert_eq!(
        moved
            .last_error
            .as_ref()
            .and_then(|failure| failure.code.as_deref()),
        Some("realdebrid.limit_reached"),
        "the reason stays readable"
    );
    assert_eq!(
        fixture.starts_on(&moved, Timestamp::now()).await,
        Some(second),
        "the next start keeps to the free account"
    );
}

#[tokio::test]
async fn the_hold_covers_the_pair_so_another_hoster_of_the_account_still_starts_on_it() {
    let fixture = Fixture::new().await;
    let first = fixture
        .account("realdebrid", &["rapidgator.net", "uploaded.net"])
        .await;
    fixture.account("alldebrid", &["rapidgator.net"]).await;
    let limited = fixture.file(RAPIDGATOR, first).await;
    let other = fixture
        .file("https://uploaded.net/file/abc123", first)
        .await;

    crate::failures::record_error(&fixture.scheduler, &limited, limit_reached())
        .await
        .expect("record");

    assert_eq!(
        fixture.starts_on(&other, Timestamp::now()).await,
        Some(first),
        "uploaded.net is not held on the first account"
    );
}

#[tokio::test]
async fn with_every_account_held_the_file_waits_for_the_earliest_end_and_says_why() {
    let fixture = Fixture::new().await;
    let now = Timestamp::now();
    let first = fixture.account("realdebrid", &["rapidgator.net"]).await;
    let second = fixture.account("alldebrid", &["rapidgator.net"]).await;
    let link: url::Url = RAPIDGATOR.parse().expect("url");
    let early = now + SignedDuration::from_mins(20);
    fixture
        .scheduler
        .routing
        .holds
        .hold(second, "rapidgator.net", early);
    let file = fixture.file(RAPIDGATOR, first).await;

    crate::failures::record_error(&fixture.scheduler, &file, limit_reached())
        .await
        .expect("record");

    let waiting = fixture.row(file.id).await;
    assert_eq!(
        waiting.state,
        DownloadState::RetryWait,
        "waits, never fails"
    );
    let due = waiting.next_retry_at.expect("a due time");
    assert!(
        (due - early).as_secs().abs() <= 1,
        "until the earliest end: {due}, not {early}"
    );
    assert_eq!(waiting.retry_count, 0);
    assert!(
        fixture
            .scheduler
            .account_held_until(first, &link, now)
            .is_some()
    );

    // A file that never ran waits the same way, and the pass says why.
    let fresh = fixture.file(RAPIDGATOR, second).await;
    fixture
        .scheduler
        .dispatch_pass(now, &mut HashMap::new())
        .await
        .expect("pass");
    let waits = fixture.scheduler.account_waits();
    let wait = waits
        .get(&fresh.id)
        .expect("the fresh file waits for an account");
    assert_eq!(wait.host, "rapidgator.net");
    assert_eq!(wait.until, early);
}

#[tokio::test]
async fn once_the_hold_ended_a_new_file_starts_on_the_first_account_again() {
    let fixture = Fixture::new().await;
    let now = Timestamp::now();
    let first = fixture.account("realdebrid", &["rapidgator.net"]).await;
    let second = fixture.account("alldebrid", &["rapidgator.net"]).await;
    let until = now + SignedDuration::from_hours(1);
    fixture
        .scheduler
        .routing
        .holds
        .hold(first, "rapidgator.net", until);
    let file = fixture.file(RAPIDGATOR, second).await;

    assert_eq!(fixture.starts_on(&file, now).await, Some(second));
    assert_eq!(
        fixture.starts_on(&file, until).await,
        Some(first),
        "back to the first account once its hold ended"
    );
}

#[tokio::test]
async fn host_unsupported_goes_to_the_next_account_and_fails_as_before_without_one() {
    let fixture = Fixture::new().await;
    let first = fixture.account("realdebrid", &["rapidgator.net"]).await;
    let second = fixture.account("alldebrid", &["rapidgator.net"]).await;
    let file = fixture.file(RAPIDGATOR, first).await;

    crate::failures::record_error(&fixture.scheduler, &file, host_unsupported())
        .await
        .expect("record");
    let moved = fixture.row(file.id).await;
    assert_eq!(moved.account_id, Some(second));
    assert_eq!(moved.state, DownloadState::Queued);

    let lonely = fixture.account("realdebrid", &["nitroflare.com"]).await;
    let alone = fixture
        .file("https://nitroflare.com/view/ABC123/part1.rar", lonely)
        .await;
    crate::failures::record_error(&fixture.scheduler, &alone, host_unsupported())
        .await
        .expect("record");
    let failed = fixture.row(alone.id).await;
    assert_eq!(failed.account_id, Some(lonely));
    assert_eq!(
        failed.state,
        DownloadState::Blocked,
        "no other account: recorded as before"
    );
}

#[tokio::test]
async fn an_account_whose_traffic_is_used_up_is_skipped_when_another_covers_the_hoster() {
    let fixture = Fixture::new().await;
    let now = Timestamp::now();
    let first = fixture.account("realdebrid", &["rapidgator.net"]).await;
    let second = fixture.account("alldebrid", &["rapidgator.net"]).await;
    fixture
        .scheduler
        .traffic_holds
        .configure(AccountTrafficAction::PauseAccount, Default::default());
    fixture
        .scheduler
        .traffic_holds
        .hold(first, now + SignedDuration::from_hours(1), now);
    let file = fixture.file(RAPIDGATOR, first).await;

    assert_eq!(fixture.starts_on(&file, now).await, Some(second));
}

#[tokio::test]
async fn an_account_named_by_hand_is_kept() {
    let fixture = Fixture::new().await;
    let now = Timestamp::now();
    let first = fixture.account("realdebrid", &["rapidgator.net"]).await;
    fixture.account("alldebrid", &["rapidgator.net"]).await;
    fixture.scheduler.routing.holds.hold(
        first,
        "rapidgator.net",
        now + SignedDuration::from_hours(1),
    );
    let file = fixture
        .scheduler
        .enqueue_direct_with_network(
            RAPIDGATOR.parse().expect("url"),
            "by hand".to_owned(),
            "part1.rar".to_owned(),
            Some(first),
            None,
            crate::PackageOptions {
                fixed_account: true,
                ..Default::default()
            },
        )
        .await
        .expect("enqueue");

    assert_eq!(fixture.starts_on(&file, now).await, Some(first));
    crate::failures::record_error(&fixture.scheduler, &file, limit_reached())
        .await
        .expect("record");
    assert_eq!(
        fixture.row(file.id).await.account_id,
        Some(first),
        "a limit does not move it either"
    );
}

/// RD-1540-03: with `rapidgator.net → [second, first]` a link starts on the second account;
/// while that one is held for the hoster it starts on the first, and on the second again once
/// the hold ended.
#[tokio::test]
async fn the_hosters_row_decides_and_a_hold_on_its_first_account_falls_back_to_the_next() {
    let fixture = Fixture::new().await;
    let now = Timestamp::now();
    let first = fixture.account("realdebrid", &["rapidgator.net"]).await;
    let second = fixture.account("alldebrid", &["rapidgator.net"]).await;
    fixture
        .scheduler
        .set_host_order(&std::collections::BTreeMap::from([(
            "rapidgator.net".to_owned(),
            vec![second, first],
        )]));
    let file = fixture.file(RAPIDGATOR, first).await;
    assert_eq!(fixture.starts_on(&file, now).await, Some(second));

    let until = now + SignedDuration::from_mins(30);
    fixture
        .scheduler
        .routing
        .holds
        .hold(second, "rapidgator.net", until);
    assert_eq!(
        fixture.starts_on(&file, now).await,
        Some(first),
        "the next one in the row while the first is held"
    );
    assert_eq!(
        fixture.starts_on(&file, until).await,
        Some(second),
        "back to the row's first once its hold ended"
    );
}

/// RD-1730-01 (#74): once the hoster takes no further sign-ins, every file of the account waits
/// for the end of the limit, one whose account was named by hand included; the first to run into
/// it is not followed by the others one by one.
#[tokio::test]
async fn a_throttled_sign_in_holds_every_file_of_the_account() {
    let fixture = Fixture::new().await;
    let account = fixture.account("rapidgator", &["rapidgator.net"]).await;
    let other = fixture.account("rapidgator", &["rapidgator.net"]).await;
    let first = fixture.file(RAPIDGATOR, account).await;
    let by_hand = fixture
        .scheduler
        .enqueue_direct_with_network(
            RAPIDGATOR.parse().expect("url"),
            "by hand".to_owned(),
            "part2.rar".to_owned(),
            Some(account),
            None,
            crate::PackageOptions {
                fixed_account: true,
                ..Default::default()
            },
        )
        .await
        .expect("enqueue");
    let throttled = Failure::coded(
        FailureKind::RateLimited {
            retry_after_seconds: Some(300),
        },
        "rapidgator.login_throttled",
        "Rapidgator login was throttled",
    );
    crate::failures::record_error(&fixture.scheduler, &by_hand, throttled)
        .await
        .expect("record");

    let now = Timestamp::now();
    assert_eq!(fixture.starts_on(&by_hand, now).await, None);
    assert_eq!(
        fixture.starts_on(&first, now).await,
        Some(other),
        "a file that may choose goes to the free account"
    );
    let later = now + SignedDuration::from_secs(301);
    assert_eq!(fixture.starts_on(&by_hand, later).await, Some(account));
}
