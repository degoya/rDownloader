//! premium.to's protocol logic, written once for both builds.
//!
//! premium.to's API takes the credentials on every call as `userid` and `apikey` query
//! parameters (`{{username}}` and `{{secret:premiumto_api_key}}` markers here; the host expands
//! them). The download endpoint is no exception — and unlike the other multihoster APIs it does
//! not generate a separate direct link. `resolve()` therefore returns the download endpoint
//! with the hoster URL as its `link` parameter, and the transfer engine appends the credential
//! per request through the provider row's query transfer authentication.
//!
//! What `resolve()` can check before the queue starts is the account's hosters catalogue and
//! its remaining traffic, both cheap JSON calls with no download traffic spent. Whether a file
//! exists, its name and its size are only known to `getfile.php`; the transfer engine reads
//! those from the response it fetches.

use plugin_common::failure::{SecretSlot, coded, require_secret};
use plugin_common::{
    Account, CheckInput, Failure, FailureKind, Header, HttpRequest, HttpResponse, Label, LinkCheck,
    PluginHost, ResolveInput, Resolved,
};

use crate::{api, messages};

/// The secret every call needs, and the words its absence is refused with.
const ACCOUNT_SECRET: SecretSlot = SecretSlot {
    reference: api::API_KEY_REFERENCE,
    missing: messages::API_KEY_MISSING,
};

/// Whether this plugin claims `url`. A multihoster claims by account catalogue rather than by
/// host, so anything fetchable over http(s) is a candidate.
#[must_use]
pub(crate) fn matches(url: &str) -> bool {
    plugin_common::address::Parts::http(url)
        .is_some_and(|url| api::matches(&url.scheme.to_ascii_lowercase()))
}

/// What the account is worth, from `traffic.php`. A successful answer is premium traffic:
/// premium.to has no free API tier, and the remaining traffic is `traffic + specialtraffic`.
pub(crate) async fn check_account<H: PluginHost>(
    host: &H,
    account_id: &str,
) -> Result<Account, Failure> {
    require_secret(host, account_id, ACCOUNT_SECRET).await?;
    let traffic_left = fetch_traffic(host).await?;
    Ok(Account {
        valid: true,
        premium: true,
        label: Label::new().into(),
        traffic_used: None,
        traffic_left: Some(traffic_left),
    })
}

/// Hands the transfer engine premium.to's download endpoint for `request.url`, after checking
/// that the account serves the link's hoster and still has traffic.
///
/// The returned address carries only `link`; the engine adds `userid` and `apikey` to each
/// request for `api.premium.to` and to no other host.
pub(crate) async fn resolve<H: PluginHost>(
    host: &H,
    request: &ResolveInput,
) -> Result<Resolved, Failure> {
    let account_id = request
        .account_id
        .as_deref()
        .filter(|id| !id.is_empty())
        .ok_or_else(|| coded(FailureKind::AuthRequired, messages::ACCOUNT_MISSING))?;
    require_secret(host, account_id, ACCOUNT_SECRET).await?;
    let link_host = api::link_host(&request.url)
        .ok_or_else(|| coded(FailureKind::Permanent, messages::INVALID_LINK))?;
    let catalogue = fetch_hosters(host).await?;
    if !api::covers(&catalogue, &link_host) {
        return Err(coded(FailureKind::Unsupported, messages::HOST_UNSUPPORTED));
    }
    if fetch_traffic(host).await? == 0 {
        return Err(coded(
            FailureKind::RateLimited(Some(messages::TRAFFIC_EXHAUSTED_WAIT_SECONDS)),
            messages::TRAFFIC_EXHAUSTED,
        ));
    }
    Ok(Resolved {
        url: api::getfile_url(&request.url),
        // Only `getfile.php` knows these; the transfer engine reads them from its response.
        file_name: None,
        size: None,
        headers: Vec::new(),
        checksum: None,
    })
}

/// The hosters this account has enabled, from `hosts.php`.
pub(crate) async fn hosters<H: PluginHost>(
    host: &H,
    account_id: &str,
) -> Result<Vec<String>, Failure> {
    require_secret(host, account_id, ACCOUNT_SECRET).await?;
    fetch_hosters(host).await
}

/// Answers the LinkGrabber's check from the account's hosters catalogue, without fetching any
/// file. premium.to's API has no link-status endpoint that does not involve `getfile.php`, and
/// that endpoint streams the file or spends a connection.
///
/// - **A link on a served hoster is `Unknown`**: premium.to serves the hoster, but whether the
///   file is there is what the download learns.
/// - **A batch with no served link fails `Unsupported`** (`premiumto.host_unsupported`), as on
///   the other multihosters: a link status has no word for "not this provider".
/// - **A catalogue that cannot be fetched leaves every link `Unknown`**; a check has nothing to
///   wait for, and a wait reported here would hold links whose download is fine.
pub(crate) async fn check<H: PluginHost>(
    host: &H,
    request: &CheckInput,
) -> Result<Vec<LinkCheck>, Failure> {
    let catalogue = match request.account_id.as_deref() {
        Some(account_id)
            if !account_id.is_empty()
                && host
                    .secret_available(account_id, api::API_KEY_REFERENCE)
                    .await =>
        {
            fetch_hosters(host).await.ok()
        }
        _ => None,
    };
    if let Some(catalogue) = &catalogue
        && !request.urls.is_empty()
        && !request
            .urls
            .iter()
            .any(|url| api::link_host(url).is_some_and(|host| api::covers(catalogue, &host)))
    {
        return Err(coded(FailureKind::Unsupported, messages::HOST_UNSUPPORTED));
    }
    Ok(request
        .urls
        .iter()
        .map(|url| LinkCheck::unknown(url))
        .collect())
}

/// Remaining traffic in bytes, from `traffic.php`; `traffic + specialtraffic`.
async fn fetch_traffic<H: PluginHost>(host: &H) -> Result<u64, Failure> {
    let envelope = api_call(host, "traffic.php").await?;
    envelope.traffic_left().ok_or_else(invalid_response)
}

/// Normalized hoster domains enabled for the account, from `hosts.php`.
async fn fetch_hosters<H: PluginHost>(host: &H) -> Result<Vec<String>, Failure> {
    let envelope = api_call(host, "hosts.php").await?;
    if envelope.hosts.is_none() {
        return Err(invalid_response());
    }
    Ok(api::hosters_from(envelope))
}

/// `userid`/`apikey` as the query markers the host expands. Neither value enters the plugin.
fn credential_query() -> Vec<Header> {
    vec![
        Header::new("userid", "{{username}}"),
        Header::new(
            "apikey",
            format!("{{{{secret:{}}}}}", api::API_KEY_REFERENCE),
        ),
    ]
}

/// `GET {API_BASE}/{path}?{credential_query}`, decoding the JSON envelope and classifying any
/// error. Falls back to a bare HTTP-status classification when the body is not JSON at all.
async fn api_call<H: PluginHost>(host: &H, path: &str) -> Result<api::Envelope, Failure> {
    let response = get(host, path).await?;
    let envelope: api::Envelope = match serde_json::from_slice(&response.body) {
        Ok(envelope) => envelope,
        Err(_) => {
            api::ensure_http_status(
                response.status,
                plugin_common::retry_after(&response.headers),
            )?;
            return Err(invalid_response());
        }
    };
    match envelope.code {
        Some(200) => Ok(envelope),
        Some(code) => Err(api::classify(code, envelope.message.as_deref(), false).into()),
        None => {
            api::ensure_http_status(
                response.status,
                plugin_common::retry_after(&response.headers),
            )?;
            Err(invalid_response())
        }
    }
}

async fn get<H: PluginHost>(host: &H, path: &str) -> Result<HttpResponse, Failure> {
    host.http(HttpRequest {
        method: "GET".to_owned(),
        url: format!("{}/{path}", api::API_BASE),
        query: credential_query(),
        headers: Vec::new(),
        body: Vec::new(),
    })
    .await
}

fn invalid_response() -> Failure {
    coded(FailureKind::Transient(None), messages::INVALID_RESPONSE)
}
