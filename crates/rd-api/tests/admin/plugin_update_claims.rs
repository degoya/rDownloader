//! An update that claims more than the installed version waits for a click (RD-1650-29): more
//! links, network targets or credentials, read from the package's own manifest once it is
//! downloaded and verified. What waits names its new entries in the updates list, the preview and
//! the notice alike, outlives a restart, and a click confirms exactly the package it was shown.

use std::sync::Arc;

use axum::http::StatusCode;
use serde_json::{Value, json};

use crate::{
    common::{self, get_json, post_json, put_json},
    plugin_auto_updates::{GOOD_INDEX, MapFetcher, add_repository, package_url, signed_index},
};

const EMPTY_COMPONENT: &[u8] = b"\0asm\x0d\0\x01\0";
const PLUGIN: &str = "019d0000-0000-7000-8000-0000165029a0";

/// What one version of the fixture hoster claims.
#[derive(Clone, Copy)]
struct Claimed {
    /// `match_domains`.
    links: &'static str,
    /// `[capabilities.net_http] domains`.
    domains: &'static str,
    /// The hosts the account's key may be sent to.
    key_to: &'static str,
}

const BASE: Claimed = Claimed {
    links: r#""files.example.test""#,
    domains: r#""files.example.test", "*.api.example.test", "api.example.test""#,
    key_to: r#""api.example.test""#,
};

fn package(
    author: &rd_plugin_host::GeneratedKey,
    id: &str,
    version: &str,
    claimed: Claimed,
) -> Vec<u8> {
    let slug = format!("claims{}", &id[id.len() - 2..]);
    let Claimed {
        links,
        domains,
        key_to,
    } = claimed;
    let manifest = format!(
        r#"manifest_version = 3
plugin_type = "resolver"
api_version = "0.12.0"
id = "{id}"
name = "Claims fixture {slug}"
version = "{version}"
key_id = "update-fixture-v1"
public_key = "{public_key}"
max_concurrent_downloads = 1
match_domains = [{links}]

[capabilities]
secrets = ["{slug}_key"]

[capabilities.net_http]
domains = [{domains}]

[metadata]
description = "A hoster whose claims change"
author = "Fixture Author"

[provider]
slug = "{slug}"
kind = "hoster"
credentials = "api_key"
secret_reference = "{slug}_key"
secret_domains = [{key_to}]
"#,
        public_key = author.public_base64,
    );
    rd_plugin_host::package_plugin(
        manifest.as_bytes(),
        EMPTY_COMPONENT,
        &[],
        Some(&author.signing_key),
    )
    .expect("package")
}

/// An installation with one repository and every plugin set to automatic updates.
struct Installation {
    directory: tempfile::TempDir,
    harness: common::Harness,
    router: axum::Router,
    fetcher: Arc<MapFetcher>,
    repository: rd_plugin_host::GeneratedKey,
    author: rd_plugin_host::GeneratedKey,
}

impl Installation {
    async fn new(installed: &[(&str, Claimed)]) -> Self {
        let directory = tempfile::tempdir().expect("tempdir");
        let harness = common::test_harness(directory.path()).await;
        let author = rd_plugin_host::generate_signing_key();
        let plugins = &harness.state.admin.plugins;
        plugins
            .verifier()
            .trust_key_base64("update-fixture-v1".to_owned(), &author.public_base64)
            .expect("trust the author");
        for (id, claimed) in installed {
            plugins
                .install_bytes(package(&author, id, "1.0.0", *claimed))
                .await
                .expect("install 1.0.0");
        }
        let fetcher = Arc::new(MapFetcher::default());
        let router = Self::start(&harness, directory.path(), &fetcher).await;
        let (status, body) = put_json(
            &router,
            "/api/v1/plugins/updates/settings",
            json!({ "automatic_updates": true }),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let repository = rd_plugin_host::generate_signing_key();
        fetcher.serve(GOOD_INDEX, signed_index(&repository, 1, &[]));
        add_repository(&router, GOOD_INDEX, &repository.public_base64).await;
        Self {
            directory,
            harness,
            router,
            fetcher,
            repository,
            author,
        }
    }

    /// The service as a start builds it: its caches read back from disk and the database.
    async fn start(
        harness: &common::Harness,
        directory: &std::path::Path,
        fetcher: &Arc<MapFetcher>,
    ) -> axum::Router {
        let mut state = harness.state.clone();
        state.admin.plugin_repositories =
            rd_plugin_host::repository::PluginRepositoryService::with_fetcher(
                harness.database.clone(),
                directory.join("plugin-repositories"),
                state.admin.plugins.clone(),
                fetcher.clone(),
                None,
            );
        state.admin.plugin_repositories.set_update_policy(Arc::new(
            rd_api::VersionChoicePolicy::new(harness.database.clone()),
        ));
        state.admin.plugin_repositories.load().await;
        rd_api::router(state)
    }

    async fn restart(&mut self) {
        self.router = Self::start(&self.harness, self.directory.path(), &self.fetcher).await;
    }

    /// Offers `packages` in index `sequence`.
    fn offer(&self, sequence: u64, packages: &[(&str, &str, Vec<u8>)]) {
        for (id, version, bytes) in packages {
            self.fetcher.serve(&package_url(id, version), bytes.clone());
        }
        let listed: Vec<(&str, &str, &[u8])> = packages
            .iter()
            .map(|(id, version, bytes)| (*id, *version, bytes.as_slice()))
            .collect();
        self.fetcher.serve(
            GOOD_INDEX,
            signed_index(&self.repository, sequence, &listed),
        );
    }

    async fn refresh(&self) {
        let (status, body) = post_json(
            &self.router,
            "/api/v1/plugins/repositories/refresh",
            json!({}),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }

    fn installed(&self, id: &str, version: &str) -> bool {
        self.directory
            .path()
            .join("plugins")
            .join(id)
            .join(version)
            .is_dir()
    }

    /// The waiting update of `id`, if one is listed.
    async fn update(&self, id: &str) -> Option<Value> {
        let (status, offers) = get_json(&self.router, "/api/v1/plugins/updates").await;
        assert_eq!(status, StatusCode::OK, "{offers}");
        offers["updates"]
            .as_array()
            .expect("updates")
            .iter()
            .find(|update| update["offer"]["package"]["plugin_id"] == id)
            .cloned()
    }

    async fn repository_id(&self) -> String {
        let (_, body) = get_json(&self.router, "/api/v1/plugins/repositories").await;
        body["repositories"]
            .as_array()
            .expect("repositories")
            .iter()
            .find(|row| row["url"] == GOOD_INDEX)
            .and_then(|row| row["id"].as_str())
            .expect("the repository")
            .to_owned()
    }

    async fn at_repository(&self, action: &str, body: Value) -> (StatusCode, Value) {
        let id = self.repository_id().await;
        post_json(
            &self.router,
            &format!("/api/v1/plugins/repositories/{id}/{action}"),
            body,
        )
        .await
    }
}

/// Per kind of claim: more waits and is named, the same set or less installs itself.
#[tokio::test]
async fn an_update_that_claims_more_of_any_kind_waits_and_one_that_claims_no_more_installs() {
    let more: [(&str, Claimed, &str, Value); 4] = [
        (
            "019d0000-0000-7000-8000-0000165029b1",
            Claimed {
                links: r#""files.example.test", "short.example.test""#,
                ..BASE
            },
            "links",
            json!(["short.example.test"]),
        ),
        (
            "019d0000-0000-7000-8000-0000165029b2",
            Claimed {
                links: r#""*.example.test""#,
                ..BASE
            },
            "links",
            json!(["*.example.test"]),
        ),
        (
            "019d0000-0000-7000-8000-0000165029b3",
            Claimed {
                domains: r#""files.example.test", "*.example.test", "api.example.test""#,
                ..BASE
            },
            "http_domains",
            json!(["*.example.test"]),
        ),
        (
            "019d0000-0000-7000-8000-0000165029b4",
            Claimed {
                key_to: r#""api.example.test", "files.example.test""#,
                ..BASE
            },
            "credentials",
            json!(["secret:claimsb4_key:files.example.test"]),
        ),
    ];
    let no_more: [(&str, Claimed); 3] = [
        ("019d0000-0000-7000-8000-0000165029c1", BASE),
        // A host the installed wildcard already covers, and the list in another order.
        (
            "019d0000-0000-7000-8000-0000165029c2",
            Claimed {
                domains: r#""api.example.test", "v2.api.example.test", "*.api.example.test", "files.example.test""#,
                ..BASE
            },
        ),
        (
            "019d0000-0000-7000-8000-0000165029c3",
            Claimed {
                domains: r#""files.example.test", "api.example.test""#,
                ..BASE
            },
        ),
    ];
    let installed: Vec<(&str, Claimed)> = more
        .iter()
        .map(|(id, ..)| *id)
        .chain(no_more.iter().map(|(id, _)| *id))
        .map(|id| (id, BASE))
        .collect();
    let installation = Installation::new(&installed).await;
    let offered: Vec<(&str, &str, Vec<u8>)> = more
        .iter()
        .map(|(id, claimed, ..)| (*id, *claimed))
        .chain(no_more.iter().copied())
        .map(|(id, claimed)| {
            (
                id,
                "1.1.0",
                package(&installation.author, id, "1.1.0", claimed),
            )
        })
        .collect();
    installation.offer(2, &offered);
    installation.refresh().await;

    for (id, _, kind, added) in &more {
        assert!(
            !installation.installed(id, "1.1.0"),
            "{id} installed itself"
        );
        let update = installation.update(id).await.expect("a waiting update");
        assert_eq!(update["adds_permissions"], true, "{update}");
        assert_eq!(update["package_compared"], true, "{update}");
        assert_eq!(&update["added_permissions"][kind], added, "{update}");
    }
    for (id, _) in &no_more {
        assert!(installation.installed(id, "1.1.0"), "{id} was held back");
    }
}

/// What waits is still named after a restart without a network, and goes out as one notice that
/// names the same entries, however often the refresh finds it.
#[tokio::test]
async fn a_waiting_update_outlives_a_restart_and_is_announced_once() {
    let mut installation = Installation::new(&[(PLUGIN, BASE)]).await;
    let (status, target) = post_json(
        &installation.router,
        "/api/v1/notifications/targets",
        json!({ "name": "hook", "kind": "webhook", "endpoint": "http://127.0.0.1:9/hook" }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{target}");
    let (status, rule) = post_json(
        &installation.router,
        "/api/v1/notifications/rules",
        json!({
            "name": "plugins",
            "target_id": target["id"],
            "events": ["plugin_update_available", "plugin_update_failed"]
        }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{rule}");
    let wider = package(
        &installation.author,
        PLUGIN,
        "1.1.0",
        Claimed {
            links: r#""files.example.test", "short.example.test""#,
            ..BASE
        },
    );
    installation.offer(2, &[(PLUGIN, "1.1.0", wider)]);
    installation.refresh().await;
    installation.refresh().await;
    let before = installation.update(PLUGIN).await.expect("a waiting update");
    assert_eq!(
        before["added_permissions"]["links"],
        json!(["short.example.test"])
    );

    installation
        .fetcher
        .go_offline(&package_url(PLUGIN, "1.1.0"));
    installation.restart().await;
    let after = installation.update(PLUGIN).await.expect("still waiting");
    assert_eq!(after, before, "the restart changed what waits");
    installation.refresh().await;

    let deliveries = installation
        .harness
        .database
        .list_notification_deliveries(100)
        .await
        .expect("deliveries");
    assert_eq!(deliveries.len(), 1, "{deliveries:?}");
    assert_eq!(
        deliveries[0].event,
        rd_notify::NotificationEvent::PluginUpdateAvailable
    );
    assert!(
        deliveries[0].body.contains("short.example.test")
            && !deliveries[0].body.contains("files.example.test"),
        "{deliveries:?}"
    );
}

/// The click installs the package the preview showed and no other, and the next version with a
/// further claim waits again, naming only that one.
#[tokio::test]
async fn a_click_confirms_one_package_and_the_next_claim_waits_again() {
    let installation = Installation::new(&[(PLUGIN, BASE)]).await;
    let second = Claimed {
        links: r#""files.example.test", "short.example.test""#,
        ..BASE
    };
    let offered = package(&installation.author, PLUGIN, "1.1.0", second);
    installation.offer(2, &[(PLUGIN, "1.1.0", offered)]);
    installation.refresh().await;
    let request = json!({ "plugin_id": PLUGIN, "version": "1.1.0" });
    let (status, preview) = installation.at_repository("preview", request).await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    let waiting = installation.update(PLUGIN).await.expect("a waiting update");
    assert_eq!(
        preview["added_permissions"]["permissions"],
        waiting["added_permissions"]
    );

    let confirm =
        |digest: &str| json!({ "plugin_id": PLUGIN, "version": "1.1.0", "package_digest": digest });
    let (status, refused) = installation
        .at_repository("install", confirm(&"ab".repeat(32)))
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["code"], "plugin_repository.package_changed");
    assert!(!installation.installed(PLUGIN, "1.1.0"));
    let shown = preview["package_digest"].as_str().expect("a digest");
    let (status, body) = installation.at_repository("install", confirm(shown)).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert!(installation.installed(PLUGIN, "1.1.0"));

    let third = Claimed {
        links: r#""files.example.test", "short.example.test", "new.example.test""#,
        ..BASE
    };
    let offered = package(&installation.author, PLUGIN, "1.2.0", third);
    installation.offer(3, &[(PLUGIN, "1.2.0", offered)]);
    installation.refresh().await;
    assert!(!installation.installed(PLUGIN, "1.2.0"));
    let waiting = installation.update(PLUGIN).await.expect("waiting again");
    assert_eq!(
        waiting["added_permissions"]["links"],
        json!(["new.example.test"])
    );
}
