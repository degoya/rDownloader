//! RD-1500-04: a service built as `startup.rs` builds it resolves its SOCKS5 peer proxy through
//! the vault and takes the active bandwidth profile's rates, although its background tasks hold
//! the handle from the start; without a bandwidth service the torrent settings alone decide.

use std::{num::NonZeroU32, path::PathBuf, time::Duration};

use rd_core::ByteCount;

use crate::TorrentService;

/// A directory below the system temp dir, removed again when the test ends.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        let path =
            std::env::temp_dir().join(format!("rd-torrent-builder-{}", rd_core::DownloadId::new()));
        std::fs::create_dir_all(&path).expect("scratch dir");
        Self(path)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

async fn database(scratch: &Scratch) -> (rd_db::Database, crate::SharedTorrentSettings) {
    let database = rd_db::Database::open(scratch.0.join("torrent.sqlite3"))
        .await
        .expect("database");
    let settings = crate::shared_settings(&database).await.expect("settings");
    (database, settings)
}

fn rate(bytes_per_second: u32) -> Option<NonZeroU32> {
    NonZeroU32::new(bytes_per_second)
}

/// Configures a SOCKS5 peer proxy whose password lies in `secrets`.
async fn socks5_proxy(
    database: &rd_db::Database,
    settings: &crate::SharedTorrentSettings,
    secrets: &rd_secrets::SecretStore,
) {
    let reference = secrets
        .put_string("p@ss".to_owned())
        .await
        .expect("vault entry");
    let profile = database
        .create_proxy_profile(rd_db::NewProxyProfile {
            name: "peers".to_owned(),
            kind: rd_core::ProxyKind::Socks5,
            endpoint: "socks5://127.0.0.1:1080".parse().expect("proxy url"),
            username: Some("peer".to_owned()),
            secret_ref: Some(reference),
            resolves_names: false,
        })
        .await
        .expect("proxy profile");
    settings.write().await.torrent_proxy_profile_id = Some(profile.id);
}

/// Puts a session in place that never reaches the network, built from the service's own
/// config, so the watcher's change is applied live rather than by a rebuild.
async fn offline_session(service: &TorrentService, scratch: &Scratch) {
    let session = librqbit::Session::new_with_opts(
        scratch.0.join("downloads"),
        librqbit::SessionOptions {
            dht: None,
            listen: None,
            disable_trackers: true,
            disable_local_service_discovery: true,
            ..Default::default()
        },
    )
    .await
    .expect("session");
    let config = service.session_config().await.expect("session config");
    *service.inner.session.write().await = Some(crate::session::SessionSlot {
        session,
        config,
        generation: 1,
    });
}

async fn session_upload_rate(service: &TorrentService) -> Option<NonZeroU32> {
    service
        .inner
        .session
        .read()
        .await
        .as_ref()
        .and_then(|slot| slot.config.upload_bps)
}

#[tokio::test]
async fn a_socks5_proxy_resolves_through_the_vault_given_to_the_builder() {
    let scratch = Scratch::new();
    let (database, settings) = database(&scratch).await;
    let secrets = rd_secrets::SecretStore::open(scratch.0.join("secrets"))
        .await
        .expect("vault");
    socks5_proxy(&database, &settings, &secrets).await;
    let service = TorrentService::builder(
        database,
        settings,
        scratch.0.clone(),
        scratch.0.join("downloads"),
    )
    .with_secrets(secrets)
    .with_bandwidth(rd_scheduler::BandwidthService::new())
    .start();
    // The background tasks hold the handle by now; the vault went in before them.
    tokio::task::yield_now().await;

    let url = service.proxy_url().await.expect("proxy resolved");
    assert_eq!(url.as_deref(), Some("socks5://peer:p%40ss@127.0.0.1:1080"));
    let config = service.session_config().await.expect("session config");
    assert_eq!(
        config.proxy_url.as_deref(),
        Some("socks5://peer:p%40ss@127.0.0.1:1080")
    );
    service.shutdown();
}

#[tokio::test]
async fn without_a_vault_a_configured_proxy_still_refuses_the_session() {
    let scratch = Scratch::new();
    let (database, settings) = database(&scratch).await;
    let secrets = rd_secrets::SecretStore::open(scratch.0.join("secrets"))
        .await
        .expect("vault");
    socks5_proxy(&database, &settings, &secrets).await;
    let service = TorrentService::start(
        database,
        settings,
        scratch.0.clone(),
        scratch.0.join("downloads"),
    );

    let refused = service.proxy_url().await.expect_err("no direct fallback");
    assert!(
        refused
            .to_string()
            .contains("secret store is not available"),
        "{refused:#}"
    );
    service.shutdown();
}

#[tokio::test]
async fn the_active_profile_s_rate_reaches_the_session_and_the_watcher_follows_it() {
    let scratch = Scratch::new();
    let (database, settings) = database(&scratch).await;
    let bandwidth = rd_scheduler::BandwidthService::new();
    // What the scheduler does when a profile with an upload limit becomes active.
    bandwidth.limits().apply_upload(Some(64 * 1024));
    let service = TorrentService::builder(
        database,
        settings,
        scratch.0.clone(),
        scratch.0.join("downloads"),
    )
    .with_bandwidth(bandwidth.clone())
    .with_bandwidth_interval(Duration::from_millis(20))
    .start();

    let config = service.session_config().await.expect("session config");
    assert_eq!(config.upload_bps, rate(64 * 1024));
    assert_eq!(config.download_bps, None);

    offline_session(&service, &scratch).await;
    assert_eq!(session_upload_rate(&service).await, rate(64 * 1024));
    // The schedule switches to a stricter profile; the watcher brings it to the session.
    bandwidth.limits().apply_upload(Some(16 * 1024));
    let mut applied = None;
    for _ in 0..250 {
        applied = session_upload_rate(&service).await;
        if applied == rate(16 * 1024) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(
        applied,
        rate(16 * 1024),
        "the watcher never applied the profile"
    );
    service.shutdown();
}

#[tokio::test]
async fn without_a_bandwidth_service_the_torrent_settings_alone_decide() {
    let scratch = Scratch::new();
    let (database, settings) = database(&scratch).await;
    {
        let mut settings = settings.write().await;
        settings.torrent_upload_limit_bytes_per_second = ByteCount::new(8 * 1024).ok();
        settings.torrent_download_limit_bytes_per_second = ByteCount::new(32 * 1024).ok();
    }
    let service = TorrentService::start(
        database,
        settings,
        scratch.0.clone(),
        scratch.0.join("downloads"),
    );

    let config = service.session_config().await.expect("session config");
    assert_eq!(config.upload_bps, rate(8 * 1024));
    assert_eq!(config.download_bps, rate(32 * 1024));
    assert_eq!(config.proxy_url, None);
    // Nothing to watch: the watcher ends at once instead of ticking for nothing.
    tokio::time::timeout(
        Duration::from_secs(5),
        crate::session::watch_bandwidth(service.clone(), Duration::from_millis(20)),
    )
    .await
    .expect("the watcher ended at once");
    service.shutdown();
}
