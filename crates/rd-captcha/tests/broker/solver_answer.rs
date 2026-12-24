//! The solver's answer is read with a size limit, and its endpoint is https unless the setting
//! allows plain http (beside `broker.rs`, which is at its length cap).

use super::*;

#[tokio::test]
async fn an_oversized_solver_answer_is_not_read_to_the_end() {
    let fixture = fixture().await;
    // Valid JSON, but far larger than any answer a solver gives.
    let padding = "x".repeat(2 * 1024 * 1024);
    let router = Router::new().route(
        "/getBalance",
        post(async move || format!(r#"{{"errorId":0,"balance":1.0,"padding":"{padding}"}}"#)),
    );
    let server = solver_service(router).await;

    let failure = fixture
        .broker
        .test_solver_with(Some(server.url("")), Some("key".to_owned()), Some(true))
        .await
        .expect_err("answer too large");
    assert_eq!(failure.code.as_deref(), Some("captcha.solver_failed"));
    assert_eq!(failure.category, FailureKind::CaptchaFailed);
}

/// RD-1420-01 (audit L-08): a plain-http endpoint is refused with its code while the setting is
/// off — the service never sees the key — and used once the setting allows it.
#[tokio::test]
async fn a_plain_http_endpoint_is_used_only_when_the_setting_allows_it() {
    let fixture = fixture().await;
    let calls = SolverCalls::default();
    let server = solver_service(balance_service(
        calls.clone(),
        json!({ "errorId": 0, "balance": 2.0 }),
    ))
    .await;
    let reference = fixture.store_key("stored-key").await;
    let settings = json!({
        "solver": "two_captcha_compatible",
        "endpoint": server.url(""),
        "api_key_ref": reference,
    });
    fixture
        .database
        .set_setting(rd_captcha::SETTINGS_KEY.to_owned(), settings.clone())
        .await
        .expect("settings stored");

    let refused = fixture
        .broker
        .test_solver(None, None)
        .await
        .expect_err("plain http refused");
    assert_eq!(refused.code.as_deref(), Some("captcha.endpoint_plain_http"));
    assert_eq!(refused.category, FailureKind::Permanent);
    let typed = fixture
        .broker
        .test_solver_with(Some(server.url("")), Some("typed".to_owned()), Some(false))
        .await
        .expect_err("plain http refused for a typed endpoint too");
    assert_eq!(typed.code.as_deref(), Some("captcha.endpoint_plain_http"));
    let widget = fixture
        .broker
        .solve_within(widget(), AMPLE)
        .await
        .expect_err("no solving over plain http");
    assert_eq!(widget.code.as_deref(), Some("captcha.endpoint_plain_http"));
    assert!(calls.requests().is_empty(), "the key never left");

    fixture.configure(settings).await;
    let balance = fixture
        .broker
        .test_solver(None, None)
        .await
        .expect("allowed");
    assert!((balance - 2.0).abs() < f64::EPSILON);
    assert_eq!(calls.requests().len(), 1);
}

/// A solver whose `getTaskResult` answers from `polls` in turn, status and body, and its calls.
async fn polled_solver(
    fixture: &Fixture,
    polls: Vec<(axum::http::StatusCode, String)>,
) -> (rd_testkit::TestServer, SolverCalls) {
    let calls = SolverCalls::default();
    let polls = Arc::new(Mutex::new(std::collections::VecDeque::from(polls)));
    let router = Router::new()
        .route(
            "/createTask",
            post(
                async |State(calls): State<SolverCalls>, uri: Uri, Json(body): Json<Value>| {
                    calls.record(&uri, &body);
                    Json(json!({ "errorId": 0, "taskId": 4711 }))
                },
            ),
        )
        .route(
            "/getTaskResult",
            post(
                async move |State(calls): State<SolverCalls>, uri: Uri, Json(body): Json<Value>| {
                    calls.record(&uri, &body);
                    polls
                        .lock()
                        .expect("polls")
                        .pop_front()
                        .expect("a poll too many")
                },
            ),
        )
        .with_state(calls.clone());
    let server = solver_service(router).await;
    let reference = fixture.store_key("service-key").await;
    fixture
        .configure(json!({
            "solver": "two_captcha_compatible",
            "endpoint": server.url(""),
            "api_key_ref": reference,
        }))
        .await;
    (server, calls)
}

/// RD-1650-21: the task is paid for with `createTask`, so a poll that fails on the way is asked
/// again and never costs a second task.
#[tokio::test]
async fn two_failed_polls_cost_no_second_task() {
    let fixture = fixture().await;
    let ready = json!({
        "errorId": 0,
        "status": "ready",
        "solution": { "gRecaptchaResponse": "solved-token" },
    });
    let (_server, calls) = polled_solver(
        &fixture,
        vec![
            (axum::http::StatusCode::BAD_GATEWAY, String::new()),
            (axum::http::StatusCode::OK, "<html>busy</html>".to_owned()),
            (axum::http::StatusCode::OK, ready.to_string()),
        ],
    )
    .await;

    let solution = fixture
        .broker
        .solve_within(widget(), AMPLE)
        .await
        .expect("the third poll brings the answer");

    assert_eq!(solution, CaptchaAnswer::Token("solved-token".to_owned()));
    let requests = calls.requests();
    let tasks = requests
        .iter()
        .filter(|(uri, _)| uri.ends_with("/createTask"))
        .count();
    assert_eq!(tasks, 1, "{requests:?}");
    assert_eq!(requests.len(), 4, "{requests:?}");
}

/// A refusal the service states is no passing fault: it ends the wait at once.
#[tokio::test]
async fn a_refused_poll_ends_the_wait() {
    let fixture = fixture().await;
    let (_server, calls) = polled_solver(
        &fixture,
        vec![(axum::http::StatusCode::FORBIDDEN, String::new())],
    )
    .await;
    let failure = fixture
        .broker
        .solve_within(widget(), AMPLE)
        .await
        .expect_err("refused");
    assert_eq!(failure.code.as_deref(), Some("captcha.solver_failed"));
    assert_eq!(calls.requests().len(), 2);
}

/// RD-1650-21: a code about the *site's* key says nothing about the account at the service, so
/// it fails this captcha and no other.
#[tokio::test]
async fn a_site_key_error_is_not_the_accounts() {
    let fixture = fixture().await;
    for code in [
        "ERROR_GOOGLEKEY",
        "ERROR_WRONG_GOOGLEKEY",
        "ERROR_RECAPTCHA_INVALID_SITEKEY",
    ] {
        let refused = json!({ "errorId": 1, "errorCode": code }).to_string();
        let (_server, _calls) =
            polled_solver(&fixture, vec![(axum::http::StatusCode::OK, refused)]).await;
        let failure = fixture
            .broker
            .solve_within(widget(), AMPLE)
            .await
            .expect_err("refused");
        assert_eq!(failure.category, FailureKind::CaptchaFailed, "{code}");
        assert_eq!(
            failure.params.get("reason").map(String::as_str),
            Some(code),
            "{failure:?}"
        );
    }
}
