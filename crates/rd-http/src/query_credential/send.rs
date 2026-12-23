//! The one place where an address holds the credential: a request, sent hop by hop.
//!
//! The HTTP library follows redirects by itself, and for this credential that is wrong twice.
//! It drops an `Authorization` header when the host changes, but nothing drops a parameter from
//! an address, and it sends the address it came from, parameters included, to the next host as
//! `Referer`. So its policy only judges a hop here ([`crate::redirect::hold`]) — the address
//! rule, a replay's origins and a client certificate's stay in force — and the hop is taken as
//! a request of its own, to an address read against the one *without* the credential.
//!
//! A provider may write the credential into the address of its file server itself. That address
//! is followed as it was written, over `https` only and with nothing added, and it is a secret:
//! the caller gets the provider's own address in its place. Where that one led is remembered in
//! the [`QueryCredential`] alone, so the chunks of an attempt go to the file server directly and
//! the provider is asked once for a file, not once for each part of it.

use rd_core::{Failure, FailureKind};
use reqwest::{Client, Method, Request, RequestBuilder, Response, StatusCode, header};
use url::Url;

use super::QueryCredential;
use crate::{HttpDownloadError, engine::network_failure};

/// As many redirects as the clients of this crate follow.
const MAX_HOPS: usize = 10;

/// A response and the address to ask for it again. Never `response.url()`: that is the one
/// address which may hold the credential.
pub(crate) struct Answer {
    pub(crate) response: Response,
    /// The address the response came from, or the provider's own that led there when the one it
    /// came from repeats the credential.
    pub(crate) url: Url,
    /// Whether one of the provider's hosts sent the response, which `url` does not always say.
    pub(crate) from_provider: bool,
    /// Whether the request that got it went out without the credential: an address on the way,
    /// or this one, may not have it.
    pub(crate) withheld: bool,
}

/// Sends `builder`, with `credential` in the address of every hop that may carry it. Without
/// one it is the ordinary `send`, redirects and all.
pub(crate) async fn send(
    credential: Option<&QueryCredential>,
    builder: RequestBuilder,
) -> Result<Answer, HttpDownloadError> {
    let Some(credential) = credential else {
        let response = builder.send().await.map_err(network_failure)?;
        let url = response.url().clone();
        return Ok(Answer {
            response,
            url,
            from_provider: false,
            withheld: false,
        });
    };
    let (client, request) = builder.build_split();
    let mut request = request.map_err(|error| credential.network(error))?;
    // A request that is not repeated below and carries nothing is the library's to redirect.
    if !credential.admits(request.url()) && repeatable(&request).is_none() {
        let sent = client.execute(request).await;
        let response = sent.map_err(|error| credential.network(error))?;
        let url = response.url().clone();
        return Ok(Answer {
            from_provider: credential.serves(&url),
            response,
            url,
            withheld: true,
        });
    }
    let mut url = credential.strip(request.url());
    if let Some(answer) = ask_directly(credential, &client, &request, &url).await? {
        return Ok(answer);
    }
    // Whether every address so far could carry it. A foreign host that redirects back does not
    // get to choose a request that is sent with the person's credential.
    let mut trusted = true;
    // The provider's address that led to one repeating the credential.
    let mut led_from: Option<Url> = None;
    for _ in 0..=MAX_HOPS {
        trusted = trusted && credential.admits(&url);
        let following = repeatable(&request);
        *request.url_mut() = if trusted {
            credential.attach(&url)
        } else {
            url.clone()
        };
        let (sent, follows) = crate::redirect::hold(client.execute(request)).await;
        let response = sent.map_err(|error| credential.network(error))?;
        let target = follows.then(|| location(&response, &url)).flatten();
        let (Some(target), Some(mut following)) = (target, following) else {
            let from_provider = credential.serves(&url);
            let Some(kept) = led_from else {
                return Ok(Answer {
                    response,
                    url,
                    from_provider,
                    withheld: !trusted,
                });
            };
            if response.status().is_success() {
                credential.remember(&kept, url);
            }
            return Ok(Answer {
                response,
                url: kept,
                from_provider,
                withheld: false,
            });
        };
        let target = match credential.next_hop(trusted, target)? {
            Hop::Clean(target) => target,
            Hop::Written(target) => {
                led_from = Some(url.clone());
                trusted = false;
                target
            }
        };
        if origin(&target) != origin(&url) {
            forget_credentials(&mut following);
        }
        url = target;
        request = following;
    }
    Err(too_many())
}

/// The request to the address `url` led to before in this attempt, if there is one. `None` when
/// that address no longer gives the file: it is forgotten, and the provider asked again.
async fn ask_directly(
    credential: &QueryCredential,
    client: &Client,
    request: &Request,
    url: &Url,
) -> Result<Option<Answer>, HttpDownloadError> {
    let (Some(known), Some(mut direct)) = (credential.remembered(url), repeatable(request)) else {
        return Ok(None);
    };
    if origin(&known) != origin(url) {
        forget_credentials(&mut direct);
    }
    *direct.url_mut() = known.clone();
    let (sent, _) = crate::redirect::hold(client.execute(direct)).await;
    let response = match sent {
        Ok(response) => response,
        Err(error) => {
            credential.forget(url);
            return Err(credential.network(error));
        }
    };
    // The last two say that a resumed file is no longer the same, which the engine handles.
    let status = response.status();
    if !status.is_success()
        && status != StatusCode::PRECONDITION_FAILED
        && status != StatusCode::RANGE_NOT_SATISFIABLE
    {
        credential.forget(url);
        return Ok(None);
    }
    Ok(Some(Answer {
        response,
        url: url.clone(),
        from_provider: credential.serves(&known),
        withheld: false,
    }))
}

/// Where a redirect leads.
enum Hop {
    /// To an address that may be kept and shown.
    Clean(Url),
    /// To one the provider wrote the credential into: requested as it is, and kept from everyone.
    Written(Url),
}

impl QueryCredential {
    /// The address of a redirect as it is requested, or the refusal of one that repeats the
    /// credential. The provider's own hosts may name the two parameters: they are taken out and
    /// added again to the request. In any other place of the address, and on any other host, it
    /// is the provider that hands the credential on, which it may do over `https`. `trusted`
    /// says that the redirect is the provider's: nobody else's may repeat the credential, and
    /// over `http` nothing may.
    fn next_hop(&self, trusted: bool, target: Url) -> Result<Hop, HttpDownloadError> {
        if trusted && self.admits(&target) {
            let bare = self.strip(&target);
            if !self.holds(bare.as_str()) {
                return Ok(Hop::Clean(bare));
            }
        } else if !self.echoed_in(&target) {
            return Ok(Hop::Clean(target));
        }
        if trusted && target.scheme() == "https" {
            return Ok(Hop::Written(target));
        }
        Err(Failure::coded(
            FailureKind::Permanent,
            "download.credential_redirect",
            "A redirect would have sent the account's credential to an address it may not go to",
        )
        .into())
    }
}

/// The request again for the next hop: a `GET` or `HEAD`. A `POST` is answered with its
/// redirect, which no provider of this shape sends.
fn repeatable(request: &Request) -> Option<Request> {
    matches!(*request.method(), Method::GET | Method::HEAD)
        .then(|| request.try_clone())
        .flatten()
}

fn location(response: &Response, from: &Url) -> Option<Url> {
    let value = response.headers().get(header::LOCATION)?;
    from.join(std::str::from_utf8(value.as_bytes()).ok()?).ok()
}

/// What the HTTP library removes when it takes a hop to another origin itself.
fn forget_credentials(request: &mut Request) {
    for name in [
        header::AUTHORIZATION,
        header::COOKIE,
        header::PROXY_AUTHORIZATION,
        header::WWW_AUTHENTICATE,
    ] {
        request.headers_mut().remove(name);
    }
}

/// Scheme, host and effective port.
fn origin(url: &Url) -> (&str, Option<&str>, Option<u16>) {
    (url.scheme(), url.host_str(), url.port_or_known_default())
}

fn too_many() -> HttpDownloadError {
    let detail = "too many redirects";
    Failure::coded(
        FailureKind::Transient {
            retry_after_seconds: None,
        },
        "download.network_failed",
        detail,
    )
    .with_param("detail", detail)
    .into()
}

#[cfg(test)]
#[path = "send_tests.rs"]
mod tests;
