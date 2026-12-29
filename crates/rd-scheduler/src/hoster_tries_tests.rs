//! Three refused tries at Rapidgator end a download, and only a person starts it again
//! (RD-1730-10).

use std::{path::Path, sync::atomic::Ordering};

use rd_core::{AccountId, DownloadFile, DownloadState, Failure, FailureKind, Timestamp};

use rd_provider_registry::{
    CredentialKind, DynamicProvider, ProviderKind, ProviderSource, ProviderSpec, SecretFilledBy,
    SecretSlot, TransferAuth,
};

use crate::{
    SchedulerHandle, common::start, failures::record_error,
    retry::per_hoster::HOSTER_TRIES_SPENT_CODE,
};

pub(super) const RAPIDGATOR: &str = "https://rapidgator.net/file/abc/part1.rar.html";
const ELSEWHERE: &str = "https://hoster.example.invalid/file.bin";

/// Rapidgator as its plugin's manifest makes it known; without it no failure is a refusal.
fn register() {
    let rejected = rd_provider_registry::replace_dynamic(vec![DynamicProvider {
        plugin_id: "plugin-rapidgator".to_owned(),
        spec: ProviderSpec {
            slug: "rapidgator".to_owned(),
            display_name: "Rapidgator".to_owned(),
            kind: ProviderKind::Hoster,
            credentials: CredentialKind::UsernamePassword,
            username_required: true,
            transfer_auth: TransferAuth::None,
            secrets: vec![SecretSlot {
                reference: "rapidgator_password".to_owned(),
                domains: vec!["rapidgator.net".to_owned()],
                mode: None,
                filled_by: SecretFilledBy::Person,
                requests_per_second: None,
            }],
            request_domains: vec!["rapidgator.net".to_owned()],
            session_token: None,
            cookie_scope: None,
            match_hosts: vec!["rapidgator.net".to_owned()],
            host_aliases: Vec::new(),
            source: ProviderSource::Plugin,
            plugin_id: Some("plugin-rapidgator".to_owned()),
            plugin_version: Some("1.0.0".to_owned()),
        },
    }]);
    assert!(rejected.is_empty(), "{rejected:?}");
}

pub(super) async fn installation(directory: &Path) -> (SchedulerHandle, rd_db::Database) {
    register();
    let database = rd_db::Database::open(directory.join("tries.sqlite3"))
        .await
        .expect("database");
    (start(directory, &database, 0).await, database)
}

async fn account(database: &rd_db::Database) -> AccountId {
    database
        .create_account(rd_db::NewAccount {
            provider: "rapidgator".to_owned(),
            label: "the only one".to_owned(),
            username: None,
            credential_mode: None,
            secret_ref: None,
            cookie_ref: None,
            proxy_profile_id: None,
            enabled: true,
        })
        .await
        .expect("account")
        .id
}

pub(super) async fn file(
    scheduler: &SchedulerHandle,
    source: &str,
    account: Option<AccountId>,
) -> DownloadFile {
    scheduler
        .enqueue_direct_with_network(
            source.parse().expect("url"),
            "package".to_owned(),
            "part1.rar".to_owned(),
            account,
            None,
            crate::PackageOptions::default(),
        )
        .await
        .expect("enqueue")
}

pub(super) fn refused(code: &str) -> Failure {
    Failure::coded(
        FailureKind::Transient {
            retry_after_seconds: Some(1_200),
        },
        code,
        "the server is busy",
    )
}

fn limited() -> Failure {
    Failure::coded(
        FailureKind::RateLimited {
            retry_after_seconds: Some(1_200),
        },
        "rapidgator.rate_limited",
        "too many requests",
    )
}

/// What Rapidgator's plugin reports for an account without traffic.
fn used_up() -> Failure {
    Failure::coded(
        FailureKind::RateLimited {
            retry_after_seconds: Some(7_200),
        },
        "rapidgator.limit_reached",
        "no traffic left",
    )
}

/// The same for the wait between two downloads without an account.
fn free_wait() -> Failure {
    Failure::coded(
        FailureKind::IpBlocked {
            retry_after_seconds: Some(7_200),
        },
        "rapidgator.free_limit_reached",
        "another download is possible in 7200s",
    )
}

pub(super) async fn after(
    scheduler: &SchedulerHandle,
    database: &rd_db::Database,
    file: &DownloadFile,
    failure: Failure,
) -> DownloadFile {
    record_error(scheduler, file, failure)
        .await
        .expect("record");
    database
        .get_download(file.id)
        .await
        .expect("read")
        .expect("the file")
}

pub(super) fn code(file: &DownloadFile) -> Option<&str> {
    file.last_error
        .as_ref()
        .and_then(|failure| failure.code.as_deref())
}

#[tokio::test]
async fn the_third_refusal_in_a_row_ends_it_and_a_restart_counts_anew() {
    let directory = tempfile::tempdir().expect("tempdir");
    let (scheduler, database) = installation(directory.path()).await;
    let account = account(&database).await;
    let file = file(&scheduler, RAPIDGATOR, Some(account)).await;

    // A wait for a limit is a refused request like a server error.
    for failure in [refused("rapidgator.server_error"), limited()] {
        let row = after(&scheduler, &database, &file, failure).await;
        assert_eq!(row.state, DownloadState::RetryWait);
    }
    let row = after(
        &scheduler,
        &database,
        &file,
        refused("rapidgator.http_error"),
    )
    .await;
    assert_eq!(row.state, DownloadState::Failed);
    assert_eq!(code(&row), Some(HOSTER_TRIES_SPENT_CODE));
    assert_eq!(row.next_retry_at, None);
    let params = row.last_error.expect("a failure").params;
    assert_eq!(params["tries"], "3");
    assert_eq!(params["reason"], "the server is busy");
    assert_eq!(params["reason_code"], "rapidgator.http_error");

    // Not even the automatic retry of failed downloads asks the hoster again.
    scheduler.auto_retry_failed.store(true, Ordering::Release);
    scheduler
        .auto_retry_interval_hours
        .store(1, Ordering::Release);
    scheduler
        .auto_retry_pass(Timestamp::now())
        .await
        .expect("a pass");
    let row = database
        .get_download(file.id)
        .await
        .expect("read")
        .expect("the file");
    assert_eq!(
        (row.state, row.next_retry_at),
        (DownloadState::Failed, None)
    );

    database
        .retry_failed_download(file.id)
        .await
        .expect("restart")
        .expect("it was failed");
    let row = after(
        &scheduler,
        &database,
        &file,
        refused("rapidgator.server_error"),
    )
    .await;
    assert_eq!(row.state, DownloadState::RetryWait, "the first of three");
}

/// Used-up traffic is no try, and until its wait ends neither this file nor another one asks.
#[tokio::test]
async fn used_up_traffic_waits_to_its_end_without_a_request_in_between() {
    let directory = tempfile::tempdir().expect("tempdir");
    let (scheduler, database) = installation(directory.path()).await;
    let account = account(&database).await;
    let first = file(&scheduler, RAPIDGATOR, Some(account)).await;
    let other = file(
        &scheduler,
        "https://rapidgator.net/file/def/part2.rar.html",
        Some(account),
    )
    .await;
    let begun = Timestamp::now();
    for _ in 0..5 {
        let row = after(&scheduler, &database, &first, used_up()).await;
        assert_ne!(row.state, DownloadState::Failed);
    }
    for waiting in [&first, &other] {
        let until = scheduler
            .account_held_until(account, &waiting.source, begun)
            .expect("held");
        assert!(until >= begun + rd_core::SignedDuration::from_hours(2));
    }
    assert!(
        scheduler.account_traffic().is_empty(),
        "nothing checks the account in between"
    );
}

#[tokio::test]
async fn a_broken_connection_is_no_try_and_other_hosters_go_on() {
    let directory = tempfile::tempdir().expect("tempdir");
    let (scheduler, database) = installation(directory.path()).await;
    let here = file(&scheduler, RAPIDGATOR, None).await;
    for _ in 0..5 {
        let row = after(
            &scheduler,
            &database,
            &here,
            refused("download.network_failed"),
        )
        .await;
        assert_eq!(row.state, DownloadState::RetryWait);
    }
    // Nor is the wait between two free downloads.
    for _ in 0..5 {
        let row = after(&scheduler, &database, &here, free_wait()).await;
        assert_eq!(row.state, DownloadState::RetryWait);
    }
    // The same file is counted all the same once the hoster refuses it.
    for state in [
        DownloadState::RetryWait,
        DownloadState::RetryWait,
        DownloadState::Failed,
    ] {
        let row = after(
            &scheduler,
            &database,
            &here,
            refused("rapidgator.server_error"),
        )
        .await;
        assert_eq!(row.state, state);
    }
    let there = file(&scheduler, ELSEWHERE, None).await;
    for _ in 0..5 {
        let row = after(
            &scheduler,
            &database,
            &there,
            refused("download.http_status"),
        )
        .await;
        assert_eq!(row.state, DownloadState::RetryWait);
    }
}
