use rd_core::DownloadId;
use rd_plugin_api::{ClientIdentity, ResolvedDownload};

use super::AccountLinks;

fn link() -> ResolvedDownload {
    ResolvedDownload {
        url: "https://files.test/d/abc/file.bin".parse().expect("url"),
        file_name: None,
        size: None,
        headers: Vec::new(),
        checksum: None,
        client: ClientIdentity {
            account_id: None,
            proxy_profile_id: None,
            tls_revision: 0,
        },
    }
}

#[test]
fn a_link_the_file_waits_with_is_taken_once_by_its_next_attempt() {
    let links = AccountLinks::default();
    let download = DownloadId::new();
    links.made(download, &link());
    links.keep(download);
    links.ended(download);
    assert_eq!(
        links.take(download).map(|resolved| resolved.url),
        Some(link().url)
    );
    assert!(links.take(download).is_none(), "taken once");
}

#[test]
fn a_link_of_an_attempt_that_ended_otherwise_goes_with_it() {
    let links = AccountLinks::default();
    let download = DownloadId::new();
    links.made(download, &link());
    links.ended(download);
    assert!(links.take(download).is_none());
}

#[test]
fn a_link_kept_again_is_the_same_one_and_no_younger() {
    let links = AccountLinks::default();
    let download = DownloadId::new();
    links.made(download, &link());
    let made = links.with(|links| links[&download].made);
    for _ in 0..3 {
        links.keep(download);
        links.ended(download);
        assert!(links.take(download).is_some());
    }
    assert_eq!(links.with(|links| links[&download].made), made);
}
