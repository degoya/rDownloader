//! Client for solver services speaking the 2captcha `createTask`/`getTaskResult` JSON API
//! (2captcha, CapMonster, CapSolver, …).

use std::time::Duration;

use base64::{Engine, engine::general_purpose::STANDARD};
use rd_core::{Failure, FailureKind};
use rd_plugin_api::{
    CaptchaAnswer, CaptchaChallenge, ClickPoint, CutcaptchaChallenge, ImageChallenge,
    WidgetChallenge,
};
use serde_json::{Value, json};

/// Largest answer read from a solver service. A task result is a token or a few coordinates;
/// anything near this size is not an answer, and reading it whole would only cost memory.
const MAX_RESPONSE_BYTES: usize = 1024 * 1024;

/// How a solver service is polled. The service runs with the default; a test against a local
/// solver that answers at once passes shorter waits (RD-1120-08), which change nothing else.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SolverTiming {
    /// Grace period before the first poll, so the obvious "not ready yet" round trip is skipped.
    pub first_poll_delay: Duration,
    /// Delay between result polls; services need several seconds for a widget captcha.
    pub poll_interval: Duration,
    /// How long to keep polling one task before giving up.
    pub max_poll: Duration,
}

impl Default for SolverTiming {
    fn default() -> Self {
        Self {
            first_poll_delay: Duration::from_secs(8),
            poll_interval: Duration::from_secs(5),
            max_poll: Duration::from_secs(150),
        }
    }
}

/// Submits a challenge and polls until the service returns an answer in the challenge's
/// shape: a token, or a point for a click-point captcha.
pub(crate) async fn solve(
    http: &reqwest::Client,
    endpoint: &str,
    api_key: &str,
    challenge: &CaptchaChallenge,
    timing: SolverTiming,
) -> Result<CaptchaAnswer, Failure> {
    let task = task_for(challenge);
    let created = post(
        http,
        endpoint,
        "createTask",
        &json!({ "clientKey": api_key, "task": task }),
    )
    .await?;
    check_error(&created)?;
    let task_id = created
        .get("taskId")
        .and_then(|value| {
            value
                .as_i64()
                .map(|id| id.to_string())
                .or_else(|| value.as_str().map(str::to_owned))
        })
        .ok_or_else(|| solver_failure("solver did not return a task id"))?;

    tokio::time::sleep(timing.first_poll_delay).await;
    let deadline = tokio::time::Instant::now() + timing.max_poll;
    loop {
        let polled = post(
            http,
            endpoint,
            "getTaskResult",
            &json!({ "clientKey": api_key, "taskId": task_id }),
        )
        .await;
        let missed = match polled {
            Ok(result) => {
                check_error(&result)?;
                if result.get("status").and_then(Value::as_str) == Some("ready") {
                    return answer_from(&result, challenge.answers_with_point()).ok_or_else(|| {
                        solver_failure("solver returned a solution of the wrong shape")
                    });
                }
                None
            }
            // The task is paid for: a poll lost on the way is asked again within the same time
            // rather than given up for a second task (RD-1650-21).
            Err(PostError {
                failure,
                passing: true,
            }) => {
                tracing::debug!(%failure, "a poll of the captcha solver failed and is repeated");
                Some(failure)
            }
            Err(error) => return Err(error.failure),
        };
        if tokio::time::Instant::now() >= deadline {
            if let Some(failure) = missed {
                return Err(failure);
            }
            return Err(Failure::coded(
                FailureKind::CaptchaFailed,
                "captcha.solver_timeout",
                "The captcha solver did not answer in time",
            ));
        }
        tokio::time::sleep(timing.poll_interval).await;
    }
}

/// Asks the service what the key is worth, which is the cheapest way to prove that endpoint
/// and key work together before a download depends on them.
pub(crate) async fn balance(
    http: &reqwest::Client,
    endpoint: &str,
    api_key: &str,
) -> Result<f64, Failure> {
    let response = post(
        http,
        endpoint,
        "getBalance",
        &json!({ "clientKey": api_key }),
    )
    .await?;
    check_error(&response)?;
    response
        .get("balance")
        .and_then(Value::as_f64)
        .ok_or_else(|| solver_failure("solver did not report a balance"))
}

fn task_for(challenge: &CaptchaChallenge) -> Value {
    fn widget(kind: &str, value: &WidgetChallenge) -> Value {
        json!({
            "type": kind,
            "websiteURL": value.page_url,
            "websiteKey": value.site_key,
            "isInvisible": value.invisible,
        })
    }
    match challenge {
        CaptchaChallenge::RecaptchaV2(value) => widget("RecaptchaV2TaskProxyless", value),
        CaptchaChallenge::HCaptcha(value) => widget("HCaptchaTaskProxyless", value),
        CaptchaChallenge::Turnstile(value) => widget("TurnstileTaskProxyless", value),
        CaptchaChallenge::Image(ImageChallenge { data, .. }) => json!({
            "type": "ImageToTextTask",
            "body": STANDARD.encode(data),
        }),
        // The prompt is the instruction the worker needs ("click the odd one out"); without it
        // a coordinate task has no question.
        CaptchaChallenge::ClickPoint(ImageChallenge { data, prompt, .. }) => json!({
            "type": "CoordinatesTask",
            "body": STANDARD.encode(data),
            "comment": prompt.as_deref().unwrap_or_default(),
        }),
        CaptchaChallenge::Cutcaptcha(CutcaptchaChallenge {
            site_key,
            misery_key,
            page_url,
        }) => json!({
            "type": "CutCaptchaTaskProxyless",
            "miseryKey": misery_key,
            "apiKey": site_key,
            "websiteURL": page_url,
        }),
    }
}

/// Reads the answer in the shape the challenge has, or `None` when the service answered
/// with something else — an empty token, or a token where a point was asked for.
fn answer_from(result: &Value, point: bool) -> Option<CaptchaAnswer> {
    if point {
        return point_from(result).map(CaptchaAnswer::Point);
    }
    token_from(result).map(CaptchaAnswer::Token)
}

/// Services disagree on the solution field: reCAPTCHA and hCaptcha answer with
/// `gRecaptchaResponse`, Turnstile and CutCaptcha with `token`, image tasks with `text`.
fn token_from(result: &Value) -> Option<String> {
    let solution = result.get("solution")?;
    ["gRecaptchaResponse", "token", "text"]
        .into_iter()
        .find_map(|field| solution.get(field).and_then(Value::as_str))
        .filter(|token| !token.is_empty())
        .map(str::to_owned)
}

/// A coordinate task answers with a list of points; a click-point captcha wants exactly one,
/// and the first is it. Services write the numbers as numbers or as strings.
fn point_from(result: &Value) -> Option<ClickPoint> {
    let first = result.get("solution")?.get("coordinates")?.get(0)?;
    let axis = |name: &str| {
        let value = first.get(name)?;
        value
            .as_u64()
            .or_else(|| value.as_f64().map(|float| float.max(0.0) as u64))
            .or_else(|| {
                value
                    .as_str()?
                    .trim()
                    .parse::<f64>()
                    .ok()
                    .map(|float| float.max(0.0) as u64)
            })
            .and_then(|whole| u32::try_from(whole).ok())
    };
    Some(ClickPoint {
        x: axis("x")?,
        y: axis("y")?,
    })
}

fn check_error(response: &Value) -> Result<(), Failure> {
    let failed = response
        .get("errorId")
        .and_then(Value::as_i64)
        .is_some_and(|id| id != 0);
    if !failed {
        return Ok(());
    }
    let code = response
        .get("errorCode")
        .and_then(Value::as_str)
        .unwrap_or("unknown");
    // A rejected or exhausted key is a configuration problem the user must fix, not
    // something to retry on every link of the queue. The key of the *site* is neither: its
    // codes say that this one captcha cannot be solved (RD-1650-21).
    let site_key = ["SITEKEY", "SITE_KEY", "GOOGLEKEY"]
        .iter()
        .any(|name| code.contains(name));
    let category = if (code.contains("KEY") && !site_key) || code.contains("BALANCE") {
        FailureKind::Permanent
    } else {
        FailureKind::CaptchaFailed
    };
    Err(Failure::coded(
        category,
        "captcha.solver_failed",
        format!("Captcha solver rejected the request: {code}"),
    )
    .with_param("reason", code))
}

/// A request the service did not answer with JSON.
struct PostError {
    failure: Failure,
    /// Nothing the service said about the request: the connection, a gateway or a rate limit,
    /// which the next request may not meet.
    passing: bool,
}

impl PostError {
    fn passing(reason: &str) -> Self {
        Self {
            failure: solver_failure(reason),
            passing: true,
        }
    }
}

impl From<PostError> for Failure {
    fn from(error: PostError) -> Self {
        error.failure
    }
}

async fn post(
    http: &reqwest::Client,
    endpoint: &str,
    path: &str,
    body: &Value,
) -> Result<Value, PostError> {
    let url = format!("{}/{path}", endpoint.trim_end_matches('/'));
    let response = http
        .post(url)
        .json(body)
        .send()
        .await
        // The URL carries the solver API key in neither path nor query, but the error's
        // Display appends the full URL; strip it anyway to keep the habit.
        .map_err(|error| PostError::passing(&rd_core::error_with_causes(&error.without_url())))?;
    let status = response.status();
    if !status.is_success() {
        return Err(PostError {
            failure: solver_failure(&format!("HTTP {status}")),
            passing: status.is_server_error()
                || status == reqwest::StatusCode::TOO_MANY_REQUESTS
                || status == reqwest::StatusCode::REQUEST_TIMEOUT,
        });
    }
    let body = read_bounded(response, MAX_RESPONSE_BYTES).await?;
    serde_json::from_slice(&body).map_err(|error| PostError::passing(&error.to_string()))
}

/// The response body, collected chunk by chunk and abandoned once it passes `max_bytes`: the
/// declared length is checked first, but a chunked answer declares none.
async fn read_bounded(
    mut response: reqwest::Response,
    max_bytes: usize,
) -> Result<Vec<u8>, PostError> {
    let too_large = || PostError {
        failure: solver_failure("response too large"),
        passing: false,
    };
    if response
        .content_length()
        .is_some_and(|length| length > max_bytes as u64)
    {
        return Err(too_large());
    }
    let mut body = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|error| PostError::passing(&rd_core::error_with_causes(&error.without_url())))?
    {
        body.extend_from_slice(&chunk);
        if body.len() > max_bytes {
            return Err(too_large());
        }
    }
    Ok(body)
}

fn solver_failure(reason: &str) -> Failure {
    Failure::coded(
        FailureKind::CaptchaFailed,
        "captcha.solver_failed",
        format!("Captcha solver request failed: {reason}"),
    )
    .with_param("reason", reason.to_owned())
}

#[cfg(test)]
mod tests {
    use rd_plugin_api::{
        CaptchaAnswer, CaptchaChallenge, ClickPoint, CutcaptchaChallenge, ImageChallenge,
        WidgetChallenge,
    };
    use serde_json::json;

    use super::{answer_from, check_error, task_for, token_from};

    /// RD-110-15: the two new kinds map to the tasks the 2captcha API names for them, and a
    /// CutCaptcha task carries both keys the service insists on.
    #[test]
    fn click_point_and_cutcaptcha_challenges_map_to_their_task_types() {
        let clicked = CaptchaChallenge::ClickPoint(ImageChallenge {
            mime: "image/png".to_owned(),
            data: b"BM".to_vec(),
            prompt: Some("Click the circle".to_owned()),
        });
        let task = task_for(&clicked);
        assert_eq!(task["type"], "CoordinatesTask");
        assert_eq!(task["body"], "Qk0=");
        assert_eq!(task["comment"], "Click the circle");

        let cut = CaptchaChallenge::Cutcaptcha(CutcaptchaChallenge {
            site_key: "SAs61IAI".to_owned(),
            misery_key: "a1488b66da00bf332a1488993a5443c79047e752".to_owned(),
            page_url: "https://container.example/Container/ABC.html".to_owned(),
        });
        let task = task_for(&cut);
        assert_eq!(task["type"], "CutCaptchaTaskProxyless");
        assert_eq!(task["apiKey"], "SAs61IAI");
        assert_eq!(
            task["miseryKey"],
            "a1488b66da00bf332a1488993a5443c79047e752"
        );
        assert_eq!(
            task["websiteURL"],
            "https://container.example/Container/ABC.html"
        );
    }

    /// The answer is read in the challenge's shape: a point for a coordinate task, whether the
    /// service wrote the numbers as numbers or strings, and never a token in its place.
    #[test]
    fn a_coordinate_answer_is_a_point_and_a_token_is_not() {
        let numbers =
            json!({ "status": "ready", "solution": { "coordinates": [{ "x": 179, "y": 154 }] } });
        assert_eq!(
            answer_from(&numbers, true),
            Some(CaptchaAnswer::Point(ClickPoint { x: 179, y: 154 }))
        );
        let strings = json!({ "status": "ready", "solution": { "coordinates": [{ "x": "12", "y": "7.4" }] } });
        assert_eq!(
            answer_from(&strings, true),
            Some(CaptchaAnswer::Point(ClickPoint { x: 12, y: 7 }))
        );
        let token = json!({ "status": "ready", "solution": { "token": "abc" } });
        assert_eq!(
            answer_from(&token, true),
            None,
            "a token cannot answer a click"
        );
        assert_eq!(
            answer_from(&token, false),
            Some(CaptchaAnswer::Token("abc".to_owned()))
        );
        assert_eq!(
            answer_from(&numbers, false),
            None,
            "a point cannot answer text"
        );
    }

    #[test]
    fn widget_and_image_challenges_map_to_their_task_types() {
        let widget = CaptchaChallenge::RecaptchaV2(WidgetChallenge {
            site_key: "6Lc-key".to_owned(),
            page_url: "https://rapidgator.net/download/captcha".to_owned(),
            invisible: false,
        });
        let task = task_for(&widget);
        assert_eq!(task["type"], "RecaptchaV2TaskProxyless");
        assert_eq!(task["websiteKey"], "6Lc-key");
        assert_eq!(task["isInvisible"], false);

        let image = CaptchaChallenge::Image(ImageChallenge {
            mime: "image/png".to_owned(),
            data: b"BM".to_vec(),
            prompt: None,
        });
        let task = task_for(&image);
        assert_eq!(task["type"], "ImageToTextTask");
        assert_eq!(task["body"], "Qk0=");
    }

    #[test]
    fn every_services_solution_field_is_understood() {
        for field in ["gRecaptchaResponse", "token", "text"] {
            let result = json!({ "status": "ready", "solution": { field: "answer" } });
            assert_eq!(token_from(&result).as_deref(), Some("answer"), "{field}");
        }
        assert_eq!(token_from(&json!({ "status": "processing" })), None);
        let empty = json!({ "solution": { "text": "" } });
        assert_eq!(token_from(&empty), None, "an empty token is no solution");
    }

    /// A bad or empty key must not be retried for every link in the queue.
    #[test]
    fn key_and_balance_errors_are_permanent_but_others_are_retryable() {
        let key = check_error(&json!({ "errorId": 1, "errorCode": "ERROR_KEY_DOES_NOT_EXIST" }))
            .expect_err("error");
        assert_eq!(key.category, rd_core::FailureKind::Permanent);

        let balance = check_error(&json!({ "errorId": 1, "errorCode": "ERROR_ZERO_BALANCE" }))
            .expect_err("error");
        assert_eq!(balance.category, rd_core::FailureKind::Permanent);

        let busy = check_error(&json!({ "errorId": 1, "errorCode": "ERROR_NO_SLOT_AVAILABLE" }))
            .expect_err("error");
        assert_eq!(busy.category, rd_core::FailureKind::CaptchaFailed);

        assert!(check_error(&json!({ "errorId": 0, "taskId": 7 })).is_ok());
    }
}
