//! The one question to the account after a refusal the API did not explain (RD-1730-03): never
//! more than one, and a question that fails leaves the refusal as it was.

use super::*;

const TRAFFIC_LEFT: &str =
    r#"{"response":{"user":{"is_premium":true,"traffic":{"left":2048}}},"status":200}"#;
const NO_TRAFFIC: &str =
    r#"{"response":{"user":{"is_premium":true,"traffic":{"left":0}}},"status":200}"#;
const NOT_PREMIUM: &str =
    r#"{"response":{"user":{"is_premium":false,"traffic":{"left":null}}},"status":200}"#;

/// Resolves against `answers`, which have to be used up, and returns the refusal.
async fn refused(answers: &[&str]) -> (FailureKind, String, Vec<String>) {
    let host = MockHost::with_responses(
        answers
            .iter()
            .map(|answer| login_response(answer))
            .collect(),
        true,
    );
    let resolver = RapidgatorResolver::new(Arc::clone(&host) as Arc<dyn ResolverHost>);
    let failure = resolver
        .resolve(account_request(FILE_URL))
        .await
        .expect_err("refused");
    let code = failure.code.expect("a code");
    (failure.category, code, paths(&host))
}

const fn transient(seconds: u64) -> FailureKind {
    FailureKind::Transient {
        retry_after_seconds: Some(seconds),
    }
}

const ASKED_ONCE: [&str; 4] = ["user/login", "file/info", "file/download", "user/info"];

#[tokio::test]
async fn an_unexplained_refusal_is_explained_by_the_account() {
    for (account, category, code) in [
        (
            NO_TRAFFIC,
            FailureKind::RateLimited {
                retry_after_seconds: Some(7200),
            },
            "rapidgator.limit_reached",
        ),
        (
            NOT_PREMIUM,
            FailureKind::AuthRequired,
            "rapidgator.premium_required",
        ),
        // Nothing to say, or no answer: the refusal stands.
        (TRAFFIC_LEFT, transient(1200), "rapidgator.api_error"),
        (
            r#"{"response":null,"status":200}"#,
            transient(1200),
            "rapidgator.api_error",
        ),
        ("<html>", transient(1200), "rapidgator.api_error"),
        (SESSION_GONE, transient(1200), "rapidgator.api_error"),
    ] {
        let traffic = refusal(423, "Error: Exceeded traffic");
        let (kind, reported, paths) = refused(&[LOGIN_OK, FILE_OK, &traffic, account]).await;
        assert_eq!(kind, category, "{account}");
        assert_eq!(reported, code, "{account}");
        assert_eq!(paths, ASKED_ONCE, "{account}");
    }
}

/// The file was confirmed a moment before, so neither text ends the download.
#[tokio::test]
async fn a_404_on_file_download_is_tried_again_instead_of_offline() {
    for details in ["Error: File not found", "Not found"] {
        let answer = refusal(404, details);
        let (kind, code, paths) = refused(&[LOGIN_OK, FILE_OK, &answer]).await;
        assert_eq!(
            (kind, code.as_str()),
            (transient(1200), "rapidgator.download_link_unconfirmed"),
            "{details}"
        );
        assert_eq!(paths, ASKED_ONCE[..3], "an explained refusal asks nothing");
    }
}

/// The recorded case of RD-1730-01, one request longer: a new session that is refused too.
#[tokio::test]
async fn a_new_session_that_is_refused_too_asks_the_account_once_and_ends_the_attempt() {
    let refused_twice = [LOGIN_OK, SESSION_GONE, LOGIN_OK, SESSION_GONE];
    for (account, category, code) in [
        (
            SESSION_GONE,
            FailureKind::AccountInvalid,
            "rapidgator.session_invalid",
        ),
        (
            NOT_PREMIUM,
            FailureKind::AuthRequired,
            "rapidgator.premium_required",
        ),
    ] {
        let mut answers = refused_twice.to_vec();
        answers.push(account);
        let (kind, reported, paths) = refused(&answers).await;
        assert_eq!((kind, reported.as_str()), (category, code));
        assert_eq!(
            paths,
            [
                "user/login",
                "file/info",
                "user/login",
                "file/info",
                "user/info"
            ]
        );
    }
}
