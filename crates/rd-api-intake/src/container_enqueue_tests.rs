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

/// Online links of the hand-over go, by package; everything that needs a look stays: offline,
/// unsupported, an error, a page, a duplicate, a link a filter hid, a media link without a format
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
    for state in [
        "offline",
        "unsupported",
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

    let taken = online_links(&candidates, &HashSet::from([ours]));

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
    assert!(online_links(&candidates, &HashSet::from([ours])).is_empty());
}
