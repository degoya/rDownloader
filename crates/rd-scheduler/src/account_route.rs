//! The account a hoster file starts on, picked at each start rather than at the enqueue
//! (RD-1540-01).
//!
//! Every account that covers the file's hoster is a candidate: the hoster's own account first,
//! then the multihosters in the account list's order. A pair of an account and a hoster that ran
//! into its limit is held (`host_holds.rs`) and skipped, and so is an account whose traffic is
//! used up (`account_traffic.rs`). A file whose account hits such a limit moves to the next free
//! account at once, without spending an attempt; only when every candidate is held does it wait,
//! until the earliest hold ends. A file whose account was named by hand keeps it.
//!
//! The LinkGrabber's online check asks the same questions through [`SchedulerHandle::covering_accounts`]
//! and [`SchedulerHandle::pick_account`], and a limit it meets holds the pair for the downloads
//! too: one state for both.

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    sync::{Arc, Mutex, MutexGuard},
};

use anyhow::Result;
use rd_core::{
    Account, AccountId, DownloadFile, DownloadId, DownloadKind, Failure, ResolverPin,
    SignedDuration, Timestamp,
};
use url::Url;

use crate::{
    SchedulerHandle,
    account_choice::{AccountPick, host_orders, ordered_candidates, pick},
    host_holds::HostHolds,
    hoster_catalogue,
};

/// Why a queued file did not start in the last dispatch pass: every account that covers its
/// hoster is held.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AccountWait {
    /// The hoster, in [`rd_core::canonical_host`] form.
    pub host: String,
    /// When the first of those accounts is free again.
    pub until: Timestamp,
}

/// The routing state the scheduler's clones share.
#[derive(Clone, Debug, Default)]
pub(crate) struct AccountRouting {
    holds: HostHolds,
    /// Accounts whose hoster takes no further sign-ins for now; a file whose account was named
    /// by hand waits for these too (RD-1730-01).
    sign_ins: HostHolds,
    waits: Arc<Mutex<HashMap<DownloadId, AccountWait>>>,
    /// Files moved to another account since their last attempt: their next attempt may find
    /// another file behind the new account's address than the bytes on disk (`worker_phases`).
    switched: Arc<Mutex<HashSet<DownloadId>>>,
    /// The settings' order per hoster (RD-1540-03), keyed like the holds.
    host_order: Arc<Mutex<HashMap<String, Vec<AccountId>>>>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    // A poisoned lock only means a panic elsewhere held it; the data is intact.
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// What one dispatch pass reads at most once, and only when a hoster file asks for it.
#[derive(Default)]
pub(crate) struct RoutePass {
    accounts: Option<Vec<Account>>,
    fixed: Option<HashSet<DownloadId>>,
    /// Per host of a link as it stands: the hoster's form holds key on, and the accounts that
    /// cover it in order. Asked once per host and pass, not once per waiting file.
    hosts: HashMap<String, (String, Vec<AccountId>)>,
    /// The files this pass held back because every account of their hoster is held.
    pub(crate) waits: HashMap<DownloadId, AccountWait>,
    /// What the provider gate reads (`provider.rs`): the pins of the startable files, and the
    /// provider of each account, or why it has none (RD-1630-01).
    pub(crate) pins: Option<HashMap<DownloadId, ResolverPin>>,
    pub(crate) providers: HashMap<AccountId, Result<String, Failure>>,
}

/// The hoster of `url` in the form holds and per-host orders key on.
fn hoster_of(url: &Url) -> Option<String> {
    url.host_str().map(rd_core::canonical_host)
}

impl SchedulerHandle {
    /// The enabled accounts of `accounts` that cover `url`, in the order they are tried: the
    /// accounts of the link's own hoster (`hoster`, a provider slug) first, then the ones the
    /// settings' row for the hoster names (RD-1540-03), then every other account whose cached
    /// catalogue lists the hoster, in the account list's order (RD-1540-02).
    #[must_use]
    pub fn covering_accounts(
        &self,
        accounts: &[Account],
        hoster: Option<&str>,
        url: &Url,
    ) -> Vec<AccountId> {
        let host_order = hoster_of(url)
            .and_then(|host| lock(&self.routing.host_order).get(&host).cloned())
            .unwrap_or_default();
        ordered_candidates(accounts, hoster, &host_order, |account| {
            hoster_catalogue::cached_catalogue(account.id)
                .is_some_and(|hosters| hoster_catalogue::supports(&hosters, url))
        })
    }

    /// Takes the settings' order per hoster (`multihoster_host_order`, RD-1540-03).
    pub(crate) fn set_host_order(&self, raw: &BTreeMap<String, Vec<AccountId>>) {
        *lock(&self.routing.host_order) = host_orders(raw, rd_core::canonical_host);
    }

    /// Until when `account` may not serve `url`'s hoster at `now`: its limit for the hoster or
    /// its used-up traffic, whichever ends later; `None` when it is free.
    #[must_use]
    pub fn account_held_until(
        &self,
        account: AccountId,
        url: &Url,
        now: Timestamp,
    ) -> Option<Timestamp> {
        match hoster_of(url) {
            Some(host) => self.held_for_host(account, &host, now),
            None => self.traffic_holds.held_until(account, now),
        }
    }

    /// The first of `candidates` that is free for `url`'s hoster at `now`.
    #[must_use]
    pub fn pick_account(&self, candidates: &[AccountId], url: &Url, now: Timestamp) -> AccountPick {
        match hoster_of(url) {
            Some(host) => self.pick_for_host(candidates, &host, now),
            None => pick(candidates, |account| {
                self.traffic_holds.held_until(account, now)
            }),
        }
    }

    /// [`Self::account_held_until`] for a hoster already in its canonical form.
    fn held_for_host(&self, account: AccountId, host: &str, now: Timestamp) -> Option<Timestamp> {
        let pair = self.routing.holds.held_until(account, host, now);
        pair.max(self.traffic_holds.held_until(account, now))
    }

    /// [`Self::pick_account`] for a hoster already in its canonical form.
    fn pick_for_host(&self, candidates: &[AccountId], host: &str, now: Timestamp) -> AccountPick {
        pick(candidates, |account| self.held_for_host(account, host, now))
    }

    /// Holds the pair of `account` and `url`'s hoster when `failure` reports the account's
    /// limit for that hoster, or that it does not serve it (struck from its catalogue then);
    /// answers until when. `None`, and nothing held, for any other failure.
    pub fn hold_account_host(
        &self,
        account: AccountId,
        url: &Url,
        failure: &Failure,
        now: Timestamp,
    ) -> Option<Timestamp> {
        if !rd_core::is_host_hold(failure) {
            return None;
        }
        let host = hoster_of(url)?;
        let seconds = i64::try_from(rd_core::host_hold_seconds(failure)).unwrap_or(i64::MAX);
        let until = now + SignedDuration::from_secs(seconds);
        if rd_core::is_host_unsupported(failure) {
            hoster_catalogue::strike(account, &host);
        }
        self.routing.holds.hold(account, &host, until);
        if rd_core::is_login_throttled(failure) {
            self.routing.sign_ins.hold(account, &host, until);
        }
        tracing::info!(
            account_id = %account,
            host = %host,
            %until,
            code = failure.code.as_deref().unwrap_or_default(),
            "the account may not serve this hoster for now; its links go to the next account"
        );
        Some(until)
    }

    /// The queued files the last dispatch pass held back because every account that covers
    /// their hoster is held, with the hoster and when the first account is free again.
    #[must_use]
    pub fn account_waits(&self) -> HashMap<DownloadId, AccountWait> {
        lock(&self.routing.waits).clone()
    }

    /// Replaces the files the last pass held back for their accounts.
    pub(crate) fn settle_account_waits(&self, waits: HashMap<DownloadId, AccountWait>) {
        *lock(&self.routing.waits) = waits;
    }

    /// Whether `id` moved to another account since its last attempt; answered once.
    pub(crate) fn take_account_switch(&self, id: DownloadId) -> bool {
        lock(&self.routing.switched).remove(&id)
    }

    /// Asks in the background for the catalogues the cache lacks or holds for too long, one
    /// fetch per account at a time: the dispatch pass never waits for a resolver.
    fn warm_catalogues(&self, accounts: &[Account]) {
        for account in accounts.iter().filter(|account| account.enabled) {
            let id = account.id;
            if !hoster_catalogue::wants_fetch(id) || !hoster_catalogue::begin_fetch(id) {
                continue;
            }
            let resolvers = self.resolvers.clone();
            tokio::spawn(async move {
                hoster_catalogue::catalogue(&resolvers, id).await;
                hoster_catalogue::end_fetch(id);
            });
        }
    }

    /// Gives `file` the account it starts on in this pass; `false` when every account that
    /// covers its hoster is held, and the file waits (noted in `pass.waits`).
    ///
    /// A file keeps its account when it was named by hand, when nothing covers its hoster, and
    /// when it has bytes on disk and its account is free: a part-loaded file changes accounts
    /// only after its account's limit for the hoster.
    pub(crate) async fn route_account(
        &self,
        file: &mut DownloadFile,
        now: Timestamp,
        pass: &mut RoutePass,
    ) -> Result<bool> {
        if file.kind != DownloadKind::Http {
            return Ok(true);
        }
        let Some(raw_host) = file.source.host_str().map(rd_core::host_key) else {
            return Ok(true);
        };
        if pass.accounts.is_none() {
            pass.accounts = Some(self.database.list_accounts().await?);
        }
        let accounts = pass.accounts.as_deref().unwrap_or_default();
        if accounts.is_empty() {
            return Ok(true);
        }
        if pass.fixed.is_none() {
            pass.fixed = Some(self.database.fixed_account_downloads().await?);
        }
        if pass
            .fixed
            .as_ref()
            .is_some_and(|fixed| fixed.contains(&file.id))
        {
            let host = rd_core::canonical_host(&raw_host);
            let throttled = file
                .account_id
                .and_then(|account| self.routing.sign_ins.held_until(account, &host, now));
            if let Some(until) = throttled {
                pass.waits.insert(file.id, AccountWait { host, until });
            }
            return Ok(throttled.is_none());
        }
        if !pass.hosts.contains_key(&raw_host) {
            self.warm_catalogues(accounts);
            let hoster = rd_core::hoster_slug(&file.source);
            let candidates = self.covering_accounts(accounts, hoster.as_deref(), &file.source);
            let host = rd_core::canonical_host(&raw_host);
            pass.hosts.insert(raw_host.clone(), (host, candidates));
        }
        let Some((host, candidates)) = pass.hosts.get(&raw_host).cloned() else {
            return Ok(true);
        };
        if candidates.is_empty() {
            return Ok(true);
        }
        if file.committed_bytes.get() > 0
            && let Some(current) = file.account_id
            && candidates.contains(&current)
            && self.held_for_host(current, &host, now).is_none()
        {
            return Ok(true);
        }
        match self.pick_for_host(&candidates, &host, now) {
            AccountPick::Account(chosen) => {
                if file.account_id != Some(chosen) {
                    tracing::debug!(download_id = %file.id, account_id = %chosen, host = %host, "the download starts on another account");
                    *file = self.switch_account(file, chosen, None).await?;
                    // The switch may drop the pin the pass has read.
                    if let Some(pins) = pass.pins.as_mut() {
                        match self.database.resolver_pin(file.id).await? {
                            Some(pin) => pins.insert(file.id, pin),
                            None => pins.remove(&file.id),
                        };
                    }
                }
                Ok(true)
            }
            AccountPick::AllHeld { until } => {
                pass.waits.insert(file.id, AccountWait { host, until });
                Ok(false)
            }
            AccountPick::NoAccount => Ok(true),
        }
    }

    /// After a failed attempt: when `failure` is `file`'s account's limit for its hoster, holds
    /// the pair and moves the file to the next free account, queued at once — or, when every
    /// account that covers the hoster is held, lets it wait until the first is free. Neither
    /// counts an attempt. `false` when the failure is recorded the usual way: another failure,
    /// an account named by hand, or no other account for the hoster at all.
    pub(crate) async fn fail_over(&self, file: &DownloadFile, failure: &Failure) -> Result<bool> {
        let Some(account) = file.account_id else {
            return Ok(false);
        };
        let now = Timestamp::now();
        if self
            .hold_account_host(account, &file.source, failure, now)
            .is_none()
            || file.kind != DownloadKind::Http
            || self.database.download_account_fixed(file.id).await?
        {
            return Ok(false);
        }
        let accounts = self.database.list_accounts().await?;
        let hoster = rd_core::hoster_slug(&file.source);
        let candidates = self.covering_accounts(&accounts, hoster.as_deref(), &file.source);
        if !candidates.iter().any(|candidate| *candidate != account) {
            return Ok(false);
        }
        let (next, retry_at) = match self.pick_account(&candidates, &file.source, now) {
            AccountPick::Account(next) => (next, None),
            AccountPick::AllHeld { until } => (account, Some(until)),
            AccountPick::NoAccount => return Ok(false),
        };
        self.switch_account(file, next, Some((failure.clone(), retry_at)))
            .await?;
        tracing::info!(
            download_id = %file.id,
            from = %account,
            to = %next,
            waits_until = ?retry_at,
            "the download moved to the next account for its hoster"
        );
        Ok(true)
    }

    /// Writes the move and remembers it for the next attempt's look at the bytes on disk.
    async fn switch_account(
        &self,
        file: &DownloadFile,
        account: AccountId,
        after: Option<(Failure, Option<Timestamp>)>,
    ) -> Result<DownloadFile> {
        let switched = self
            .database
            .switch_download_account(file.id, account, after)
            .await?;
        if file.account_id != Some(account) {
            lock(&self.routing.switched).insert(file.id);
        }
        Ok(switched)
    }
}

#[cfg(test)]
#[path = "account_route_tests.rs"]
mod tests;
