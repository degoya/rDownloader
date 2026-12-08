//! RD-1540-01/-02/-03 — the order the accounts that cover a hoster are tried in, and the first
//! of them nothing holds, against a fixed clock.

use std::collections::HashMap;

use rd_core::{Account, AccountId, SignedDuration, Timestamp};

use super::{AccountPick, host_orders, ordered_candidates, pick};

fn account(provider: &str) -> Account {
    Account {
        id: AccountId::new(),
        provider: provider.to_owned(),
        label: format!("{provider} account"),
        username: None,
        credential_mode: None,
        proxy_profile_id: None,
        enabled: true,
        has_secret: true,
        has_cookies: false,
        sort_order: 0,
    }
}

/// Every account's catalogue, as the cache would hold it.
fn catalogues(entries: &[(&Account, &[&str])]) -> HashMap<AccountId, Vec<String>> {
    entries
        .iter()
        .map(|(account, hosters)| {
            (
                account.id,
                hosters.iter().map(|hoster| (*hoster).to_owned()).collect(),
            )
        })
        .collect()
}

/// Whether `account`'s catalogue in `known` lists `link`'s hoster.
fn covers(known: &HashMap<AccountId, Vec<String>>, link: &str) -> impl Fn(&Account) -> bool {
    let link: url::Url = link.parse().expect("url");
    move |account: &Account| {
        known
            .get(&account.id)
            .is_some_and(|hosters| crate::hoster_catalogue::supports(hosters, &link))
    }
}

#[test]
fn the_hosters_own_account_comes_first_then_the_covering_ones_in_list_order() {
    let (alldebrid, own, realdebrid) = (
        account("alldebrid"),
        account("rapidgator"),
        account("realdebrid"),
    );
    let known = catalogues(&[
        (&alldebrid, &["rapidgator.net", "nitroflare.com"][..]),
        (&realdebrid, &["rapidgator.net"][..]),
    ]);
    let accounts = vec![alldebrid.clone(), own.clone(), realdebrid.clone()];
    let ordered = ordered_candidates(
        &accounts,
        Some("rapidgator"),
        &[],
        covers(&known, "https://rapidgator.net/file/abc"),
    );
    assert_eq!(ordered, vec![own.id, alldebrid.id, realdebrid.id]);

    let nitroflare = ordered_candidates(
        &accounts,
        Some("nitroflare"),
        &[],
        covers(&known, "https://nitroflare.com/view/abc"),
    );
    assert_eq!(nitroflare, vec![alldebrid.id], "only who covers it");
}

#[test]
fn a_disabled_account_and_one_without_a_catalogue_are_no_candidates() {
    let mut disabled = account("alldebrid");
    disabled.enabled = false;
    let unknown = account("realdebrid");
    let known = catalogues(&[(&disabled, &["rapidgator.net"][..])]);
    let ordered = ordered_candidates(
        &[disabled, unknown],
        None,
        &[],
        covers(&known, "https://rapidgator.net/file/abc"),
    );
    assert!(ordered.is_empty());
}

#[test]
fn the_first_free_account_wins_and_all_held_waits_for_the_earliest_end() {
    let now = Timestamp::now();
    let (first, second) = (AccountId::new(), AccountId::new());
    let soon = now + SignedDuration::from_mins(10);
    let later = now + SignedDuration::from_hours(1);
    assert_eq!(
        pick(&[first, second], |_| None),
        AccountPick::Account(first)
    );
    assert_eq!(
        pick(&[first, second], |id| (id == first).then_some(later)),
        AccountPick::Account(second),
        "the held first one is skipped"
    );
    assert_eq!(
        pick(&[first, second], |id| Some(if id == first {
            later
        } else {
            soon
        })),
        AccountPick::AllHeld { until: soon }
    );
    assert_eq!(pick(&[], |_| None), AccountPick::NoAccount);
}

/// RD-1540-02: the order set by hand decides which multihoster gets a link both cover.
#[test]
fn the_account_order_decides_which_multihoster_gets_the_link() {
    let (mut alldebrid, mut realdebrid) = (account("alldebrid"), account("realdebrid"));
    let known = catalogues(&[
        (&alldebrid, &["rapidgator.net"][..]),
        (&realdebrid, &["rapidgator.net"][..]),
    ]);
    let link = "https://rapidgator.net/file/abc";
    let first = |accounts: &[Account]| {
        let ordered = ordered_candidates(accounts, Some("rapidgator"), &[], covers(&known, link));
        pick(&ordered, |_| None)
    };

    // As the migration numbered them: by provider, AllDebrid first.
    (alldebrid.sort_order, realdebrid.sort_order) = (0, 1);
    assert_eq!(
        first(&[alldebrid.clone(), realdebrid.clone()]),
        AccountPick::Account(alldebrid.id),
        "without the change AllDebrid gets it"
    );

    // Real-Debrid moved up.
    (alldebrid.sort_order, realdebrid.sort_order) = (1, 0);
    assert_eq!(
        first(&[alldebrid.clone(), realdebrid.clone()]),
        AccountPick::Account(realdebrid.id),
        "Real-Debrid before AllDebrid gets it"
    );
}

/// RD-1540-02: the hoster's own account stays before every multihoster, wherever it stands.
#[test]
fn the_hosters_own_account_wins_whatever_its_place_in_the_order() {
    let (mut alldebrid, mut realdebrid, mut own) = (
        account("alldebrid"),
        account("realdebrid"),
        account("rapidgator"),
    );
    (realdebrid.sort_order, alldebrid.sort_order, own.sort_order) = (0, 1, 2);
    let known = catalogues(&[
        (&alldebrid, &["rapidgator.net"][..]),
        (&realdebrid, &["rapidgator.net"][..]),
    ]);
    let ordered = ordered_candidates(
        &[realdebrid.clone(), alldebrid.clone(), own.clone()],
        Some("rapidgator"),
        &[],
        covers(&known, "https://rapidgator.net/file/abc"),
    );
    assert_eq!(ordered, vec![own.id, realdebrid.id, alldebrid.id]);
}

/// RD-1540-03: a hoster's row comes before the general order, and only for that hoster.
#[test]
fn a_hosters_row_comes_before_the_general_order_and_only_for_it() {
    let (mut first, mut second) = (account("realdebrid"), account("alldebrid"));
    (first.sort_order, second.sort_order) = (0, 1);
    let known = catalogues(&[
        (&first, &["rapidgator.net", "nitroflare.com"][..]),
        (&second, &["rapidgator.net", "nitroflare.com"][..]),
    ]);
    let accounts = [first.clone(), second.clone()];
    let rows = host_orders(
        &std::collections::BTreeMap::from([(
            "rapidgator.net".to_owned(),
            vec![second.id, first.id],
        )]),
        |host| rd_core::canonical_host_with(host, &[]),
    );
    let starts_on = |link: &str, host: &str| {
        let row = rows.get(host).cloned().unwrap_or_default();
        pick(
            &ordered_candidates(&accounts, None, &row, covers(&known, link)),
            |_| None,
        )
    };

    assert_eq!(
        starts_on("https://rapidgator.net/file/abc", "rapidgator.net"),
        AccountPick::Account(second.id),
        "the row puts the second account first for rapidgator.net"
    );
    assert_eq!(
        starts_on("https://nitroflare.com/view/abc", "nitroflare.com"),
        AccountPick::Account(first.id),
        "a hoster without a row keeps the general order"
    );
}

/// RD-1540-03: a link to an alias of a hoster follows that hoster's row, whichever name the row
/// was saved under.
#[test]
fn a_link_to_an_alias_follows_the_hosters_row() {
    let aliases = [("rg.to".to_owned(), "rapidgator.net".to_owned())];
    let canonical = |host: &str| rd_core::canonical_host_with(host, &aliases);
    let (first, second) = (AccountId::new(), AccountId::new());
    for saved_as in ["rapidgator.net", "rg.to", "www.RapidGator.net"] {
        let rows = host_orders(
            &std::collections::BTreeMap::from([(saved_as.to_owned(), vec![second, first])]),
            canonical,
        );
        assert_eq!(
            rows.get(&canonical("rg.to")),
            Some(&vec![second, first]),
            "a row saved as {saved_as}"
        );
    }
}
