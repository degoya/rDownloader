//! What a connection does when the stored host keys cannot be read (RD-1620-18).

use crate::support::Harness;

#[tokio::test(flavor = "multi_thread")]
async fn a_key_nobody_could_look_up_is_not_taken_for_a_first_sighting() {
    let harness = Harness::start().await;
    // With first-use trust on, an unknown key would be accepted.
    harness.allow_first_use_trust().await;
    let id = harness.credential().await;
    let credential = harness
        .database
        .list_remote_credentials()
        .await
        .expect("logins")
        .into_iter()
        .find(|credential| credential.id == id)
        .expect("the fixture login");
    harness.database.close().await.expect("close");

    let failure = harness
        .service
        .test_credential(&credential)
        .await
        .expect("the refusal is an answer, not an error")
        .expect("the connection is refused");
    assert_eq!(
        failure.code.as_deref(),
        Some(rd_sftp::HOST_KEY_LOOKUP_FAILED)
    );
    assert!(failure.category.is_retryable(), "{failure:?}");
}
