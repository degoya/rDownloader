//! A playlist address becomes one candidate per video (RD-1240-37), each knowing the playlist's
//! title (RD-1250-03).

use crate::select::MediaCapabilities;

/// `yt-dlp -J --flat-playlist --no-playlist --playlist-end 200` against a YouTube playlist,
/// 2026.08.19, trimmed to four entries; the two stand-ins are from another list's listing.
const FLAT_PLAYLIST: &str = r#"{
  "_type": "playlist",
  "id": "PLa1F2ddGya_-UvuAqHAksYnB0qL9yWDO6",
  "title": "Blender Fundamentals 2.8",
  "uploader": "Blender",
  "webpage_url": "https://www.youtube.com/playlist?list=PLa1F2ddGya_-UvuAqHAksYnB0qL9yWDO6",
  "extractor": "youtube:tab",
  "playlist_count": 43,
  "entries": [
    {"_type": "url", "ie_key": "Youtube", "id": "MF1qEhBSfq4",
     "url": "https://www.youtube.com/watch?v=MF1qEhBSfq4",
     "title": "First Steps - Blender 2.80 Fundamentals", "duration": 59, "uploader": "Blender",
     "thumbnails": [{"url": "https://i.ytimg.com/vi/MF1qEhBSfq4/hqdefault.jpg", "height": 94, "width": 168}]},
    {"_type": "url", "ie_key": "Youtube", "id": "Xh_SGzJgauM",
     "url": "https://www.youtube.com/watch?v=Xh_SGzJgauM",
     "title": "[Private video]", "duration": null, "uploader": null,
     "thumbnails": [{"url": "https://i.ytimg.com/img/no_thumbnail.jpg", "height": 90, "width": 120}]},
    {"_type": "url", "ie_key": "Youtube", "id": "ILqOWe3zAbk",
     "url": "https://www.youtube.com/watch?v=ILqOWe3zAbk",
     "title": "Viewport Navigation - Blender 2.80 Fundamentals", "duration": 222, "uploader": "Blender",
     "thumbnails": [{"url": "https://i.ytimg.com/vi/ILqOWe3zAbk/hqdefault.jpg", "height": 94, "width": 168}]},
    {"_type": "url", "ie_key": "Youtube", "id": "jQU_UhBWZFk",
     "url": "https://www.youtube.com/watch?v=jQU_UhBWZFk",
     "title": "[Deleted video]", "duration": null, "uploader": null,
     "thumbnails": [{"url": "https://i.ytimg.com/img/no_thumbnail.jpg", "height": 90, "width": 120}]}
  ]
}"#;

fn probed() -> url::Url {
    "https://www.youtube.com/playlist?list=PLa1F2ddGya_-UvuAqHAksYnB0qL9yWDO6"
        .parse()
        .expect("url")
}

#[test]
fn a_flat_youtube_listing_becomes_one_candidate_per_available_video() {
    let metadata: super::Metadata = serde_json::from_str(FLAT_PLAYLIST).expect("metadata");
    let candidates = super::candidates(metadata, &probed(), "best", MediaCapabilities::complete())
        .expect("candidates");
    let pages: Vec<&str> = candidates
        .iter()
        .map(|candidate| candidate.info.page_url.as_str())
        .collect();
    assert_eq!(
        pages,
        [
            "https://www.youtube.com/watch?v=MF1qEhBSfq4",
            "https://www.youtube.com/watch?v=ILqOWe3zAbk",
        ],
        "the private and the deleted stand-in are never offered"
    );
    let first = &candidates[0].info;
    assert_eq!(first.title, "First Steps - Blender 2.80 Fundamentals");
    assert_eq!(first.duration_seconds, Some(59));
    assert_eq!(first.video_id.as_deref(), Some("MF1qEhBSfq4"));
    assert_eq!(
        first.thumbnail.as_deref(),
        Some("https://i.ytimg.com/vi/MF1qEhBSfq4/hqdefault.jpg")
    );
    assert!(
        first.selection().is_some(),
        "a flat entry still carries a selection (RD-120-50)"
    );
    // What the LinkGrabber names the package after, on every entry rather than "youtube.com".
    assert!(
        candidates.iter().all(|candidate| {
            candidate.info.playlist_title.as_deref() == Some("Blender Fundamentals 2.8")
        }),
        "every entry names its playlist"
    );
}

/// A listing without a title (a channel's tab can come without one) is named after its
/// channel, and a blank title counts as none.
#[test]
fn a_playlist_without_a_title_is_named_after_its_channel() {
    let metadata: super::Metadata = serde_json::from_value(serde_json::json!({
        "_type": "playlist",
        "title": "  ",
        "channel": "Blender",
        "uploader": "Blender Studio",
        "entries": [
            {"id": "a", "url": "https://www.youtube.com/watch?v=a", "title": "One", "duration": 12},
        ],
    }))
    .expect("metadata");
    let candidates = super::candidates(metadata, &probed(), "best", MediaCapabilities::complete())
        .expect("candidates");
    assert_eq!(
        candidates[0].info.playlist_title.as_deref(),
        Some("Blender")
    );
}

#[test]
fn a_listing_of_stand_ins_only_is_an_empty_playlist() {
    let metadata: super::Metadata = serde_json::from_value(serde_json::json!({
        "_type": "playlist",
        "title": "Gone",
        "entries": [
            {"_type": "url", "id": "Xh_SGzJgauM", "url": "https://www.youtube.com/watch?v=Xh_SGzJgauM",
             "title": "[Private video]", "duration": null},
        ],
    }))
    .expect("metadata");
    let failure = super::candidates(metadata, &probed(), "best", MediaCapabilities::complete())
        .expect_err("nothing to offer");
    assert_eq!(failure.code.as_deref(), Some("media.playlist_empty"));
}

/// A video that happens to be titled like a stand-in but has a length is a real video.
#[test]
fn only_a_stand_in_without_a_length_is_skipped() {
    let metadata: super::Metadata = serde_json::from_value(serde_json::json!({
        "_type": "playlist",
        "entries": [
            {"id": "a", "url": "https://www.youtube.com/watch?v=a", "title": "[Private video]", "duration": 12},
        ],
    }))
    .expect("metadata");
    let candidates = super::candidates(metadata, &probed(), "best", MediaCapabilities::complete())
        .expect("candidates");
    assert_eq!(candidates.len(), 1);
}

#[test]
fn a_single_page_stays_one_candidate() {
    let metadata: super::Metadata = serde_json::from_value(serde_json::json!({
        "_type": "video",
        "id": "MF1qEhBSfq4",
        "title": "First Steps - Blender 2.80 Fundamentals",
        "webpage_url": "https://www.youtube.com/watch?v=MF1qEhBSfq4",
        "formats": [],
    }))
    .expect("metadata");
    let probed: url::Url = "https://www.youtube.com/watch?v=MF1qEhBSfq4"
        .parse()
        .expect("url");
    let candidates = super::candidates(metadata, &probed, "best", MediaCapabilities::complete())
        .expect("candidates");
    assert_eq!(candidates.len(), 1);
    assert_eq!(candidates[0].info.page_url, probed);
    assert_eq!(
        candidates[0].info.playlist_title, None,
        "a single page belongs to no playlist"
    );
}

/// A listing of `listed` videos of which `unavailable` are stand-ins, from a playlist that
/// states `count` entries; answers how many are offered and the limit the entries name.
///
/// The limit is read from the serialised entry, as the interface gets it.
fn offered(listed: usize, unavailable: usize, count: Option<usize>) -> (usize, serde_json::Value) {
    let entries: Vec<serde_json::Value> = (0..listed)
        .map(|index| {
            if index < unavailable {
                serde_json::json!({"id": format!("v{index}"), "title": "[Private video]"})
            } else {
                serde_json::json!({"id": format!("v{index}"), "title": "Video", "duration": 10})
            }
        })
        .collect();
    let metadata: super::Metadata = serde_json::from_value(serde_json::json!({
        "_type": "playlist",
        "title": "Long",
        "playlist_count": count,
        "entries": entries,
    }))
    .expect("metadata");
    let candidates = super::candidates(metadata, &probed(), "best", MediaCapabilities::complete())
        .expect("candidates");
    let limits: Vec<serde_json::Value> = candidates
        .iter()
        .map(|candidate| {
            serde_json::to_value(&candidate.info)
                .expect("json")
                .get("playlist_limit")
                .cloned()
                .unwrap_or_default()
        })
        .collect();
    assert!(
        limits.iter().all(|limit| *limit == limits[0]),
        "every entry says the same, whichever of them stays in the list"
    );
    (candidates.len(), limits[0].clone())
}

/// RD-1630-07: a playlist longer than the limit says on its entries that it was cut.
#[test]
fn a_playlist_beyond_the_limit_says_it_was_cut() {
    let limit = serde_json::json!(super::MAX_PLAYLIST_ENTRIES);
    let max = super::MAX_PLAYLIST_ENTRIES;
    assert_eq!(offered(max + 1, 0, None), (max, limit.clone()));
    assert_eq!(
        offered(max + 1, 1, None),
        (max, limit),
        "the entries after the listed ones are unknown"
    );
}

#[test]
fn a_playlist_within_the_limit_says_nothing() {
    let max = super::MAX_PLAYLIST_ENTRIES;
    assert_eq!(offered(3, 0, Some(3)), (3, serde_json::Value::Null));
    assert_eq!(offered(max, 0, None), (max, serde_json::Value::Null));
    assert_eq!(
        offered(max + 1, 1, Some(max + 1)),
        (max, serde_json::Value::Null),
        "one of the listed is unavailable, and nothing comes after them"
    );
}

/// RD-1630-07: the listing yt-dlp is asked for is long enough to tell a cut playlist from one
/// that ends exactly at the limit.
#[cfg(unix)]
#[tokio::test]
async fn the_probe_of_a_long_playlist_says_it_was_cut() {
    use super::MediaProbe as _;

    let fixture = std::path::PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").expect("dir"))
        .join("tests/fixtures/fake-yt-dlp.sh")
        .to_string_lossy()
        .into_owned();
    let settings = std::sync::Arc::new(tokio::sync::RwLock::new(rd_core::MediaSettings {
        media_ytdlp_executable: Some(fixture.clone()),
        media_ffmpeg_executable: Some(fixture),
        ..rd_core::MediaSettings::default()
    }));
    let candidates = super::YtDlpProbe::new(settings)
        .probe(
            &"https://www.youtube.com/playlist?list=PLlong"
                .parse()
                .expect("url"),
            rd_core::AuthProfileSelection::Auto,
            None,
        )
        .await
        .expect("probe");
    assert_eq!(candidates.len(), super::MAX_PLAYLIST_ENTRIES);
    let last = serde_json::to_value(&candidates[candidates.len() - 1].info).expect("json");
    assert_eq!(
        last["playlist_limit"],
        serde_json::json!(super::MAX_PLAYLIST_ENTRIES)
    );
}
