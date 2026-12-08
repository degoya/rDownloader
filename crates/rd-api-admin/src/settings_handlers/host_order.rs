//! The order per hoster of the settings document (`multihoster_host_order`, RD-1540-03): which
//! accounts a hoster's links are offered to first.
//!
//! Stored in the form the scheduler reads: each host as holds key on (lower case, no `www.`, an
//! alias such as `rg.to` as the hoster its provider lists, `rapidgator.net`), rows that end on
//! the same hoster joined, each account once, empty rows dropped. A change names only accounts
//! that exist; an account deleted since a row was saved drops out of it without holding up the
//! rest of the document.

use std::collections::{BTreeMap, HashSet};

use rd_core::AccountId;

use crate::{ApiError, AppState};

type HostOrder = BTreeMap<String, Vec<AccountId>>;

/// Settles `order` against the accounts there are. `strict` refuses an empty host and an id no
/// account has, unless `kept` (the rows stored before) already named it; without it both drop.
pub(super) async fn settle_host_order(
    state: &AppState,
    kept: Option<&HostOrder>,
    strict: bool,
    order: &mut HostOrder,
) -> Result<(), ApiError> {
    if order.is_empty() {
        return Ok(());
    }
    let known: HashSet<AccountId> = state
        .database
        .list_accounts()
        .await?
        .into_iter()
        .map(|account| account.id)
        .collect();
    *order = settled(order, &known, kept, strict, rd_core::canonical_host)?;
    Ok(())
}

/// [`settle_host_order`] once the accounts are known; `canonical` is the host form.
fn settled(
    order: &HostOrder,
    known: &HashSet<AccountId>,
    kept: Option<&HostOrder>,
    strict: bool,
    canonical: impl Fn(&str) -> String,
) -> Result<HostOrder, ApiError> {
    let was_kept =
        |id: &AccountId| kept.is_some_and(|kept| kept.values().any(|ids| ids.contains(id)));
    let mut settled = HostOrder::new();
    for (host, accounts) in order {
        let key = canonical(host.trim());
        if key.is_empty() {
            if strict {
                return Err(ApiError::bad_request(
                    "settings.host_order_host_empty",
                    "A row of multihoster_host_order names no host",
                ));
            }
            continue;
        }
        let row = settled.entry(key.clone()).or_default();
        for id in accounts {
            if row.contains(id) {
                continue;
            }
            if known.contains(id) {
                row.push(*id);
            } else if strict && !was_kept(id) {
                return Err(ApiError::bad_request(
                    "settings.host_order_account_unknown",
                    "A row of multihoster_host_order names an account that does not exist",
                )
                .with_param("host", &key)
                .with_param("account_id", id));
            }
        }
    }
    settled.retain(|_, row| !row.is_empty());
    Ok(settled)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn aliases(host: &str) -> String {
        rd_core::canonical_host_with(host, &[("rg.to".to_owned(), "rapidgator.net".to_owned())])
    }

    fn order(rows: &[(&str, &[AccountId])]) -> HostOrder {
        rows.iter()
            .map(|(host, ids)| ((*host).to_owned(), ids.to_vec()))
            .collect()
    }

    #[test]
    fn hosts_are_stored_as_the_hoster_and_an_alias_joins_its_row() {
        let (first, second) = (AccountId::new(), AccountId::new());
        let known = HashSet::from([first, second]);
        let stored = settled(
            &order(&[
                ("WWW.Rapidgator.net", &[second]),
                ("rg.to", &[second, first]),
            ]),
            &known,
            None,
            true,
            aliases,
        )
        .expect("settled");
        assert_eq!(stored, order(&[("rapidgator.net", &[second, first])]));
    }

    #[test]
    fn an_unknown_account_or_an_empty_host_is_refused() {
        let known = HashSet::from([AccountId::new()]);
        let unknown = settled(
            &order(&[("rapidgator.net", &[AccountId::new()])]),
            &known,
            None,
            true,
            aliases,
        )
        .expect_err("unknown account");
        assert_eq!(unknown.code(), "settings.host_order_account_unknown");
        let empty =
            settled(&order(&[(" ", &[])]), &known, None, true, aliases).expect_err("empty host");
        assert_eq!(empty.code(), "settings.host_order_host_empty");
    }

    #[test]
    fn an_account_deleted_since_drops_out_of_its_row() {
        let (kept, gone) = (AccountId::new(), AccountId::new());
        let before = order(&[("rapidgator.net", &[gone, kept])]);
        let stored = settled(
            &before,
            &HashSet::from([kept]),
            Some(&before),
            true,
            aliases,
        )
        .expect("settled");
        assert_eq!(stored, order(&[("rapidgator.net", &[kept])]));
        let emptied =
            settled(&before, &HashSet::new(), Some(&before), true, aliases).expect("settled");
        assert!(emptied.is_empty(), "a row without an account is no row");
    }
}
