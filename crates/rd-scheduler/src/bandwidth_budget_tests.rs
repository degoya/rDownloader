//! RD-1291-02: the traffic budget counts from the first sample, also when a profile has been
//! active at every sample since the installation, and charges no profile for earlier traffic.
//! RD-1580-01: it counts from the moment the profile is switched on, not from its first sample.
//!
//! Against a real database, with the supervisor stopped, so every sample is the test's own
//! `supervise_bandwidth` — a reload from the database and a count, as the fifteen-second tick
//! does.

use std::path::Path;

use rd_core::{DownloadId, DownloadKind};
use rd_limits::ManualEnd;

use super::odometer::BUDGET_BASELINE_KEY;
use crate::{FileSpec, PackageSpec, SchedulerConfig, SchedulerHandle};

async fn scheduler_over(directory: &Path) -> (SchedulerHandle, rd_db::Database) {
    let database = rd_db::Database::open(directory.join("budget.sqlite3"))
        .await
        .expect("database");
    let secrets = rd_secrets::SecretStore::open(directory.join("secrets"))
        .await
        .expect("secrets");
    let scheduler = SchedulerHandle::start(
        database.clone(),
        SchedulerConfig::for_directory(directory.join("downloads")),
        secrets,
        None,
        Vec::new(),
    )
    .await
    .expect("scheduler");
    scheduler.shutdown().await.expect("shutdown");
    (scheduler, database)
}

/// One paused file whose committed bytes stand in for the queue's traffic.
async fn file(scheduler: &SchedulerHandle, directory: &Path) -> DownloadId {
    let spec = PackageSpec {
        name: "traffic".to_owned(),
        destination: directory.join("storage"),
        category_id: None,
        priority: Some(rd_core::DownloadPriority::default()),
        password: None,
        start_paused: true,
        postprocess_level: None,
        script: None,
        enrichment: Vec::new(),
    };
    let file = FileSpec {
        source: "https://files.example/traffic.bin".parse().expect("url"),
        file_name: "traffic.bin".to_owned(),
        size: None,
        account_id: None,
        proxy_profile_id: None,
        auth_profile: rd_core::AuthProfileSelection::default(),
        kind: DownloadKind::Http,
        media: None,
        remote_credential_id: None,
        replay: None,
        mirror_group: None,
        skipped: false,
        enrichment: Vec::new(),
        secret_fragment: None,
        source_set: None,
    };
    let (_, files) = scheduler
        .enqueue_package(spec, vec![file])
        .await
        .expect("enqueue");
    files[0].id
}

/// Switches on, by hand, a profile with a daily budget of `limit` bytes.
async fn capped(scheduler: &SchedulerHandle, database: &rd_db::Database, limit: u64) {
    let profile = database
        .create_bandwidth_profile(rd_db::NewBandwidthProfile {
            name: format!("Tiny {limit}"),
            download_bytes_per_second: None,
            upload_bytes_per_second: None,
            max_active_files: None,
            daily_budget_bytes: Some(rd_core::ByteCount::new(limit).expect("limit")),
            monthly_budget_bytes: None,
            scopes: Vec::new(),
            pause_downloads: false,
        })
        .await
        .expect("profile");
    scheduler
        .switch_bandwidth_profile(Some(profile.id), ManualEnd::Never, None)
        .await
        .expect("switch");
}

/// The queue has committed `bytes` in all, then one supervision cycle samples it.
async fn sample(
    scheduler: &SchedulerHandle,
    database: &rd_db::Database,
    id: DownloadId,
    bytes: u64,
) {
    database
        .set_download_progress(id, bytes, None)
        .await
        .expect("progress");
    scheduler.supervise_bandwidth().await.expect("supervise");
}

/// Today's traffic of the active profile, as the status reports it.
async fn used_today(scheduler: &SchedulerHandle) -> u64 {
    scheduler
        .bandwidth()
        .status()
        .await
        .budget
        .map_or(0, |budget| budget.daily.used_bytes)
}

/// The tester's case: the profile is switched on before the first sample, so no sample ever ran
/// without one. 1.29.0 started every sample at the current total and never counted.
#[tokio::test]
async fn a_profile_active_from_the_first_sample_counts_and_runs_out_once() {
    let directory = tempfile::tempdir().expect("temp");
    let (scheduler, database) = scheduler_over(directory.path()).await;
    let id = file(&scheduler, directory.path()).await;
    capped(&scheduler, &database, 1000).await;
    let mut events = database.subscribe();

    // The profile was on before this traffic, so the first sample counts it (RD-1580-01).
    sample(&scheduler, &database, id, 300).await;
    assert_eq!(
        database
            .get_setting(BUDGET_BASELINE_KEY)
            .await
            .expect("setting"),
        Some(serde_json::json!(300)),
        "the first sample stores the odometer"
    );
    assert_eq!(used_today(&scheduler).await, 300);

    sample(&scheduler, &database, id, 800).await;
    assert_eq!(used_today(&scheduler).await, 800, "the budget counts");
    assert!(scheduler.bandwidth().budget_exceeded().await.is_none());

    sample(&scheduler, &database, id, 1500).await;
    assert_eq!(used_today(&scheduler).await, 1500);
    let exceeded = scheduler
        .bandwidth()
        .budget_exceeded()
        .await
        .expect("the budget ran out");
    assert_eq!(exceeded.limit_bytes, 1000);
    // Still used up on the next samples, with or without traffic: nothing new to announce.
    sample(&scheduler, &database, id, 1500).await;
    sample(&scheduler, &database, id, 1700).await;
    assert!(scheduler.bandwidth().budget_exceeded().await.is_some());

    let mut announced = 0;
    while let Ok(event) = events.try_recv() {
        if event.kind == rd_core::EventKind::BandwidthChanged
            && event.payload["entity"] == "budget"
            && event.payload["exhausted"] == true
        {
            announced += 1;
        }
    }
    assert_eq!(announced, 1, "budget_exhausted goes out once");
}

/// A profile counting for the first time after traffic without one is not charged for it.
#[tokio::test]
async fn a_profile_counting_for_the_first_time_is_not_charged_for_earlier_traffic() {
    let directory = tempfile::tempdir().expect("temp");
    let (scheduler, database) = scheduler_over(directory.path()).await;
    let id = file(&scheduler, directory.path()).await;

    sample(&scheduler, &database, id, 5000).await;
    capped(&scheduler, &database, 1000).await;
    sample(&scheduler, &database, id, 5000).await;
    assert_eq!(used_today(&scheduler).await, 0, "no back-charge");
    assert!(scheduler.bandwidth().budget_exceeded().await.is_none());

    sample(&scheduler, &database, id, 5400).await;
    assert_eq!(used_today(&scheduler).await, 400);
}

/// What a notification reads: booked traffic plus what the queue committed since the last
/// sample (RD-1430-05).
async fn read(scheduler: &SchedulerHandle, database: &rd_db::Database) -> rd_limits::BudgetReading {
    scheduler
        .bandwidth()
        .budget_reading(database)
        .await
        .expect("reading")
        .expect("an active budget")
}

/// RD-1430-05: a package that finished after the last sample is named against the budget with
/// its traffic, the reading books nothing, and the next sample counts the bytes once.
#[tokio::test]
async fn a_reading_counts_the_traffic_since_the_last_sample_without_booking_it() {
    let directory = tempfile::tempdir().expect("temp");
    let (scheduler, database) = scheduler_over(directory.path()).await;
    let id = file(&scheduler, directory.path()).await;
    sample(&scheduler, &database, id, 300).await;
    capped(&scheduler, &database, 1000).await;
    sample(&scheduler, &database, id, 800).await;
    assert_eq!(read(&scheduler, &database).await.used_bytes, 500);

    // The package finishes between two samples: 300 bytes the cycle has not booked.
    database
        .set_download_progress(id, 1100, None)
        .await
        .expect("progress");
    let reading = read(&scheduler, &database).await;
    assert_eq!(
        reading.used_bytes, 800,
        "booked 500 plus 300 since the sample"
    );
    assert_eq!(reading.left_bytes(), 200);
    assert_eq!(
        used_today(&scheduler).await,
        500,
        "the reading books nothing"
    );

    // The next sample books the 300 once, as it would have without the reading.
    scheduler.supervise_bandwidth().await.expect("supervise");
    assert_eq!(used_today(&scheduler).await, 800);
    assert_eq!(read(&scheduler, &database).await.used_bytes, 800);

    // Past the limit before the cycle noticed: nothing left, not the booked remainder.
    database
        .set_download_progress(id, 1600, None)
        .await
        .expect("progress");
    let reading = read(&scheduler, &database).await;
    assert_eq!(reading.used_bytes, 1300);
    assert_eq!(reading.left_bytes(), 0);
    scheduler.supervise_bandwidth().await.expect("supervise");
    assert_eq!(used_today(&scheduler).await, 1300);
}

/// A profile the cycle has not counted yet reads from the stored odometer, not from zero.
#[tokio::test]
async fn a_profile_not_sampled_yet_reads_from_the_odometer() {
    let directory = tempfile::tempdir().expect("temp");
    let (scheduler, database) = scheduler_over(directory.path()).await;
    let id = file(&scheduler, directory.path()).await;
    sample(&scheduler, &database, id, 5000).await;
    capped(&scheduler, &database, 1000).await;
    database
        .set_download_progress(id, 5400, None)
        .await
        .expect("progress");
    assert_eq!(read(&scheduler, &database).await.used_bytes, 400);
}

/// The queue has committed `bytes` in all, and no cycle has looked yet.
async fn commit(database: &rd_db::Database, id: DownloadId, bytes: u64) {
    database
        .set_download_progress(id, bytes, None)
        .await
        .expect("progress");
}

/// RD-1580-01: on an installation without a sample, a profile is switched on and the traffic
/// runs before its first tick. It is read and booked in full, and the budget is used up.
#[tokio::test]
async fn traffic_between_the_switch_and_the_first_sample_counts() {
    let directory = tempfile::tempdir().expect("temp");
    let (scheduler, database) = scheduler_over(directory.path()).await;
    let id = file(&scheduler, directory.path()).await;
    capped(&scheduler, &database, 1000).await;

    commit(&database, id, 250).await;
    let reading = read(&scheduler, &database).await;
    assert_eq!((reading.used_bytes, reading.left_bytes()), (250, 750));

    sample(&scheduler, &database, id, 1050).await;
    assert_eq!(used_today(&scheduler).await, 1050);
    assert!(scheduler.bandwidth().budget_exceeded().await.is_some());
}

/// Traffic since the last sample belongs to who was in force: nobody before the first profile,
/// the old profile before the second.
#[tokio::test]
async fn a_switch_between_two_samples_charges_each_profile_its_own_traffic() {
    let directory = tempfile::tempdir().expect("temp");
    let (scheduler, database) = scheduler_over(directory.path()).await;
    let id = file(&scheduler, directory.path()).await;
    sample(&scheduler, &database, id, 100).await;

    commit(&database, id, 600).await;
    capped(&scheduler, &database, 1000).await;
    commit(&database, id, 900).await;
    assert_eq!(read(&scheduler, &database).await.used_bytes, 300);

    capped(&scheduler, &database, 2000).await;
    assert_eq!(read(&scheduler, &database).await.used_bytes, 0);
    sample(&scheduler, &database, id, 950).await;
    assert_eq!(used_today(&scheduler).await, 50);
    let mut booked = database
        .bandwidth_budgets()
        .await
        .expect("budgets")
        .values()
        .map(|budget| budget.daily.used_bytes)
        .collect::<Vec<_>>();
    booked.sort_unstable();
    assert_eq!(booked, [50, 300], "the old profile kept its own traffic");
}

/// What was committed between the last sample and a stop is the profile's still.
#[tokio::test]
async fn a_restart_keeps_the_traffic_since_the_last_sample() {
    let directory = tempfile::tempdir().expect("temp");
    let (scheduler, database) = scheduler_over(directory.path()).await;
    let id = file(&scheduler, directory.path()).await;
    capped(&scheduler, &database, 1000).await;
    sample(&scheduler, &database, id, 300).await;
    commit(&database, id, 700).await;
    drop((scheduler, database));

    let (scheduler, _database) = scheduler_over(directory.path()).await;
    scheduler.supervise_bandwidth().await.expect("supervise");
    assert_eq!(used_today(&scheduler).await, 700);
}

/// RD-1620-16: the traffic of a removed download stays counted, and the traffic after the removal
/// counts from its first byte, whether a sample ran in between or not.
#[tokio::test]
async fn removing_a_download_hides_no_later_traffic() {
    let directory = tempfile::tempdir().expect("temp");
    let (scheduler, database) = scheduler_over(directory.path()).await;
    let first = file(&scheduler, directory.path()).await;
    let second = file(&scheduler, directory.path()).await;
    let third = file(&scheduler, directory.path()).await;
    capped(&scheduler, &database, 10_000).await;
    sample(&scheduler, &database, first, 500).await;

    // Between two samples: 100 more for the first, removed, and 200 for the second.
    commit(&database, first, 600).await;
    database.delete_download(first).await.expect("remove");
    sample(&scheduler, &database, second, 200).await;
    assert_eq!(used_today(&scheduler).await, 800);

    // A sample right after the removal, before any new traffic.
    database.delete_download(second).await.expect("remove");
    scheduler.supervise_bandwidth().await.expect("supervise");
    assert_eq!(used_today(&scheduler).await, 800, "a removal is no traffic");
    assert_eq!(read(&scheduler, &database).await.used_bytes, 800);
    sample(&scheduler, &database, third, 50).await;
    assert_eq!(used_today(&scheduler).await, 850);
}

/// A download that starts over fetches its bytes again, and they count again.
#[tokio::test]
async fn a_download_that_starts_over_counts_its_traffic_again() {
    let directory = tempfile::tempdir().expect("temp");
    let (scheduler, database) = scheduler_over(directory.path()).await;
    let id = file(&scheduler, directory.path()).await;
    capped(&scheduler, &database, 10_000).await;
    sample(&scheduler, &database, id, 500).await;

    database.reset_transfer(id).await.expect("start over");
    scheduler.supervise_bandwidth().await.expect("supervise");
    assert_eq!(used_today(&scheduler).await, 500);
    sample(&scheduler, &database, id, 300).await;
    assert_eq!(used_today(&scheduler).await, 800);
}
