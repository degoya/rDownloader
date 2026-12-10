//! KatFile's protocol logic, written once for both builds.
//!
//! Every function here takes the host as a parameter rather than reaching for one, so the same
//! code runs against the native `ResolverHost` and against the WIT imports. The two adapters
//! that supply it — `native.rs` and `guest.rs` — hold nothing but type conversions.
//!
//! KatFile runs the same XFileSharing engine as `plugins/ddownload`, with three additions of
//! its own: every link is rewritten to the current main domain before it is browsed,
//! both fetched pages are checked for a premium-only marker and a pre-download wait, and the
//! `download2` form is checked for a captcha before it is posted — this plugin cannot solve one
//! there, so it says so instead of submitting a form the server will reject.
//!
//! Premium status is decided by comparing the account's expiry against the host's clock, and
//! only where that expiry exists. Both builds used to guess at it differently — the native one
//! with `Utc::now()`, the guest by asserting `premium: true` — because the guest had no clock
//! at all; `host.now-unix-seconds` removed the reason for the guess. The cookie-only branch has
//! no expiry to compare at any clock, so it reports `premium: false` and says in its label that
//! the subscription was not read (RD-109-38).

pub(crate) mod api;
mod free;

#[cfg(test)]
mod direct_link_tests;

use plugin_common::address::Parts;
use plugin_common::{
    Account, CheckInput, Failure, FailureKind, HttpRequest, HttpResponse, Label, LabelPart,
    LinkCheck, PluginHost, ResolveInput, Resolved, file_name_from_disposition,
};
use xfs_common::site::{premium_until, second_path_segment};

use self::api::{
    MATCH_HOSTS, SITE, api_request, coded, ensure_http_status, file_code, invalid_url, is_html,
    range_probe,
};
use crate::{messages, page};

/// Whether this plugin claims `url`.
#[must_use]
pub(crate) fn matches(url: &str) -> bool {
    xfs_common::site::matches(url, MATCH_HOSTS)
}

/// Hoster domains this account can download from. A single hoster serves its own, so neither
/// the host nor the account changes the answer — the arguments are here because a multihoster's
/// catalogue does depend on both.
pub(crate) async fn hosters<H: PluginHost>(
    _host: &H,
    _account_id: &str,
) -> Result<Vec<String>, Failure> {
    Ok(plugin_common::own_hosters(crate::HOSTERS))
}

/// What the account is worth, through the API key when there is one and through the cookie
/// session otherwise.
pub(crate) async fn check_account<H: PluginHost>(
    host: &H,
    account_id: &str,
) -> Result<Account, Failure> {
    if !host
        .secret_available(account_id, api::API_KEY_REFERENCE)
        .await
    {
        // No API key: the session is the account, so it is verified rather than assumed.
        let scope = format!("https://{}/", api::PRIMARY_DOMAIN);
        let cookies = host.cookies(account_id, &scope).await;
        if cookies.is_empty() {
            return Err(coded(
                FailureKind::AuthRequired,
                messages::COOKIE_SESSION_REQUIRED,
            ));
        }
        let response = host.http(HttpRequest::get(scope)).await?;
        ensure_http_status(&response)?;
        // A 200 says the site answered, not that it knows the session: an expired cookie jar
        // is served the guest homepage with exactly that status, and until RD-120-13 this
        // branch asked for nothing more. Only the site's own sign-out link is a session, and
        // only the site's own guest markup disproves one — a page carrying neither is
        // unrecognized, not a broken account.
        //
        // Still the homepage, deliberately (RD-120-46). DDownload moved to its account page
        // because that page's behaviour is measured there; for KatFile no page has been
        // measured at all, signed in or not, so `/?op=my_account` would trade one unmeasured
        // page for another. And here nothing but the session proves the account, so a page
        // that settles nothing is neither a pass nor a verdict: it is reported as unconfirmed,
        // retryable, and traced in the log so the next one can be measured.
        let body = response.text();
        match page::classify_session(&body) {
            page::SessionState::Active => {}
            page::SessionState::Expired(diagnosis) => {
                return Err(Failure::coded(
                    FailureKind::AccountInvalid,
                    messages::COOKIE_SESSION_INVALID,
                    messages::cookie_session_invalid(&diagnosis),
                )
                .with_param("diagnosis", diagnosis));
            }
            page::SessionState::Unconfirmed(diagnosis) => {
                trace_unconfirmed(host, &body);
                return Err(Failure::coded(
                    FailureKind::Transient(None),
                    messages::COOKIE_SESSION_UNCONFIRMED,
                    messages::cookie_session_unconfirmed(&diagnosis),
                )
                .with_param("diagnosis", diagnosis));
            }
        }
        return Ok(Account {
            valid: true,
            // The verified session proves the cookies, and nothing here proves the
            // subscription: `premium_expire` lives behind `api/account/info`, which knows only
            // API keys, and this is the branch that has none. This answered `true` regardless
            // until RD-109-38, so a free account was reported as "Premium active" exactly like
            // a paid one.
            premium: false,
            label: Label::new()
                .cookies(cookies.len())
                .session_active()
                .premium_unchecked()
                .into(),
            traffic_left: None,
        });
    }
    let info = SITE
        .account_info(host, api_request("account/info", &[]))
        .await?;
    let premium = premium_until(host.now_unix_seconds().await, &info.premium_expire);
    // The key proves the account; the download runs on the cookie session, and until RD-120-13
    // nothing here looked at that session at all — it counted the jar and reported the count.
    let label = match verify_download_session(host, account_id).await? {
        DownloadSession::Absent => crate::account::account_label(&info.email, 0, false),
        DownloadSession::Confirmed(cookies) => {
            crate::account::account_label(&info.email, cookies, true)
        }
        DownloadSession::Unconfirmed(cookies) => {
            crate::account::account_label(&info.email, cookies, false).part(LabelPart::coded(
                messages::SESSION_UNCONFIRMED.0,
                messages::SESSION_UNCONFIRMED.1,
            ))
        }
    };
    Ok(Account {
        valid: true,
        premium,
        label: label.into(),
        traffic_left: xfs_common::api::traffic_left_bytes(info.traffic_left),
    })
}

/// What the probe learned about the cookie session a download runs on.
enum DownloadSession {
    /// No cookies: nothing to ask the site about.
    Absent,
    /// The site showed the sign-out link to this many cookies.
    Confirmed(usize),
    /// The site answered with a page that settles nothing.
    Unconfirmed(usize),
}

/// Verifies the cookie session a download will run on.
///
/// The request the `api_key` branch of [`check_account`] used to leave out. The key answers for
/// the *account* and says nothing whatever about the browser session the premium flow needs, so
/// the check counted the cookies instead and reported the count as though it were a verdict
/// (RD-120-13). Here the account is proven and only the session can be gone, so the refusal
/// says that rather than condemning the account.
///
/// A page that settles nothing is no refusal either (RD-120-46, after DDownload's RD-120-44):
/// the key has proven the account, and not knowing about the session is no reason to fail a
/// check it passed. The label says the session is unconfirmed, and the page is traced in the
/// log. It asks the homepage, as the cookie-only branch does and for the reason given there.
///
/// Zero cookies is deliberately not a refusal: link checks run on the key alone, so an account
/// held for them is legitimate, and the label states the absence in words.
async fn verify_download_session<H: PluginHost>(
    host: &H,
    account_id: &str,
) -> Result<DownloadSession, Failure> {
    let scope = format!("https://{}/", api::PRIMARY_DOMAIN);
    let cookies = host.cookies(account_id, &scope).await;
    if cookies.is_empty() {
        return Ok(DownloadSession::Absent);
    }
    let response = host.http(HttpRequest::get(scope)).await?;
    ensure_http_status(&response)?;
    let body = response.text();
    match page::classify_session(&body) {
        page::SessionState::Active => Ok(DownloadSession::Confirmed(cookies.len())),
        page::SessionState::Expired(diagnosis) => Err(Failure::coded(
            FailureKind::AuthRequired,
            messages::DOWNLOAD_SESSION_EXPIRED,
            messages::download_session_expired(&diagnosis),
        )
        .with_param("diagnosis", diagnosis)),
        page::SessionState::Unconfirmed(_) => {
            trace_unconfirmed(host, &body);
            Ok(DownloadSession::Unconfirmed(cookies.len()))
        }
    }
}

/// The one log line a session page nobody recognizes leaves: title, length and markers, never
/// the body (RD-120-46).
fn trace_unconfirmed<H: PluginHost>(host: &H, body: &str) {
    host.log(
        "warn",
        &xfs_common::session_trace::unconfirmed_page_line(SITE.provider, "the homepage", body),
    );
}

/// Turns a link into a download: the free flow without an account, otherwise the API's direct
/// link when it answers and the cookie-backed premium flow when it does not.
pub(crate) async fn resolve<H: PluginHost>(
    host: &H,
    request: &ResolveInput,
) -> Result<Resolved, Failure> {
    let parsed = Parts::http(&request.url)
        .ok_or_else(|| coded(FailureKind::Permanent, messages::INVALID_LINK))?;
    let code = file_code(&parsed)
        .ok_or_else(|| coded(FailureKind::Unsupported, messages::UNSUPPORTED_LINK))?
        .to_owned();
    let Some(account_id) = request.account_id.as_deref() else {
        return free::resolve(host, request, &parsed, &code).await;
    };
    let has_api_key = host
        .secret_available(account_id, api::API_KEY_REFERENCE)
        .await;
    if has_api_key && let Some(resolved) = SITE.direct_link(host, &code).await {
        return Ok(resolved);
    }
    if SITE.cookie_count(host, account_id).await == 0 {
        return Err(coded(
            FailureKind::AuthRequired,
            messages::COOKIE_SESSION_REQUIRED_FOR_DOWNLOAD,
        ));
    }
    let metadata = if has_api_key {
        SITE.file_info(host, &code).await?
    } else {
        None
    };
    let url_name = second_path_segment(&parsed);
    let transfer = premium_transfer(host, &request.url, &code, url_name.as_deref()).await?;
    let disposition = transfer.header("content-disposition").map(str::to_owned);
    if disposition.is_none() && is_html(&transfer) {
        let diagnosis = page::diagnose(&transfer.text());
        return Err(Failure::coded(
            FailureKind::AccountInvalid,
            messages::NO_PREMIUM_FILE,
            messages::no_premium_file(&diagnosis),
        )
        .with_param("diagnosis", diagnosis));
    }
    let file_name = metadata
        .as_ref()
        .and_then(|item| item.name.clone())
        .or_else(|| disposition.as_deref().and_then(file_name_from_disposition))
        .or(url_name);
    Ok(Resolved {
        url: transfer.final_url,
        file_name,
        size: metadata
            .and_then(|item| item.size)
            .and_then(xfs_common::api::FlexibleU64::into_u64),
        headers: Vec::new(),
        checksum: None,
    })
}

/// Batched link check through the metadata API, which is the only thing that can answer it.
pub(crate) async fn check<H: PluginHost>(
    host: &H,
    request: &CheckInput,
) -> Result<Vec<LinkCheck>, Failure> {
    let Some(account_id) = request.account_id.as_deref() else {
        return Err(coded(FailureKind::AuthRequired, messages::ACCOUNT_MISSING));
    };
    if !host
        .secret_available(account_id, api::API_KEY_REFERENCE)
        .await
    {
        return Err(coded(FailureKind::AuthRequired, messages::API_KEY_REQUIRED));
    }
    SITE.link_checks(host, &request.urls, file_code, api_request)
        .await
}

/// Runs the XFileSharing premium flow: the file page carries a `download2` form that must be
/// posted with the logged-in cookie session; the answer is either the file (via redirect) or a
/// page carrying the direct link.
async fn premium_transfer<H: PluginHost>(
    host: &H,
    url: &str,
    code: &str,
    url_name: Option<&str>,
) -> Result<HttpResponse, Failure> {
    let page_response = host.http(range_probe(api::canonicalize_host(url))).await?;
    ensure_http_status(&page_response)?;
    if !is_html(&page_response) {
        return Ok(page_response);
    }
    let body = page_response.text().into_owned();
    if let Some(failure) = premium_only_or_wait_failure(&body, &page_response.final_url) {
        return Err(failure);
    }
    let Some(form) = page::download_form(&body) else {
        return Ok(page_response);
    };
    // Only the found form is checked, not the page, so a widget elsewhere — a login
    // modal, a site banner — never aborts a resolve.
    if page::form_html(&body).is_some_and(page::has_captcha_challenge) {
        return Err(coded(FailureKind::NeedsCaptcha, messages::CAPTCHA_REQUIRED));
    }
    let posted = host
        .http(
            HttpRequest::post(
                page_response.final_url.clone(),
                page::encode_form(&page::premium_form(&form)),
            )
            .with_header("Content-Type", "application/x-www-form-urlencoded")
            .with_header("Range", "bytes=0-0"),
        )
        .await?;
    ensure_http_status(&posted)?;
    if !is_html(&posted) {
        return Ok(posted);
    }
    let posted_body = posted.text().into_owned();
    if let Some(failure) = premium_only_or_wait_failure(&posted_body, &posted.final_url) {
        return Err(failure);
    }
    let hints: Vec<&str> = url_name.into_iter().chain([code]).collect();
    let Some(link) = page::direct_link(&posted_body, &hints) else {
        return Ok(posted);
    };
    Parts::require(&link).map_err(|error| invalid_url(&error))?;
    let transfer = host.http(range_probe(link)).await?;
    ensure_http_status(&transfer)?;
    Ok(transfer)
}

/// KatFile's premium-only markers first, then its pre-download wait, mirroring `checkErrors`'
/// precedence. `None` when the page carries neither.
fn premium_only_or_wait_failure(html: &str, final_url: &str) -> Option<Failure> {
    if let Some(reason) = page::premium_only_reason(html, final_url) {
        return Some(
            Failure::coded(
                FailureKind::AuthRequired,
                messages::PREMIUM_ONLY,
                messages::premium_only(reason),
            )
            .with_param("reason", reason),
        );
    }
    let seconds = page::estimated_wait_seconds(html)?;
    Some(
        Failure::coded(
            FailureKind::Transient(Some(seconds)),
            messages::DOWNLOAD_WAIT,
            messages::download_wait(seconds),
        )
        .with_param("wait_seconds", seconds.to_string()),
    )
}
