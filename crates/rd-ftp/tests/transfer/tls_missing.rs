//! A login that asks for FTPS at a server without TLS (RD-1650-21).

use rd_core::{FailureKind, RemoteAuthMode, RemoteProtocol};
use rd_db::NewRemoteCredential;
use rd_scheduler::{ExternalRunner, RunOutcome};
use tokio_util::sync::CancellationToken;

use crate::fixture_server::RemoteFile;
use crate::harness::{Harness, payload, run_limits};

/// The fixture answers `AUTH TLS` with 502, as a server without TLS does. The file is there, so
/// what is reported has to be the missing encryption, and the login must not be sent.
#[tokio::test]
async fn a_server_without_tls_is_named_as_such() {
    let harness = Harness::start().await;
    harness
        .fixture
        .put("/pub/movie.bin", RemoteFile::new(payload()));
    harness
        .database
        .create_remote_credential(NewRemoteCredential {
            name: "encrypted".to_owned(),
            protocol: RemoteProtocol::Ftps,
            host: "127.0.0.1".to_owned(),
            port: harness.fixture.port,
            username: None,
            auth_mode: RemoteAuthMode::Anonymous,
            passive: true,
            enabled: true,
            secret_ref: None,
            key_ref: None,
            passphrase_ref: None,
        })
        .await
        .expect("credential");
    let file = harness.queue("/pub/movie.bin", "movie.bin").await;

    let outcome = harness
        .runner()
        .run(
            &file,
            &harness.package_of(&file).await,
            CancellationToken::new(),
            run_limits(),
        )
        .await
        .expect("run");

    let RunOutcome::Failed(failure) = outcome else {
        panic!("fetched without encryption: {outcome:?}");
    };
    assert_eq!(failure.code.as_deref(), Some("ftp.tls_required"));
    assert_eq!(failure.category, FailureKind::Permanent);
    let commands = harness.fixture.commands.lock().expect("commands").clone();
    assert!(!commands.contains(&"USER".to_owned()), "{commands:?}");
}
