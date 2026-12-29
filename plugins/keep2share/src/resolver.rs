//! Keep2Share's protocol logic, written once for both builds.
//!
//! Session-based: every invocation sends the login, because a WebAssembly guest is stateless. The
//! host answers it from the account's kept session (`session_token` in the manifest, RD-1730-01)
//! and signs in only when there is none; sending it again in the same invocation says that the
//! hoster refused the session. The account-less path is different again — an
//! image captcha and a server-side countdown, both mediated by the host.

mod free;

use plugin_common::address::Parts;
pub(crate) use plugin_common::failure::coded;
use plugin_common::failure::{SecretSlot, require_secret};
use plugin_common::{
    Account, CheckInput, Failure, FailureKind, HttpRequest, Label, LinkCheck, PluginHost,
    ResolveInput, Resolved,
};
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::{api, messages};

/// The secret every call needs, and the words its absence is refused with.
const ACCOUNT_SECRET: SecretSlot = SecretSlot {
    reference: crate::PASSWORD_REFERENCE,
    missing: messages::PASSWORD_MISSING,
};

/// What an API round trip can fail with: a host-level problem (transport, budget, a rejected
/// captcha hand-off) already in the host's shape, or an error the API itself reported and
/// [`api`] classified. The free flow reinterprets the second kind — a limit becomes an IP block,
/// a captcha demand is not a failure at all — so it must not be flattened before it gets there.
pub(crate) enum CallError {
    Host(Failure),
    Api(api::ApiFailure),
}

impl From<Failure> for CallError {
    fn from(failure: Failure) -> Self {
        Self::Host(failure)
    }
}

impl From<api::ApiFailure> for CallError {
    fn from(failure: api::ApiFailure) -> Self {
        Self::Api(failure)
    }
}

impl From<CallError> for Failure {
    fn from(error: CallError) -> Self {
        match error {
            CallError::Host(failure) => failure,
            CallError::Api(failure) => failure.into(),
        }
    }
}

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

/// What the account is worth, from `accountinfo`.
pub(crate) async fn check_account<H: PluginHost>(
    host: &H,
    account_id: &str,
) -> Result<Account, Failure> {
    require_secret(host, account_id, ACCOUNT_SECRET).await?;
    let info: api::AccountInfoResult =
        signed_in_call(host, "accountinfo", api::accountinfo_body).await?;
    let premium = api::is_premium(info.account_expires.as_ref());
    Ok(Account {
        valid: true,
        premium,
        label: Label::new()
            .premium_until(api::premium_until(premium, info.account_expires.as_ref()).as_deref())
            .into(),
        traffic_used: None,
        traffic_left: api::traffic_left(info.available_traffic.as_ref()),
    })
}

/// Resolves through `geturl` with an account, through the free flow without one.
pub(crate) async fn resolve<H: PluginHost>(
    host: &H,
    request: &ResolveInput,
) -> Result<Resolved, Failure> {
    let parsed =
        Parts::require(&request.url).map_err(|error| Failure::from(api::invalid_url(&error)))?;
    let file_id = api::file_id(&parsed)
        .ok_or_else(|| coded(FailureKind::Unsupported, messages::UNSUPPORTED_LINK))?
        .to_owned();
    let Some(account_id) = request.account_id.as_deref() else {
        return free::resolve(host, &file_id).await;
    };
    require_secret(host, account_id, ACCOUNT_SECRET).await?;
    let result: api::GetUrlResult =
        signed_in_call(host, "geturl", |token| api::geturl_body(&file_id, token)).await?;
    let raw_url = result
        .url
        .ok_or_else(|| coded(FailureKind::Permanent, messages::NO_DOWNLOAD_URL))?;
    let url = api::parse_download_url(&raw_url)?;
    Ok(Resolved {
        url,
        // `/geturl` never returns a filename or size on any path; the caller learns those from a
        // separate `check()` call.
        file_name: None,
        size: None,
        headers: Vec::new(),
        checksum: None,
    })
}

/// Batched availability check.
///
/// `/getfilesinfo` is genuinely unauthenticated — it needs no account — so this
/// needs neither an account nor the secret gate. Every entry starts `Unknown`; a chunk that
/// answers overwrites its own entries, and a chunk whose request fails leaves them `Unknown`
/// rather than letting them read as offline.
pub(crate) async fn check<H: PluginHost>(
    host: &H,
    request: &CheckInput,
) -> Result<Vec<LinkCheck>, Failure> {
    /// At most 100 file ids go in one call; a check loops over the chunks.
    const CHUNK_SIZE: usize = 100;

    let mut results: Vec<LinkCheck> = request
        .urls
        .iter()
        .map(|url| LinkCheck::unknown(url))
        .collect();
    let indexed_ids: Vec<(usize, String)> = request
        .urls
        .iter()
        .enumerate()
        .filter_map(|(index, url)| {
            Parts::of(url)
                .as_ref()
                .and_then(api::file_id)
                .map(|fuid| (index, fuid.to_owned()))
        })
        .collect();

    for chunk in indexed_ids.chunks(CHUNK_SIZE) {
        let ids: Vec<&str> = chunk.iter().map(|(_, fuid)| fuid.as_str()).collect();
        let Ok(body) = api::getfilesinfo_body(&ids) else {
            continue;
        };
        let files = match api_call::<H, api::GetFilesInfoResult>(host, "getfilesinfo", body).await {
            Ok(result) => result.entries(),
            Err(_) => continue,
        };
        for (index, fuid) in chunk {
            results[*index] = check_one(&request.urls[*index], fuid, &files);
        }
    }
    Ok(results)
}

/// One `check()` entry, matched by id or `requested_id`. Only an entry that says so is offline;
/// an id the answer does not mention is unknown (RD-1650-15).
fn check_one(url: &str, fuid: &str, files: &[api::FileEntry]) -> LinkCheck {
    match files.iter().find(|entry| entry.matches_fuid(fuid)) {
        Some(entry) if entry.is_online() => LinkCheck::online(
            url,
            entry.name.clone(),
            entry.size.and_then(|size| u64::try_from(size).ok()),
        ),
        Some(_) => LinkCheck::offline(url),
        None => LinkCheck::unknown(url),
    }
}

/// One call with the account's session: `body` writes the token into it. When the hoster no
/// longer knows the session, it signs in once more and repeats the call.
async fn signed_in_call<H, T, B>(host: &H, path: &str, body: B) -> Result<T, Failure>
where
    H: PluginHost,
    T: DeserializeOwned,
    B: Fn(&str) -> Result<Vec<u8>, api::ApiFailure>,
{
    let token = require_token(host).await?;
    match api_call(host, path, body(&token)?).await {
        Err(failure) if failure.code.as_deref() == Some(messages::SESSION_INVALID.0) => {
            let token = require_token(host).await?;
            api_call(host, path, body(&token)?).await
        }
        other => other,
    }
}

/// `POST /login` — the account's session token, from the host's memory where it holds one.
async fn require_token<H: PluginHost>(host: &H) -> Result<String, Failure> {
    let result: api::LoginResult = api_call(host, "login", api::login_body()?).await?;
    result
        .auth_token
        .ok_or_else(|| coded(FailureKind::Permanent, messages::NO_TOKEN))
}

async fn api_call<H: PluginHost, T: DeserializeOwned>(
    host: &H,
    path: &str,
    body: Vec<u8>,
) -> Result<T, Failure> {
    api_call_raw(host, path, body).await.map_err(Failure::from)
}

/// [`api_call`] without the conversion to the host's failure type. The free flow needs the
/// classified [`api::ApiFailure`] itself.
pub(crate) async fn api_call_raw<H: PluginHost, T: DeserializeOwned>(
    host: &H,
    path: &str,
    body: Vec<u8>,
) -> Result<T, CallError> {
    let response = host
        .http(
            HttpRequest {
                method: "POST".to_owned(),
                url: format!("{}/{path}", api::API_BASE),
                query: Vec::new(),
                headers: Vec::new(),
                body,
            }
            .with_header("Content-Type", api::CONTENT_TYPE_JSON),
        )
        .await?;
    let answer = match serde_json::from_slice::<Value>(&response.body) {
        Ok(answer) if answer.is_object() => answer,
        _ => {
            api::ensure_http_status(
                response.status,
                plugin_common::retry_after(&response.headers),
            )?;
            return Err(api::invalid_response().into());
        }
    };
    if let Some(failure) = api::error_from_probe(&api::ErrorProbe::from_json(&answer)) {
        return Err(failure.into());
    }
    serde_json::from_value(answer).map_err(|_| api::invalid_response().into())
}
