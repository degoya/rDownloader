//! Which settings rebuild the session, and what the engine is said to support.

use rd_core::{ByteCount, TorrentSettings};

use super::{CAPABILITIES, SessionConfig, holds_port};

#[test]
fn only_construction_time_settings_force_a_rebuild() {
    let base = SessionConfig::from_settings(&TorrentSettings::default());
    let faster = SessionConfig::from_settings(&TorrentSettings {
        torrent_upload_limit_bytes_per_second: ByteCount::new(1_024).ok(),
        ..TorrentSettings::default()
    });
    // A rate limit is live-settable.
    assert!(!base.needs_rebuild(&faster));

    let other_port = SessionConfig::from_settings(&TorrentSettings {
        torrent_listen_port: Some(6_881),
        ..TorrentSettings::default()
    });
    assert!(base.needs_rebuild(&other_port));
}

/// RD-1240-28: switching sharing off with a fixed port built the new session beside the
/// old one, which still listened on that port; the bind failed and the old engine, sharing
/// on, kept running.
#[test]
fn a_rebuild_on_the_running_session_s_port_releases_it_first() {
    let fixed = SessionConfig::from_settings(&TorrentSettings {
        torrent_listen_port: Some(51_413),
        torrent_sharing_enabled: false,
        ..TorrentSettings::default()
    });
    assert!(holds_port(Some(51_413), &fixed));
    assert!(!holds_port(Some(6_881), &fixed));
    assert!(!holds_port(None, &fixed));
    let random = SessionConfig::from_settings(&TorrentSettings::default());
    assert!(!holds_port(Some(51_413), &random));
}

#[test]
fn an_unsupported_rate_limit_is_dropped_rather_than_truncated() {
    let huge = SessionConfig::from_settings(&TorrentSettings {
        torrent_upload_limit_bytes_per_second: ByteCount::new(u64::from(u32::MAX) + 1).ok(),
        ..TorrentSettings::default()
    });
    assert!(huge.upload_bps.is_none());
}

#[test]
fn the_capability_matrix_reports_the_known_engine_gaps() {
    // Through `supports` rather than the fields directly, so these stay real
    // assertions instead of constants the compiler folds away.
    let capabilities = CAPABILITIES;
    assert!(capabilities.supports("file_selection"));
    assert!(capabilities.priorities_emulated);
    for missing in [
        "sequential_download",
        "first_last_piece",
        "protocol_encryption",
        "per_class_proxy",
        "natpmp",
        "pcp",
        "web_seeds",
        "per_torrent_limits",
    ] {
        assert!(
            !capabilities.supports(missing),
            "{missing} is not supported"
        );
    }
}
