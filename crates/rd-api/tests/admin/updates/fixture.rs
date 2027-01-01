//! A signed update offered from memory, for the suites about updates: nothing reaches GitHub.

use std::sync::Arc;

use rd_core::{SignedDuration, Timestamp};
use rd_update::{
    Artifact, Channel, MemoryFetcher, SigningKey, Sources, TrustStore, UpdateManifest,
};

use crate::common::{self, test_harness};

pub const KEY_ID: &str = "rdownloader-update-v1";
pub const STABLE: &str = "https://updates.example.test/stable.json";

pub fn key() -> SigningKey {
    SigningKey::from_bytes(&[42; 32])
}

pub fn manifest(version: &str, sequence: u64) -> UpdateManifest {
    let now = Timestamp::now();
    UpdateManifest {
        schema_version: 1,
        sequence,
        issued_at: now - SignedDuration::from_mins(5),
        not_after: now + SignedDuration::from_hours(24 * 30),
        channel: Channel::Stable,
        version: version.to_owned(),
        released_at: now - SignedDuration::from_mins(5),
        notes: "- A thing".to_owned(),
        changelog_anchor: Some("9900---2026-10-10".to_owned()),
        artifacts: vec![Artifact {
            platform: "linux".to_owned(),
            arch: "x86_64".to_owned(),
            kind: "archive".to_owned(),
            url: "https://updates.example.test/rdownloader-linux-x86_64.tar.gz".to_owned(),
            sha256: "cd".repeat(32),
            size: 4096,
        }],
        schema_change: None,
        agent_artifacts: Vec::new(),
        plugin_contracts: Vec::new(),
    }
}

pub fn signed(manifest: &UpdateManifest, key: &SigningKey) -> Vec<u8> {
    rd_update::manifest::sign(KEY_ID, key, manifest).expect("sign")
}

/// A harness whose update check reads `fetcher` under the test key.
pub async fn served(directory: &std::path::Path) -> (common::Harness, MemoryFetcher) {
    let harness = test_harness(directory).await;
    let fetcher = serves_updates(&harness);
    (harness, fetcher)
}

/// Lets the harness' update check read the returned fetcher under the test key.
pub fn serves_updates(harness: &common::Harness) -> MemoryFetcher {
    let fetcher = MemoryFetcher::new();
    let trust = TrustStore::new();
    trust
        .trust(KEY_ID.to_owned(), key().verifying_key())
        .expect("trust");
    harness.state.admin.updates.use_source(
        Arc::new(fetcher.clone()),
        Sources {
            stable: url::Url::parse(STABLE).expect("url"),
            releases: url::Url::parse("https://updates.example.test/releases").expect("url"),
            download_prefix: "https://updates.example.test/".to_owned(),
        },
        trust,
    );
    fetcher
}

/// Offers `99.0.0` to the harness, whoever is signed in.
pub async fn offers_an_update(harness: &common::Harness) {
    let fetcher = serves_updates(harness);
    fetcher.serve(STABLE, signed(&manifest("99.0.0", 10), &key()));
    harness.state.admin.updates.check().await.expect("check");
}
