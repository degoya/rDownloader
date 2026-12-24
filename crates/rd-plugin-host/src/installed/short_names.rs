//! One short name, one switched-on plugin (RD-1650-12).
//!
//! A provider's short name (`[provider] slug`) is what accounts, vault references and the
//! resolver of a link are looked up by. Installing a plugin whose name is taken is refused; two
//! of one name can still be installed when one of them was switched off at the time, or took the
//! name with an update. The name then belongs to the one that is on, and the other stays off
//! until it is free.

use std::{collections::BTreeMap, path::Path, time::SystemTime};

use anyhow::Result;

use super::VerifiedContents;
use crate::{PluginInstaller, VersionRole};

/// The switched-on plugin that has the short name another one asks for.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ShortNameHolder {
    pub slug: String,
    /// The holder's display name.
    pub name: String,
}

/// A plugin a start switched off, because one installed before it has its short name.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ShortNameLoser {
    pub id: String,
    pub name: String,
    pub holder: ShortNameHolder,
}

/// The short name of a plugin that has a provider; a plugin of any other kind shares its name
/// with the provider it works for.
fn short_name(package: &VerifiedContents) -> Option<&str> {
    (package.role == VersionRole::Default)
        .then_some(package.manifest.provider.as_ref())
        .flatten()
        .map(|provider| provider.slug.as_str())
}

impl PluginInstaller {
    /// Which switched-on plugin has the short name of the plugin `id`; `None` when the name is
    /// free, or `id` has none.
    ///
    /// # Errors
    ///
    /// When the plugin folder cannot be read.
    pub async fn short_name_holder(&self, id: &str) -> Result<Option<ShortNameHolder>> {
        let packages = self.verified_contents().await?;
        let Some(wanted) = packages
            .iter()
            .filter(|package| package.manifest.id.to_string() == id)
            .find_map(short_name)
        else {
            return Ok(None);
        };
        Ok(packages
            .iter()
            .filter(|package| short_name(package) == Some(wanted))
            .find(|package| {
                let other = package.manifest.id.to_string();
                other != id && !self.is_disabled(&other)
            })
            .map(|package| ShortNameHolder {
                slug: wanted.to_owned(),
                name: package.manifest.name.clone(),
            }))
    }

    /// Switches off every plugin whose short name one installed before it has, and answers which
    /// they are. Called at start, before anything loads a plugin; the caller keeps the choice.
    ///
    /// # Errors
    ///
    /// When the plugin folder cannot be read; nothing is switched off then.
    pub async fn settle_short_names(&self) -> Result<Vec<ShortNameLoser>> {
        let packages = self.verified_contents().await?;
        let mut named: BTreeMap<String, Vec<(String, String)>> = BTreeMap::new();
        for package in packages.iter() {
            let id = package.manifest.id.to_string();
            if let Some(slug) = short_name(package)
                && !self.is_disabled(&id)
            {
                let sharing = named.entry(slug.to_owned()).or_default();
                if !sharing.iter().any(|(known, _)| *known == id) {
                    sharing.push((id, package.manifest.name.clone()));
                }
            }
        }
        named.retain(|_, sharing| sharing.len() > 1);
        if named.is_empty() {
            return Ok(Vec::new());
        }
        let root = self.root().to_path_buf();
        let losers = tokio::task::spawn_blocking(move || {
            let mut losers = Vec::new();
            for (slug, mut sharing) in named {
                sharing.sort_by_cached_key(|(id, _)| (installed_at(&root.join(id)), id.clone()));
                let mut sharing = sharing.into_iter();
                let Some((_, holder)) = sharing.next() else {
                    continue;
                };
                losers.extend(sharing.map(|(id, name)| ShortNameLoser {
                    id,
                    name,
                    holder: ShortNameHolder {
                        slug: slug.clone(),
                        name: holder.clone(),
                    },
                }));
            }
            losers
        })
        .await?;
        self.switch_off(losers.iter().map(|loser| loser.id.clone()));
        Ok(losers)
    }
}

/// When a plugin was first installed: its folder is created then, and an update adds a version
/// to it. Where the file system keeps no such time, the oldest version that is left says it; a
/// plugin nothing can be read of comes last.
fn installed_at(folder: &Path) -> (bool, SystemTime) {
    let created = std::fs::metadata(folder)
        .and_then(|folder| folder.created())
        .ok()
        .or_else(|| {
            std::fs::read_dir(folder)
                .ok()?
                .flatten()
                .filter_map(|version| {
                    std::fs::metadata(version.path().join("manifest.toml"))
                        .and_then(|manifest| manifest.modified())
                        .ok()
                })
                .min()
        });
    (created.is_none(), created.unwrap_or(SystemTime::UNIX_EPOCH))
}
