//! How many links of one folder reach the LinkGrabber (RD-1650-21).

use std::collections::HashMap;

use anyhow::Result;
use async_trait::async_trait;
use rd_core::AccountId;
use rd_plugin_host::extension::{CrawlRefusal, CrawledLink as HostLink, MAX_CRAWLED_LINKS};

use super::{CrawlOutcome, Crawler, CrawlerPlugin, FolderCrawlers};

/// A crawler that claims every address and answers with this many files.
struct Folder(usize);

#[async_trait]
impl CrawlerPlugin for Folder {
    async fn claims_address(&self, _url: &str) -> Result<bool> {
        Ok(true)
    }

    async fn crawl_address(
        &self,
        _url: &str,
        _account: Option<AccountId>,
    ) -> Result<Result<Vec<HostLink>, CrawlRefusal>> {
        Ok(Ok((0..self.0)
            .map(|index| HostLink {
                url: format!("https://cloud.example.org/f/{index}.bin"),
                file_name: None,
                size: None,
                package_hint: None,
                mirror_hint: None,
            })
            .collect()))
    }
}

async fn expand(files: usize) -> CrawlOutcome {
    let crawlers = FolderCrawlers {
        plugins: vec![Crawler {
            id: "plugin.folder".to_owned(),
            name: "folder".to_owned(),
            claims: Vec::new(),
            generic: false,
            plugin: Box::new(Folder(files)),
        }],
        rules: None,
    };
    let address = "https://cloud.example.org/s/abc123".parse().expect("url");
    crawlers.expand(&address, &HashMap::new()).await
}

/// As many as the host takes from one crawler arrive, every one of them.
#[tokio::test]
async fn a_folder_at_the_limit_arrives_whole() {
    assert_eq!(MAX_CRAWLED_LINKS, 1_000);
    let CrawlOutcome::Links(links) = expand(MAX_CRAWLED_LINKS).await else {
        panic!("the folder has files, and none is left out");
    };
    assert_eq!(links.len(), MAX_CRAWLED_LINKS);
    assert_eq!(links[999].url.path(), "/f/999.bin");
}

/// Past the limit the folder is cut, and the answer says by how many.
#[tokio::test]
async fn a_larger_folder_says_how_many_links_are_missing() {
    let outcome = expand(MAX_CRAWLED_LINKS + 234).await;
    assert_eq!(outcome.left_out(), 234);
    let CrawlOutcome::LinksCut { links, left_out } = outcome else {
        panic!("the cut must be stated");
    };
    assert_eq!((links.len(), left_out), (MAX_CRAWLED_LINKS, 234));
}
