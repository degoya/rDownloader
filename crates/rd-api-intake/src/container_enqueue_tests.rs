//! Which links a hand-over with `enqueue` queues by itself (RD-1540-04).

use std::collections::HashSet;

use rd_core::{BatchId, CollectorPackageId, LinkCandidate, LinkFilterRuleId};

use super::online_links;

fn candidate(
    batch: BatchId,
    package: CollectorPackageId,
    state: &str,
    provider: Option<&str>,
) -> LinkCandidate {
    serde_json::from_value(serde_json::json!({
        "id": rd_core::CandidateId::new(),
        "batch_id": batch,
        "url": "https://files.example.com/release.bin",
        "state": state,
        "file_name": null,
        "size": null,
        "provider": provider,
        "category_id": null,
        "route": null,
        "error": null,
        "error_code": null,
        "package_id": package,
        "checked_at": null,
        "created_at": rd_core::Timestamp::now(),
    }))
    .expect("a candidate")
}

/// Online links of the hand-over go, by package; everything that needs a look stays: offline, a
/// link nothing here could download, an error, a page, a duplicate, a link a filter hid, a media link without a format
/// and every link of another hand-over in the same package.
#[test]
fn only_the_online_links_of_the_hand_over_are_taken() {
    let ours = BatchId::new();
    let earlier = BatchId::new();
    let (first, second) = (CollectorPackageId::new(), CollectorPackageId::new());
    let online = candidate(ours, first, "online", Some("direct_http"));
    let other_online = candidate(ours, second, "online", None);
    let mut hidden = candidate(ours, first, "online", None);
    hidden.hidden_by_filter = Some(LinkFilterRuleId::new());
    let mut candidates = vec![online.clone(), hidden, other_online.clone()];
    let mut without_source = candidate(ours, first, "unsupported", None);
    without_source.error_code = Some("collector.check_no_source".to_owned());
    candidates.push(without_source);
    for state in [
        "offline",
        "error",
        "unresolvable",
        "duplicate",
        "checking",
        "enqueued",
    ] {
        candidates.push(candidate(ours, first, state, None));
    }
    // A media link the check could not give a downloadable format.
    candidates.push(candidate(
        ours,
        first,
        "online",
        Some(rd_core::MEDIA_PROVIDER),
    ));
    // Somebody else's link, online, in the package this hand-over shares.
    candidates.push(candidate(earlier, first, "online", None));

    let taken = online_links(
        &candidates,
        &HashSet::from([ours]),
        LinkCandidate::goes_unasked,
    );

    assert_eq!(
        taken,
        vec![(first, vec![online.id]), (second, vec![other_online.id])]
    );
}

#[test]
fn a_hand_over_with_nothing_online_takes_nothing() {
    let ours = BatchId::new();
    let package = CollectorPackageId::new();
    let candidates = vec![
        candidate(ours, package, "offline", None),
        candidate(ours, package, "duplicate", None),
    ];
    assert!(
        online_links(
            &candidates,
            &HashSet::from([ours]),
            LinkCandidate::goes_unasked
        )
        .is_empty()
    );
}

/// RD-1640-02: a check that came to no conclusion says nothing against the link, so it goes along
/// as it always did, also behind a multihoster that cannot check.
#[test]
fn a_link_nobody_could_check_is_taken_along() {
    let ours = BatchId::new();
    let package = CollectorPackageId::new();
    let candidates: Vec<LinkCandidate> = [
        "collector.check_not_possible",
        "collector.check_unknown_no_account",
        "collector.check_inconclusive",
        "collector.check_accounts_held",
        "collector.check_interrupted",
    ]
    .into_iter()
    .map(|code| {
        let mut unknown = candidate(ours, package, "unsupported", None);
        unknown.error_code = Some(code.to_owned());
        unknown
    })
    .collect();

    let taken = online_links(
        &candidates,
        &HashSet::from([ours]),
        LinkCandidate::goes_unasked,
    );

    let ids = candidates.iter().map(|candidate| candidate.id).collect();
    assert_eq!(taken, vec![(package, ids)]);
}
