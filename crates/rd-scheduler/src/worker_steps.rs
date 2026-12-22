//! The steps of [`super::run`] from the resolver's answer to the engine's, each ending the run
//! where the original ended it, by the rule of `worker_phases.rs`.

use std::{ops::ControlFlow, path::PathBuf, sync::Arc};

use anyhow::Result;
use rd_core::DownloadFile;
use rd_http::{
    ChunkSpec, DownloadOutcome, DownloadRequest, HttpDownloadError, ProbeResult, TransformPlan,
    probe_with_headers,
};
use rd_plugin_api::ResolvedDownload;
use tokio_util::sync::CancellationToken;
use url::Url;

use super::{
    NetworkClient, ProviderCredential, build_replay_client, internal_address,
    phases::{self, Step, recorded, stopped},
    provider_authorization, provider_query_parameters, sources, transition_stopped,
};
use crate::{
    ProfileBoundary, SchedulerHandle,
    failures::{not_a_file, record_http_error, record_http_error_with_replay},
    profile_boundary::admitted,
    replay::ReplayContext,
};

#[path = "worker_fetch.rs"]
mod fetch;
pub(super) use fetch::fetch;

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

/// What the transfer starts from once the resolver had its say.
pub(super) struct Origin {
    /// The download, under the name the resolver gave it.
    pub(super) file: DownloadFile,
    pub(super) source: Url,
    pub(super) headers: Vec<(String, String)>,
    pub(super) resolved_size: Option<rd_core::ByteCount>,
}

/// Takes over the resolver's transfer URL, headers, size and file name; without a resolver
/// the link is fetched exactly as it was added.
pub(super) async fn adopt_resolution(
    scheduler: &SchedulerHandle,
    file: &DownloadFile,
    resolved: Option<ResolvedDownload>,
) -> Result<Origin> {
    let mut working_file = file.clone();
    let (source, headers, resolved_size) = match resolved {
        Some(resolved) => {
            if let Some(name) = resolved.file_name {
                let name = rd_files::sanitize_file_name(&name);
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
        source,
        headers,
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
    source: Url,
    headers: Vec<(String, String)>,
    replay: Option<&ReplayContext>,
    resolved_now: bool,
) -> Step<(Url, Vec<(String, String)>)> {
    let mut source = source;
    let mut headers = headers;
    if file.committed_bytes.get() > 0 && !resolved_now {
        match crate::replay::before_resume(scheduler, file, &source, replay).await? {
            crate::replay::Refreshed::Fresh => {}
            crate::replay::Refreshed::Replaced {
                url,
                headers: resolved,
            } => {
                source = url;
                headers = resolved;
            }
            crate::replay::Refreshed::Impossible(reason) => {
                return recorded(scheduler, file, crate::replay::blocked(reason)).await;
            }
        }
    }
    Ok(ControlFlow::Continue((source, headers)))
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
    pub(super) provider_credential: Option<ProviderCredential>,
}

/// `url` with the account's query credential appended, for the one request that goes to a host
/// the provider's gate allows. A pair the URL already carries is not added twice.
///
/// The result is a credential: it is built immediately before a request and never stored, put
/// in a [`ProbeResult`], or written into a failure or a log line.
pub(super) fn with_query_credentials(url: &Url, params: &[(String, String)]) -> Url {
    if params.is_empty() {
        return url.clone();
    }
    let existing: Vec<(String, String)> = url
        .query_pairs()
        .map(|(name, value)| (name.into_owned(), value.into_owned()))
        .collect();
    let mut credentialed = url.clone();
    {
        let mut query = credentialed.query_pairs_mut();
        for (name, value) in params {
            if !existing
                .iter()
                .any(|(present, present_value)| present == name && present_value == value)
            {
                query.append_pair(name, value);
            }
        }
    }
    credentialed
}

/// `url` without the query pairs `params` names and carries. Used on the URL a probe ended at
/// when that host is again the credential's own: reqwest keeps the request's query in
/// `final-url`, and everything downstream — resolution records, logs, failures — must see the
/// address without the credential. A redirect's own pre-signed parameters, or a parameter of the
/// same name with another value, stay untouched.
///
/// Kept off a redirect target the credential gate refuses: what that target's URL carries is
/// the provider's own `Location`, not something this engine added. premium.to answers
/// `getfile.php` with a redirect to a per-account CDN host whose `Location` already carries
/// `userid` and `apikey`; following it as written is what makes the transfer work. The engine
/// itself never attaches the pair there, and the address stays transient — it is never stored,
/// broadcast or logged.
fn without_query_credentials(url: &Url, params: &[(String, String)]) -> Url {
    if params.is_empty() {
        return url.clone();
    }
    let present: Vec<(String, String)> = url
        .query_pairs()
        .map(|(name, value)| (name.into_owned(), value.into_owned()))
        .collect();
    let kept: Vec<&(String, String)> = present
        .iter()
        .filter(|(name, value)| {
            !params
                .iter()
                .any(|(secret_name, secret_value)| secret_name == name && secret_value == value)
        })
        .collect();
    if kept.len() == present.len() {
        return url.clone();
    }
    let mut clean = url.clone();
    clean.set_query(None);
    if !kept.is_empty() {
        let mut query = clean.query_pairs_mut();
        for (name, value) in kept {
            query.append_pair(name, value);
        }
    }
    clean
}

/// The query credential for one target: the provider's pairs, an empty list when its gate does
/// not allow this host, or the attempt ends with the recorded failure (a required user name is
/// missing).
async fn query_parameters(
    scheduler: &SchedulerHandle,
    file: &DownloadFile,
    credential: Option<&ProviderCredential>,
    target: &Url,
) -> Step<Vec<(String, String)>> {
    match provider_query_parameters(scheduler, credential, target).await? {
        Ok(params) => Ok(ControlFlow::Continue(params.unwrap_or_default())),
        Err(failure) => recorded(scheduler, file, failure).await,
    }
}

/// The URL the chunks of an attempt go to: the address the probe ended at, with the account's
/// query credential attached when the provider's gate allows it for that host. It is decided
/// afresh for where the bytes actually come from, never copied from the first request, so a
/// redirect to a foreign host does not inherit the credential.
pub(super) async fn credentialed_chunk_url(
    scheduler: &SchedulerHandle,
    file: &DownloadFile,
    credential: Option<&ProviderCredential>,
    final_url: &Url,
) -> Step<Url> {
    let ControlFlow::Continue(query) =
        query_parameters(scheduler, file, credential, final_url).await?
    else {
        return Ok(ControlFlow::Break(()));
    };
    Ok(ControlFlow::Continue(with_query_credentials(
        final_url, &query,
    )))
}

/// The address the attempt starts from, refreshed for a resume and held to the address rule,
/// with the client and the headers that go to it. `resolved_now`: a resolver or a
/// stream-transform plugin gave `source` in this attempt.
#[expect(
    clippy::too_many_arguments,
    reason = "one more flag of the attempt; a struct for a single caller would only rename them"
)]
pub(super) async fn connect(
    scheduler: &SchedulerHandle,
    file: &DownloadFile,
    source: Url,
    headers: Vec<(String, String)>,
    replay: Option<&ReplayContext>,
    address_policy: Option<rd_http::AddressPolicy>,
    resolved_now: bool,
    cancellation: &CancellationToken,
) -> Step<(Url, Connected)> {
    let ControlFlow::Continue((source, headers)) =
        refresh_before_resume(scheduler, file, source, headers, replay, resolved_now).await?
    else {
        return Ok(ControlFlow::Break(()));
    };
    let ControlFlow::Continue(()) =
        refuse_internal_address(scheduler, file, address_policy.as_ref(), &source).await?
    else {
        return Ok(ControlFlow::Break(()));
    };
    let ControlFlow::Continue(connected) = client_for(
        scheduler,
        file,
        replay,
        address_policy,
        &source,
        headers,
        cancellation,
    )
    .await?
    else {
        return Ok(ControlFlow::Break(()));
    };
    Ok(ControlFlow::Continue((source, connected)))
}

/// Builds the transfer client and the headers for `source`.
async fn client_for(
    scheduler: &SchedulerHandle,
    file: &DownloadFile,
    replay: Option<&ReplayContext>,
    address_policy: Option<rd_http::AddressPolicy>,
    source: &Url,
    headers: Vec<(String, String)>,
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
    let unauthenticated = headers.clone();
    let mut headers = headers;
    // The profile was chosen for the link as it was added; `source` may be a resolver's answer
    // on another host, and gets the profile's headers only inside its scope (RD-120-43).
    headers.extend(admitted(
        &profile_headers,
        profile_boundary.as_ref(),
        source,
    ));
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
    let ControlFlow::Continue(query) = query_parameters(
        scheduler,
        file,
        connected.provider_credential.as_ref(),
        &source,
    )
    .await?
    else {
        return Ok(ControlFlow::Break(()));
    };
    // The credential is ours on this request. Cleared from the result's `final_url` below when
    // the probe ended on a host the gate allows again; on another host, query parameters there
    // came from the provider's own `Location` and are followed as written.
    let request_url = with_query_credentials(&source, &query);
    let mut probe_result = match tokio::select! {
        () = cancellation.cancelled() => return stopped(scheduler, file).await,
        result = probe_with_headers(&connected.client, request_url.clone(), &connected.headers) => result,
    } {
        Ok(result) => result,
        Err(error) => {
            return record_http_error(scheduler, file, error)
                .await
                .map(ControlFlow::Break);
        }
    };
    // Our own pairs are removed only where the chunk request would attach them again. On a
    // different final host the URL is the provider's `Location` verbatim: premium.to redirects
    // to its CDN with the pair already in the query, and stripping it would turn a working
    // download into a 401. The engine adds nothing to that host (`credentialed_chunk_url` asks
    // the same gate), and the transient address is never persisted or logged.
    let final_host_takes_query = connected
        .provider_credential
        .as_ref()
        .is_some_and(|credential| {
            rd_plugin_host::provider_download_uses_query(
                &credential.provider,
                &probe_result.final_url,
            )
        });
    if final_host_takes_query {
        probe_result.final_url = without_query_credentials(&probe_result.final_url, &query);
    }
    // A resolver that hands back a landing page (expired direct link, hoster limit notice)
    // must not be written to disk as if it were the file.
    if resolved_by_plugin && !probe_result.looks_downloadable() {
        // Quoting the page takes another request, and a stop does not wait for it either.
        let failure = tokio::select! {
            () = cancellation.cancelled() => return stopped(scheduler, file).await,
            failure = not_a_file(
                &connected.client,
                &request_url,
                &connected.headers,
                &probe_result,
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

/// The client and the headers the chunks are fetched with from `transfer_url`.
///
/// The account's credential belongs to the address the chunks come from (RD-120-38). The probe
/// followed the source's redirects, and reqwest dropped `Authorization` at every change of host
/// on the way; the chunks are then fetched from where it ended, directly. Reusing the probe's
/// headers there would hand the credential to exactly the foreign host the redirect was
/// stripped for. So it is decided again, against the address the bytes actually come from.
/// The profile's headers the same way, against the profile's scope (RD-120-43): they had the
/// same hole.
pub(super) async fn transfer_headers(
    scheduler: &SchedulerHandle,
    file: &DownloadFile,
    connected: Connected,
    source: &Url,
    transfer_url: &Url,
) -> Step<(reqwest::Client, Vec<(String, String)>)> {
    let Connected {
        client,
        headers,
        unauthenticated,
        profile_headers,
        profile_boundary,
        provider_credential,
    } = connected;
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
    Ok(ControlFlow::Continue((client, headers)))
}

/// The engine's request for the probed address.
///
/// `url` is the address the chunks go to, which is the probe's `final-url` plus the account's
/// query credential when the provider's gate allows it for that host; keeping it apart from
/// `probe_result.final_url` keeps the credential out of the value records and failures read.
#[expect(
    clippy::too_many_arguments,
    reason = "one more argument separates the credentialed chunk URL from the probed address"
)]
pub(super) fn request(
    probe_result: ProbeResult,
    url: Url,
    part_path: PathBuf,
    total_bytes: Option<u64>,
    chunks: Vec<ChunkSpec>,
    headers: Vec<(String, String)>,
    replay: Option<&ReplayContext>,
    transform: Option<TransformPlan>,
) -> DownloadRequest {
    DownloadRequest {
        url,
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
mod credential_url_tests {
    use url::Url;

    use super::{with_query_credentials, without_query_credentials};

    fn url(value: &str) -> Url {
        Url::parse(value).expect("url")
    }

    #[test]
    fn query_credentials_are_encoded_appended_once_and_removed_again() {
        let params = vec![
            ("userid".to_owned(), "a+b&c=d".to_owned()),
            ("apikey".to_owned(), "key/with spaces".to_owned()),
        ];
        let base =
            url("https://api.premium.to/api/2/getfile.php?link=https%3A%2F%2Fexample.test%2Ff%2F1");
        let credentialed = with_query_credentials(&base, &params);
        let pairs: Vec<(String, String)> = credentialed
            .query_pairs()
            .map(|(name, value)| (name.into_owned(), value.into_owned()))
            .collect();
        assert_eq!(
            pairs,
            vec![
                ("link".to_owned(), "https://example.test/f/1".to_owned()),
                ("userid".to_owned(), "a+b&c=d".to_owned()),
                ("apikey".to_owned(), "key/with spaces".to_owned()),
            ],
            "{credentialed}"
        );
        // Attaching again changes nothing: a redirect may already have copied the pair.
        assert_eq!(with_query_credentials(&credentialed, &params), credentialed);
        assert_eq!(without_query_credentials(&credentialed, &params), base);
    }

    #[test]
    fn only_the_exact_pair_is_removed_and_other_query_parameters_survive() {
        let params = vec![("apikey".to_owned(), "ours".to_owned())];
        let redirect = url("https://cdn.example/file?token=signed&apikey=theirs&apikey=ours");
        let clean = without_query_credentials(&redirect, &params);
        assert_eq!(
            clean.as_str(),
            "https://cdn.example/file?token=signed&apikey=theirs"
        );
        // Nothing matched: the URL is returned untouched, spelling and order intact.
        let other = url("https://cdn.example/file?x=%2F&y=a+b");
        assert_eq!(without_query_credentials(&other, &params), other);
    }
}

#[cfg(test)]
#[path = "worker_transform_tests.rs"]
mod transform_tests;
