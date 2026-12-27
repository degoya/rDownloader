//! The steps of [`super::run`] from the resolver's answer to the engine's, each ending the run
//! where the original ended it, by the rule of `worker_phases.rs`.

use std::{ops::ControlFlow, path::PathBuf, sync::Arc};

use anyhow::Result;
use rd_core::DownloadFile;
use rd_http::{
    ChunkSpec, DownloadOutcome, DownloadRequest, HttpDownloadError, ProbeResult, QueryCredential,
    TransformPlan, probe_with_credential,
};
use rd_plugin_api::ResolvedDownload;
use tokio_util::sync::CancellationToken;
use url::Url;

use super::{
    NetworkClient, ProviderCredential, build_replay_client, internal_address,
    phases::{self, Step, recorded, stopped},
    provider_authorization, provider_query,
    resolve::AddressFrom,
    sources, transition_stopped,
};
use crate::{
    ProfileBoundary, SchedulerHandle,
    failures::{not_a_file, record_http_error, record_http_error_with_replay},
    profile_boundary::admitted,
    replay::ReplayContext,
};

#[path = "worker_fetch.rs"]
mod fetch;
pub(super) use fetch::{Replan, fetch};

/// A file with several sources (RD-150-03) is fetched from them, unless a resolver or a
/// transform plugin claimed its address (`unclaimed` is false): then the address is a
/// hoster's, not a mirror's.
///
/// Answers the address rule the single path keeps to. Its own address is one of the set's, so
/// the single path keeps to the set's address rule as well. So does a link a document or a
/// page proposed without mirrors: its one source row is its own address, which the single
/// path fetches — it needs no ranges — held to the rule the row was written with.
pub(super) async fn try_sources(
    scheduler: &SchedulerHandle,
    file: &DownloadFile,
    unclaimed: bool,
    cancellation: &CancellationToken,
) -> Step<Option<rd_http::AddressPolicy>> {
    let mut address_policy = None;
    if unclaimed && file.kind == rd_core::DownloadKind::Http {
        let listed = scheduler.database.download_sources(file.id).await?;
        if !listed.is_empty() {
            address_policy = Some(sources::address_policy(scheduler, &listed));
        }
        if listed.iter().any(|source| source.protocol.serves_chunks())
            && !sources::only_its_own_address(scheduler, file, &listed).await?
            && sources::run(scheduler, file, listed, cancellation.clone())
                .await?
                .is_break()
        {
            return Ok(ControlFlow::Break(()));
        }
    }
    Ok(ControlFlow::Continue(address_policy))
}

/// The address an attempt starts from, the headers that came with it and who gave it.
pub(super) struct Address {
    pub(super) url: Url,
    pub(super) headers: Vec<(String, String)>,
    pub(super) from: AddressFrom,
}

/// What the transfer starts from once the resolver had its say.
pub(super) struct Origin {
    /// The download, under the name the resolver gave it.
    pub(super) file: DownloadFile,
    pub(super) address: Address,
    pub(super) resolved_size: Option<rd_core::ByteCount>,
}

/// Takes over the resolver's transfer URL, headers, size and file name; without a resolver
/// the link is fetched exactly as it was added.
pub(super) async fn adopt_resolution(
    scheduler: &SchedulerHandle,
    file: &DownloadFile,
    resolved: Option<ResolvedDownload>,
    from: AddressFrom,
) -> Result<Origin> {
    let mut working_file = file.clone();
    let (url, headers, resolved_size) = match resolved {
        Some(resolved) => {
            if let Some(name) = resolved.file_name {
                // No name keeps the archive password it carried (RD-1640-03).
                let (name, password) = rd_files::split_file_name(&name);
                let name = rd_files::sanitize_file_name(&name);
                scheduler
                    .database
                    .fill_package_password(file.package_id, password)
                    .await;
                scheduler
                    .database
                    .set_download_file_name(file.id, name.clone())
                    .await?;
                // The package may still be named after the hoster, because intake had nothing
                // else: this address carries no path segment and no check result (RD-109-45).
                // It happens here, before the destination directory is created below, so the
                // folder is named rather than renamed. A failure costs a name, not a download.
                if let Err(error) = scheduler.adopt_resolved_package_name(file, &name).await {
                    tracing::warn!(
                        package_id = %file.package_id,
                        %error,
                        "the package kept its hoster name"
                    );
                }
                working_file.file_name = name;
            }
            let headers = resolved
                .headers
                .into_iter()
                .map(|header| (header.name, header.value))
                .collect::<Vec<_>>();
            (resolved.url, headers, resolved.size)
        }
        None => (file.source.clone(), Vec::new(), None),
    };
    Ok(Origin {
        file: working_file,
        address: Address { url, headers, from },
        resolved_size,
    })
}

/// Only a resume risks continuing a partial file that was fetched from a URL which has
/// since expired. A fresh start has nothing to protect and pays nothing here.
///
/// Nor does an address a resolver gave this very attempt (RD-1591-01): it cannot have expired
/// since, and renewing it resolves the link a second time. That happened on every retry after
/// a `401`/`403` on the transfer — the worker holds the row as `RetryWait` read it, with that
/// failure as its last error, which the check reads as "the address is stale" — and a hoster
/// that counts a download per link it makes counted the file once more each time.
async fn refresh_before_resume(
    scheduler: &SchedulerHandle,
    file: &DownloadFile,
    mut address: Address,
    replay: Option<&ReplayContext>,
) -> Step<Address> {
    if file.committed_bytes.get() > 0
        && !address.from.is_resolved()
        // Nor has what a broken connection left (RD-1650-18).
        && !crate::part_progress::only_kept(scheduler, file).await?
    {
        match crate::replay::before_resume(scheduler, file, &address.url, replay).await? {
            crate::replay::Refreshed::Fresh => {}
            crate::replay::Refreshed::Resolved { url, headers } => {
                address = Address {
                    url,
                    headers,
                    from: AddressFrom::Resolver,
                };
            }
            crate::replay::Refreshed::Recaptured(url) => {
                address = Address {
                    url,
                    headers: Vec::new(),
                    from: AddressFrom::Link,
                };
            }
            crate::replay::Refreshed::Impossible(reason) => {
                return recorded(scheduler, file, crate::replay::blocked(reason)).await;
            }
        }
    }
    Ok(ControlFlow::Continue(address))
}

/// An address a stranger's document or page named is judged before the first request
/// (RD-150-03). The client below holds every name to the same rule when it connects, but a
/// literal address never reaches its resolver, so this is where `127.0.0.1` is refused.
async fn refuse_internal_address(
    scheduler: &SchedulerHandle,
    file: &DownloadFile,
    address_policy: Option<&rd_http::AddressPolicy>,
    source: &Url,
) -> Step<()> {
    if let Some(policy) = address_policy
        && let Err(rd_http::TargetRefusal::Refused(refused)) =
            rd_http::check_target(policy, &rd_http::SystemLookup, source).await
    {
        tracing::warn!(
            download_id = %file.id,
            address = ?refused.address,
            "the download's address points at an address it may not reach; it is not requested"
        );
        return recorded(scheduler, file, internal_address()).await;
    }
    Ok(ControlFlow::Continue(()))
}

/// The client of an attempt and the headers that go to its source.
pub(super) struct Connected {
    client: reqwest::Client,
    /// What goes to `source`: the resolver's or the capture's own headers, the profile's inside
    /// its scope and the account's credential where it may go.
    headers: Vec<(String, String)>,
    /// What goes to every address: the resolver's or the capture's own headers. The profile's
    /// and the account's are decided per address, because each is confined to a scope.
    unauthenticated: Vec<(String, String)>,
    profile_headers: Vec<(String, String)>,
    profile_boundary: Option<ProfileBoundary>,
    provider_credential: Option<ProviderCredential>,
    /// The account's credential where its provider takes it in the address; `rd_http` decides
    /// which address gets it.
    query: Option<Arc<QueryCredential>>,
}

/// The address the attempt starts from, refreshed for a resume and held to the address rule,
/// with the client and the headers that go to it.
pub(super) async fn connect(
    scheduler: &SchedulerHandle,
    file: &DownloadFile,
    address: Address,
    replay: Option<&ReplayContext>,
    address_policy: Option<rd_http::AddressPolicy>,
    cancellation: &CancellationToken,
) -> Step<(Url, Connected)> {
    let ControlFlow::Continue(address) =
        refresh_before_resume(scheduler, file, address, replay).await?
    else {
        return Ok(ControlFlow::Break(()));
    };
    let ControlFlow::Continue(()) =
        refuse_internal_address(scheduler, file, address_policy.as_ref(), &address.url).await?
    else {
        return Ok(ControlFlow::Break(()));
    };
    let ControlFlow::Continue(connected) = client_for(
        scheduler,
        file,
        replay,
        address_policy,
        &address,
        cancellation,
    )
    .await?
    else {
        return Ok(ControlFlow::Break(()));
    };
    Ok(ControlFlow::Continue((address.url, connected)))
}

/// Builds the transfer client and the headers for `address`.
async fn client_for(
    scheduler: &SchedulerHandle,
    file: &DownloadFile,
    replay: Option<&ReplayContext>,
    address_policy: Option<rd_http::AddressPolicy>,
    address: &Address,
    cancellation: &CancellationToken,
) -> Step<Connected> {
    let network = tokio::select! {
        () = cancellation.cancelled() => return stopped(scheduler, file).await,
        result = build_replay_client(scheduler, file, replay, address_policy) => result?,
    };
    let NetworkClient {
        client,
        headers: profile_headers,
        profile_boundary,
        provider_credential,
    } = network;
    let source = &address.url;
    let unauthenticated = address.headers.clone();
    let mut headers = address.headers.clone();
    // The profile was chosen for the link as it was added; `source` may be a resolver's answer
    // on another host, and gets the profile's headers only inside its scope (RD-120-43).
    headers.extend(admitted(
        &profile_headers,
        profile_boundary.as_ref(),
        source,
    ));
    // The account's credential is for an address its own plugin gave (RD-1640-05): any other gets
    // none, though it may be on the provider's host.
    let own = provider_credential
        .as_ref()
        .is_some_and(|held| address.from.is_of(held));
    let query = match provider_query(scheduler, provider_credential.as_ref(), own).await? {
        Ok(query) => query,
        Err(failure) => return recorded(scheduler, file, failure).await,
    };
    let provider_credential = provider_credential.filter(|_| own);
    // Credential headers go in before the probe so the online check authenticates too.
    match provider_authorization(scheduler, provider_credential.as_ref(), source).await? {
        Ok(Some(header)) => headers.push(header),
        Ok(None) => {}
        Err(failure) => return recorded(scheduler, file, failure).await,
    }
    Ok(ControlFlow::Continue(Connected {
        client,
        headers,
        unauthenticated,
        profile_headers,
        profile_boundary,
        provider_credential,
        query,
    }))
}

/// An attempt whose address has answered the probe.
pub(super) struct Probed {
    pub(super) source: Url,
    pub(super) connected: Connected,
    pub(super) probe_result: ProbeResult,
}

/// Probes `source` with the attempt's headers.
pub(super) async fn probe(
    scheduler: &SchedulerHandle,
    file: &DownloadFile,
    source: Url,
    connected: Connected,
    resolved_by_plugin: bool,
    cancellation: &CancellationToken,
) -> Step<Probed> {
    let probe_result = match tokio::select! {
        () = cancellation.cancelled() => return stopped(scheduler, file).await,
        result = probe_with_credential(
            &connected.client,
            source.clone(),
            &connected.headers,
            connected.query.as_deref(),
        ) => result,
    } {
        Ok(result) => {
            // The hoster counted this look as well.
            if let Some(account) = file.account_id {
                scheduler.account_gates.looked_at(account);
            }
            result
        }
        Err(error) => {
            return record_http_error(scheduler, file, error)
                .await
                .map(ControlFlow::Break);
        }
    };
    // A resolver that hands back a landing page (expired direct link, hoster limit notice)
    // must not be written to disk as if it were the file.
    if resolved_by_plugin && !probe_result.looks_downloadable() {
        // Quoting the page takes another request, and a stop does not wait for it either.
        let failure = tokio::select! {
            () = cancellation.cancelled() => return stopped(scheduler, file).await,
            failure = not_a_file(
                &connected.client,
                &source,
                &connected.headers,
                &probe_result,
                !connected
                    .query
                    .as_ref()
                    .is_some_and(|query| query.admits(&source)),
            ) => failure,
        };
        return recorded(scheduler, file, failure).await;
    }
    Ok(ControlFlow::Continue(Probed {
        source,
        connected,
        probe_result,
    }))
}

/// What the chunks are fetched with, beside their address.
pub(super) struct Carried {
    pub(super) client: reqwest::Client,
    pub(super) headers: Vec<(String, String)>,
    pub(super) query: Option<Arc<QueryCredential>>,
}

/// The client and the headers the chunks are fetched with from `transfer_url`.
///
/// The account's credential belongs to the address the chunks come from (RD-120-38). The probe
/// followed the source's redirects, and reqwest dropped `Authorization` at every change of host
/// on the way; the chunks are then fetched from where it ended, directly. Reusing the probe's
/// headers there would hand the credential to exactly the foreign host the redirect was
/// stripped for. So it is decided again, against the address the bytes actually come from.
/// The profile's headers the same way, against the profile's scope (RD-120-43): they had the
/// same hole. A credential that goes into the address is judged by `rd_http` for each request;
/// here it is withheld from all of them when another host had a say in the address the probe
/// ended at (RD-1630-08).
pub(super) async fn transfer_headers(
    scheduler: &SchedulerHandle,
    file: &DownloadFile,
    connected: Connected,
    source: &Url,
    probe_result: &ProbeResult,
) -> Step<Carried> {
    let Connected {
        client,
        headers,
        unauthenticated,
        profile_headers,
        profile_boundary,
        provider_credential,
        query,
    } = connected;
    let transfer_url = &probe_result.final_url;
    let query = query.map(|query| query.after(probe_result));
    let headers = if transfer_url == source {
        headers
    } else {
        let mut rebuilt = unauthenticated;
        rebuilt.extend(admitted(
            &profile_headers,
            profile_boundary.as_ref(),
            transfer_url,
        ));
        match provider_authorization(scheduler, provider_credential.as_ref(), transfer_url).await? {
            Ok(Some(header)) => rebuilt.push(header),
            Ok(None) => {}
            Err(failure) => return recorded(scheduler, file, failure).await,
        }
        rebuilt
    };
    Ok(ControlFlow::Continue(Carried {
        client,
        headers,
        query,
    }))
}

/// The engine's request for the probed address.
pub(super) fn request(
    probe_result: ProbeResult,
    part_path: PathBuf,
    total_bytes: Option<u64>,
    chunks: Vec<ChunkSpec>,
    headers: Vec<(String, String)>,
    replay: Option<&ReplayContext>,
    transform: Option<TransformPlan>,
) -> DownloadRequest {
    DownloadRequest {
        url: probe_result.final_url,
        part_path,
        total_bytes,
        etag: probe_result.etag,
        last_modified: probe_result.last_modified,
        use_ranges: probe_result.accepts_ranges,
        chunks,
        headers,
        method: replay.map(|r| r.method).unwrap_or_default(),
        body: replay.and_then(|r| r.body.clone()),
        approved_origins: Arc::new(
            replay
                .map(|r| r.approved_origins.clone())
                .unwrap_or_default(),
        ),
        captured_user_agent: replay.and_then(|r| r.captured_user_agent.clone()),
        // `None` for every ordinary download, which therefore runs exactly the
        // code it ran before the twelfth world existed (RD-110-33).
        transform,
    }
}

/// Records how the transfer ended: the finished file promoted, a stop, or the failure.
pub(super) async fn settle(
    scheduler: &SchedulerHandle,
    file: &DownloadFile,
    outcome: Result<DownloadOutcome, HttpDownloadError>,
    replay: Option<&ReplayContext>,
    transfer_url: &Url,
    destination: phases::Destination,
) -> Result<()> {
    let phases::Destination {
        root,
        staging,
        part_path,
        final_path,
        restarted: _,
    } = destination;
    match outcome {
        Ok(DownloadOutcome::Complete) => {
            phases::finish_download(scheduler, file, &root, &staging, &part_path, final_path).await
        }
        Ok(DownloadOutcome::Paused) => transition_stopped(scheduler, file).await,
        Err(error) => {
            let is_post_replay = replay.is_some_and(ReplayContext::is_post);
            // Remembered for the retry: this host does not serve the parts it was asked
            // for, so the next attempt asks for the whole file in one connection instead
            // of repeating the same refusal four times.
            if matches!(error, HttpDownloadError::RangeIgnored) && !is_post_replay {
                scheduler.host_limits().note_ranges_ignored(transfer_url);
            }
            record_http_error_with_replay(scheduler, file, error, is_post_replay).await
        }
    }
}

#[cfg(test)]
#[path = "worker_transform_tests.rs"]
mod transform_tests;
