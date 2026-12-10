//! The single token read agrees with the list it replaces a scan of (RD-1560-26).

use rd_core::{CaptureTokenId, SignedDuration, Timestamp};

use crate::Database;

#[tokio::test]
async fn one_token_is_the_row_the_list_shows_for_the_same_scopes() {
    let directory = tempfile::tempdir().expect("tempdir");
    let database = Database::open(directory.path().join("token-read.sqlite"))
        .await
        .expect("database");
    let api = CaptureTokenId::new();
    let capture = CaptureTokenId::new();
    let revoked = CaptureTokenId::new();
    let expired = CaptureTokenId::new();
    for (id, sha, scope, expires_at) in [
        (api, "aa", rd_core::API_READ_SCOPE, None),
        (capture, "bb", rd_core::CAPTURE_SCOPE, None),
        (revoked, "cc", rd_core::API_READ_SCOPE, None),
        (
            expired,
            "dd",
            rd_core::API_READ_SCOPE,
            Some(Timestamp::now() - SignedDuration::from_mins(1)),
        ),
    ] {
        database
            .create_expiring_capture_token(
                id,
                format!("token {sha}"),
                sha.repeat(32),
                vec![scope.to_owned()],
                expires_at,
            )
            .await
            .expect("token");
    }
    database
        .revoke_capture_token(revoked)
        .await
        .expect("revoke");

    let scopes = [rd_core::API_READ_SCOPE];
    let listed = database.list_capture_tokens(&scopes).await.expect("list");
    for id in [api, capture, revoked, expired, CaptureTokenId::new()] {
        let one = database.capture_token(id, &scopes).await.expect("read");
        let in_list = listed.iter().find(|token| token.id == id);
        assert_eq!(
            one.as_ref()
                .map(|token| (token.id, token.label.clone(), token.scopes.clone())),
            in_list.map(|token| (token.id, token.label.clone(), token.scopes.clone())),
            "{id}"
        );
    }
    assert!(
        database
            .capture_token(api, &scopes)
            .await
            .expect("read")
            .is_some_and(|token| token.label == "token aa")
    );
}
