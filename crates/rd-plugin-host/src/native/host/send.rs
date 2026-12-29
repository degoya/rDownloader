//! Sending one plugin request whose credentials are filled in, and recognising the one that signs
//! an account in.
//!
//! Split out of `resolver_host.rs` (RD-1730-01).

use std::sync::Arc;

use rd_core::{AccountId, Failure, FailureKind};
use rd_plugin_api::{ClientIdentity, HostHttpRequest, HostHttpResponse};
use reqwest::Method;

use super::super::check_gate;
use super::super::expand::{allowed_header, method_allowed};
use super::super::references::secret_references;
use super::super::sessions::{SessionUse, running_call};
use super::{
    EXCHANGE_TIMEOUT, Limits, NativeHost, address_policy, check_reach, exchange, response_limit,
    send_timeout, upload_allowance,
};

impl NativeHost {
    /// The running call, its account and where the session token stands in the answer, when
    /// `request` (its markers still in it) is the sign-in of a provider that names that place: it
    /// carries the account's own secret, and the plugin sending it is the provider's.
    pub(super) async fn kept_sign_in(
        &self,
        identity: &ClientIdentity,
        request: &HostHttpRequest,
    ) -> Result<Option<(Arc<SessionUse>, AccountId, String)>, Failure> {
        let (Some(call), Some(account)) = (running_call(), identity.account_id) else {
            return Ok(None);
        };
        let references = secret_references(request)?;
        if references.is_empty() {
            return Ok(None);
        }
        let (provider, _) = super::account_credentials(&self.database, account).await?;
        let token_at = rd_provider_registry::by_slug(&provider)
            .filter(|spec| spec.plugin_id.as_deref() == Some(call.plugin_id()))
            .filter(|spec| {
                references
                    .iter()
                    .any(|reference| spec.secret_slot(reference).is_some())
            })
            .and_then(|spec| spec.session_token);
        Ok(token_at.map(|token_at| (call, account, token_at)))
    }

    /// Sends `request`, its credentials filled in and its query in the address.
    pub(super) async fn send_expanded(
        &self,
        identity: &ClientIdentity,
        request: HostHttpRequest,
        carries_credential: bool,
    ) -> Result<HostHttpResponse, Failure> {
        let policy = address_policy(&self.own, &request.url);
        let (client, resolution) = self.client(identity, &request.url, &policy).await?;
        check_reach(&policy, &request.url, resolution, &self.own).await?;
        let method = Method::from_bytes(request.method.as_bytes()).map_err(super::permanent)?;
        // Reading is the default, and `PROPFIND` reads: it lists a collection. A storage
        // destination also writes — that is what it is for — and WebDAV spells that `PUT`,
        // `MKCOL` and `DELETE`; nothing else may reach those.
        if !method_allowed(method.as_str(), request.write_methods) {
            return Err(Failure::coded(
                FailureKind::Unsupported,
                "plugin.http_method_not_allowed",
                "Plugin HTTP method is not allowed",
            ));
        }
        // A method that carries content states its length even when there is none: hyper sends
        // an empty HTTP/1.1 body with no `Content-Length` at all, and a server may answer that
        // with 411. The plugin cannot say it itself — the header is not on the allowlist, and
        // must not be, since it would have to agree with the body the host sends (RD-120-60).
        let empty_content = request.body.is_empty() && matches!(method.as_str(), "POST" | "PUT");
        let mut builder = client.request(method, request.url.clone());
        if empty_content {
            builder = builder.header(reqwest::header::CONTENT_LENGTH, "0");
        }
        for header in request.headers {
            if !allowed_header(&header.name) {
                return Err(Failure::coded(
                    FailureKind::Permanent,
                    "plugin.http_header_not_allowed",
                    "Resolver HTTP header is not allowed",
                ));
            }
            builder = builder.header(header.name, header.value_template);
        }
        // Sending the body is not the server being slow to answer: its time comes on top of both
        // limits rather than out of them (RA-HOST-04).
        let upload = upload_allowance(request.body.len());
        if !request.body.is_empty() {
            builder = builder.body(request.body);
        }
        let answer = exchange(
            builder,
            &request.url,
            carries_credential,
            response_limit(),
            Limits {
                head: send_timeout() + upload,
                whole: EXCHANGE_TIMEOUT + upload,
            },
            &self.own,
        )
        .await?;
        check_gate::settle(answer.status);
        Ok(answer)
    }
}

#[cfg(test)]
#[path = "send_tests.rs"]
mod tests;
