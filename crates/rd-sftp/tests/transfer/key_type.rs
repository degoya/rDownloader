//! What a connection does when a confirmed server has host keys of several types (RD-1630-05).

use rd_core::{Failure, RemoteCredential, SshHostKey};
use russh::keys::{HashAlg, PrivateKey};

use crate::{
    fixture_server::Fixture,
    support::{CLIENT_RSA_KEY, Harness, host_key, parse_host_key},
};

/// The RSA fixture key, here as the server's identity.
fn rsa_host_key() -> PrivateKey {
    parse_host_key(CLIENT_RSA_KEY)
}

fn fingerprint(key: &PrivateKey) -> String {
    key.public_key().fingerprint(HashAlg::Sha256).to_string()
}

async fn server_with(host_keys: Vec<PrivateKey>) -> Harness {
    let kex = russh::Preferred::default().kex;
    Harness::start_with(Fixture::start_with(host_keys, None, kex).await).await
}

/// Confirms `key` for the fixture under the name `algorithm`.
async fn confirm(harness: &Harness, algorithm: &str, key: &PrivateKey) {
    harness
        .database
        .trust_ssh_host_key(SshHostKey {
            host: "127.0.0.1".to_owned(),
            port: harness.fixture.port,
            algorithm: algorithm.to_owned(),
            fingerprint: fingerprint(key),
            first_seen: rd_core::Timestamp::now(),
        })
        .await
        .expect("trust");
}

async fn login(harness: &Harness) -> RemoteCredential {
    let id = harness.credential().await;
    harness
        .database
        .list_remote_credentials()
        .await
        .expect("logins")
        .into_iter()
        .find(|credential| credential.id == id)
        .expect("the fixture login")
}

/// Connects once; `None` when the server was accepted.
async fn connect(harness: &Harness) -> Option<Failure> {
    harness
        .service
        .test_credential(&login(harness).await)
        .await
        .expect("a refusal is an answer, not an error")
}

#[tokio::test(flavor = "multi_thread")]
async fn a_confirmed_server_with_another_key_type_counts_as_changed() {
    for first_use_trust in [false, true] {
        let harness = server_with(vec![rsa_host_key()]).await;
        if first_use_trust {
            harness.allow_first_use_trust().await;
        }
        confirm(&harness, "ssh-ed25519", &host_key()).await;

        let failure = connect(&harness).await.expect("the connection is refused");
        assert_eq!(
            failure.code.as_deref(),
            Some(rd_sftp::HOST_KEY_CHANGED),
            "first-use trust {first_use_trust}: {failure:?}"
        );
        let param = |name: &str| failure.params.get(name).cloned();
        assert_eq!(param("algorithm").as_deref(), Some("ssh-rsa"));
        assert_eq!(param("fingerprint"), Some(fingerprint(&rsa_host_key())));
        assert_eq!(param("stored_fingerprint"), Some(fingerprint(&host_key())));
        let stored = harness.database.list_ssh_host_keys().await.expect("keys");
        assert_eq!(stored.len(), 1, "nothing is confirmed on its own");

        // Confirmed by a person, the second key is one of the server's like the first.
        confirm(&harness, "ssh-rsa", &rsa_host_key()).await;
        assert_eq!(connect(&harness).await.map(|failure| failure.code), None);
    }
}

/// An honest server with several keys: without the confirmed type ahead of the client's own
/// order, it would answer with its Ed25519 key and raise an alarm for nothing.
#[tokio::test(flavor = "multi_thread")]
async fn the_confirmed_key_type_is_negotiated_first() {
    // RSA has one key and three names; a key confirmed over the REST route may carry any.
    for name in ["ssh-rsa", "rsa-sha2-512"] {
        let harness = server_with(vec![host_key(), rsa_host_key()]).await;
        confirm(&harness, name, &rsa_host_key()).await;

        let failure = connect(&harness).await;
        assert!(failure.is_none(), "{name}: {failure:?}");
    }
}

/// Another port is another server: its confirmed key says nothing about this one.
#[tokio::test(flavor = "multi_thread")]
async fn a_key_confirmed_for_another_port_leaves_the_server_unknown() {
    let harness = server_with(vec![rsa_host_key()]).await;
    let mut elsewhere = SshHostKey {
        host: "127.0.0.1".to_owned(),
        port: harness.fixture.port,
        algorithm: "ssh-ed25519".to_owned(),
        fingerprint: fingerprint(&host_key()),
        first_seen: rd_core::Timestamp::now(),
    };
    elsewhere.port ^= 1;
    harness
        .database
        .trust_ssh_host_key(elsewhere)
        .await
        .expect("trust");

    let failure = connect(&harness).await.expect("the connection is refused");
    assert_eq!(failure.code.as_deref(), Some(rd_sftp::HOST_KEY_UNKNOWN));
}
