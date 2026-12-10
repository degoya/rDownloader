//! The single session read agrees with the list it replaces a scan of (RD-1560-26).

use rd_core::{SessionId, SessionLimits};

use crate::Database;

#[tokio::test]
async fn one_session_is_the_row_the_list_shows_under_the_same_limits() {
    let directory = tempfile::tempdir().expect("tempdir");
    let database = Database::open(directory.path().join("session-read.sqlite"))
        .await
        .expect("database");
    let live = SessionId::new();
    let revoked = SessionId::new();
    let expired = SessionId::new();
    // A lifetime of zero hours ends the row at the instant it was written.
    for (id, sha, lifetime_hours) in [(live, "aa", 24), (revoked, "bb", 24), (expired, "cc", 0)] {
        database
            .create_session(id, sha.repeat(32), None, None, lifetime_hours)
            .await
            .expect("session");
    }
    assert!(database.revoke_session(revoked).await.expect("revoke"));

    let limits = SessionLimits::default();
    let listed = database.list_sessions(limits).await.expect("list");
    for id in [live, revoked, expired, SessionId::new()] {
        let one = database.session_by_id(id, limits).await.expect("read");
        let in_list = listed.iter().find(|session| session.id == id);
        assert_eq!(
            one.as_ref().map(|session| (session.id, session.expires_at)),
            in_list.map(|session| (session.id, session.expires_at)),
            "{id}"
        );
    }
    assert!(
        database
            .session_by_id(live, limits)
            .await
            .expect("read")
            .is_some()
    );
}
