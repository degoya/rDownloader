//! The link check at the hoster itself, without an account (RD-1640-02).
//!
//! It answers one question: is the file still there? It never decides who downloads it, sends no
//! account's credential or cookie, and takes the way out a download without an account takes.
//! Anything but a clear answer is unknown.

use std::sync::Arc;

use rd_core::{LinkCheckResult, LinkStatus, PluginId};
use rd_plugin_api::{CheckRequest, ClientIdentity};
use url::Url;

use super::{
    ResolverService,
    check_gate::{self, CheckGate},
};

/// Links handed to the plugin in one call. A hoster with a batch question answers all of them
/// with one request; for the others a call that ends badly costs no more than these.
const LINKS_PER_CALL: usize = 25;

impl ResolverService {
    /// Asks the hoster's own plugin about `urls` without an account, one call after the other,
    /// and answers for every one of them in that order.
    ///
    /// `plugin` is what [`Self::free_resolver_plugin`] names for them. How much the run may ask
    /// is the gate's (`check_gate`); what it does not get to is unknown, as is every link of a call that
    /// failed.
    pub async fn check_without_account(
        &self,
        plugin: PluginId,
        urls: Vec<Url>,
    ) -> Vec<LinkCheckResult> {
        self.check_within(plugin, urls, CheckGate::new()).await
    }

    /// [`Self::check_without_account`] within what `gate` leaves.
    pub(super) async fn check_within(
        &self,
        plugin: PluginId,
        urls: Vec<Url>,
        gate: Arc<CheckGate>,
    ) -> Vec<LinkCheckResult> {
        let chain = self.chain();
        let resolver = chain.resolvers.iter().find(|resolver| {
            let metadata = resolver.metadata();
            metadata.plugin_id == plugin && !metadata.requires_account && chain.selectable(resolver)
        });
        let mut results = Vec::with_capacity(urls.len());
        for slice in urls.chunks(LINKS_PER_CALL) {
            // A link that carries a placeholder is not handed to any plugin; it stays unknown.
            let (asked, _) = crate::foreign_address::checkable(slice.to_vec());
            let mut answers = Vec::new();
            if let Some(resolver) = resolver
                && !asked.is_empty()
                && gate.is_open()
            {
                let request = CheckRequest {
                    urls: asked,
                    client: ClientIdentity {
                        account_id: None,
                        proxy_profile_id: None,
                        tls_revision: 0,
                    },
                };
                match check_gate::within(Arc::clone(&gate), resolver.check(request)).await {
                    Ok(checked) => {
                        answers = checked;
                        // Without the countdown or the captcha it asked for, the plugin did not
                        // see the page that says a file is gone.
                        if gate.take_paused() {
                            answers.retain(|answer| answer.status != LinkStatus::Offline);
                        }
                    }
                    Err(failure) => {
                        gate.take_paused();
                        if failure.category.is_limit() {
                            gate.close();
                        }
                        tracing::debug!(
                            plugin = %resolver.metadata().name,
                            code = failure.code.as_deref().unwrap_or("(none)"),
                            "a link check without an account came to nothing"
                        );
                    }
                }
            }
            for url in slice {
                let answer = answers.iter().find(|answer| {
                    answer.url == *url
                        && matches!(answer.status, LinkStatus::Online | LinkStatus::Offline)
                });
                results.push(answer.cloned().map_or_else(
                    || LinkCheckResult {
                        url: url.clone(),
                        status: LinkStatus::Unknown,
                        file_name: None,
                        size: None,
                        media: None,
                    },
                    LinkCheckResult::from,
                ));
            }
        }
        results
    }
}

#[cfg(test)]
#[path = "hoster_check_tests.rs"]
mod tests;
