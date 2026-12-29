//! The selection rules, and the builders `package_clear` tests the same predicate with.

use super::*;

fn settings(delay_hours: u32, keep_failed: bool) -> SettingsResponse {
    SettingsResponse {
        auto_remove_finished: true,
        auto_remove_delay_hours: delay_hours,
        auto_remove_keep_failed: keep_failed,
        ..SettingsResponse::default()
    }
}

pub(crate) fn package(state: PackageState, completed_at: Option<Timestamp>) -> DownloadPackage {
    DownloadPackage {
        id: PackageId::new(),
        name: "Release".to_owned(),
        state,
        created_at: Timestamp::now(),
        destination: "/tmp".to_owned(),
        category_id: None,
        priority: rd_core::DownloadPriority::Normal,
        priority_chosen: false,
        position: 0,
        has_password: false,
        password: None,
        kind: rd_core::DownloadKind::Http,
        nzb_import_id: None,
        completed_at,
        postprocess_level: None,
        script: None,
        postprocess: rd_core::PostprocessStatus::default(),
        extraction_result: None,
        enrichment: Vec::new(),
        start_after: None,
        download_window: None,
    }
}

pub(crate) fn file(package_id: PackageId, state: DownloadState) -> DownloadFile {
    let now = Timestamp::now();
    DownloadFile {
        recording: None,
        id: rd_core::DownloadId::new(),
        package_id,
        source: "https://example.test/a.bin".parse().expect("url"),
        file_name: "a.bin".to_owned(),
        state,
        total_bytes: None,
        committed_bytes: rd_core::ByteCount::default(),
        retry_count: 0,
        next_retry_at: None,
        expected_checksum: None,
        computed_checksum: None,
        last_error: None,
        account_id: None,
        proxy_profile_id: None,
        remote_credential_id: None,
        mirror_group: None,
        auth_profile: rd_core::AuthProfileSelection::Auto,
        position: 0,
        kind: rd_core::DownloadKind::Http,
        nzb_file_id: None,
        recovery: false,
        media: None,
        enrichment: Vec::new(),
        created_at: now,
        updated_at: now,
    }
}

/// Whatever "keep failed" says: its archives wait for the unpack program (RD-1650-25).
#[test]
fn a_package_that_is_not_unpacked_is_never_due() {
    let now = Timestamp::now();
    let mut waiting = package(
        PackageState::Completed,
        Some(now - SignedDuration::from_hours(48)),
    );
    waiting.extraction_result = Some(rd_core::ExtractionResult::NotUnpacked);
    let downloads = vec![file(waiting.id, DownloadState::Completed)];
    for keep_failed in [true, false] {
        let due = due_packages(
            std::slice::from_ref(&waiting),
            &downloads,
            &HashSet::new(),
            &settings(1, keep_failed),
            now,
        );
        assert!(due.is_empty(), "keep_failed={keep_failed}");
    }
}

#[test]
fn a_package_waits_out_the_delay() {
    let now = Timestamp::now();
    let fresh = package(
        PackageState::Completed,
        Some(now - SignedDuration::from_hours(1)),
    );
    let stale = package(
        PackageState::Completed,
        Some(now - SignedDuration::from_hours(25)),
    );
    let packages = vec![fresh, stale.clone()];

    let due = due_packages(&packages, &[], &HashSet::new(), &settings(24, true), now);

    assert_eq!(due, vec![stale.id], "only the one past the delay");
}

#[test]
fn an_unfinished_package_is_never_due() {
    let now = Timestamp::now();
    let packages = vec![package(
        PackageState::Downloading,
        Some(now - SignedDuration::from_hours(48)),
    )];

    let due = due_packages(&packages, &[], &HashSet::new(), &settings(1, true), now);

    assert!(due.is_empty(), "a package that is not finished stays");
}

#[test]
fn a_package_without_a_finish_time_is_left_alone() {
    let now = Timestamp::now();
    let packages = vec![package(PackageState::Completed, None)];

    let due = due_packages(&packages, &[], &HashSet::new(), &settings(1, true), now);

    assert!(due.is_empty(), "nothing to measure the delay against");
}

#[test]
fn a_failed_file_keeps_its_package_unless_that_is_switched_off() {
    let now = Timestamp::now();
    let package = package(
        PackageState::Completed,
        Some(now - SignedDuration::from_hours(4)),
    );
    let downloads = vec![
        file(package.id, DownloadState::Completed),
        file(package.id, DownloadState::Failed),
    ];
    let packages = vec![package.clone()];

    let kept = due_packages(
        &packages,
        &downloads,
        &HashSet::new(),
        &settings(1, true),
        now,
    );
    assert!(kept.is_empty(), "the failed file is a loose end");

    let removed = due_packages(
        &packages,
        &downloads,
        &HashSet::new(),
        &settings(1, false),
        now,
    );
    assert_eq!(
        removed,
        vec![package.id],
        "unless the setting says otherwise"
    );
}

#[test]
fn a_seeding_torrent_is_never_removed() {
    let now = Timestamp::now();
    let package = package(
        PackageState::Completed,
        Some(now - SignedDuration::from_hours(4)),
    );
    let downloads = vec![file(package.id, DownloadState::Seeding)];
    let packages = vec![package];

    // Even with the loose-end rule switched off: seeding is work in progress, not a remnant.
    let due = due_packages(
        &packages,
        &downloads,
        &HashSet::new(),
        &settings(1, false),
        now,
    );

    assert!(due.is_empty());
}

#[test]
fn a_package_still_being_unpacked_waits() {
    let now = Timestamp::now();
    let package = package(
        PackageState::Completed,
        Some(now - SignedDuration::from_hours(4)),
    );
    let pending = HashSet::from([package.id]);
    let packages = vec![package];

    let due = due_packages(&packages, &[], &pending, &settings(1, true), now);

    assert!(due.is_empty());
}

#[test]
fn one_running_member_outranks_any_number_of_finished_ones() {
    let id = PackageId::new();
    let downloads = vec![
        file(id, DownloadState::Completed),
        file(id, DownloadState::Downloading),
        file(id, DownloadState::Completed),
    ];

    assert_eq!(package_progress(&downloads, id), PackageProgress::Running);
    assert!(package_progress(&downloads, id).blocking_code().is_some());
    assert_eq!(
        package_progress(&downloads, id).blocking_code(),
        Some("package.members_active")
    );
}

#[test]
fn a_waiting_member_blocks_just_as_a_running_one_does() {
    let id = PackageId::new();
    for state in [
        DownloadState::Queued,
        DownloadState::RetryWait,
        DownloadState::Paused,
    ] {
        let downloads = vec![file(id, DownloadState::Completed), file(id, state)];

        assert_eq!(
            package_progress(&downloads, id),
            PackageProgress::Waiting,
            "{state:?} is work that has not happened yet"
        );
        assert_eq!(
            package_progress(&downloads, id).blocking_code(),
            Some("package.members_active")
        );
    }
}

#[test]
fn a_skipped_mirror_still_counts_as_finished() {
    let id = PackageId::new();
    let downloads = vec![
        file(id, DownloadState::Completed),
        file(id, DownloadState::Skipped),
    ];

    assert_eq!(package_progress(&downloads, id), PackageProgress::Finished);
    assert_eq!(package_progress(&downloads, id).blocking_code(), None);
}

#[test]
fn a_failed_member_settles_the_package_without_finishing_it() {
    let id = PackageId::new();
    let downloads = vec![
        file(id, DownloadState::Completed),
        file(id, DownloadState::Failed),
    ];

    assert_eq!(
        package_progress(&downloads, id),
        PackageProgress::Unfinished
    );
    assert!(package_progress(&downloads, id).blocking_code().is_none());
}

#[test]
fn seeding_blocks_with_a_code_of_its_own() {
    let id = PackageId::new();
    let downloads = vec![file(id, DownloadState::Seeding)];

    assert_eq!(package_progress(&downloads, id), PackageProgress::Seeding);
    assert_eq!(
        package_progress(&downloads, id).blocking_code(),
        Some("package.members_seeding")
    );
}

#[test]
fn the_members_of_other_packages_do_not_count() {
    let id = PackageId::new();
    let downloads = vec![
        file(id, DownloadState::Completed),
        file(PackageId::new(), DownloadState::Downloading),
    ];

    assert_eq!(package_progress(&downloads, id), PackageProgress::Finished);
}

/// Without a delay a finished package is due at once, also when the clock was set back since it
/// finished; what still runs or waits keeps it all the same (RD-1730-05).
#[test]
fn without_a_delay_a_finished_package_is_due_at_once() {
    let now = Timestamp::now();
    let finished = package(PackageState::Completed, Some(now));
    let ahead = package(
        PackageState::Completed,
        Some(now + SignedDuration::from_hours(2)),
    );
    let seeding = package(PackageState::Completed, Some(now));
    let unpacking = package(PackageState::Completed, Some(now));
    let packages = vec![
        finished.clone(),
        ahead.clone(),
        seeding.clone(),
        unpacking.clone(),
    ];
    let downloads = vec![
        file(finished.id, DownloadState::Completed),
        file(ahead.id, DownloadState::Completed),
        file(seeding.id, DownloadState::Seeding),
        file(unpacking.id, DownloadState::Completed),
    ];

    let due = due_packages(
        &packages,
        &downloads,
        &HashSet::from([unpacking.id]),
        &settings(0, true),
        now,
    );
    assert_eq!(due, vec![finished.id, ahead.id]);
}
