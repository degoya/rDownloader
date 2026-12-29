//! When a link check that got no answer is asked again (RD-1740-07).
//!
//! Only a request without an answer is: no connection, a broken one, silence until the time limit.
//! A plugin turns that into "unknown" like an answer that says nothing about the file, so the host
//! takes note of it itself (`check_gate`).

use std::time::Duration;

use rd_core::{AccountId, Failure, LinkStatus, PluginLinkCheck};
use rd_plugin_api::{CheckRequest, ClientIdentity, Resolver};
use url::Url;

use super::{
    ResolverService,
    check_gate::{self, CheckGate},
};

/// The pauses before a check without an answer is asked again: twice, soon after each other. A
/// connection that dropped for a moment is back by then; one that is down for longer is not worth
/// holding the LinkGrabber for.
const PAUSES: [Duration; 2] = [Duration::from_secs(5), Duration::from_secs(15)];

impl ResolverService {
    /// The pause before each further try of a link check nobody answered.
    #[must_use]
    pub fn check_pauses(&self) -> Vec<Duration> {
        #[cfg(any(test, feature = "test-support"))]
        if let Some(pauses) = &*self.check_pauses.lock().expect("check pauses") {
            return pauses.clone();
        }
        PAUSES.to_vec()
    }

    /// Replaces the pauses for a test, in every clone of the service.
    #[cfg(any(test, feature = "test-support"))]
    pub fn set_check_pauses(&self, pauses: &[Duration]) {
        *self.check_pauses.lock().expect("check pauses") = Some(pauses.to_vec());
    }
}

/// Asks an account's plugin about `urls`, and again after each of `pauses` about those that are
/// open because a request got no answer.
pub(super) async fn by_account(
    resolver: &dyn Resolver,
    account: AccountId,
    urls: Vec<Url>,
    pauses: Vec<Duration>,
) -> Result<Vec<PluginLinkCheck>, Failure> {
    let mut gate = CheckGate::of_account(false);
    let ask = |urls| {
        resolver.check(CheckRequest {
            urls,
            client: ClientIdentity {
                account_id: Some(account),
                proxy_profile_id: None,
                tls_revision: 0,
            },
        })
    };
    let mut checked = check_gate::within(gate.clone(), ask(urls.clone())).await;
    for pause in pauses {
        let open = open_links(&urls, &checked, &gate);
        if open.is_empty() {
            break;
        }
        tokio::time::sleep(pause).await;
        gate = CheckGate::of_account(true);
        let again = check_gate::within(gate.clone(), ask(open)).await;
        checked = match (checked, again) {
            (Ok(first), Ok(again)) => Ok(merged(first, again)),
            (Err(_), Ok(again)) => Ok(again),
            (Ok(first), Err(_)) => Ok(first),
            // The gate's own refusal is no news; the silence before it is the reason.
            (Err(first), Err(_)) if gate.is_unanswered() => Err(first),
            (Err(_), Err(again)) => Err(again),
        };
    }
    checked
}

/// The links worth asking about again: none, unless a request got no answer.
fn open_links(
    urls: &[Url],
    checked: &Result<Vec<PluginLinkCheck>, Failure>,
    gate: &CheckGate,
) -> Vec<Url> {
    match checked {
        // A stand-in for a plugin reports the failure without a request through the host.
        Err(failure) if failure.code.as_deref().is_some_and(rd_core::is_unanswered) => {
            urls.to_vec()
        }
        Ok(checked) if gate.is_unanswered() => urls
            .iter()
            .filter(|url| {
                !checked
                    .iter()
                    .any(|check| check.url == **url && check.status != LinkStatus::Unknown)
            })
            .cloned()
            .collect(),
        _ => Vec::new(),
    }
}

/// `first` with what `again` found out about its open links.
fn merged(mut first: Vec<PluginLinkCheck>, again: Vec<PluginLinkCheck>) -> Vec<PluginLinkCheck> {
    for answer in again {
        match first.iter_mut().find(|check| check.url == answer.url) {
            Some(check) => *check = answer,
            None => first.push(answer),
        }
    }
    first
}
