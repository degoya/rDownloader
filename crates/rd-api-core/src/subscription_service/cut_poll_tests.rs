//! A source with more entries than one poll reads (RD-1640-08): the run counts one more than the
//! limit, which is what the interface says "only the first 200" from.

use std::sync::{Arc, Mutex};

use rd_core::{MediaCandidate, MediaCandidateState, SubscriptionKind, Timestamp};
use rd_subscription::{
    ClaimedAddresses, FeedFetcher, FetchedFeed, MediaAdapter, RuleAdapter, SourceAdapter,
};
use url::Url;

use super::{indexer_poll_tests::indexer, tests::service_with};

const LIMIT: u32 = 200;

/// A listing the probe answers: `videos` entries, of a playlist that was cut or of a whole one.
struct Playlist {
    videos: u32,
    cut: bool,
}

#[async_trait::async_trait]
impl rd_media::MediaProbe for Playlist {
    async fn probe(
        &self,
        _url: &Url,
        _auth: rd_core::AuthProfileSelection,
        _guard: Option<&rd_http::AddressPolicy>,
    ) -> Result<Vec<MediaCandidate>, rd_core::Failure> {
        let limit = self.cut.then_some(LIMIT);
        Ok((0..self.videos)
            .map(|video| MediaCandidate {
                info: serde_json::from_value(serde_json::json!({
                    "title": format!("Video {video}"),
                    "page_url": format!("https://www.youtube.com/watch?v={video}"),
                    "video_id": format!("v{video}"),
                    "variants": [],
                    "selected": "best",
                    "playlist_limit": limit,
                }))
                .expect("media info"),
                state: MediaCandidateState::default(),
            })
            .collect())
    }
}

/// A board page with links to this many releases.
struct Board(u32);

#[async_trait::async_trait]
impl FeedFetcher for Board {
    async fn fetch(
        &self,
        _url: &Url,
        _etag: Option<&str>,
        _last_modified: Option<&str>,
    ) -> anyhow::Result<FetchedFeed> {
        let body = (0..self.0)
            .map(|release| format!("<a href=\"/release/{release}/\">Release {release}</a>"))
            .collect();
        Ok(FetchedFeed {
            body: Some(body),
            ..FetchedFeed::default()
        })
    }
}

struct EveryAddress;

impl ClaimedAddresses for EveryAddress {
    fn claims(&self, _url: &Url) -> bool {
        true
    }
}

/// The entries the run of one poll through `adapter` counts as found and as taken.
async fn counted(kind: SubscriptionKind, adapter: Arc<dyn SourceAdapter>) -> (u32, u32) {
    let directory = tempfile::tempdir().expect("tempdir");
    let start = Timestamp::from_ymd_hms(2030, 1, 15, 12, 0, 0).expect("time");
    let (service, database) =
        service_with(directory.path(), vec![adapter], Arc::new(Mutex::new(start))).await;
    let created = database
        .create_subscription(rd_db::NewSubscription {
            kind,
            every_release: true,
            url: "https://source.test/list".parse().expect("url"),
            ..indexer()
        })
        .await
        .expect("subscription");
    service.poll_now(created.id).await.expect("poll");
    let runs = database
        .subscription_runs(created.id, 1)
        .await
        .expect("runs");
    service.shutdown();
    let run = runs.first().expect("one run");
    assert_eq!(run.error, None);
    (run.found, run.accepted + run.skipped)
}

#[tokio::test]
async fn a_cut_playlist_counts_more_than_the_limit() {
    // Unavailable videos leave fewer entries than the limit, and the playlist is cut all the same.
    for (videos, cut, found) in [(200, true, 201), (196, true, 201), (200, false, 200)] {
        let adapter = MediaAdapter::new(Arc::new(Playlist { videos, cut }));
        assert_eq!(
            counted(SubscriptionKind::Media, Arc::new(adapter)).await,
            (found, videos),
            "{videos} videos, cut: {cut}"
        );
    }
}

#[tokio::test]
async fn a_cut_release_page_counts_more_than_the_limit() {
    for (links, found) in [(200, 200), (230, 201)] {
        let adapter = RuleAdapter::new(Arc::new(Board(links)), Arc::new(EveryAddress));
        assert_eq!(
            counted(SubscriptionKind::SiteRule, Arc::new(adapter)).await,
            (found, LIMIT),
            "{links} links"
        );
    }
}
