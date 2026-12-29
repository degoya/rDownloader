//! What the torrent engine is given of the limits every other transfer keeps (RD-1730-09).

use rd_core::DownloadKind;
use rd_limits::LimitScope;

use super::BandwidthService;

#[tokio::test]
async fn torrents_keep_the_strictest_download_limit() {
    let service = BandwidthService::new();
    assert_eq!(service.torrent_rates().await, (None, None));

    // Set by hand, without any profile: the case that was left out.
    service.limits.set_manual_limit(Some(3_000));
    assert_eq!(service.torrent_rates().await.0, Some(3_000));

    service.limits.apply(Some(2_000), &[]);
    assert_eq!(service.torrent_rates().await.0, Some(2_000), "the profile");

    let torrents = LimitScope::Protocol(DownloadKind::Torrent);
    let usenet = LimitScope::Protocol(DownloadKind::Usenet);
    service
        .limits
        .apply(Some(2_000), &[(torrents, 1_000), (usenet, 10)]);
    assert_eq!(service.torrent_rates().await.0, Some(1_000), "its protocol");

    service.limits.apply(None, &[]);
    service.limits.set_manual_limit(None);
    assert_eq!(service.torrent_rates().await, (None, None));
}
