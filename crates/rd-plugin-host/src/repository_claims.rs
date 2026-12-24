//! What the offered packages claim, remembered from their download (RD-1650-29).
//!
//! The index says nothing about a package's links and credentials, so an update is compared by
//! its own manifest after the download. That is kept by package digest in the settings row
//! [`SETTINGS_KEY`]: what waits for a click is still named after a restart, without a network,
//! and nothing is fetched a second time to find out. A row that is gone or unreadable costs one
//! download, never a grant — an install compares the package it holds.

use std::collections::{BTreeMap, BTreeSet};

use super::{Offer, PluginRepositoryService, offers::newest_installed};
use crate::Claims;

/// The settings key: claims by package digest.
const SETTINGS_KEY: &str = "plugin_package_claims";

impl PluginRepositoryService {
    /// The claims of the packages downloaded so far, by digest.
    pub(super) async fn known_claims(&self) -> BTreeMap<String, Claims> {
        match self.database().get_setting(SETTINGS_KEY).await {
            Ok(value) => value
                .and_then(|value| serde_json::from_value(value).ok())
                .unwrap_or_default(),
            Err(error) => {
                tracing::warn!(%error, "could not read what the offered plugin packages claim");
                BTreeMap::new()
            }
        }
    }

    /// Remembers what the package of `offer` claims, and forgets packages `offers` no longer
    /// lists for an installed plugin.
    pub(super) async fn remember_claims(&self, offers: &[Offer], offer: &Offer, claims: Claims) {
        let _turn = self.0.claims.lock().await;
        let mut known = self.known_claims().await;
        let digest = &offer.entry.package_digest;
        if known.get(digest) == Some(&claims) {
            return;
        }
        let listed: BTreeSet<&str> = offers
            .iter()
            .filter(|offer| offer.installed_version.is_some())
            .map(|offer| offer.entry.package_digest.as_str())
            .collect();
        known.retain(|digest, _| listed.contains(digest.as_str()));
        known.insert(digest.clone(), claims);
        let stored = match serde_json::to_value(&known) {
            Ok(value) => {
                self.database()
                    .set_setting(SETTINGS_KEY.to_owned(), value)
                    .await
            }
            Err(error) => Err(error.into()),
        };
        if let Err(error) = stored {
            tracing::warn!(%error, "could not store what an offered plugin package claims");
        }
    }

    /// What the downloaded package in `bytes` claims beyond the newest installed version of
    /// `plugin_id`; everything it claims when none is installed any more.
    ///
    /// # Errors
    ///
    /// A package that cannot be read, or a list of the installed plugins that cannot be.
    pub async fn claims_beyond_installed(
        &self,
        plugin_id: &str,
        bytes: &[u8],
    ) -> anyhow::Result<Claims> {
        let wanted = Claims::of_package(bytes)?;
        let installed = newest_installed(&self.installer().list_update_bases().await?);
        Ok(match installed.get(plugin_id) {
            Some(held) => wanted.beyond(&held.claims),
            None => wanted,
        })
    }
}
