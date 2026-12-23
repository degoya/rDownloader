//! A plugin's `download_domains` judge the address its `resolve` answers with (RD-1630-08).
//!
//! Premium.to always answers with its API's own address, so its list names that host alone. Where
//! the API redirects a transfer to afterwards is the download engine's to follow, and no list of
//! the plugin's: `rd-scheduler`'s `provider_transfer_query` loads files through such a redirect.

use std::{path::PathBuf, sync::Arc};

use async_trait::async_trait;
use rd_core::{AccountId, Failure, FailureKind};
use rd_plugin_api::{
    ClientIdentity, HostHttpRequest, HostHttpResponse, ResolveRequest, ResolvedDownload, Resolver,
    ResolverHost,
};
use rd_plugin_host::{ComponentResolver, PluginManifest, artifact::component};

/// An account with its key, and no network: resolving asks nothing.
struct Offline;

#[async_trait]
impl ResolverHost for Offline {
    async fn http_request(
        &self,
        _client: &ClientIdentity,
        request: HostHttpRequest,
    ) -> Result<HostHttpResponse, Failure> {
        Err(Failure::new(
            FailureKind::Permanent,
            format!("{} was requested", request.url),
        ))
    }

    async fn secret_available(&self, _account_id: AccountId, _reference: &str) -> bool {
        true
    }
}

fn manifest() -> PluginManifest {
    let path = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").expect("directory"))
        .join("../../plugins/premium-to/manifest.toml");
    toml::from_str(&std::fs::read_to_string(path).expect("manifest")).expect("parse manifest")
}

async fn resolve(manifest: PluginManifest) -> Result<ResolvedDownload, Failure> {
    ComponentResolver::new(
        manifest,
        &component("rd-plugin-premium-to"),
        Arc::new(Offline),
    )
    .expect("load")
    .resolve(ResolveRequest {
        url: "https://hoster.test/file/abc".parse().expect("link"),
        client: ClientIdentity {
            account_id: Some(AccountId::new()),
            proxy_profile_id: None,
            tls_revision: 0,
        },
    })
    .await
}

#[tokio::test]
async fn premium_to_lists_its_api_alone_and_its_address_passes() {
    let manifest = manifest();
    assert_eq!(manifest.download_domains, ["api.premium.to"]);
    let resolved = resolve(manifest).await.expect("resolved");
    assert_eq!(resolved.url.host_str(), Some("api.premium.to"));
}

/// The list is in force: with another host in it the same answer is refused.
#[tokio::test]
async fn an_address_outside_the_list_is_refused() {
    let mut manifest = manifest();
    manifest.download_domains = vec!["cdn.test".to_owned()];
    let refused = resolve(manifest).await.expect_err("not on the list");
    assert_eq!(
        refused.code.as_deref(),
        Some("plugin.resolved_url_not_allowed")
    );
}
