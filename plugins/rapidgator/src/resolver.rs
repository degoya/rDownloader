//! Rapidgator's protocol logic, written once for both builds.
//!
//! Session-based: every invocation sends the login, because a WebAssembly guest is stateless. The
//! host answers it from the account's kept session (`session_token` in the manifest, RD-1730-01)
//! and signs in only when there is none; sending it again in the same invocation says that the
//! hoster refused the session. The account-less path is the website's own countdown-and-captcha
//! flow instead.

mod free;

use plugin_common::address::Parts;
pub(crate) use plugin_common::failure::coded;
use plugin_common::failure::{SecretSlot, require_secret};
use plugin_common::{
    Account, CheckInput, Failure, FailureKind, Header, HttpRequest, Label, LinkCheck, PluginHost,
    ResolveInput, Resolved,
};
use serde::de::DeserializeOwned;

use crate::{api, messages};

/// The secret every call needs, and the words its absence is refused with.
const ACCOUNT_SECRET: SecretSlot = SecretSlot {
    reference: crate::PASSWORD_REFERENCE,
    missing: messages::PASSWORD_MISSING,
};

/// Whether this plugin claims `url`.
#[must_use]
pub(crate) fn matches(url: &str) -> bool {
    Parts::of(url).as_ref().and_then(api::file_id).is_some()
}

/// The hoster domains this plugin serves.
pub(crate) async fn hosters<H: PluginHost>(
    _host: &H,
    _account_id: &str,
) -> Result<Vec<String>, Failure> {
    Ok(plugin_common::own_hosters(api::MATCH_HOSTS))
}

/// What the account is worth: the login answer carries it.
pub(crate) async fn check_account<H: PluginHost>(
    host: &H,
    account_id: &str,
) -> Result<Account, Failure> {
    require_secret(host, account_id, ACCOUNT_SECRET).await?;
    let user = login(host).await?.user;
    let premium = user
        .as_ref()
        .and_then(|user| user.is_premium)
        .unwrap_or(false);
    Ok(Account {
        valid: true,
        premium,
        label: Label::new()
            .premium_until(
                api::premium_until(
                    premium,
                    user.as_ref().and_then(|user| user.premium_end_time),
                )
                .as_deref(),
            )
            .into(),
        traffic_used: None,
        traffic_left: user
            .as_ref()
            .and_then(|user| user.traffic.as_ref())
            .and_then(|traffic| traffic.left)
            .and_then(|value| u64::try_from(value).ok()),
    })
}

/// Resolves through the API with an account, through the website flow without one.
pub(crate) async fn resolve<H: PluginHost>(
    host: &H,
    request: &ResolveInput,
) -> Result<Resolved, Failure> {
    let parsed = Parts::require(&request.url).map_err(|error| invalid_url(&error))?;
    let file_id = api::file_id(&parsed)
        .ok_or_else(|| coded(FailureKind::Unsupported, messages::UNSUPPORTED_LINK))?
        .to_owned();
    let Some(account_id) = request.account_id.as_deref() else {
        return free::resolve(host, &parsed, &file_id).await;
    };
    require_secret(host, account_id, ACCOUNT_SECRET).await?;
    let mut result = resolve_signed_in(host, &file_id).await;
    if result
        .as_ref()
        .is_err_and(|refusal| session_refused(&refusal.failure))
    {
        result = resolve_signed_in(host, &file_id).await;
    }
    match result {
        Ok(resolved) => Ok(resolved),
        Err(refusal) => Err(explained(host, refusal).await),
    }
}

/// Why an attempt failed, and the session to ask the account with where that may say more.
struct Refusal {
    failure: Failure,
    ask_with: Option<String>,
}

impl From<Failure> for Refusal {
    fn from(failure: Failure) -> Self {
        Self {
            failure,
            ask_with: None,
        }
    }
}

/// One attempt with the account's session, for `resolve`, which makes a second one when the
/// hoster refused it.
async fn resolve_signed_in<H: PluginHost>(host: &H, file_id: &str) -> Result<Resolved, Refusal> {
    let token = login(host)
        .await?
        .token
        .ok_or_else(|| coded(FailureKind::Permanent, messages::NO_TOKEN))?;
    let metadata = file_info(host, &token, file_id)
        .await
        .map_err(|failure| Refusal {
            ask_with: session_refused(&failure).then(|| token.clone()),
            failure,
        })?;
    let raw_url = download_url(host, &token, file_id)
        .await
        .map_err(|failure| Refusal {
            ask_with: (session_refused(&failure) || unexplained(&failure)).then(|| token.clone()),
            failure,
        })?;
    let url = api::parse_download_url(&raw_url).map_err(Failure::from)?;
    Ok(Resolved {
        url,
        file_name: metadata.name,
        size: metadata.size.and_then(|size| u64::try_from(size).ok()),
        headers: Vec::new(),
        checksum: None,
    })
}

/// Whether the hoster refused in words that `api/errors.rs` does not know.
fn unexplained(failure: &Failure) -> bool {
    failure.code.as_deref() == Some(messages::API_ERROR)
        && matches!(failure.kind, FailureKind::Transient(_))
}

/// The failure to report: what the account says about the refusal, asked for once with
/// `user/info`, else the refusal itself. Not read from the login answer, which the host may have
/// kept for hours.
async fn explained<H: PluginHost>(host: &H, refusal: Refusal) -> Failure {
    let Some(token) = refusal.ask_with else {
        return refusal.failure;
    };
    let answer = api_call::<H, api::AccountResult>(
        host,
        "user/info",
        vec![Header::new("token", token)],
        api::Call::FileInfo,
    )
    .await;
    answer
        .ok()
        .and_then(|account| account.user)
        .and_then(|user| {
            api::from_account(
                user.is_premium,
                user.traffic.and_then(|traffic| traffic.left),
            )
        })
        .map_or(refusal.failure, Failure::from)
}

/// One link at a time: `file/info` takes no batch, so one link's problem must not invalidate
/// the others. Without an account the public file page answers (RD-1640-02).
pub(crate) async fn check<H: PluginHost>(
    host: &H,
    request: &CheckInput,
) -> Result<Vec<LinkCheck>, Failure> {
    let Some(account_id) = request.account_id.as_deref() else {
        return Ok(free::check(host, &request.urls).await);
    };
    require_secret(host, account_id, ACCOUNT_SECRET).await?;
    let Some(mut token) = login(host).await?.token else {
        return Ok(request
            .urls
            .iter()
            .map(|url| LinkCheck::unknown(url))
            .collect());
    };
    let mut results = Vec::with_capacity(request.urls.len());
    let mut renewed = false;
    for url in &request.urls {
        let mut answer = check_one(host, &token, url).await;
        if !renewed && answer.as_ref().is_err_and(session_refused) {
            renewed = true;
            if let Ok(Some(fresh)) = login(host).await.map(|login| login.token) {
                token = fresh;
                answer = check_one(host, &token, url).await;
            }
        }
        results.push(answer.unwrap_or_else(|_| LinkCheck::unknown(url)));
    }
    Ok(results)
}

/// Whether the hoster no longer knows the session a call was made with.
fn session_refused(failure: &Failure) -> bool {
    failure.code.as_deref() == Some(messages::SESSION_INVALID.0)
}

/// One `check()` entry; the caller turns a failure, no definitive answer, into `Unknown`.
async fn check_one<H: PluginHost>(host: &H, token: &str, url: &str) -> Result<LinkCheck, Failure> {
    let file_id = Parts::of(url)
        .as_ref()
        .and_then(api::file_id)
        .map(str::to_owned);
    let Some(file_id) = file_id else {
        return Ok(LinkCheck::unknown(url));
    };
    Ok(match file_info_status(host, token, &file_id).await? {
        Some(entry) => LinkCheck::online(
            url,
            entry.name,
            entry.size.and_then(|size| u64::try_from(size).ok()),
        ),
        None => LinkCheck::offline(url),
    })
}

/// `GET user/login?login={{username}}&password={{secret:…}}` — the account's session token, from
/// the host's memory where it holds one.
async fn login<H: PluginHost>(host: &H) -> Result<api::LoginResult, Failure> {
    api_call(
        host,
        "user/login",
        vec![
            Header::new("login", "{{username}}"),
            Header::new(
                "password",
                format!("{{{{secret:{}}}}}", crate::PASSWORD_REFERENCE),
            ),
        ],
        api::Call::Login,
    )
    .await
}

/// `token=<t>&file_id=<id>`, the query `file/info` and `file/download` share.
fn file_query(token: &str, file_id: &str) -> Vec<Header> {
    vec![Header::new("token", token), Header::new("file_id", file_id)]
}

/// `GET file/info`. `Ok(Some(_))` is online with metadata, `Ok(None)` a file that is
/// gone, `Err` anything else. Read by its code, which a bare HTTP status and the API's own answer
/// share.
async fn file_info_status<H: PluginHost>(
    host: &H,
    token: &str,
    file_id: &str,
) -> Result<Option<api::FileEntry>, Failure> {
    match file_info(host, token, file_id).await {
        Ok(file) => Ok(Some(file)),
        Err(failure) if failure.code.as_deref() == Some(messages::FILE_OFFLINE.0) => Ok(None),
        Err(failure) => Err(failure),
    }
}

/// `GET file/info` for `resolve`, which cannot hand an offline file back: the refusal travels
/// in the class it was given — an HTTP 404 or 410 final (owner, 2026-10-04), the API's own
/// answer `Offline`.
async fn file_info<H: PluginHost>(
    host: &H,
    token: &str,
    file_id: &str,
) -> Result<api::FileEntry, Failure> {
    api_call::<H, api::FileInfoResult>(
        host,
        "file/info",
        file_query(token, file_id),
        api::Call::FileInfo,
    )
    .await?
    .file
    .ok_or_else(invalid_response)
}

/// `GET file/download` — the raw `download_url` string.
async fn download_url<H: PluginHost>(
    host: &H,
    token: &str,
    file_id: &str,
) -> Result<String, Failure> {
    let result: api::DownloadResult = api_call(
        host,
        "file/download",
        file_query(token, file_id),
        api::Call::Download,
    )
    .await?;
    result
        .download_url
        .ok_or_else(|| coded(FailureKind::Permanent, messages::NO_DOWNLOAD_URL))
}

/// `GET {API_BASE}/{path}?{query}`, decoding the `{"response":..,"status":..,"details":..}`
/// envelope and classifying any error. Falls back to a bare HTTP-status classification when the
/// body is not the expected JSON shape at all. `call` says which request it is,
/// because the same refusal means different things.
async fn api_call<H: PluginHost, T: DeserializeOwned>(
    host: &H,
    path: &str,
    query: Vec<Header>,
    call: api::Call,
) -> Result<T, Failure> {
    let response = host
        .http(HttpRequest {
            method: "GET".to_owned(),
            url: format!("{}/{path}", api::API_BASE),
            query,
            headers: Vec::new(),
            body: Vec::new(),
        })
        .await?;
    let envelope: api::Envelope<T> = match serde_json::from_slice(&response.body) {
        Ok(envelope) => envelope,
        Err(_) => {
            api::ensure_http_status(
                response.status,
                call,
                plugin_common::retry_after(&response.headers),
            )?;
            return Err(invalid_response());
        }
    };
    if let Some(failure) =
        api::error_from_envelope(envelope.status, envelope.details.as_deref(), call)
    {
        return Err(failure.into());
    }
    envelope.response.ok_or_else(invalid_response)
}

fn invalid_response() -> Failure {
    coded(FailureKind::Transient(None), messages::INVALID_RESPONSE)
}

pub(crate) fn invalid_url(error: &plugin_common::address::NotAnAddress) -> Failure {
    plugin_common::failure::invalid_url(messages::INVALID_URL, error).into()
}
