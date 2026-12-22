//! Reading a stored `.torrent` for the engine.

use super::add_request;

#[tokio::test]
async fn a_stored_torrent_over_the_limit_is_refused_before_it_is_read() {
    let path = std::env::temp_dir().join(format!(
        "rd-torrent-oversized-{}.torrent",
        rd_core::DownloadId::new()
    ));
    let file = std::fs::File::create(&path).expect("create");
    file.set_len(crate::MAX_TORRENT_BYTES as u64 + 1)
        .expect("size");
    drop(file);
    let source = url::Url::from_file_path(&path).expect("file URL");
    let refused = add_request(&source).await;
    let _ = std::fs::remove_file(&path);
    let error = refused.err().expect("refused");
    assert!(error.to_string().contains("16 MiB"));
}

#[tokio::test]
async fn a_missing_stored_torrent_is_an_error() {
    let path = std::env::temp_dir().join(format!(
        "rd-torrent-missing-{}.torrent",
        rd_core::DownloadId::new()
    ));
    let source = url::Url::from_file_path(&path).expect("file URL");
    assert!(add_request(&source).await.is_err());
}
