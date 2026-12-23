//! Premium.to's protocol logic, written once for both builds.
//!
//! Two calls, the account's traffic and its hosters. A link is not asked about at all: the only
//! method that takes one delivers the file, so `resolve` writes its address and the download
//! engine makes the request.

use plugin_common::failure::{SecretSlot, coded, require_account, require_secret};
use plugin_common::http::retry_after;
use plugin_common::{
    Account, CheckInput, Failure, FailureKind, HttpRequest, Label, LinkCheck, PluginHost,
    ResolveInput, Resolved,
};
use serde_json::{Map, Value};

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

/// What the account is worth, from `traffic.php`. The service sells traffic and names no expiry,
/// so an account with traffic left is one that can download.
pub(crate) async fn check_account<H: PluginHost>(
    host: &H,
    account_id: &str,
) -> Result<Account, Failure> {
    let fields = call(host, account_id, "traffic.php").await?;
    let left = api::traffic_left(&fields)?;
    Ok(Account {
        valid: true,
        premium: left > 0,
        label: Label::new().into(),
        traffic_used: None,
        traffic_left: Some(left),
    })
}

/// The address `getfile.php` delivers the link's file at. No request is made: one would start
/// the download and spend the account's traffic. The user ID and the key are not in the address;
/// the manifest's `transfer_auth` has the download engine add them. Name and size are in the
/// headers of the transfer's answer.
pub(crate) async fn resolve<H: PluginHost>(
    host: &H,
    request: &ResolveInput,
) -> Result<Resolved, Failure> {
    let account_id = require_account(request.account_id.as_deref(), messages::ACCOUNT_MISSING)?;
    require_secret(host, account_id, ACCOUNT_SECRET).await?;
    Ok(Resolved::new(api::file_address(&request.url)))
}

/// The hosters the account has enabled, from `hosts.php`.
pub(crate) async fn hosters<H: PluginHost>(
    host: &H,
    account_id: &str,
) -> Result<Vec<String>, Failure> {
    let fields = call(host, account_id, "hosts.php").await?;
    Ok(api::hosters(&fields)?)
}

/// The API has no method that asks about a link without downloading it.
pub(crate) async fn check<H: PluginHost>(
    _host: &H,
    _request: &CheckInput,
) -> Result<Vec<LinkCheck>, Failure> {
    Err(coded(FailureKind::Unsupported, messages::CHECK_UNSUPPORTED))
}

/// One API method with the account's credentials, as the markers the host expands. Neither value
/// enters the plugin.
async fn call<H: PluginHost>(
    host: &H,
    account_id: &str,
    method: &str,
) -> Result<Map<String, Value>, Failure> {
    require_secret(host, account_id, ACCOUNT_SECRET).await?;
    let response = host
        .http(
            HttpRequest::get(format!("{}/{method}", api::API_BASE))
                .with_query("userid", "{{username}}")
                .with_query(
                    "apikey",
                    format!("{{{{secret:{}}}}}", api::API_KEY_REFERENCE),
                ),
        )
        .await?;
    Ok(api::parse_answer(
        response.status,
        retry_after(&response.headers),
        &response.body,
    )?)
}
