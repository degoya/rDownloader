//! Which account a hoster link runs through (RD-1540-01, -02, -03): the order the accounts that
//! cover its hoster are tried in, and the first of them nothing holds.
//!
//! Pure, so the order and the holds are tested with a fixed clock; `account_route.rs` feeds it
//! the account list, the cached catalogues and the holds of the running scheduler.

use std::collections::{BTreeMap, HashMap};

use rd_core::{Account, AccountId, Timestamp};

/// What the choice found for a link.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AccountPick {
    /// The first account in order that nothing holds.
    Account(AccountId),
    /// Every account that covers the hoster is held; the earliest is free again at `until`.
    AllHeld { until: Timestamp },
    /// No account covers the hoster.
    NoAccount,
}

/// The enabled accounts that cover a link, in the order they are tried: the link's own
/// hoster's accounts first (`hoster`, a provider slug), then the accounts `host_order` names for
/// the hoster, in its order, then every other account `covers` admits, by `sort_order` (the
/// account list's order, RD-1540-02).
///
/// `covers` answers whether an account's cached hoster catalogue lists the link's hoster; an
/// account without one covers nothing but its own hoster.
pub(crate) fn ordered_candidates(
    accounts: &[Account],
    hoster: Option<&str>,
    host_order: &[AccountId],
    covers: impl Fn(&Account) -> bool,
) -> Vec<AccountId> {
    let own =
        |account: &Account| hoster.is_some_and(|slug| account.provider.eq_ignore_ascii_case(slug));
    let enabled = || accounts.iter().filter(|account| account.enabled);
    let mut ordered: Vec<AccountId> = enabled()
        .filter(|account| own(account))
        .map(|account| account.id)
        .collect();
    // The account list's order, set by hand (RD-1540-02); stable, so equal places keep the
    // order of `accounts`.
    let mut covering: Vec<&Account> = enabled()
        .filter(|account| !own(account) && covers(account))
        .collect();
    covering.sort_by_key(|account| account.sort_order);
    let covering: Vec<AccountId> = covering.into_iter().map(|account| account.id).collect();
    for id in host_order {
        if covering.contains(id) && !ordered.contains(id) {
            ordered.push(*id);
        }
    }
    for id in covering {
        if !ordered.contains(&id) {
            ordered.push(id);
        }
    }
    ordered
}

/// The per-hoster orders of the settings (`multihoster_host_order`, RD-1540-03), keyed by the
/// hoster's form holds key on: `canonical` turns a row's host into it (lower case, no `www.`, an
/// alias such as `rg.to` into the name its provider lists, `rapidgator.net`). Rows that end on
/// the same hoster are joined, the first one's accounts first; an account named twice counts
/// once, and an empty host is no row.
pub(crate) fn host_orders(
    raw: &BTreeMap<String, Vec<AccountId>>,
    canonical: impl Fn(&str) -> String,
) -> HashMap<String, Vec<AccountId>> {
    let mut orders: HashMap<String, Vec<AccountId>> = HashMap::new();
    for (host, accounts) in raw {
        let host = canonical(host.trim());
        if host.is_empty() {
            continue;
        }
        let row = orders.entry(host).or_default();
        for id in accounts {
            if !row.contains(id) {
                row.push(*id);
            }
        }
    }
    orders
}

/// The first of `candidates` that `held_until` does not hold, or the earliest end when it
/// holds them all.
pub(crate) fn pick(
    candidates: &[AccountId],
    held_until: impl Fn(AccountId) -> Option<Timestamp>,
) -> AccountPick {
    let mut earliest: Option<Timestamp> = None;
    for account in candidates {
        match held_until(*account) {
            None => return AccountPick::Account(*account),
            Some(until) => earliest = Some(earliest.map_or(until, |known| known.min(until))),
        }
    }
    earliest.map_or(AccountPick::NoAccount, |until| AccountPick::AllHeld {
        until,
    })
}

#[cfg(test)]
#[path = "account_choice_tests.rs"]
mod tests;
