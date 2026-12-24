//! Installs `.rdplug` packages shipped next to the executable: newer versions of what is
//! installed, and on a fresh installation's first start the services that need no account.

use std::path::{Path, PathBuf};

use anyhow::Result;
use rd_core::PluginId;

use crate::{
    BundledPackage, Claims, PluginInstaller, bundled_services::group_services, claims::newest_held,
    manifest::PluginType,
};

/// Which bundled packages a start installs that are not installed at all yet (RD-160-05).
///
/// A package whose plugin is installed is updated whatever the policy: an update run keeps what
/// the person chose current. What differs is a plugin that is not installed — the person did not
/// choose it, removed it, or it is new in this release — and that is offered as available rather
/// than installed behind their back.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BundledPolicy {
    /// Install nothing new. Every start after the first, and the first start of an installation
    /// that already has plugins.
    InstalledOnly,
    /// The first start of a fresh installation: also install every service that needs no
    /// account or destination, so the service works before the setup wizard ran.
    FirstStart,
    /// Install every bundled package, as every start did before RD-160-05.
    All,
}

/// An installed plugin the bundle updated to a version that claims more (RD-1650-29).
#[derive(Clone, Debug)]
pub struct WidenedPlugin {
    pub id: PluginId,
    pub name: String,
    pub from: String,
    pub version: String,
    /// What the version before did not claim.
    pub added: Claims,
}

/// What `sync_bundled` did.
#[derive(Debug, Default)]
pub struct BundledSyncReport {
    pub installed: Vec<(PluginId, String)>,
    /// Those of `installed` that claim more than the version they update. They come with a new
    /// version of the program and do not wait for a click; the start announces what is new.
    pub widened: Vec<WidenedPlugin>,
    pub skipped: usize,
    /// Bundled packages whose plugin is not installed and that the policy left alone; the
    /// wizard and the plugin manager offer them.
    pub available: usize,
    pub rejected: Vec<(String, String)>,
    /// Installed versions removed because they sat under a bundled plugin's id while being a
    /// different plugin entirely — the leftovers of an id collision (RD-098-03).
    pub orphaned: Vec<(PluginId, String, String)>,
}

/// The `*.rdplug` files in `directory`, sorted; `None` when it is no folder. Blocking: async
/// code calls it through `spawn_blocking`.
fn bundled_packages(directory: &Path) -> std::io::Result<Option<Vec<PathBuf>>> {
    if !directory.is_dir() {
        return Ok(None);
    }
    let mut entries: Vec<_> = std::fs::read_dir(directory)?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("rdplug"))
        })
        .collect();
    entries.sort();
    Ok(Some(entries))
}

/// Scans `directory` for `*.rdplug` files and installs every package whose version is newer
/// than every installed version of the same plugin id. A plugin with no installed version is
/// installed only as far as `policy` says. Older versions are never removed (the highest
/// installed version wins at load time).
///
/// Every package that verifies is remembered on `installer` as the bundle, so the plugin
/// manager can offer what was not installed.
pub async fn sync_bundled(
    installer: &PluginInstaller,
    directory: &Path,
    policy: BundledPolicy,
) -> Result<BundledSyncReport> {
    let mut report = BundledSyncReport::default();
    let listed = directory.to_path_buf();
    let Some(entries) = tokio::task::spawn_blocking(move || bundled_packages(&listed)).await??
    else {
        installer.set_bundled(Vec::new());
        return Ok(report);
    };
    // A refused version counts as installed: the bundle is what replaces it (RD-1251-01).
    let installed = installer.installed_or_refused_versions().await?;
    // What each bundled id *is*, so a leftover of a different type under the same id can be
    // recognised after the loop.
    let mut bundled_types: std::collections::HashMap<PluginId, PluginType> =
        std::collections::HashMap::new();
    let mut catalogue = Vec::new();
    // Packages of plugins that are not installed: whether they are wanted depends on the
    // service they belong to, which is known only once every manifest has been read.
    let mut absent: Vec<(String, PathBuf, PluginId)> = Vec::new();
    let _batch = crate::unsigned_notice::UnsignedBatch::open();
    for path in entries {
        let name = path
            .file_name()
            .and_then(|value| value.to_str())
            .unwrap_or("?")
            .to_owned();
        let verifier = installer.verifier.clone();
        let candidate = path.clone();
        let package =
            match tokio::task::spawn_blocking(move || verifier.verify_file(&candidate)).await? {
                Ok(package) => package,
                Err(error) => {
                    report.rejected.push((name, error.to_string()));
                    continue;
                }
            };
        bundled_types.insert(package.manifest.id, package.manifest.plugin_type.clone());
        catalogue.push(BundledPackage::from_verified(path.clone(), &package));
        let bundled_version = semver::Version::parse(&package.manifest.version).ok();
        let newest_installed = installed
            .iter()
            .filter(|(id, _)| *id == package.manifest.id)
            .filter_map(|(_, version)| semver::Version::parse(version).ok())
            .max();
        let is_installed = installed.iter().any(|(id, _)| *id == package.manifest.id);
        if bundled_version.is_some() && !is_installed {
            absent.push((name, path, package.manifest.id));
            continue;
        }
        let is_newer = match (&bundled_version, &newest_installed) {
            (Some(bundled), Some(current)) => bundled > current,
            (Some(_), None) => true,
            (None, _) => false,
        };
        if !is_newer {
            report.skipped += 1;
            continue;
        }
        // Read here, not before the loop: a start that updates nothing reads nothing.
        let bases = installer.list_update_bases().await.unwrap_or_else(|error| {
            tracing::warn!(%error, "could not read what the installed plugins claim");
            Vec::new()
        });
        let widened = newest_held(&bases, package.manifest.id).and_then(|(from, held)| {
            let added = Claims::of(&package.manifest).beyond(&held);
            (!added.is_empty()).then(|| WidenedPlugin {
                id: package.manifest.id,
                name: package.manifest.name.clone(),
                from,
                version: package.manifest.version.clone(),
                added,
            })
        });
        match installer.install_verified(package).await {
            Ok(installed) => {
                report.widened.extend(widened);
                report
                    .installed
                    .push((installed.manifest.id, installed.manifest.version));
            }
            Err(error) => report.rejected.push((name, error.to_string())),
        }
    }
    let services = group_services(&catalogue);
    for (name, path, id) in absent {
        let wanted = match policy {
            BundledPolicy::InstalledOnly => false,
            BundledPolicy::All => true,
            BundledPolicy::FirstStart => services
                .iter()
                .find(|service| service.contains(&id))
                .is_some_and(|service| !service.needs_account),
        };
        if !wanted {
            report.available += 1;
            continue;
        }
        // Verified again rather than kept from the loop: holding every component of the bundle
        // in memory until the grouping is known costs more than a second check of the few
        // packages a first start installs.
        match installer.install(path).await {
            Ok(installed) => report
                .installed
                .push((installed.manifest.id, installed.manifest.version)),
            Err(error) => report.rejected.push((name, error.to_string())),
        }
    }
    installer.set_bundled(catalogue);
    remove_orphans(installer, &bundled_types, &mut report).await?;
    Ok(report)
}

/// Removes installed versions that sit under a bundled plugin's id but are a different plugin.
///
/// Until 0.9.8 the SponsorBlock enricher and the file-name tidier shipped with the same id, so
/// a machine that installed both ended up with two unrelated packages under one identity — and
/// because the loader keeps only the highest version per id, one of them was silently never
/// loaded. Moving SponsorBlock to its own id fixes new installations; this clears what the old
/// ones were left holding, which would otherwise linger forever and read like a plugin that had
/// been updated.
///
/// The rule is narrow on purpose: only ids a *bundled* package claims are considered, and only
/// a version whose `plugin_type` disagrees with what we ship under that id is removed. A
/// third-party plugin that collided with a bundled id would be removed too — but such a
/// collision has no good outcome, and the bundled package is the one that owns its own id.
async fn remove_orphans(
    installer: &PluginInstaller,
    bundled_types: &std::collections::HashMap<PluginId, PluginType>,
    report: &mut BundledSyncReport,
) -> Result<()> {
    for manifest in installer.list_installed().await? {
        let Some(expected) = bundled_types.get(&manifest.id) else {
            continue;
        };
        if *expected == manifest.plugin_type {
            continue;
        }
        if installer
            .remove_version(&manifest.id.to_string(), &manifest.version)
            .await?
        {
            report.orphaned.push((
                manifest.id,
                manifest.version,
                manifest.plugin_type.as_str().to_owned(),
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "bundled_refused_tests.rs"]
mod refused_tests;

#[cfg(test)]
#[path = "bundled_tests.rs"]
mod tests;
