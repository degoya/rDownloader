//! The first phase of [`super::run`]: what the plugins make of the link, and whose answer the
//! address is that the attempt starts from (RD-1640-05).

use std::ops::ControlFlow;

use rd_core::{ContentTransform, DownloadFile, DownloadState, PluginId, TransformKey};
use rd_plugin_api::ResolvedDownload;
use tokio_util::sync::CancellationToken;

use super::{
    ProviderCredential,
    phases::{Step, recorded, stopped},
};
use crate::SchedulerHandle;

/// Where the address of an attempt comes from. An account's credential goes to an address its
/// own plugin resolved for this download and to no other, whatever host the other is on.
#[derive(Clone, Copy)]
pub(super) enum AddressFrom {
    /// The link as it was added, a source of its set or a captured redirect: no plugin spoke.
    Link,
    /// The resolver of the download's account, or without an account a free one.
    Resolver,
    /// This stream-transform plugin, which need not be the account's.
    Transform(PluginId),
}

impl AddressFrom {
    /// Whether a plugin gave the address in this attempt.
    pub(super) const fn is_resolved(self) -> bool {
        !matches!(self, Self::Link)
    }

    /// Whether the plugin of the account behind `credential` gave the address.
    pub(super) fn is_of(self, credential: &ProviderCredential) -> bool {
        match self {
            Self::Link => false,
            // The chain asks the account's own resolver only, `ResolverService::resolve`.
            Self::Resolver => true,
            Self::Transform(plugin) => {
                rd_plugin_host::is_plugin_of_provider(plugin, &credential.provider)
            }
        }
    }
}

/// What a resolver or a stream-transform plugin made of the link.
pub(super) struct Resolution {
    pub(super) resolved: Option<ResolvedDownload>,
    pub(super) transform: Option<(ContentTransform, TransformKey)>,
    pub(super) from: AddressFrom,
}

/// Moves the download to `Resolving` and asks the resolvers, then the stream-transform
/// plugins, what the link stands for.
pub(super) async fn resolve_source(
    scheduler: &SchedulerHandle,
    file: &DownloadFile,
    cancellation: &CancellationToken,
) -> Step<Resolution> {
    if file.state == DownloadState::RetryWait {
        scheduler
            .database
            .transition_download(file.id, DownloadState::Queued)
            .await?;
    }
    scheduler
        .database
        .transition_download(file.id, DownloadState::Resolving)
        .await?;
    // The link the last attempt made and could not use, for want of a free connection: taken
    // up again rather than sending the hoster's form once more (RD-1600-09).
    if let Some(kept) = scheduler
        .account_links
        .take(file.id)
        .filter(|kept| kept.client.account_id == file.account_id)
    {
        return Ok(ControlFlow::Continue(Resolution {
            resolved: Some(kept),
            transform: None,
            from: AddressFrom::Resolver,
        }));
    }
    let resolver_pin = scheduler.pin_for_resolving(file).await?;
    // A span of its own inside the download's trace (RD-110-03), so a slow or failing
    // resolver is visible as a step rather than as a gap. No address goes on it: the span
    // carries the download id, and the trace leads to the log records that name the rest.
    let resolve = tracing::Instrument::instrument(
        scheduler.resolvers.resolve(
            file.source.clone(),
            file.account_id,
            file.proxy_profile_id,
            resolver_pin.as_ref(),
        ),
        tracing::info_span!("download.resolve", download_id = %file.id),
    );
    let resolved = match tokio::select! {
        () = cancellation.cancelled() => return stopped(scheduler, file).await,
        result = resolve => result,
    } {
        Ok(resolved) => {
            if let Some(resolved) = &resolved
                && file.account_id.is_some()
            {
                scheduler.account_links.made(file.id, resolved);
                // The plugin looked at the link.
                if let Some(account) = file.account_id {
                    scheduler.account_gates.looked_at(account);
                }
            }
            resolved
        }
        Err(failure) => {
            crate::resolve_log::resolve_failed(file, &failure);
            if scheduler.waits_for_connection(file, &failure).await? {
                return Ok(ControlFlow::Break(()));
            }
            return recorded(scheduler, file, failure).await;
        }
    };
    // A provider that encrypts on the client answers with an address *and* how its bytes
    // become a file (RD-103-02, ADR 0011). Asked only where the resolver chain said nothing,
    // so an ordinary link never pays for a world no installed plugin may even implement.
    let transformed = if resolved.is_some() || scheduler.transforms.is_empty() {
        None
    } else {
        // The fragment the intake put in the vault comes back here, and only here
        // (RD-110-38). The stored address lost it so that no row, event or log line could
        // ever carry a decryption key; the plugin needs it to derive one, so it is restored
        // onto the address a single call before it is handed over, and the restored `Url`
        // never leaves this block. A download with no reference, or a vault that cannot open
        // it, is asked with the address exactly as it is stored -- the plugin then refuses on
        // its own terms instead of being handed something half-rebuilt.
        let mut url = file.source.clone();
        match scheduler.database.download_secret_fragment(file.id).await {
            Ok(Some(fragment)) => url.set_fragment(Some(&fragment)),
            Ok(None) => {}
            Err(error) => tracing::warn!(
                %error,
                download_id = %file.id,
                "the vaulted link fragment could not be read back"
            ),
        }
        let request = rd_plugin_api::ResolveRequest {
            url,
            client: rd_plugin_api::ClientIdentity {
                account_id: file.account_id,
                proxy_profile_id: file.proxy_profile_id,
                tls_revision: 0,
            },
        };
        let ask = tracing::Instrument::instrument(
            scheduler.transforms.resolve(&request),
            tracing::info_span!("download.transform", download_id = %file.id),
        );
        match tokio::select! {
            () = cancellation.cancelled() => return stopped(scheduler, file).await,
            answer = ask => answer,
        } {
            None => None,
            Some(Ok(answer)) => Some(answer),
            Some(Err(failure)) => return recorded(scheduler, file, failure).await,
        }
    };
    // From here the address is handled exactly like a resolver's, which is the point: the
    // only thing the twelfth world adds is the description travelling beside it.
    let resolution = match transformed {
        Some(answer) => Resolution {
            resolved: Some(answer.download),
            transform: Some((answer.transform, answer.key)),
            from: AddressFrom::Transform(answer.plugin_id),
        },
        None => Resolution {
            from: if resolved.is_some() {
                AddressFrom::Resolver
            } else {
                AddressFrom::Link
            },
            resolved,
            transform: None,
        },
    };
    Ok(ControlFlow::Continue(resolution))
}
