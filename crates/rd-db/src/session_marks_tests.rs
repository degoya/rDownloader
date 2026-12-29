//! Handing out, using and recognising the marks of a session that stays signed in (RD-1750-05).

use rd_core::{
    MARK_ISSUE_LIMIT, MarkIssue, MarkState, Session, SessionId, SessionLimits, SignedDuration,
    Timestamp,
};

use crate::{Database, NewSession};

const PASSWORD: &str = "admin.password_hash";

async fn database(directory: &tempfile::TempDir) -> Database {
    Database::open(directory.path().join("marks.sqlite"))
        .await
        .expect("database")
}

async fn open(database: &Database, digest: &str, stays: bool) -> Session {
    database
        .open_session(NewSession {
            id: SessionId::new(),
            token_sha256: digest.to_owned(),
            user_agent: None,
            client_ip: None,
            lifetime_hours: 720,
            stays,
            signed_in_with: rd_core::SignInMethod::Password,
            password: None,
        })
        .await
        .expect("open")
        .expect("opened")
}

/// Moves a moment of a table into the past; no command writes one.
async fn age(directory: &tempfile::TempDir, set: &str, hours: i64) {
    let pool = sqlx::SqlitePool::connect(&format!(
        "sqlite://{}",
        directory.path().join("marks.sqlite").display()
    ))
    .await
    .expect("pool");
    sqlx::query(sqlx::AssertSqlSafe(set))
        .bind(Timestamp::now() - SignedDuration::from_hours(hours))
        .execute(&pool)
        .await
        .expect("age");
    pool.close().await;
}

async fn state(database: &Database, digest: &str) -> Option<MarkState> {
    database
        .session_mark(digest, SessionLimits::default())
        .await
        .expect("read")
        .map(|mark| mark.state)
}

async fn issue(database: &Database, current: &str, fresh: &str) -> MarkIssue {
    database
        .issue_session_mark(current.to_owned(), fresh.to_owned())
        .await
        .expect("issue")
}

const RENEWAL_DUE: &str = "UPDATE sessions SET created_at = ?1, renewed_at = NULL";
const ISSUE_OLDER: &str = "UPDATE session_marks SET issued_at = ?1 WHERE spent_at IS NULL";
const SPENT_OLDER: &str = "UPDATE session_marks SET spent_at = ?1 WHERE spent_at IS NOT NULL";

#[tokio::test]
async fn the_old_mark_holds_until_a_new_one_is_used_and_is_then_known_as_replaced() {
    let directory = tempfile::tempdir().expect("tempdir");
    let database = database(&directory).await;
    let session = open(&database, "a", true).await;
    assert_eq!(issue(&database, "a", "early").await, MarkIssue::NotDue);

    age(&directory, RENEWAL_DUE, 25).await;
    assert_eq!(issue(&database, "a", "lost").await, MarkIssue::Issued);
    // The second tab, a moment later.
    assert_eq!(issue(&database, "a", "b").await, MarkIssue::NotDue);
    age(&directory, ISSUE_OLDER, 1).await;
    assert_eq!(issue(&database, "a", "b").await, MarkIssue::Issued);
    assert_eq!(state(&database, "a").await, Some(MarkState::InForce));
    assert_eq!(state(&database, "lost").await, Some(MarkState::Issued));
    assert_eq!(state(&database, "b").await, Some(MarkState::Issued));

    assert!(
        database
            .use_session_mark("b".to_owned())
            .await
            .expect("use")
    );
    assert_eq!(state(&database, "b").await, Some(MarkState::InForce));
    for replaced in ["a", "lost"] {
        assert_eq!(state(&database, replaced).await, Some(MarkState::Passing));
    }
    assert!(
        !database
            .use_session_mark("lost".to_owned())
            .await
            .expect("use"),
        "a replaced mark took over again"
    );
    // The next one is a day away, and a replaced mark never gets one.
    assert_eq!(issue(&database, "b", "c").await, MarkIssue::NotDue);
    age(&directory, RENEWAL_DUE, 25).await;
    assert_eq!(issue(&database, "a", "c").await, MarkIssue::NotDue);

    age(&directory, "UPDATE session_marks SET spent_at = ?1", 0).await;
    age(&directory, SPENT_OLDER, 1).await;
    assert_eq!(state(&database, "a").await, Some(MarkState::Copied));
    let found = database
        .session_mark("b", SessionLimits::default())
        .await
        .expect("read")
        .expect("live");
    assert_eq!(found.session.id, session.id);
}

/// Whoever takes every new mark and throws it away would otherwise never be noticed.
#[tokio::test]
async fn marks_that_are_never_used_end_the_session_after_the_last_allowed_one() {
    let directory = tempfile::tempdir().expect("tempdir");
    let database = database(&directory).await;
    let session = open(&database, "a", true).await;
    age(&directory, RENEWAL_DUE, 25).await;
    for number in 0..MARK_ISSUE_LIMIT {
        assert_eq!(
            issue(&database, "a", &format!("fresh-{number}")).await,
            MarkIssue::Issued
        );
        age(&directory, ISSUE_OLDER, 1).await;
    }
    // The last one still may be used; that is why the next request ends it and not this one.
    assert_eq!(state(&database, "fresh-9").await, Some(MarkState::Issued));
    assert_eq!(
        issue(&database, "a", "one-more").await,
        MarkIssue::Ended(session.id)
    );
    assert_eq!(state(&database, "a").await, None);
    assert_eq!(state(&database, "fresh-9").await, None);
}

#[tokio::test]
async fn only_a_session_that_stays_gets_new_marks_and_outlives_the_limits() {
    let directory = tempfile::tempdir().expect("tempdir");
    let database = database(&directory).await;
    open(&database, "ordinary", false).await;
    let staying = open(&database, "staying", true).await;
    age(&directory, RENEWAL_DUE, 24 * 200).await;
    age(&directory, "UPDATE sessions SET expires_at = ?1", 24 * 170).await;
    age(
        &directory,
        "UPDATE sessions SET last_used_at = ?1",
        24 * 120,
    )
    .await;

    assert_eq!(state(&database, "ordinary").await, None);
    assert_eq!(issue(&database, "ordinary", "x").await, MarkIssue::NotDue);
    let limits = SessionLimits::default();
    let listed = database.list_sessions(limits).await.expect("list");
    assert_eq!(listed.len(), 1);
    assert!(listed[0].stays);
    assert_eq!(listed[0].id, staying.id);
    assert_eq!(
        listed[0].expires_at,
        listed[0].last_used_at + rd_core::STAY_UNUSED
    );
    // The clean-up takes the other one and leaves this one.
    assert_eq!(
        database
            .purge_expired_sessions(limits)
            .await
            .expect("purge"),
        1
    );
    assert_eq!(state(&database, "staying").await, Some(MarkState::InForce));

    let nobody_stays = SessionLimits {
        stay_signed_in: false,
        ..limits
    };
    assert!(
        database
            .list_sessions(nobody_stays)
            .await
            .expect("list")
            .is_empty()
    );
    assert_eq!(database.end_staying_sessions().await.expect("end"), 1);
    assert_eq!(
        state(&database, "staying").await,
        None,
        "the choice coming back revived it"
    );

    age(
        &directory,
        "UPDATE sessions SET stays = 1, last_used_at = ?1",
        24 * 401,
    )
    .await;
    assert_eq!(
        state(&database, "staying").await,
        None,
        "older than any cookie"
    );
}

#[tokio::test]
async fn a_password_change_ends_every_session_and_refuses_one_checked_before_it() {
    let directory = tempfile::tempdir().expect("tempdir");
    let database = database(&directory).await;
    database
        .set_setting(PASSWORD.to_owned(), "old".into())
        .await
        .expect("password");
    open(&database, "a", true).await;
    let ended = database
        .change_password(PASSWORD, "new".to_owned())
        .await
        .expect("change");
    assert_eq!(ended, 1);
    assert_eq!(state(&database, "a").await, None);
    let with = |checked: &str, digest: &str| NewSession {
        id: SessionId::new(),
        token_sha256: digest.to_owned(),
        user_agent: None,
        client_ip: None,
        lifetime_hours: 1,
        stays: true,
        signed_in_with: rd_core::SignInMethod::Password,
        password: Some((PASSWORD, checked.into())),
    };
    assert!(
        database
            .open_session(with("old", "b"))
            .await
            .expect("open")
            .is_none()
    );
    assert!(
        database
            .open_session(with("new", "c"))
            .await
            .expect("open")
            .is_some()
    );
}

/// A clock that stood ahead when the mark was replaced says nothing about who holds it.
#[test]
fn a_replaced_mark_is_let_pass_then_refused_then_taken_for_a_copy() {
    let now = Timestamp::now();
    let ago = |minutes| MarkState::spent(now - SignedDuration::from_mins(minutes), now);
    assert_eq!(ago(4), MarkState::Passing);
    assert_eq!(ago(6), MarkState::Late);
    assert_eq!(ago(59), MarkState::Late);
    assert_eq!(ago(61), MarkState::Copied);
    assert_eq!(ago(-600), MarkState::Late);
    assert!(!MarkState::Late.opens() && !MarkState::Copied.opens());
}
