//! RD-1500-01: requested UPnP forwarding on a machine with and without a CA store.

use std::{path::PathBuf, sync::atomic::Ordering};

use super::{UPNP_SKIPPED_NO_CA_STORE, forwarding, skipped};
use crate::TorrentService;

/// What `rd_http::platform_trust_problem` says on a container without `ca-certificates`.
const PROBLEM: &str = "No CA certificates were loaded from the system";

fn no_ca_store() -> Option<&'static str> {
    Some(PROBLEM)
}

fn working_store() -> Option<&'static str> {
    None
}

/// A directory below the system temp dir, removed again when the test ends.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        let path =
            std::env::temp_dir().join(format!("rd-torrent-upnp-{}", rd_core::DownloadId::new()));
        std::fs::create_dir_all(&path).expect("scratch dir");
        Self(path)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A service with UPnP switched on whose trust store answers as `probe` says.
async fn service(scratch: &Scratch, probe: super::TrustProbe) -> TorrentService {
    let database = rd_db::Database::open(scratch.0.join("torrent.sqlite3"))
        .await
        .expect("database");
    let settings = crate::shared_settings(&database).await.expect("settings");
    settings.write().await.torrent_upnp_enabled = true;
    TorrentService::builder(
        database,
        settings,
        scratch.0.clone(),
        scratch.0.join("downloads"),
    )
    .with_trust_probe(probe)
    .start()
}

/// Puts a session in place that never reaches the network, so the port test does not build
/// one that asks a real router.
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
    *service.inner.session.write().await = Some(crate::session::SessionSlot {
        session,
        config: crate::session::SessionConfig::default(),
        generation: 1,
    });
}

#[test]
fn only_a_request_on_a_machine_without_a_store_is_skipped() {
    assert_eq!(skipped(false, no_ca_store), None);
    assert_eq!(skipped(false, working_store), None);
    assert_eq!(skipped(true, working_store), None);
    let skip = skipped(true, no_ca_store).expect("skipped");
    assert_eq!(skip.code, UPNP_SKIPPED_NO_CA_STORE);
    assert_eq!(skip.code, "torrent.upnp_no_ca_store");
    assert_eq!(skip.detail, PROBLEM);
}

#[tokio::test]
async fn without_a_store_the_session_does_not_ask_the_router_and_says_so_once() {
    let scratch = Scratch::new();
    let service = service(&scratch, no_ca_store).await;
    assert!(!service.inner.upnp_skip_logged.load(Ordering::SeqCst));
    assert!(!forwarding(&service.inner, true));
    assert!(service.inner.upnp_skip_logged.load(Ordering::SeqCst));
    // A rebuild asks again and gets the same answer, without a second warning.
    assert!(!forwarding(&service.inner, true));
    service.shutdown();
}

#[tokio::test]
async fn with_a_store_upnp_is_requested_as_configured() {
    let scratch = Scratch::new();
    let service = service(&scratch, working_store).await;
    assert!(forwarding(&service.inner, true));
    assert!(!forwarding(&service.inner, false));
    assert!(!service.inner.upnp_skip_logged.load(Ordering::SeqCst));
    service.shutdown();
}

#[tokio::test]
async fn the_port_test_names_the_skipped_forwarding_and_why() {
    let scratch = Scratch::new();
    let service = service(&scratch, no_ca_store).await;
    offline_session(&service, &scratch).await;
    let report = service.port_test().await;
    service.shutdown();
    assert!(report.upnp_enabled);
    let skip = report.upnp_skipped.expect("UPnP skipped");
    assert_eq!(skip.code, UPNP_SKIPPED_NO_CA_STORE);
    assert_eq!(skip.detail, PROBLEM);
    let body = serde_json::to_value(&skip).expect("json");
    assert_eq!(body["code"], "torrent.upnp_no_ca_store");
}

#[tokio::test]
async fn with_a_store_the_port_test_leaves_the_field_empty() {
    let scratch = Scratch::new();
    let service = service(&scratch, working_store).await;
    offline_session(&service, &scratch).await;
    let report = service.port_test().await;
    service.shutdown();
    assert!(report.upnp_enabled);
    assert_eq!(report.upnp_skipped, None);
}

/// Marks the child process of [`a_machine_without_ca_certificates_skips_upnp_without_a_panic`].
const CHILD: &str = "RD_TORRENT_EMPTY_STORE_CHILD";

/// A real service with UPnP switched on and the real trust probe, on an empty store.
///
/// The session itself does not start there: librqbit 9.1.0 builds its own tracker client with
/// `reqwest::Client::builder().build()` before the listener's UPnP task is spawned
/// (`librqbit/src/session.rs:713`), and that build fails without a platform store. It fails
/// with an error the port test reports, not a panic; once librqbit takes a client or builds it
/// without the store, this test says so and the start can be asserted instead.
#[tokio::test]
#[ignore = "run in a child process with an empty certificate store"]
async fn child_without_ca_certificates() {
    // Only as the parent's child: a run of every ignored test has a store.
    if std::env::var_os(CHILD).is_none() {
        return;
    }
    assert!(
        rd_http::platform_trust_problem().is_some(),
        "the environment must reproduce the empty store"
    );
    let scratch = Scratch::new();
    let database = rd_db::Database::open(scratch.0.join("torrent.sqlite3"))
        .await
        .expect("database");
    let settings = crate::shared_settings(&database).await.expect("settings");
    settings.write().await.torrent_upnp_enabled = true;
    let service = TorrentService::start(
        database,
        settings,
        scratch.0.clone(),
        scratch.0.join("downloads"),
    );
    let report = service.port_test().await;
    service.shutdown();
    assert!(service.inner.upnp_skip_logged.load(Ordering::SeqCst));
    let skip = report.upnp_skipped.expect("UPnP skipped");
    assert_eq!(skip.code, UPNP_SKIPPED_NO_CA_STORE);
    let error = report.error.expect("librqbit's own client needs the store");
    assert!(error.contains("HTTP(S) client"), "{error}");
}

#[cfg(target_os = "linux")]
#[test]
fn a_machine_without_ca_certificates_skips_upnp_without_a_panic() {
    let scratch = Scratch::new();
    let file = scratch.0.join("empty.pem");
    std::fs::write(&file, b"").expect("empty bundle");
    let certificates = scratch.0.join("certs");
    std::fs::create_dir(&certificates).expect("empty folder");
    let output = std::process::Command::new(std::env::current_exe().expect("test binary"))
        .args([
            "upnp::tests::child_without_ca_certificates",
            "--exact",
            "--ignored",
        ])
        .env(CHILD, "1")
        .env("SSL_CERT_FILE", &file)
        .env("SSL_CERT_DIR", &certificates)
        .output()
        .expect("run the child");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success() && stdout.contains("1 passed"),
        "{stdout}\n{stderr}"
    );
    assert!(!stderr.contains("panicked"), "{stderr}");
}
