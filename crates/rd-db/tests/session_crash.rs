//! The sessions' crash binary (RD-1750-05, recovery matrix): the two transactions that decide who
//! is signed in stop just before they commit.
#![cfg(feature = "failpoints")]

use std::path::Path;

use rd_core::{
    MarkState, SessionId, SessionLimits, SignedDuration, Timestamp, failpoint::FailpointGuard,
};
use rd_db::{Database, NewSession};

const PASSWORD: &str = "admin.password_hash";

async fn open(directory: &Path) -> Database {
    Database::open(directory.join("rdownloader.sqlite3"))
        .await
        .expect("database")
}

async fn signed_in(database: &Database) {
    database
        .open_session(NewSession {
            id: SessionId::new(),
            token_sha256: "old".to_owned(),
            user_agent: None,
            client_ip: None,
            lifetime_hours: 720,
            stays: true,
            signed_in_with: rd_core::SignInMethod::Password,
            password: None,
        })
        .await
        .expect("open")
        .expect("opened");
}

async fn state(database: &Database, digest: &str) -> Option<MarkState> {
    database
        .session_mark(digest, SessionLimits::default())
        .await
        .expect("read")
        .map(|mark| mark.state)
}

#[tokio::test]
async fn a_mark_stopped_before_its_commit_leaves_the_old_one_in_force_and_is_used_again() {
    let directory = tempfile::tempdir().expect("tempdir");
    let data = directory.path();
    {
        let database = open(data).await;
        signed_in(&database).await;
        let pool = sqlx::SqlitePool::connect(&format!(
            "sqlite://{}",
            data.join("rdownloader.sqlite3").display()
        ))
        .await
        .expect("pool");
        sqlx::query("UPDATE sessions SET created_at = ?")
            .bind(Timestamp::now() - SignedDuration::from_hours(25))
            .execute(&pool)
            .await
            .expect("age");
        pool.close().await;
        database
            .issue_session_mark("old".to_owned(), "new".to_owned())
            .await
            .expect("issue");
        let guard = FailpointGuard::once("sessions.before_mark_committed");
        database
            .use_session_mark("new".to_owned())
            .await
            .expect_err("stops at the crash point");
        assert!(guard.fired());
    }
    let database = open(data).await;
    assert_eq!(state(&database, "old").await, Some(MarkState::InForce));
    assert_eq!(state(&database, "new").await, Some(MarkState::Issued));
    assert!(
        database
            .use_session_mark("new".to_owned())
            .await
            .expect("use")
    );
    assert_eq!(state(&database, "new").await, Some(MarkState::InForce));
    assert_eq!(state(&database, "old").await, Some(MarkState::Passing));
}

#[tokio::test]
async fn a_password_change_stopped_before_its_commit_changes_nothing_and_is_done_again() {
    let directory = tempfile::tempdir().expect("tempdir");
    let data = directory.path();
    {
        let database = open(data).await;
        database
            .set_setting(PASSWORD.to_owned(), "before".into())
            .await
            .expect("password");
        signed_in(&database).await;
        let guard = FailpointGuard::once("sessions.before_password_change_committed");
        database
            .change_password(PASSWORD, "after".to_owned())
            .await
            .expect_err("stops at the crash point");
        assert!(guard.fired());
    }
    let database = open(data).await;
    let stored = database.get_setting(PASSWORD).await.expect("read");
    assert_eq!(stored, Some("before".into()));
    assert_eq!(state(&database, "old").await, Some(MarkState::InForce));
    let ended = database
        .change_password(PASSWORD, "after".to_owned())
        .await
        .expect("change");
    assert_eq!(ended, 1);
    let stored = database.get_setting(PASSWORD).await.expect("read");
    assert_eq!(stored, Some("after".into()));
    assert_eq!(state(&database, "old").await, None);
}
