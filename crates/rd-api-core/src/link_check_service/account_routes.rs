//! Which account checks a hoster link, and the next one when it meets its limit (RD-1540-01).
//!
//! The online check picks its account the way a download's start does
//! (`rd_scheduler::SchedulerHandle::covering_accounts`, `pick_account`): the hoster's own account
//! first, then the multihosters in the account list's order, a pair of an account and a hoster
//! held for its limit skipped. A check that meets such a limit holds the pair for the downloads as
//! well and goes on with the next account; with every account held the link is "unknown", never
//! "offline".
//!
//! An account that cannot answer -- a multihoster without a link check, one that says "unknown"
//! -- leaves the question to the next one as well, and nobody left hands it to the hoster's own
//! plugin (`without_account`, RD-1640-02). A check that really failed ends the search there.

use super::{
    without_account::{Unanswered, unknown_result},
    *,
};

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
    pick_untried(scheduler, accounts, candidate, &[], now)
}

/// The same among the accounts that have not been asked about this link yet.
fn pick_untried(
    scheduler: &SchedulerHandle,
    accounts: &[Account],
    candidate: &LinkCandidate,
    tried: &[rd_core::AccountId],
    now: rd_core::Timestamp,
) -> rd_scheduler::AccountPick {
    let hoster = candidate
        .provider
        .as_deref()
        .filter(|provider| *provider != "direct_http");
    let mut ordered = scheduler.covering_accounts(accounts, hoster, &candidate.url);
    ordered.retain(|account| !tried.contains(account));
    scheduler.pick_account(&ordered, &candidate.url, now)
}

/// The message for a link whose account answered that it cannot check links; `None` for a
/// failure that is one.
///
/// A missing API key counts: that account downloads and cannot check, and the sentence that
/// says so names what to do about it.
fn cannot_check(failure: &rd_core::Failure) -> Option<rd_core::CandidateMessage> {
    let code = failure.code.as_deref()?;
    if code.ends_with(".check_unsupported") {
        return Some(rd_core::CandidateMessage::coded(
            "collector.check_not_possible",
            "Nobody could check this link; whether the file is still there shows at the download",
        ));
    }
    code.ends_with(".api_key_required").then(|| failure.into())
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

/// A hoster link on its way through the accounts that may answer about it.
struct Asking {
    candidate: LinkCandidate,
    own_account: bool,
    /// The accounts asked so far; none is asked twice in one check.
    tried: Vec<rd_core::AccountId>,
}

/// Links by the account that is asked about them next.
type Pending = HashMap<rd_core::AccountId, Vec<Asking>>;

impl LinkCheckService {
    /// Records the links every covering account is held for as "unknown", with when the first
    /// account is free again: nothing said they are gone.
    pub(super) async fn record_held(&self, held: Vec<(LinkCandidate, rd_core::Timestamp)>) {
        for (candidate, until) in held {
            let result = unknown_result(&candidate);
            self.record(&candidate, Some(result), Some(held_message(until)))
                .await;
        }
    }

    /// Checks every hoster link through the account it was routed to, and through the next one
    /// where that account cannot answer or meets its limit for the hoster, which holds the
    /// pair. Returns the links no account answered about; every other one is recorded.
    pub(super) async fn check_by_account(
        &self,
        by_account: HashMap<rd_core::AccountId, Vec<(LinkCandidate, bool)>>,
        accounts: &[Account],
        hints: &HashMap<CandidateId, link_check_cache::CacheHint>,
    ) -> Vec<Unanswered> {
        let mut open = Vec::new();
        // Every turn adds an account to what its links have tried, so this ends.
        let mut pending: Vec<(rd_core::AccountId, Vec<Asking>)> = by_account
            .into_iter()
            .map(|(account, candidates)| {
                let asking = candidates
                    .into_iter()
                    .map(|(candidate, own_account)| Asking {
                        candidate,
                        own_account,
                        tried: Vec::new(),
                    })
                    .collect();
                (account, asking)
            })
            .collect();
        while let Some((account, mut asking)) = pending.pop() {
            for link in &mut asking {
                link.tried.push(account);
            }
            let urls = asking
                .iter()
                .map(|link| link.candidate.url.clone())
                .collect();
            let checked = self.inner.scheduler.resolvers().check(account, urls).await;
            let mut next = Pending::new();
            match checked {
                Ok(results) => {
                    let checked_by = accounts
                        .iter()
                        .find(|known| known.id == account)
                        .map(|known| known.provider.to_ascii_lowercase());
                    for link in asking {
                        let result = results
                            .iter()
                            .find(|result| result.url == link.candidate.url)
                            .cloned();
                        let hint = hints.get(&link.candidate.id);
                        let message = provider_message(result.as_ref(), link.own_account);
                        // Asked with the cache's answer merged in: a file a cache holds or
                        // knows is an answer, whatever the account said.
                        let (merged, _) = link_check_cache::merge(result.clone(), hint, None);
                        match (merged.map(|merged| merged.status), message) {
                            (None | Some(LinkStatus::Unknown), Some(message)) => {
                                self.ask_next(link, message, accounts, &mut next, &mut open);
                            }
                            (_, message) => {
                                self.record_with_cache(
                                    &link.candidate,
                                    result,
                                    message,
                                    hint,
                                    checked_by.as_deref(),
                                )
                                .await;
                            }
                        }
                    }
                }
                Err(failure) => {
                    for link in asking {
                        self.after_failure(link, account, &failure, accounts, &mut next, &mut open)
                            .await;
                    }
                }
            }
            pending.extend(next);
        }
        open
    }

    /// What becomes of a link whose account's check failed as a whole.
    async fn after_failure(
        &self,
        link: Asking,
        account: rd_core::AccountId,
        failure: &rd_core::Failure,
        accounts: &[Account],
        next: &mut Pending,
        open: &mut Vec<Unanswered>,
    ) {
        if let Some(message) = cannot_check(failure) {
            self.ask_next(link, message, accounts, next, open);
            return;
        }
        let scheduler = &self.inner.scheduler;
        let now = rd_core::Timestamp::now();
        let url = &link.candidate.url;
        let Some(until) = scheduler.hold_account_host(account, url, failure, now) else {
            // The failure already carries its own code, and flattening it to prose here would
            // throw that away.
            self.record(&link.candidate, None, Some(failure.into()))
                .await;
            return;
        };
        match pick_untried(scheduler, accounts, &link.candidate, &link.tried, now) {
            rd_scheduler::AccountPick::Account(account) => {
                next.entry(account).or_default().push(link);
            }
            rd_scheduler::AccountPick::AllHeld { .. } | rd_scheduler::AccountPick::NoAccount => {
                let until = match pick_for(scheduler, accounts, &link.candidate, now) {
                    rd_scheduler::AccountPick::AllHeld { until } => until,
                    _ => until,
                };
                self.record_held(vec![(link.candidate, until)]).await;
            }
        }
    }

    /// Hands a link its account could not answer about to the next one, or, when none is left,
    /// to `open` with `message` as the reason.
    fn ask_next(
        &self,
        link: Asking,
        message: rd_core::CandidateMessage,
        accounts: &[Account],
        next: &mut Pending,
        open: &mut Vec<Unanswered>,
    ) {
        let now = rd_core::Timestamp::now();
        let scheduler = &self.inner.scheduler;
        let message = match pick_untried(scheduler, accounts, &link.candidate, &link.tried, now) {
            rd_scheduler::AccountPick::Account(account) => {
                next.entry(account).or_default().push(link);
                return;
            }
            rd_scheduler::AccountPick::AllHeld { until } => held_message(until),
            rd_scheduler::AccountPick::NoAccount => message,
        };
        open.push(Unanswered {
            candidate: link.candidate,
            message: Some(message),
        });
    }
}
