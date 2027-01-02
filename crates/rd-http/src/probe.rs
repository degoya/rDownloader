#[path = "probe_headers.rs"]
mod headers;

use futures_util::StreamExt;
use reqwest::{Client, StatusCode, header};
use url::Url;

use crate::{
    HttpDownloadError, QueryCredential,
    deadlines::ProbeDeadlines,
    engine::{stalled, status_failure},
    query_credential::{Answer, send},
};

use headers::{header_content_length, header_string, is_weak_etag};
pub(crate) use headers::{
    parse_content_range_end, parse_content_range_start, parse_content_range_total,
};

/// Payload size above which a text-ish content type is still accepted as a file: hoster
/// error pages are small, real payloads are not.
const LARGE_PAYLOAD_BYTES: u64 = 2 * 1024 * 1024;

/// Slack allowed between an announced size and the one the server offers, as a percentage of
/// the announcement. Hosters round what they print ("405.44 MB"), so an exact match cannot be
/// required.
const SIZE_TOLERANCE_PERCENT: u64 = 1;

/// Slack allowed regardless of the announced size. It exists so that no small file can ever
/// trip the rule: below this, the two numbers are treated as agreeing whatever they are.
const SIZE_TOLERANCE_FLOOR_BYTES: u64 = 4096;

/// Whether the length a server offers contradicts the size the hoster announced for the file.
///
/// The rule fires only where both numbers exist and disagree; it never judges a size on its own.
/// That is deliberate: "the response is small" is not evidence -- a legitimately tiny file is
/// tiny, and [`SIZE_TOLERANCE_FLOOR_BYTES`] keeps it out of reach of this rule entirely. What is
/// evidence is a hoster saying 405 MB and then offering 1150 bytes, which is the shape of a
/// refusal served in place of the payload (RD-109-36).
#[must_use]
pub fn contradicts_announced_size(announced: u64, offered: u64) -> bool {
    let tolerance = (announced / 100 * SIZE_TOLERANCE_PERCENT).max(SIZE_TOLERANCE_FLOOR_BYTES);
    announced.abs_diff(offered) > tolerance
}

/// Server metadata used to select safe resume behavior.
#[derive(Clone, Debug)]
pub struct ProbeResult {
    pub final_url: Url,
    pub total_bytes: Option<u64>,
    pub accepts_ranges: bool,
    pub etag: Option<String>,
    pub last_modified: Option<String>,
    pub content_disposition: Option<String>,
    pub content_type: Option<String>,
    /// Whether the account's credential was kept from the request to `final_url`, because an
    /// address on the way, or this one, may not have it (RD-1630-08). Then no request to
    /// `final_url` carries it: another host chose that address. `false` without a credential.
    pub credential_withheld: bool,
}

impl ProbeResult {
    /// Whether the response headers describe file content rather than a hoster page.
    ///
    /// An explicit attachment always
    /// counts, markup never does, and other text-ish types are only rejected while the
    /// payload is small enough to be an error page.
    #[must_use]
    pub fn looks_downloadable(&self) -> bool {
        looks_downloadable(
            self.content_disposition.as_deref(),
            self.content_type.as_deref(),
            self.total_bytes,
        )
    }
}

/// The same judgement on the bare headers of any response.
///
/// Shared with the transfer engine: a hoster that answers a chunk request with a throttle
/// notice sends exactly the response the probe would have rejected, and there must not be a
/// second, differently-minded copy of this rule.
#[must_use]
pub(crate) fn looks_downloadable(
    content_disposition: Option<&str>,
    content_type: Option<&str>,
    total_bytes: Option<u64>,
) -> bool {
    if content_disposition.is_some_and(is_attachment) {
        return true;
    }
    let Some(essence) = content_type.map(mime_essence) else {
        return true;
    };
    if is_markup(&essence) {
        return false;
    }
    if !is_texty(&essence) {
        return true;
    }
    total_bytes.is_some_and(|total| total >= LARGE_PAYLOAD_BYTES)
}

/// Probes with HEAD and falls back to a one-byte range request when metadata is incomplete.
pub async fn probe(client: &Client, url: Url) -> Result<ProbeResult, HttpDownloadError> {
    probe_with_headers(client, url, &[]).await
}

/// Probes while replaying the headers a resolver attached to the transfer (Referer, …).
pub async fn probe_with_headers(
    client: &Client,
    url: Url,
    headers: &[(String, String)],
) -> Result<ProbeResult, HttpDownloadError> {
    Ok(probe_answer(client, url, headers, ProbeDeadlines::PROBE)
        .await?
        .0)
}

/// The same for an account whose provider takes the credential in the address (RD-1630-08):
/// `credential` goes along where the address may carry it, and neither the result nor an error
/// holds any of it.
pub async fn probe_with_credential(
    client: &Client,
    url: Url,
    headers: &[(String, String)],
    credential: Option<&QueryCredential>,
) -> Result<ProbeResult, HttpDownloadError> {
    let Some(credential) = credential else {
        return probe_with_headers(client, url, headers).await;
    };
    match ask(
        client,
        url,
        headers,
        Some(credential),
        ProbeDeadlines::PROBE,
    )
    .await
    {
        Ok((probe, _)) => Ok(credential.clean(probe)),
        Err(error) => Err(credential.scrub(error)),
    }
}

/// The probe, and the fallback GET's response when the server ignored its range: a `200`
/// carries the whole entity, which a caller may read instead of asking again (RD-1490-02). A
/// `HEAD` unanswered past its deadline counts as refused; a `GET` unanswered past its own is a
/// transient failure (RD-1620-13).
pub(crate) async fn probe_answer(
    client: &Client,
    url: Url,
    headers: &[(String, String)],
    deadlines: ProbeDeadlines,
) -> Result<(ProbeResult, Option<reqwest::Response>), HttpDownloadError> {
    ask(client, url, headers, None, deadlines).await
}

async fn ask(
    client: &Client,
    url: Url,
    headers: &[(String, String)],
    credential: Option<&QueryCredential>,
    deadlines: ProbeDeadlines,
) -> Result<(ProbeResult, Option<reqwest::Response>), HttpDownloadError> {
    let head = send(credential, apply_headers(client.head(url.clone()), headers));
    let head = tokio::time::timeout(deadlines.head, head).await;
    // `Response::content_length()` reflects the body size hint, which is always zero for
    // HEAD responses; the advertised entity length lives in the Content-Length header.
    if let Ok(Ok(Answer {
        response,
        url,
        withheld,
        ..
    })) = head
        && response.status().is_success()
        && let Some(total) = header_content_length(response.headers())
    {
        let probe = from_response(&response, url, withheld, Some(total), false);
        if credential.is_none_or(|credential| credential.accepts_head(&probe)) {
            return Ok((probe, None));
        }
    }

    let get = apply_headers(client.get(url), headers).header(header::RANGE, "bytes=0-0");
    let Answer {
        mut response,
        url,
        from_provider,
        withheld,
    } = tokio::time::timeout(deadlines.answer, send(credential, get))
        .await
        .map_err(|_| stalled("the server sent no answer"))??;
    // A provider's refusal under a status of success is no file to plan for (RD-1630-08).
    if let Some(credential) = credential {
        response = credential
            .inspect(response, from_provider, deadlines.answer)
            .await?
            .response;
    }
    if !response.status().is_success() {
        return Err(status_failure(response.status(), response.headers()));
    }
    let ranged = response.status() == StatusCode::PARTIAL_CONTENT;
    let total = if ranged {
        response
            .headers()
            .get(header::CONTENT_RANGE)
            .and_then(|value| value.to_str().ok())
            .and_then(parse_content_range_total)
    } else {
        header_content_length(response.headers())
    };
    let result = from_response(&response, url, withheld, total, ranged);
    Ok((result, (!ranged).then_some(response)))
}

/// Reads the beginning of a response **verbatim**, with its line structure intact.
///
/// [`crate::peek_body_text`] exists to turn a hoster's HTML error page into one readable line, and
/// it strips tags and collapses whitespace to do that. A manifest is the opposite kind of
/// document: every newline is load-bearing and an MPD is nothing but tags. This returns the
/// bytes as they arrived, along with the content type and the URL the response actually came
/// from, which is what relative URIs inside the document have to resolve against.
pub async fn fetch_text_verbatim(
    client: &Client,
    url: Url,
    headers: &[(String, String)],
    limit: usize,
) -> Option<VerbatimBody> {
    let response = apply_headers(client.get(url), headers).send().await.ok()?;
    if !response.status().is_success() {
        return None;
    }
    let final_url = response.url().clone();
    let content_type = response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned);
    let mut collected = Vec::new();
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        collected.extend_from_slice(&chunk.ok()?);
        if collected.len() >= limit {
            collected.truncate(limit);
            break;
        }
    }
    Some(VerbatimBody {
        text: String::from_utf8_lossy(&collected).into_owned(),
        content_type,
        final_url,
    })
}

/// A body read verbatim, with the two headers a document needs to interpret itself.
#[derive(Clone, Debug)]
pub struct VerbatimBody {
    pub text: String,
    pub content_type: Option<String>,
    /// Where the response came from after redirects; relative URIs resolve against this.
    pub final_url: Url,
}

/// Downloads a bounded response body as bytes, following redirects.
///
/// For documents that are fetched to be *parsed* rather than stored — an NZB from an
/// indexer, say. Bytes rather than text because the caller hashes them, and a lossy UTF-8
/// conversion would change the hash.
pub async fn fetch_bytes(
    client: &Client,
    url: Url,
    headers: &[(String, String)],
    limit: usize,
) -> Result<Vec<u8>, anyhow::Error> {
    Ok(fetch_document(client, url, headers, limit).await?.bytes)
}

/// The same fetch, with the response headers the caller needs to interpret the document.
///
/// An indexer says what it just handed out — `Content-Disposition`, and the `X-DNZB-*`
/// headers SABnzbd established — and that is the only place the release name and a refusal
/// dressed up as `200 OK` can be read. Dropping the headers means naming the job after the
/// API endpoint every hit shares.
pub async fn fetch_document(
    client: &Client,
    url: Url,
    headers: &[(String, String)],
    limit: usize,
) -> Result<FetchedDocument, anyhow::Error> {
    let response = apply_headers(client.get(url), headers).send().await?;
    let status = response.status();
    if status.is_redirection()
        && let Some(location) = response
            .headers()
            .get(header::LOCATION)
            .and_then(|value| value.to_str().ok())
    {
        return Err(anyhow::Error::new(UnfollowedRedirect {
            status,
            location: location.to_owned(),
        }));
    }
    if !status.is_success() {
        anyhow::bail!("HTTP {status}");
    }
    let headers = response.headers().clone();
    let mut collected = Vec::new();
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        collected.extend_from_slice(&chunk?);
        if collected.len() > limit {
            anyhow::bail!("response exceeds the {limit} byte limit");
        }
    }
    Ok(FetchedDocument {
        bytes: collected,
        headers,
    })
}

/// A redirect [`fetch_document`] got back instead of following it: one that leaves HTTP, as
/// Prowlarr's `301 Location: magnet:…` for a magnet-only hit (RD-1240-33), or one the client's
/// policy does not follow. Its message is the status, as before; a caller that can use the
/// target finds it with `downcast_ref`.
#[derive(Clone, Debug)]
pub struct UnfollowedRedirect {
    pub status: StatusCode,
    pub location: String,
}

impl std::fmt::Display for UnfollowedRedirect {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "HTTP {}", self.status)
    }
}

impl std::error::Error for UnfollowedRedirect {}

/// A document fetched to be parsed, with the response headers that describe it.
#[derive(Clone, Debug)]
pub struct FetchedDocument {
    pub bytes: Vec<u8>,
    pub headers: header::HeaderMap,
}

impl FetchedDocument {
    /// The header's value as a string, for the callers that read one by name.
    #[must_use]
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).and_then(|value| value.to_str().ok())
    }
}

/// A conditional GET whose `304` is an outcome rather than an error.
///
/// Feeds are polled on a schedule and mostly do not change, so `If-None-Match` /
/// `If-Modified-Since` are what keep an hourly subscription from downloading the same
/// document 24 times a day (RD-080-10).
pub async fn fetch_conditional(
    client: &Client,
    url: Url,
    headers: &[(String, String)],
    limit: usize,
) -> Result<ConditionalBody, anyhow::Error> {
    let response = apply_headers(client.get(url), headers).send().await?;
    let status = response.status();
    let final_url = response.url().clone();
    let etag = header_string(response.headers(), header::ETAG);
    let last_modified = header_string(response.headers(), header::LAST_MODIFIED);
    if status == reqwest::StatusCode::NOT_MODIFIED {
        return Ok(ConditionalBody {
            body: None,
            etag,
            last_modified,
            final_url,
        });
    }
    // A `429` keeps its class and its `Retry-After` (RD-1150-05), which a subscription poll waits
    // out, and a `401` its class, for the search to name the key. The message is `HTTP …` as ever.
    if matches!(status.as_u16(), 401 | 429) {
        return Err(status_failure(status, response.headers()).into());
    }
    if !status.is_success() {
        anyhow::bail!("HTTP {status}");
    }
    let mut collected = Vec::new();
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        collected.extend_from_slice(&chunk?);
        if collected.len() >= limit {
            collected.truncate(limit);
            break;
        }
    }
    Ok(ConditionalBody {
        body: Some(String::from_utf8_lossy(&collected).into_owned()),
        etag,
        last_modified,
        final_url,
    })
}

/// The result of [`fetch_conditional`]; `body` is `None` for a `304`.
#[derive(Clone, Debug)]
pub struct ConditionalBody {
    pub body: Option<String>,
    pub etag: Option<String>,
    pub last_modified: Option<String>,
    pub final_url: Url,
}

/// Collapses an HTML error page into a single line of readable text.
pub(crate) fn strip_markup(text: &str) -> String {
    let mut plain = String::with_capacity(text.len());
    let mut depth = 0_usize;
    for character in text.chars() {
        match character {
            '<' => depth += 1,
            '>' => depth = depth.saturating_sub(1),
            _ if depth == 0 => plain.push(character),
            _ => {}
        }
    }
    plain.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(crate) fn apply_headers(
    mut builder: reqwest::RequestBuilder,
    headers: &[(String, String)],
) -> reqwest::RequestBuilder {
    for (name, value) in headers {
        if let Ok(name) = header::HeaderName::from_bytes(name.as_bytes())
            && let Ok(value) = header::HeaderValue::from_str(value)
        {
            builder = builder.header(name, value);
        }
    }
    builder
}

fn mime_essence(value: &str) -> String {
    value
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase()
}

fn is_attachment(disposition: &str) -> bool {
    disposition.to_ascii_lowercase().contains("attachment")
}

fn is_markup(essence: &str) -> bool {
    matches!(essence, "text/html" | "application/xhtml+xml")
}

fn is_texty(essence: &str) -> bool {
    matches!(
        essence,
        "text/plain"
            | "text/xml"
            | "text/css"
            | "text/javascript"
            | "application/xml"
            | "application/json"
            | "application/javascript"
    )
}

fn from_response(
    response: &reqwest::Response,
    final_url: Url,
    credential_withheld: bool,
    total: Option<u64>,
    ranged: bool,
) -> ProbeResult {
    let headers = response.headers();
    let accepts_ranges = ranged
        || headers
            .get(header::ACCEPT_RANGES)
            .and_then(|value| value.to_str().ok())
            .is_some_and(|value| value.eq_ignore_ascii_case("bytes"));
    ProbeResult {
        final_url,
        total_bytes: total,
        accepts_ranges,
        etag: header_string(headers, header::ETAG).filter(|etag| !is_weak_etag(etag)),
        last_modified: header_string(headers, header::LAST_MODIFIED),
        content_disposition: header_string(headers, header::CONTENT_DISPOSITION),
        content_type: header_string(headers, header::CONTENT_TYPE),
        credential_withheld,
    }
}

#[cfg(test)]
#[path = "probe_tests.rs"]
mod tests;
