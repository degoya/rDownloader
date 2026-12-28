//! Building the client of one key, and which redirects it follows.

use std::{sync::Arc, time::Duration};

use anyhow::{Context, Result};
use reqwest::{
    Certificate, Client, Identity,
    cookie::Jar,
    redirect::{Attempt, Policy},
};
use secrecy::ExposeSecret;
use url::Url;

use super::{AuthMaterial, BodyEncoding, ClientContext};

/// Redirect budget shared by the default and the scope-bounded policy.
const MAX_REDIRECTS: usize = 10;

pub(super) fn build_client(
    context: &ClientContext,
    cookie_jar: Arc<Jar>,
    encoding: BodyEncoding,
) -> Result<Client> {
    let builder = crate::client_builder(crate::ClientPurpose::Direct);
    // Without gzip the client also stops offering it, so a server that keeps to the request
    // sends the file as stored (reqwest 0.13 decodes in a `tower_http` layer that judges the
    // answer's `Content-Encoding` only, whatever the request asked for).
    let builder = match encoding {
        BodyEncoding::Decoded => builder.cookie_provider(cookie_jar),
        BodyEncoding::AsSent => builder.no_gzip().cookie_provider(cookie_jar),
        BodyEncoding::AsSentWithoutCookies => builder.no_gzip(),
    };
    let mut builder = builder
        .connect_timeout(Duration::from_secs(20))
        .pool_idle_timeout(Duration::from_secs(90))
        .redirect(redirect_policy(
            context.auth.as_ref(),
            context.replay_scope.clone(),
            context.key.address_policy.clone(),
        ));

    for pem in &context.custom_ca_pem {
        let certificate = Certificate::from_pem(pem).context("parse custom CA certificate")?;
        builder = builder.add_root_certificate(certificate);
    }

    if let Some(auth) = &context.auth {
        let identity = Identity::from_pem(auth.identity_pem.expose_secret().as_bytes())
            .context("parse client certificate")?;
        builder = builder.identity(identity);
    }

    // A guarded client resolves and checks every target itself, when the connection is made;
    // behind a proxy the proxy is then handed the checked address, not the name, which it
    // would resolve again — unless the profile says it resolves names itself (RD-1320-07); then
    // each connection's target, a redirect hop's too, is judged before the proxy is asked for
    // it (RD-1420-01). The target is also judged before the request (`check_target`), and every
    // redirect hop is.
    let guard = context.key.address_policy.as_ref();
    builder = match (&context.proxy, guard) {
        (Some(profile), _) => crate::with_proxy(
            builder,
            &profile.endpoint,
            context.proxy_credentials.as_ref(),
            guard,
            crate::NameResolution::of(Some(profile)),
            &context.custom_ca_pem,
        )?,
        // A port refused on this machine alone is checked where the addresses are known.
        (None, Some(policy)) => crate::connect_target::refusing_this_machine(
            builder.dns_resolver(crate::GuardedResolver::system(policy.clone())),
            policy,
        ),
        (None, None) => builder,
    };

    builder.build().context("build HTTP client")
}

/// Redirects are only confined when a client certificate is attached.
///
/// Cookies and `Authorization` contain themselves: the jar refuses to emit for a foreign
/// host, and reqwest strips `Authorization` on every host/port/scheme change. A client
/// certificate has no such protection — it is a property of the client and is offered
/// during the handshake with whatever host a redirect points at, before any of this code
/// runs again. Confining every profile instead would break ordinary downloads, because
/// hosters routinely hand the payload off to a foreign CDN.
///
/// The bar is the request's own origin rather than the profile scope: a scope may cover
/// subdomains, and presenting a client certificate to a sibling host is exactly the leak
/// this prevents. It is also the definition of "cross-origin" reqwest itself uses when it
/// strips credential headers.
///
/// A client with an address rule refuses, on top of all that, a hop to a scheme other than
/// HTTP(S) or to a literal address the rule does not permit: a literal never reaches the
/// resolver that judges names.
fn redirect_policy(
    auth: Option<&AuthMaterial>,
    replay: Option<Arc<crate::ReplayScope>>,
    guard: Option<crate::AddressPolicy>,
) -> Policy {
    // A consented replay is confined to the origins a person approved, which is narrower
    // and more explicit than the same-origin rule a client certificate gets.
    if let Some(scope) = replay {
        return Policy::custom(move |attempt: Attempt| {
            if attempt.previous().len() >= MAX_REDIRECTS {
                return attempt.error(RedirectRefused::TooMany);
            }
            if let Some(refused) = hop_refusal(guard.as_ref(), attempt.url()) {
                return attempt.error(refused);
            }
            if !crate::redirect::gate_allows(attempt.url()) {
                return attempt.stop();
            }
            if crate::redirect::is_approved(&scope.approved_origins, attempt.url()) {
                return crate::redirect::follow(attempt);
            }
            // The address of a held hop may repeat the credential it was asked with; whoever
            // holds it reports the refusal (RD-1630-08).
            if !crate::redirect::is_held() {
                tracing::warn!(
                    target = %rd_core::Redacted(attempt.url()),
                    "refused a replay redirect outside the approved origins"
                );
            }
            // `stop()` rather than `error()`: the engine's post-condition turns the
            // resulting 3xx into `download.redirect_not_allowed`, which is a permanent,
            // translatable failure instead of a retried transport error.
            attempt.stop()
        });
    }
    // Every policy asks the request's redirect gate first, if its sender set one
    // (`with_redirect_gate`, RD-130-24): a plugin request may be narrowed to hosts no client
    // can know about. Stopping hands the redirect back as the response, unfollowed; the
    // sender refuses it by its own rules. Without a gate this is `Policy::limited`.
    if auth.is_none() {
        return Policy::custom(move |attempt: Attempt| {
            if attempt.previous().len() >= MAX_REDIRECTS {
                return attempt.error(RedirectRefused::TooMany);
            }
            if let Some(refused) = hop_refusal(guard.as_ref(), attempt.url()) {
                return attempt.error(refused);
            }
            if !crate::redirect::gate_allows(attempt.url()) {
                return attempt.stop();
            }
            crate::redirect::follow(attempt)
        });
    }
    Policy::custom(move |attempt: Attempt| {
        // A custom policy inherits no loop or limit handling, so the budget is explicit.
        if attempt.previous().len() >= MAX_REDIRECTS {
            return attempt.error(RedirectRefused::TooMany);
        }
        if let Some(refused) = hop_refusal(guard.as_ref(), attempt.url()) {
            return attempt.error(refused);
        }
        if !crate::redirect::gate_allows(attempt.url()) {
            return attempt.stop();
        }
        let origin = attempt.previous().first().map(origin_of);
        if origin == Some(origin_of(attempt.url())) {
            crate::redirect::follow(attempt)
        } else {
            // An error, not `stop()`: stopping would surface the 30x as a successful
            // response and the engine would report a puzzling bad status instead.
            attempt.error(RedirectRefused::OutOfScope)
        }
    })
}

/// Why a guarded client may not follow a hop; `None` without a guard. An error rather than
/// `stop()`, so the refusal travels in the error chain and the engine reports it by its code.
fn hop_refusal(
    guard: Option<&crate::AddressPolicy>,
    target: &Url,
) -> Option<crate::AddressRefused> {
    guard.and_then(|policy| policy.hop_refusal(target))
}

/// Scheme, host and effective port — the triple reqwest treats as one origin.
fn origin_of(url: &Url) -> (String, Option<String>, Option<u16>) {
    (
        url.scheme().to_owned(),
        url.host_str().map(str::to_ascii_lowercase),
        url.port_or_known_default(),
    )
}

/// Why a redirect was not followed.
#[derive(Debug)]
enum RedirectRefused {
    OutOfScope,
    TooMany,
}

impl std::fmt::Display for RedirectRefused {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let text = match self {
            Self::OutOfScope => {
                "redirect leaves the request origin while a client certificate is attached"
            }
            Self::TooMany => "too many redirects",
        };
        formatter.write_str(text)
    }
}

impl std::error::Error for RedirectRefused {}
