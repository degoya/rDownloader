use std::collections::HashSet;

use super::queue_overview;
use rd_api_core::dto::{QueueOverview, QueueStateCounts};
use rd_core::{ByteCount, DownloadState, PackageId};
use rd_db::QueueRow;

const GIB: u64 = 1024 * 1024 * 1024;

fn row(package_id: PackageId, state: DownloadState, committed: u64, total: u64) -> QueueRow {
    QueueRow {
        figures: crate::download_handlers::tests::file(state, committed, Some(total)),
        package_id,
        recovery: false,
        mirror_group: None,
    }
}

fn overview(rows: &[QueueRow]) -> QueueOverview {
    queue_overview(rows, &HashSet::new())
}

fn bytes(value: u64) -> Option<ByteCount> {
    ByteCount::new(value).ok()
}

/// The report: four packages, two loading and two waiting, were shown as "waiting 4, active 2,
/// finished 2", and the recovery volumes held back stood in "of 18.6 GiB" but not in what was left.
#[test]
fn a_package_counts_once_and_held_back_volumes_are_not_wanted() {
    let (one, two) = (PackageId::new(), PackageId::new());
    let mut rows = vec![
        row(one, DownloadState::Downloading, GIB, 4 * GIB),
        row(one, DownloadState::Completed, GIB, GIB),
        row(two, DownloadState::Downloading, GIB, 4 * GIB),
        row(two, DownloadState::Completed, GIB, GIB),
        row(PackageId::new(), DownloadState::Queued, 0, GIB),
        row(PackageId::new(), DownloadState::Queued, 0, GIB),
    ];
    for _ in 0..9 {
        let mut volume = row(one, DownloadState::Skipped, 0, GIB);
        volume.recovery = true;
        rows.push(volume);
    }

    let seen = overview(&rows);

    assert_eq!(
        seen.packages,
        QueueStateCounts {
            active: 2,
            queued: 2,
            ..Default::default()
        }
    );
    assert_eq!(
        seen.files,
        QueueStateCounts {
            active: 2,
            queued: 2,
            completed: 2,
            ..Default::default()
        }
    );
    assert_eq!(seen.held_back_files, 9);
    assert_eq!(Some(seen.committed_bytes), bytes(4 * GIB));
    assert_eq!(seen.remaining_bytes, bytes(8 * GIB));
    assert_eq!(seen.total_bytes, bytes(12 * GIB));
}

#[test]
fn a_held_back_volume_counts_from_the_moment_it_is_asked_for() {
    let package = PackageId::new();
    let mut volume = row(package, DownloadState::Skipped, 0, 100);
    volume.recovery = true;
    let mut rows = vec![row(package, DownloadState::Completed, 900, 900), volume];
    let before = overview(&rows);
    assert_eq!(before.total_bytes, bytes(900));
    assert_eq!(before.packages.completed, 1);

    rows[1].figures.state = DownloadState::Queued;
    let after = overview(&rows);

    assert_eq!(after.total_bytes, bytes(1_000));
    assert_eq!(after.remaining_bytes, bytes(100));
    assert_eq!(after.held_back_files, 0);
    assert_eq!(after.packages.queued, 1);
    assert_eq!(after.packages.completed, 0);
}

/// Active before waiting before paused before blocked before failed before seeding before done,
/// whatever the order of the rows.
#[test]
fn the_first_state_in_the_order_is_the_packages() {
    let order = [
        DownloadState::Verifying,
        DownloadState::RetryWait,
        DownloadState::Paused,
        DownloadState::Blocked,
        DownloadState::Cancelled,
        DownloadState::Seeding,
        DownloadState::Completed,
    ];
    let count = |seen: QueueStateCounts| {
        [
            seen.active,
            seen.queued,
            seen.paused,
            seen.blocked,
            seen.failed,
            seen.seeding,
            seen.completed,
        ]
    };
    for first in 0..order.len() {
        let package = PackageId::new();
        let rows: Vec<QueueRow> = order[first..]
            .iter()
            .rev()
            .map(|state| row(package, *state, 0, 1))
            .collect();
        let mut expected = [0; 7];
        expected[first] = 1;
        assert_eq!(
            count(overview(&rows).packages),
            expected,
            "{:?}",
            order[first]
        );
    }
}

/// Every state is in exactly one figure, so nothing leaves the cards unseen.
#[test]
fn no_state_disappears() {
    for state in DownloadState::ALL {
        let seen = overview(&[row(PackageId::new(), state, 0, 1)]);
        let sum = |counts: QueueStateCounts| {
            counts.active
                + counts.queued
                + counts.paused
                + counts.blocked
                + counts.failed
                + counts.seeding
                + counts.completed
        };
        assert_eq!(sum(seen.packages), 1, "{state:?}");
        assert_eq!(sum(seen.files) + seen.held_back_files, 1, "{state:?}");
    }
}

#[test]
fn an_unknown_size_leaves_the_total_open() {
    let package = PackageId::new();
    let mut unknown = row(package, DownloadState::Queued, 0, 1);
    unknown.figures.total_bytes = None;
    let mut rows = vec![row(package, DownloadState::Downloading, 5, 10), unknown];
    let seen = overview(&rows);
    assert_eq!(seen.total_bytes, None);
    assert_eq!(seen.remaining_bytes, None);
    assert_eq!(Some(seen.committed_bytes), bytes(5));

    // Once it is there its size is what arrived.
    rows[1].figures.state = DownloadState::Completed;
    rows[1].figures.committed_bytes = ByteCount::new(7).expect("size");
    let seen = overview(&rows);
    assert_eq!(seen.total_bytes, bytes(17));
    assert_eq!(seen.remaining_bytes, bytes(5));
}

#[test]
fn a_failed_recovery_volume_matters_only_while_the_payload_is_short() {
    let package = PackageId::new();
    let mut volume = row(package, DownloadState::Failed, 0, 100);
    volume.recovery = true;
    let mut rows = vec![row(package, DownloadState::Completed, 900, 900), volume];
    let seen = overview(&rows);
    assert_eq!(seen.packages.completed, 1);
    assert_eq!(seen.files.failed, 0);
    assert_eq!(seen.total_bytes, bytes(900));

    rows[0].figures.state = DownloadState::Failed;
    let seen = overview(&rows);
    assert_eq!(seen.packages.failed, 1);
    assert_eq!(seen.files.failed, 2);
}

/// Two links to one file: the one that gave up is an error, but its bytes come through the other.
#[test]
fn a_failed_mirror_is_not_owed_twice() {
    let package = PackageId::new();
    let mut failed = row(package, DownloadState::Failed, 0, 100);
    failed.mirror_group = Some("group".to_owned());
    let mut other = row(package, DownloadState::Downloading, 40, 100);
    other.mirror_group = Some("group".to_owned());
    let mut rows = vec![failed, other];
    let seen = overview(&rows);
    assert_eq!(seen.files.failed, 1);
    assert_eq!(seen.total_bytes, bytes(100));
    assert_eq!(seen.remaining_bytes, bytes(60));

    // With nobody left to bring it, the file is missing and counts as missing.
    rows[1].figures.state = DownloadState::Cancelled;
    assert_eq!(overview(&rows).remaining_bytes, bytes(100));
}

#[test]
fn what_a_reconnect_paused_is_waiting() {
    let paused = row(PackageId::new(), DownloadState::Paused, 0, 1);
    let held = HashSet::from([paused.figures.id]);
    let seen = queue_overview(&[paused], &held);
    assert_eq!(seen.packages.queued, 1);
    assert_eq!(seen.packages.paused, 0);
}
