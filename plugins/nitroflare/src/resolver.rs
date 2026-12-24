//! Nitroflare's protocol logic, written once for both builds.
//!
//! Two entirely different paths behind one resolver: an account resolves through the documented
//! API, while an account-less link goes through the website's own free flow — start the
//! server-side countdown, solve its captcha, wait, ask for the link. `crate::api` and
//! `crate::page` already held the parts that touch no host; what moves here is everything that
//! talks to one.

mod free;

use std::collections::HashMap;

use plugin_common::address::Parts;
pub(crate) use plugin_common::failure::coded;
use plugin_common::failure::{SecretSlot, require_secret};
use plugin_common::{
    Account, CheckInput, Failure, FailureKind, Header, HttpRequest, HttpResponse, Label, LinkCheck,
    PluginHost, ResolveInput, Resolved,
};
use serde::Deserialize;

use crate::{api, messages};

/// The secret every call needs, and the words its absence is refused with.
const ACCOUNT_SECRET: SecretSlot = SecretSlot {
    reference: crate::PREMIUM_KEY_REFERENCE,
    missing: messages::PREMIUM_KEY_MISSING,
};

/// At most 100 file ids per `getFileInfo` call.
const FILE_INFO_BATCH_SIZE: usize = 100;

/// Whether this plugin claims `url`.
#[must_use]
pub(crate) fn matches(url: &str) -> bool {
    Parts::of(url).as_ref().and_then(api::file_id).is_some()
}

/// The hoster this account can download from.
pub(crate) async fn hosters<H: PluginHost>(
    _host: &H,
    _account_id: &str,
) -> Result<Vec<String>, Failure> {
    Ok(vec![api::MATCH_HOST.to_owned()])
}

/// What the premium key is worth, from `getKeyInfo`.
pub(crate) async fn check_account<H: PluginHost>(
    host: &H,
    account_id: &str,
) -> Result<Account, Failure> {
    require_secret(host, account_id, ACCOUNT_SECRET).await?;
    let response = call(host, "getKeyInfo", authenticated_query()).await?;
    let envelope: api::Envelope<api::KeyInfoResult> = parse_json(&response)?;
    if let Some(failure) = api::error_from_envelope(envelope.code, envelope.message.as_deref()) {
        return Err(failure.into());
    }
    let result = envelope.result.ok_or_else(invalid_response)?;
    let active = result
        .status
        .as_deref()
        .is_some_and(|status| status.eq_ignore_ascii_case("active"));
    let expiry = result.expiry_date.as_ref().and_then(api::expiry_text);
    let premium = active && expiry.is_some();
    Ok(Account {
        valid: true,
        premium,
        label: Label::new()
            .premium_until(expiry.as_deref().filter(|_| premium))
            .into(),
        traffic_used: None,
        traffic_left: result.traffic_left.and_then(api::FlexibleU64::into_u64),
    })
}

/// Resolves through the API with an account, through the website's free flow without one.
pub(crate) async fn resolve<H: PluginHost>(
    host: &H,
    request: &ResolveInput,
) -> Result<Resolved, Failure> {
    let parsed = Parts::require(&request.url).map_err(|error| invalid_url(&error))?;
    let file_id = api::file_id(&parsed)
        .ok_or_else(|| coded(FailureKind::Unsupported, messages::UNSUPPORTED_LINK))?
        .to_owned();
    let Some(account_id) = request.account_id.as_deref() else {
        return free::resolve(host, &file_id).await;
    };
    require_secret(host, account_id, ACCOUNT_SECRET).await?;
    let metadata = file_info_one(host, &file_id).await?;
    let raw_url = download_link(host, &file_id).await?;
    let url = api::parse_download_url(&raw_url)?;
    Ok(Resolved {
        url,
        file_name: metadata.name,
        size: metadata.size.and_then(api::FlexibleU64::into_u64),
        headers: Vec::new(),
        checksum: None,
    })
}

/// Batched availability check; `getFileInfo` needs no credential.
pub(crate) async fn check<H: PluginHost>(
    host: &H,
    request: &CheckInput,
) -> Result<Vec<LinkCheck>, Failure> {
    let coded: Vec<(String, Option<String>)> = request
        .urls
        .iter()
        .map(|url| {
            let id = Parts::of(url)
                .as_ref()
                .and_then(api::file_id)
                .map(str::to_owned);
            (url.clone(), id)
        })
        .collect();
    let mut results = Vec::with_capacity(coded.len());
    for chunk in coded.chunks(FILE_INFO_BATCH_SIZE) {
        let ids: Vec<&str> = chunk.iter().filter_map(|(_, id)| id.as_deref()).collect();
        let batch = if ids.is_empty() {
            Ok(HashMap::new())
        } else {
            file_info_batch(host, &ids).await
        };
        for (url, id) in chunk {
            results.push(check_result(url, id.as_deref(), &batch));
        }
    }
    Ok(results)
}

fn check_result(
    url: &str,
    id: Option<&str>,
    batch: &Result<HashMap<String, api::FileEntry>, Failure>,
) -> LinkCheck {
    let (Some(id), Ok(files)) = (id, batch) else {
        return LinkCheck::unknown(url);
    };
    match files.get(id) {
        Some(entry) if entry.is_online() => LinkCheck::online(
            url,
            entry.name.clone(),
            entry.size.clone().and_then(api::FlexibleU64::into_u64),
        ),
        Some(entry) if entry.is_offline() => LinkCheck::offline(url),
        // Left out, or a status that is neither: nothing was said about the file.
        _ => LinkCheck::unknown(url),
    }
}

/// `GET /getDownloadLink?user=…&premiumKey=…&file=<id>` — authenticated, one file id.
async fn download_link<H: PluginHost>(host: &H, file_id: &str) -> Result<String, Failure> {
    let mut query = authenticated_query();
    query.push(Header::new("file", file_id));
    let response = call(host, "getDownloadLink", query).await?;
    let envelope: api::Envelope<api::DownloadLinkResult> = parse_json(&response)?;
    if let Some(failure) = api::error_from_envelope(envelope.code, envelope.message.as_deref()) {
        return Err(failure.into());
    }
    envelope
        .result
        .ok_or_else(invalid_response)?
        .url
        .ok_or_else(|| coded(FailureKind::Permanent, messages::NO_DOWNLOAD_URL))
}

/// `GET /getFileInfo?files=<id1,id2,…>` — unauthenticated, entries keyed by file id.
async fn file_info_batch<H: PluginHost>(
    host: &H,
    ids: &[&str],
) -> Result<HashMap<String, api::FileEntry>, Failure> {
    let response = call(
        host,
        "getFileInfo",
        vec![Header::new("files", ids.join(","))],
    )
    .await?;
    let envelope: api::Envelope<api::FileInfoResult> = parse_json(&response)?;
    if let Some(failure) = api::error_from_envelope(envelope.code, envelope.message.as_deref()) {
        return Err(failure.into());
    }
    Ok(envelope
        .result
        .map(|result| result.files)
        .unwrap_or_default())
}

/// Availability and metadata for one file: `nitroflare.file_offline` when the hoster says so, and
/// `nitroflare.invalid_response`, which is tried again, when it says nothing about the file.
async fn file_info_one<H: PluginHost>(host: &H, file_id: &str) -> Result<api::FileEntry, Failure> {
    let mut files = file_info_batch(host, &[file_id]).await?;
    let entry = files.remove(file_id).ok_or_else(invalid_response)?;
    if entry.is_offline() {
        return Err(coded(FailureKind::Offline, messages::FILE_OFFLINE));
    }
    if !entry.is_online() {
        return Err(invalid_response());
    }
    Ok(entry)
}

/// `user={{username}}&premiumKey={{secret:…}}`, the query prefix every authenticated endpoint
/// requires. Neither value enters the plugin.
fn authenticated_query() -> Vec<Header> {
    vec![
        Header::new("user", "{{username}}"),
        Header::new(
            "premiumKey",
            format!("{{{{secret:{}}}}}", crate::PREMIUM_KEY_REFERENCE),
        ),
    ]
}

async fn call<H: PluginHost>(
    host: &H,
    path: &str,
    query: Vec<Header>,
) -> Result<HttpResponse, Failure> {
    let request = HttpRequest {
        method: "GET".to_owned(),
        url: format!("{}/{path}", api::API_BASE),
        query,
        headers: Vec::new(),
        body: Vec::new(),
    };
    send(host, request).await
}

/// One request; a status the JSON envelope does not explain is refused in Nitroflare's words.
pub(crate) async fn send<H: PluginHost>(
    host: &H,
    request: HttpRequest,
) -> Result<HttpResponse, Failure> {
    plugin_common::failure::call(host, request, |status, retry_after, _| {
        api::HTTP.ensure_http_status(status, retry_after).err()
    })
    .await
}

fn parse_json<T: for<'de> Deserialize<'de>>(response: &HttpResponse) -> Result<T, Failure> {
    serde_json::from_slice(&response.body).map_err(|_| invalid_response())
}

fn invalid_response() -> Failure {
    coded(FailureKind::Transient(None), messages::INVALID_RESPONSE)
}

pub(crate) fn invalid_url(error: &plugin_common::address::NotAnAddress) -> Failure {
    plugin_common::failure::invalid_url(messages::INVALID_URL, error).into()
}
