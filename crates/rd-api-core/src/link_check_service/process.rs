//! One check job: the candidates it claims, and the way each of them is checked.

use super::*;

/// The most one direct link's check may take, every step together (RD-1490-13). Each step has
/// its own deadline (`link_check_probe::Deadlines`); this one ends a chain of them that adds up,
/// so the check of a host that answers slowly at every step ends too.
pub(super) const DIRECT_CHECK_DEADLINE: std::time::Duration = std::time::Duration::from_secs(120);

/// The most the probing of one FTP, SFTP or object storage link may take, with every
/// directory below it (RD-1620-13). A silent server ends much earlier, at the step it does not
/// answer; this one ends a listing that goes on without coming to its end. Ten minutes, as the
/// other listings of remote storage here have: a review of thousands of files in many folders is
/// one request after the other, and slow is not wrong.
pub(super) const REMOTE_CHECK_DEADLINE: std::time::Duration = std::time::Duration::from_secs(600);

impl LinkCheckService {
    pub(super) async fn process(&self, job: CheckJob, place: OwnedSemaphorePermit) -> Result<()> {
        let (ids, batch_id) = match job {
            CheckJob::Candidates(ids) => (ids, None),
            CheckJob::Batch(batch_id) => (
                self.inner
                    .database
                    .batch_candidates(batch_id)
                    .await?
                    .into_iter()
                    .map(|candidate| candidate.id)
                    .collect(),
                Some(batch_id),
            ),
        };
        let claimed = self.inner.database.claim_candidates_for_check(ids).await?;
        if claimed.is_empty() {
            return Ok(());
        }
        let (claimed, guards) = self.screen_remote(claimed).await?;
        if claimed.is_empty() {
            if let Some(batch_id) = batch_id {
                self.inner
                    .database
                    .regroup_collector_batches(vec![batch_id])
                    .await?;
            }
            return Ok(());
        }
        let accounts: Vec<Account> = self
            .inner
            .database
            .list_accounts()
            .await?
            .into_iter()
            .filter(|account| account.enabled)
            .collect();
        let resolvers = self.inner.scheduler.resolvers();
        // Fetched here so the choice below finds every catalogue cached (RD-1540-01).
        for account in &accounts {
            hosters::catalogue(&resolvers, account.id).await;
        }
        // Which provider's cache holds what, asked before any link is checked and merged into
        // each result as it is written (RD-130-11).
        let hints = match self.inner.cache_checkers.get() {
            Some(checkers) => {
                link_check_cache::hints(checkers, &self.inner.database, &claimed, &accounts).await
            }
            None => HashMap::new(),
        };
        let routes = account_routes::route(claimed, &accounts, &self.inner.scheduler);
        self.record_held(routes.held).await;
        let mut open = self
            .check_by_account(routes.by_account, &accounts, &hints)
            .await;
        self.check_direct(routes.direct, &guards).await?;
        for candidate in routes.media {
            let guard = guards.get(&candidate.id).cloned();
            self.check_media(candidate, guard.as_ref()).await;
        }
        for candidate in routes.remote {
            let guard = guards.get(&candidate.id).cloned();
            self.check_remote(candidate, guard.as_ref()).await;
        }
        self.pass_unprobed(routes.gallery, &hints).await;
        // Last, because it is the slowest: every other link has its answer by now, and the job
        // gives its place back in there.
        open.extend(
            routes
                .unsupported
                .into_iter()
                .map(|candidate| without_account::Unanswered {
                    candidate,
                    message: None,
                }),
        );
        self.check_at_hosters(open, &hints, place).await;
        if let Some(batch_id) = batch_id {
            self.inner
                .database
                .regroup_collector_batches(vec![batch_id])
                .await?;
        }
        Ok(())
    }

    /// Holds the links a document or a page proposed to their address rule (RD-150-03).
    ///
    /// A candidate the person added themselves passes as it always did. One a Metalink, an
    /// intake parser or a crawler on a stranger's page proposed is checked before anything
    /// asks for it, and so is a subscription's entry unless the subscription may reach into the
    /// own network (RD-1660-04): an address that is, or resolves to, this machine — or the person's own
    /// network, unless they handed the document over themselves — is marked with
    /// `collector.check_internal_address` and never requested. The others go on with their
    /// rule, which the HTTP probes below take into a guarded client, so a name that answers
    /// differently when the connection is made is refused there too. So do the WebDAV
    /// `PROPFIND` (the same guarded client) and the FTP and SFTP probes, which resolve the host
    /// once, check every address and open their socket to exactly those. The yt-dlp probe
    /// opens its own sockets in another process and goes through a gateway that holds them to
    /// the rule (RD-1670-01). A bucket check goes to the endpoint of the person's
    /// own storage profile; the link names only the bucket and the key.
    async fn screen_remote(
        &self,
        claimed: Vec<LinkCandidate>,
    ) -> Result<(
        Vec<LinkCandidate>,
        HashMap<CandidateId, rd_http::AddressPolicy>,
    )> {
        let reaches = self.inner.database.candidates_remote_reach().await?;
        let mut guards = HashMap::new();
        let mut admitted = Vec::with_capacity(claimed.len());
        for candidate in claimed {
            let Some(local_network) = reaches.get(&candidate.id).copied() else {
                admitted.push(candidate);
                continue;
            };
            // A magnet names no host and nothing here asks for one (RD-1660-04). Its trackers are
            // held to the torrent settings' own rule.
            if candidate.url.scheme() == "magnet" {
                admitted.push(candidate);
                continue;
            }
            let policy = self.inner.scheduler.remote_address_policy(local_network);
            if let Err(rd_http::TargetRefusal::Refused(_)) =
                rd_http::check_target(&policy, &rd_http::SystemLookup, &candidate.url).await
            {
                tracing::warn!(
                    candidate_id = %candidate.id,
                    "a proposed link points at an address it may not reach; it was not checked"
                );
                self.record(&candidate, None, Some(refused_address())).await;
                continue;
            }
            guards.insert(candidate.id, policy);
            admitted.push(candidate);
        }
        Ok((admitted, guards))
    }

    /// Probes the direct links, four at a time, and reroutes the ones that turn out to be a
    /// document.
    ///
    /// Each link is checked and recorded on its own task, within [`DIRECT_CHECK_DEADLINE`]: a
    /// host that never answers, or stalls its answer, ends as inconclusive and holds none of the
    /// links beside it (RD-1490-13). They used to be recorded in order, and the reclassification
    /// asked a host that had not answered the probe again, with no deadline at all.
    async fn check_direct(
        &self,
        direct: Vec<LinkCandidate>,
        guards: &HashMap<CandidateId, rd_http::AddressPolicy>,
    ) -> Result<()> {
        let slots = Arc::new(tokio::sync::Semaphore::new(4));
        let mut tasks = tokio::task::JoinSet::new();
        for candidate in direct {
            let permit = Arc::clone(&slots).acquire_owned().await?;
            let service = self.clone();
            let guard = guards.get(&candidate.id).cloned();
            tasks.spawn(async move {
                let _permit = permit;
                service.check_one_direct(candidate, guard).await;
            });
        }
        while let Some(joined) = tasks.join_next().await {
            if let Err(error) = joined {
                tracing::warn!(%error, "a direct link check ended without its result");
            }
        }
        Ok(())
    }

    /// Checks one direct link and records the outcome.
    async fn check_one_direct(
        &self,
        candidate: LinkCandidate,
        guard: Option<rd_http::AddressPolicy>,
    ) {
        let checked = tokio::time::timeout(
            DIRECT_CHECK_DEADLINE,
            self.probe_direct_link(&candidate, guard.as_ref()),
        )
        .await;
        let (result, message) = match checked {
            Ok(Some(outcome)) => outcome,
            // Recorded where it was classified: a protected or a live manifest.
            Ok(None) => return,
            Err(_) => {
                tracing::warn!(
                    candidate_id = %candidate.id,
                    url = %rd_core::redact_url(&candidate.url),
                    "a direct link check ran out of time"
                );
                unanswered(&candidate)
            }
        };
        self.record(&candidate, result, message).await;
    }

    /// The probe of one direct link and what it turned out to be; `None` when the manifest
    /// classification recorded it already.
    async fn probe_direct_link(
        &self,
        candidate: &LinkCandidate,
        guard: Option<&rd_http::AddressPolicy>,
    ) -> Option<(Option<LinkCheckResult>, Option<rd_core::CandidateMessage>)> {
        let (result, probed) = match self
            .client_for(&candidate.url, candidate.auth_profile, guard)
            .await
        {
            Ok(network) => {
                let url = candidate.url.clone();
                let (result, probed) =
                    probe_direct_kept(&network.client, &network.headers, url).await;
                (Some(result), probed)
            }
            Err(_) => (None, DirectProbe::Unasked),
        };
        // Where the address led is what the rule refuses, not a server that gave no answer: the
        // same reason as for an address refused before the request.
        if matches!(probed, DirectProbe::Refused) {
            return Some((None, Some(refused_address())));
        }
        // Only an address that answered, kept answering and could be serving a manifest is read
        // for one; the probe's own headers decide that, so it is not asked a second time.
        let plausible = match &probed {
            DirectProbe::Answered(probed) => {
                let probe = &probed.probe;
                !probed.stalled
                    && manifest_plausible(probe.content_type.as_deref(), probe.total_bytes)
            }
            DirectProbe::Unasked | DirectProbe::Failed | DirectProbe::Refused => false,
        };
        // An indexer link often hides the extension behind a query — NZBHydra and Prowlarr
        // both do — so the declared content type is what identifies it (RD-080-11). Asked
        // first since RD-130-18: a torrent served as `application/octet-stream` is plausible
        // as a manifest too, and reading it for one would be a grab of its own. Handed the
        // probe since RD-1490-02, so the address is asked once.
        let rerouted = self.reclassify_document(candidate, guard, probed).await;
        // A manifest does not have to announce itself in its address: a signed CDN link has
        // no extension and is often served as `text/plain` (RD-080-06). Reclassifying here is
        // what keeps it from being queued as a text file.
        if matches!(rerouted, Rerouted::No)
            && plausible
            && self.classify_manifest(candidate, guard).await
        {
            return None;
        }
        let result = rerouted_document(&rerouted, result);
        let message = direct_message(result.as_ref());
        Some((result, message))
    }

    /// Records the links that pass without a probe: galleries, torrents, NZBs and recordings.
    async fn pass_unprobed(
        &self,
        gallery: Vec<LinkCandidate>,
        hints: &HashMap<CandidateId, link_check_cache::CacheHint>,
    ) {
        // Enumerating a gallery means crawling it, and probing a torrent means joining the
        // swarm — both cost as much as the download, so these links pass without a probe.
        for candidate in gallery {
            let result = LinkCheckResult {
                url: candidate.url.clone(),
                status: LinkStatus::Online,
                file_name: None,
                size: None,
                media: None,
            };
            // A cache that holds the torrent or the NZB raises it to `cached` (RD-130-11).
            self.record_with_cache(
                &candidate,
                Some(result),
                None,
                hints.get(&candidate.id),
                None,
            )
            .await;
        }
    }

    /// Marks a hoster link no account covers and no hoster answered about, with whether a free
    /// download is possible.
    pub(super) async fn mark_unsupported(
        &self,
        candidate: &LinkCandidate,
        hint: Option<&link_check_cache::CacheHint>,
    ) {
        // Never presented as online: nothing answered. Downloading it may still work when a
        // resolver offers a free path, so the message distinguishes the two cases.
        let resolvers = self.inner.scheduler.resolvers();
        let message = if resolvers.has_free_resolver(&candidate.url) {
            rd_core::CandidateMessage::coded(
                "collector.check_not_checked_free",
                "Not checked (no account); a free download will be attempted",
            )
        } else {
            rd_core::CandidateMessage::coded(
                rd_core::CODE_CHECK_NO_SOURCE,
                "No check source for this hoster (account missing)",
            )
        };
        // Another provider's cache may hold the file all the same (RD-130-11): the state and
        // the message stay, and the answer is stamped next to them.
        let cached_by = link_check_cache::unsupported_cached_by(hint);
        if let Err(problem) = self
            .inner
            .database
            .mark_candidate_unsupported(candidate.id, message, cached_by)
            .await
        {
            tracing::warn!(candidate_id = %candidate.id, %problem, "could not store link check");
        }
    }
}

/// What a check that ran out of time is recorded as: inconclusive, whatever the protocol.
pub(super) fn unanswered(
    candidate: &LinkCandidate,
) -> (Option<LinkCheckResult>, Option<rd_core::CandidateMessage>) {
    let result = without_account::unknown_result(candidate);
    let message = direct_message(Some(&result));
    (Some(result), message)
}

/// What a link says that its address rule refused.
pub(super) fn refused_address() -> rd_core::CandidateMessage {
    rd_core::CandidateMessage::coded(
        CODE_CHECK_INTERNAL_ADDRESS,
        "This link points at this machine or into your own network, so it was not checked",
    )
}
