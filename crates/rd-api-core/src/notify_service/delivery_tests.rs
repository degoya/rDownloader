//! A delivery goes out once (RD-1620-16): its target stays claimed until the outcome is recorded,
//! and a sweep decides by what is due once it holds the claim.

use std::{
    collections::HashSet,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use rd_notify::{DeliveryState, NotificationEvent, NotificationTarget, Severity, TargetKind};
use tokio::sync::Mutex;

use super::{Inner, NotificationService};

pub(super) struct Fixture {
    pub(super) service: NotificationService,
    pub(super) database: rd_db::Database,
    target: NotificationTarget,
    rule: rd_notify::NotificationRule,
    received: Arc<AtomicUsize>,
    _server: rd_testkit::TestServer,
    _directory: tempfile::TempDir,
}

/// The hub without its loops, so a sweep runs only when a test asks for it, and one webhook
/// target that counts what it receives.
pub(super) async fn fixture() -> Fixture {
    let directory = tempfile::tempdir().expect("tempdir");
    let database = rd_testkit::temp_database(directory.path()).await;
    let secrets = rd_secrets::SecretStore::open(directory.path().join("secrets"))
        .await
        .expect("secrets");
    let scheduler = rd_scheduler::SchedulerHandle::start(
        database.clone(),
        rd_scheduler::SchedulerConfig::for_directory(directory.path().join("downloads")),
        secrets.clone(),
        None,
        Vec::new(),
    )
    .await
    .expect("scheduler");
    let received = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&received);
    let server = rd_testkit::serve(axum::Router::new().fallback(move || {
        let counter = Arc::clone(&counter);
        async move {
            counter.fetch_add(1, Ordering::SeqCst);
        }
    }))
    .await;
    let target = database
        .upsert_notification_target(
            None,
            rd_db::NewNotificationTarget {
                name: "Webhook".to_owned(),
                kind: TargetKind::Webhook,
                enabled: true,
                endpoint: server.url("/hook"),
                config: serde_json::json!({}),
                secret_ref: None,
                clear_secret: false,
            },
        )
        .await
        .expect("target");
    let rule = database
        .upsert_notification_rule(
            None,
            rd_db::NewNotificationRule {
                name: "Everything".to_owned(),
                enabled: true,
                target_id: target.id,
                events: vec![NotificationEvent::PackageCompleted],
                category_id: None,
                min_severity: Severity::Info,
                title_template: None,
                body_template: None,
            },
        )
        .await
        .expect("rule");
    let service = NotificationService {
        inner: Arc::new(Inner {
            database: database.clone(),
            secrets,
            power: rd_power::PowerService::default(),
            bandwidth: scheduler.bandwidth(),
            plugins: rd_plugin_host::PluginInstaller::new(
                directory.path().join("plugins"),
                rd_plugin_host::PluginVerifier::new(true),
            ),
            plugin_host: scheduler.plugin_host(),
            notifiers: tokio::sync::OnceCell::new(),
            in_flight: Mutex::new(HashSet::new()),
            bursts: Mutex::new(rd_notify::Coalescer::default()),
            shutdown: tokio_util::sync::CancellationToken::new(),
        }),
    };
    Fixture {
        service,
        database,
        target,
        rule,
        received,
        _server: server,
        _directory: directory,
    }
}

impl Fixture {
    async fn queue(&self, key: &str) {
        assert!(
            self.database
                .queue_notification_delivery(rd_db::NewDelivery {
                    rule_id: self.rule.id,
                    target_id: self.target.id,
                    idempotency_key: key.to_owned(),
                    event: NotificationEvent::PackageCompleted,
                    title: format!("Package {key}"),
                    body: "done".to_owned(),
                    package_path: None,
                    subject: rd_notify::Subject::default(),
                })
                .await
                .expect("queue")
        );
    }

    async fn due(&self) -> Vec<rd_notify::Delivery> {
        self.database
            .due_notification_deliveries(rd_core::Timestamp::now())
            .await
            .expect("due")
    }

    /// Waits until no attempt holds the target.
    async fn target_free(&self) {
        tokio::time::timeout(Duration::from_secs(30), async {
            while self
                .service
                .inner
                .in_flight
                .lock()
                .await
                .contains(&self.target.id)
            {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("the attempt ends");
    }
}

#[tokio::test]
async fn a_target_is_free_only_once_every_delivery_of_its_attempt_is_recorded() {
    let fixture = fixture().await;
    for index in 0..40 {
        fixture.queue(&format!("event-{index}")).await;
    }
    let batch = fixture.due().await;
    assert_eq!(batch.len(), 40);
    fixture
        .service
        .inner
        .in_flight
        .lock()
        .await
        .insert(fixture.target.id);
    let attempt = tokio::spawn({
        let service = fixture.service.clone();
        let target = fixture.target.clone();
        async move { service.attempt(batch, target).await }
    });

    fixture.target_free().await;

    assert_eq!(
        fixture.due().await.len(),
        0,
        "a sweep would send these a second time"
    );
    attempt.await.expect("attempt");
    assert_eq!(fixture.received.load(Ordering::SeqCst), 1, "one summary");
}

/// The sweep reads what is due, then finds the target held by an attempt that is just ending.
#[tokio::test]
async fn a_delivery_recorded_before_the_claim_is_not_sent_again() {
    let fixture = fixture().await;
    fixture.queue("first").await;
    let held = fixture.service.inner.in_flight.lock().await;
    let sweep = tokio::spawn({
        let service = fixture.service.clone();
        async move { service.sweep().await }
    });
    // Long enough for the sweep to have read and to wait for the claim. Were it shorter, the
    // sweep would find nothing due and the test would pass without having looked.
    tokio::time::sleep(Duration::from_millis(500)).await;
    let delivery = fixture.due().await.remove(0);
    fixture
        .database
        .record_notification_attempt(delivery.id, DeliveryState::Delivered, 1, None, None, None)
        .await
        .expect("record");
    drop(held);
    sweep.await.expect("sweep").expect("swept");
    fixture.target_free().await;
    assert_eq!(fixture.received.load(Ordering::SeqCst), 0);

    // The target is free for what comes due next.
    fixture.queue("second").await;
    fixture.service.sweep().await.expect("swept");
    fixture.target_free().await;
    assert_eq!(fixture.received.load(Ordering::SeqCst), 1);
    assert_eq!(fixture.due().await.len(), 0);
}
