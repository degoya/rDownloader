//! Which account checks a hoster link, and the next one when it meets its limit (RD-1540-01).
//!
//! The online check picks its account the way a download's start does
//! (`rd_scheduler::SchedulerHandle::covering_accounts`, `pick_account`): the hoster's own account
//! first, then the multihosters in the account list's order, a pair of an account and a hoster
//! held for its limit skipped. A check that meets such a limit holds the pair for the downloads as
//! well and goes on with the next account; with every account held the link is "unknown", never
//! "offline".

use super::*;

/// The claimed candidates of one job, sorted by the way each of them is checked.
pub(super) struct Routes {
    pub(super) by_account: HashMap<rd_core::AccountId, Vec<(LinkCandidate, bool)>>,
    /// Hoster links every covering account is held for, with when the first is free again.
    pub(super) held: Vec<(LinkCandidate, rd_core::Timestamp)>,
    pub(super) direct: Vec<LinkCandidate>,
    pub(super) unsupported: Vec<LinkCandidate>,
    pub(super) media: Vec<LinkCandidate>,
    pub(super) gallery: Vec<LinkCandidate>,
    pub(super) remote: Vec<LinkCandidate>,
}

/// The account a hoster link is checked through, as the start of its download would pick it.
fn pick_for(
    scheduler: &SchedulerHandle,
    accounts: &[Account],
    candidate: &LinkCandidate,
    now: rd_core::Timestamp,
) -> rd_scheduler::AccountPick {
    let hoster = candidate
        .provider
        .as_deref()
        .filter(|provider| *provider != "direct_http");
    let ordered = scheduler.covering_accounts(accounts, hoster, &candidate.url);
    scheduler.pick_account(&ordered, &candidate.url, now)
}

/// Sorts the claimed candidates by the way each of them is checked.
pub(super) fn route(
    claimed: Vec<LinkCandidate>,
    accounts: &[Account],
    scheduler: &SchedulerHandle,
) -> Routes {
    let now = rd_core::Timestamp::now();
    let mut routes = Routes {
        by_account: HashMap::new(),
        held: Vec::new(),
        direct: Vec::new(),
        unsupported: Vec::new(),
        media: Vec::new(),
        gallery: Vec::new(),
        remote: Vec::new(),
    };
    for candidate in claimed {
        let provider = candidate.provider.as_deref().unwrap_or("direct_http");
        if provider == rd_core::MEDIA_PROVIDER {
            routes.media.push(candidate);
            continue;
        }
        if matches!(
            provider,
            rd_core::FTP_PROVIDER
                | rd_core::SFTP_PROVIDER
                | rd_core::WEBDAV_PROVIDER
                | rd_core::OBJECT_STORAGE_PROVIDER
        ) {
            routes.remote.push(candidate);
            continue;
        }
        if provider == rd_core::GALLERY_PROVIDER
            || provider == rd_core::TORRENT_PROVIDER
            // An NZB is fetched and parsed at enqueue time, not probed here: reading it
            // twice would double the load on an indexer for no new information.
            || provider == rd_core::NZB_PROVIDER
            // A live manifest was already probed and classified by an earlier check;
            // re-opening the stream would only tell us what we know (RD-080-06).
            || provider == rd_core::RECORD_PROVIDER
        {
            routes.gallery.push(candidate);
            continue;
        }
        // The candidate travels with whether *its own* hoster has an account, because that is
        // what an inconclusive answer has to be read against: a check that ran through a
        // covering multihoster, or through no account of this hoster at all, is inconclusive
        // for a reason the reader can do something about (RD-109-43).
        let own_account = accounts
            .iter()
            .any(|account| account.provider.eq_ignore_ascii_case(provider));
        match pick_for(scheduler, accounts, &candidate, now) {
            rd_scheduler::AccountPick::Account(account) => routes
                .by_account
                .entry(account)
                .or_default()
                .push((candidate, own_account)),
            rd_scheduler::AccountPick::AllHeld { until } => routes.held.push((candidate, until)),
            rd_scheduler::AccountPick::NoAccount if provider == "direct_http" => {
                routes.direct.push(candidate);
            }
            rd_scheduler::AccountPick::NoAccount => routes.unsupported.push(candidate),
        }
    }
    routes
}

/// What a link every covering account is held for is recorded with.
fn held_message(until: rd_core::Timestamp) -> rd_core::CandidateMessage {
    let mut message = rd_core::CandidateMessage::coded(
        "collector.check_accounts_held",
        "Every account for this hoster is at its limit for it; the link was not checked",
    );
    message.params.insert("until".to_owned(), until.to_string());
    message
}

/// One account's links waiting for their check, with how often they were handed on.
type PendingTurn = (rd_core::AccountId, Vec<(LinkCandidate, bool)>, usize);

impl LinkCheckService {
    /// Records the links every covering account is held for as "unknown", with when the first
    /// account is free again: nothing said they are gone.
    pub(super) async fn record_held(&self, held: Vec<(LinkCandidate, rd_core::Timestamp)>) {
        for (candidate, until) in held {
            let result = LinkCheckResult {
                url: candidate.url.clone(),
                status: LinkStatus::Unknown,
                file_name: None,
                size: None,
                media: None,
            };
            self.record(&candidate, Some(result), Some(held_message(until)))
                .await;
        }
    }

    /// Checks every hoster link through the account it was routed to; a batch that meets the
    /// account's limit for a hoster holds the pair and goes on with the next free account.
    pub(super) async fn check_by_account(
        &self,
        by_account: HashMap<rd_core::AccountId, Vec<(LinkCandidate, bool)>>,
        accounts: &[Account],
        hints: &HashMap<CandidateId, link_check_cache::CacheHint>,
    ) {
        let scheduler = &self.inner.scheduler;
        // Each turn holds at least one more pair, so a link is handed on at most once per
        // account; the bound only guards against a hold shorter than the check itself.
        let mut pending: Vec<PendingTurn> = by_account
            .into_iter()
            .map(|(account, candidates)| (account, candidates, 0))
            .collect();
        while let Some((account, candidates, turn)) = pending.pop() {
            let checked_by = accounts
                .iter()
                .find(|known| known.id == account)
                .map(|known| known.provider.to_ascii_lowercase());
            let urls: Vec<url::Url> = candidates.iter().map(|(c, _)| c.url.clone()).collect();
            let failure = match scheduler.resolvers().check(account, urls).await {
                Ok(results) => {
                    for (candidate, own_account) in candidates {
                        let result = results.iter().find(|r| r.url == candidate.url).cloned();
                        let message = provider_message(result.as_ref(), own_account);
                        self.record_with_cache(
                            &candidate,
                            result,
                            message,
                            hints.get(&candidate.id),
                            checked_by.as_deref(),
                        )
                        .await;
                    }
                    continue;
                }
                Err(failure) => failure,
            };
            let now = rd_core::Timestamp::now();
            let mut handed_on: HashMap<rd_core::AccountId, Vec<(LinkCandidate, bool)>> =
                HashMap::new();
            for (candidate, own_account) in candidates {
                let held = scheduler
                    .hold_account_host(account, &candidate.url, &failure, now)
                    .is_some();
                if held && turn < accounts.len() {
                    match pick_for(scheduler, accounts, &candidate, now) {
                        rd_scheduler::AccountPick::Account(next) => {
                            handed_on
                                .entry(next)
                                .or_default()
                                .push((candidate, own_account));
                            continue;
                        }
                        rd_scheduler::AccountPick::AllHeld { until } => {
                            self.record_held(vec![(candidate, until)]).await;
                            continue;
                        }
                        rd_scheduler::AccountPick::NoAccount => {}
                    }
                }
                // The whole batch failed: the failure already carries its own code, and
                // flattening it to prose here would throw that away.
                self.record(&candidate, None, Some((&failure).into())).await;
            }
            pending.extend(
                handed_on
                    .into_iter()
                    .map(|(next, candidates)| (next, candidates, turn + 1)),
            );
        }
    }
}
