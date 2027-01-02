//! The check of direct links, which are probed here rather than by a plugin.

use super::process::{DIRECT_CHECK_DEADLINE, refused_address, unanswered};
use super::*;

/// How many direct links one job probes at a time.
const PROBES: usize = 4;

/// What a link's check is recorded with.
type Checked = (Option<LinkCheckResult>, Option<rd_core::CandidateMessage>);

/// What the probe of a direct link came to.
enum Outcome {
    /// What is recorded; boxed, because the other answer is empty.
    Checked(Box<Checked>),
    /// The server could not be reached or said nothing.
    Silent,
}

impl LinkCheckService {
    /// Probes the direct links, four at a time, and reroutes the ones that turn out to be a
    /// document.
    ///
    /// Each link is checked and recorded on its own task, within [`DIRECT_CHECK_DEADLINE`]: a
    /// host that never answers, or stalls its answer, ends as inconclusive and holds none of the
    /// links beside it (RD-1490-13). They used to be recorded in order, and the reclassification
    /// asked a host that had not answered the probe again, with no deadline at all.
    ///
    /// Returns the links whose server said nothing, still unrecorded, for
    /// [`Self::check_direct_again`].
    pub(super) async fn check_direct(
        &self,
        direct: Vec<LinkCandidate>,
        guards: &HashMap<CandidateId, rd_http::AddressPolicy>,
    ) -> Result<Vec<LinkCandidate>> {
        let slots = Arc::new(tokio::sync::Semaphore::new(PROBES));
        let mut silent = Vec::new();
        let mut tasks = tokio::task::JoinSet::new();
        for candidate in direct {
            let permit = Arc::clone(&slots).acquire_owned().await?;
            let service = self.clone();
            let guard = guards.get(&candidate.id).cloned();
            tasks.spawn(async move {
                let _permit = permit;
                service.check_one_direct(candidate, guard).await
            });
        }
        while let Some(joined) = tasks.join_next().await {
            match joined {
                Ok(open) => silent.extend(open),
                Err(error) => {
                    tracing::warn!(%error, "a direct link check ended without its result");
                }
            }
        }
        Ok(silent)
    }

    /// Asks the servers that said nothing again after each pause (RD-1740-07), and records what
    /// stays without an answer as inconclusive.
    ///
    /// The job has given its place back by then, so the tries of all jobs share
    /// [`Inner::direct_again`] instead. A server silent in a try is not asked about its other
    /// links in the same one.
    pub(super) async fn check_direct_again(
        &self,
        mut silent: Vec<LinkCandidate>,
        guards: &HashMap<CandidateId, rd_http::AddressPolicy>,
    ) -> Result<()> {
        for pause in self.inner.scheduler.resolvers().check_pauses() {
            if silent.is_empty() {
                return Ok(());
            }
            if !crate::background::pause(&self.inner.cancellation, pause).await {
                // The next start settles what is left (`settle_interrupted`).
                return Ok(());
            }
            let _turn = self.inner.direct_again.acquire().await?;
            let mut by_server: HashMap<String, Vec<LinkCandidate>> = HashMap::new();
            for candidate in silent.drain(..) {
                let server = candidate.url.origin().ascii_serialization();
                by_server.entry(server).or_default().push(candidate);
            }
            let slots = Arc::new(tokio::sync::Semaphore::new(PROBES));
            let mut tasks = tokio::task::JoinSet::new();
            for links in by_server.into_values() {
                let service = self.clone();
                let slots = Arc::clone(&slots);
                let links: Vec<_> = links
                    .into_iter()
                    .map(|link| {
                        let guard = guards.get(&link.id).cloned();
                        (link, guard)
                    })
                    .collect();
                tasks.spawn(async move {
                    let mut links = links.into_iter();
                    let mut open = Vec::new();
                    for (link, guard) in links.by_ref() {
                        let _slot = slots.acquire().await;
                        if let Some(link) = service.check_one_direct(link, guard).await {
                            open.push(link);
                            break;
                        }
                    }
                    open.extend(links.map(|(link, _)| link));
                    open
                });
            }
            while let Some(joined) = tasks.join_next().await {
                match joined {
                    Ok(open) => silent.extend(open),
                    Err(error) => {
                        tracing::warn!(%error, "a direct link check ended without its result");
                    }
                }
            }
        }
        for candidate in silent {
            let (result, message) = unanswered(&candidate);
            self.record(&candidate, result, message).await;
        }
        Ok(())
    }

    /// Checks one direct link and records the outcome; hands it back when its server said
    /// nothing.
    async fn check_one_direct(
        &self,
        candidate: LinkCandidate,
        guard: Option<rd_http::AddressPolicy>,
    ) -> Option<LinkCandidate> {
        let checked = tokio::time::timeout(
            DIRECT_CHECK_DEADLINE,
            self.probe_direct_link(&candidate, guard.as_ref()),
        )
        .await;
        let (result, message) = match checked {
            Ok(Some(Outcome::Silent)) => return Some(candidate),
            Ok(Some(Outcome::Checked(checked))) => *checked,
            // Recorded where it was classified: a protected or a live manifest.
            Ok(None) => return None,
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
        None
    }

    /// The probe of one direct link and what it turned out to be; `None` when the manifest
    /// classification recorded it already.
    async fn probe_direct_link(
        &self,
        candidate: &LinkCandidate,
        guard: Option<&rd_http::AddressPolicy>,
    ) -> Option<Outcome> {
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
            return Some(Outcome::Checked(Box::new((None, Some(refused_address())))));
        }
        if matches!(probed, DirectProbe::Unanswered) {
            return Some(Outcome::Silent);
        }
        // Only an address that answered, kept answering and could be serving a manifest is read
        // for one; the probe's own headers decide that, so it is not asked a second time.
        let plausible = match &probed {
            DirectProbe::Answered(probed) => {
                let probe = &probed.probe;
                !probed.stalled
                    && manifest_plausible(probe.content_type.as_deref(), probe.total_bytes)
            }
            DirectProbe::Unasked
            | DirectProbe::Failed
            | DirectProbe::Unanswered
            | DirectProbe::Refused => false,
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
        let message = self
            .name_switched_off_plugin(candidate, direct_message(result.as_ref()))
            .await;
        Some(Outcome::Checked(Box::new((result, message))))
    }
}
