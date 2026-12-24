//! What a plugin claims, read from its own manifest, and what one version claims beyond another
//! (RD-1650-29).
//!
//! An index entry carries a package's [`Permissions`] and nothing else, so an update can be held
//! back by them before it is downloaded. The links a plugin takes, the hosts its downloads come
//! from and where an account's credentials go stand only in the manifest: they are compared once
//! the package is there and verified. [`Claims::beyond`] is that comparison for everything, the
//! permissions through [`Permissions::beyond`], and what it returns is what the updates list, the
//! install preview, the tools and the notice show.
//!
//! Every entry is one string. The lists that hold more than one sort of entry name the sort in
//! front, as the grants do (`secrets:<reference>`): see [`Claims::links`] and
//! [`Claims::credentials`].

use std::io::Cursor;

use anyhow::{Context, Result};
use rd_core::PluginId;
use serde::{Deserialize, Serialize};

use crate::{
    CredentialKindManifest, PluginManifest, PluginType,
    index::{IndexPackage, Permissions},
    read_archive,
};

/// Everything a plugin claims, one list per kind.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct Claims {
    /// The grants, web addresses and direct connections, as the index carries them.
    pub permissions: Permissions,
    /// Hosts the download engine may fetch this plugin's files from, beyond its web addresses.
    pub download_domains: Vec<String>,
    /// The links it takes: a host pattern (`*` for every link), `<scheme>://` for a transfer
    /// protocol, `.<format>` for a container, `generic` for any address no other plugin takes.
    pub links: Vec<String>,
    /// The credentials it works with: `account:<provider>`, `secret:<reference>:<host>` and
    /// `cookies:<host>` for where they are sent, `link_key:<host>` for keys in links.
    pub credentials: Vec<String>,
    /// What its type allows without the manifest asking: `package_files_read`,
    /// `package_files_rename`, `package_files_upload`.
    pub kind_access: Vec<String>,
}

impl Claims {
    /// What `manifest` claims.
    #[must_use]
    pub fn of(manifest: &PluginManifest) -> Self {
        let permissions = Permissions::of(manifest);
        let download_domains = missing(
            &manifest.download_domains,
            &permissions.http_domains,
            host_covered,
        );
        Self {
            download_domains,
            links: links(manifest),
            credentials: credentials(manifest),
            kind_access: kind_access(&manifest.plugin_type),
            permissions,
        }
    }

    /// What the package in `bytes` claims, by its own manifest.
    pub fn of_package(bytes: &[u8]) -> Result<Self> {
        let (manifest, ..) = read_archive(Cursor::new(bytes))?;
        let manifest: PluginManifest =
            toml::from_slice(&manifest).context("parse plugin manifest")?;
        Ok(Self::of(&manifest))
    }

    /// What an index says about a package not downloaded yet: its permissions and its type.
    pub(crate) fn of_entry(entry: &IndexPackage) -> Self {
        Self {
            permissions: entry.permissions.clone(),
            kind_access: kind_access(&entry.plugin_type),
            ..Self::default()
        }
    }

    /// What these claims hold that `held` does not, kind by kind. The set counts, not its
    /// spelling: a wildcard covers what lies below it, a wider one is new.
    #[must_use]
    pub fn beyond(&self, held: &Self) -> Self {
        // A host the plugin may talk to itself is no new one to fetch a file from.
        let fetched: Vec<String> = [
            &held.download_domains,
            &held.permissions.http_domains,
            &self.permissions.http_domains,
        ]
        .into_iter()
        .flatten()
        .cloned()
        .collect();
        Self {
            permissions: self.permissions.beyond(&held.permissions),
            download_domains: missing(&self.download_domains, &fetched, host_covered),
            links: missing(&self.links, &held.links, link_covered),
            credentials: missing(&self.credentials, &held.credentials, credential_covered),
            kind_access: missing(&self.kind_access, &held.kind_access, |held, wanted| {
                held == wanted
            }),
        }
    }

    /// Whether this claims nothing at all.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.permissions.is_empty()
            && self.download_domains.is_empty()
            && self.links.is_empty()
            && self.credentials.is_empty()
            && self.kind_access.is_empty()
    }
}

/// The newest version of `id` among `manifests`, and what it claims.
pub(crate) fn newest_held(manifests: &[PluginManifest], id: PluginId) -> Option<(String, Claims)> {
    manifests
        .iter()
        .filter(|manifest| manifest.id == id)
        .filter_map(|manifest| {
            let version = semver::Version::parse(&manifest.version).ok()?;
            Some((version, manifest))
        })
        .max_by(|(left, _), (right, _)| left.cmp(right))
        .map(|(_, manifest)| (manifest.version.clone(), Claims::of(manifest)))
}

/// The entries of `wanted` nothing in `held` covers, each once and in their order.
pub(crate) fn missing(
    wanted: &[String],
    held: &[String],
    covers: fn(&str, &str) -> bool,
) -> Vec<String> {
    let mut missing: Vec<String> = Vec::new();
    for entry in wanted {
        if !missing.contains(entry) && !held.iter().any(|held| covers(held, entry)) {
            missing.push(entry.clone());
        }
    }
    missing
}

/// Whether the host pattern `held` covers everything `wanted` does; `*` covers every host.
pub(crate) fn host_covered(held: &str, wanted: &str) -> bool {
    held == "*" || held == wanted || rd_provider_registry::host_pattern_covers(held, wanted)
}

/// [`missing`] over the grants, where `net_stream:<ports>` is a set of ports and only the new
/// ones are named.
pub(crate) fn missing_grants(wanted: &[String], held: &[String]) -> Vec<String> {
    const STREAM: &str = "net_stream:";
    let ports: Vec<&str> = held
        .iter()
        .filter_map(|grant| grant.strip_prefix(STREAM))
        .flat_map(|ports| ports.split(','))
        .collect();
    let wanted: Vec<String> = wanted
        .iter()
        .filter_map(|grant| {
            let Some(asked) = grant.strip_prefix(STREAM) else {
                return Some(grant.clone());
            };
            let new: Vec<&str> = asked
                .split(',')
                .filter(|port| !ports.contains(port))
                .collect();
            (!new.is_empty()).then(|| format!("{STREAM}{}", new.join(",")))
        })
        .collect();
    missing(&wanted, held, |held, wanted| held == wanted)
}

/// The link entry of a generic crawler (`[extension] generic`).
const GENERIC: &str = "generic";

/// A host pattern like any other; a scheme, a container or [`GENERIC`] only by its own name.
fn link_covered(held: &str, wanted: &str) -> bool {
    let host = !wanted.ends_with("://") && !wanted.starts_with('.') && wanted != GENERIC;
    held == wanted || (host && host_covered(held, wanted))
}

/// The same credential, and a host the held one already covers.
fn credential_covered(held: &str, wanted: &str) -> bool {
    match (held.rsplit_once(':'), wanted.rsplit_once(':')) {
        (Some((what, held)), Some((asked, wanted))) => what == asked && host_covered(held, wanted),
        _ => held == wanted,
    }
}

fn add(list: &mut Vec<String>, entry: String) {
    if !list.contains(&entry) {
        list.push(entry);
    }
}

fn links(manifest: &PluginManifest) -> Vec<String> {
    let mut links = Vec::new();
    // A resolver without a list of its own takes the links of every address it may reach
    // (`ComponentResolver`).
    let matched =
        if manifest.match_domains.is_empty() && manifest.plugin_type == PluginType::Resolver {
            manifest.domains()
        } else {
            manifest.match_domains.as_slice()
        };
    for pattern in matched {
        add(&mut links, pattern.clone());
    }
    if let Some(provider) = &manifest.provider {
        for (alias, _) in &provider.host_aliases {
            add(&mut links, alias.clone());
        }
    }
    if let Some(transfer) = &manifest.transfer {
        for scheme in &transfer.schemes {
            add(&mut links, format!("{scheme}://"));
        }
    }
    if let Some(extension) = &manifest.extension {
        // Only these two read their claims as sites: a name is the domain and all below it, and
        // none at all is every link.
        if matches!(
            manifest.plugin_type,
            PluginType::Enricher | PluginType::Intake
        ) {
            if extension.claims.is_empty() {
                add(&mut links, "*".to_owned());
            }
            for claim in &extension.claims {
                let claim = claim.to_ascii_lowercase();
                let site = claim.strip_prefix("*.").unwrap_or(&claim);
                add(&mut links, site.to_owned());
                if site != "*" {
                    add(&mut links, format!("*.{site}"));
                }
            }
        }
        // Such a crawler is asked for any address, after the ones that name a service.
        if extension.generic && manifest.plugin_type == PluginType::Crawler {
            add(&mut links, GENERIC.to_owned());
        }
        for container in &extension.containers {
            add(&mut links, format!(".{container}"));
        }
    }
    links
}

fn credentials(manifest: &PluginManifest) -> Vec<String> {
    let mut credentials = Vec::new();
    if let Some(provider) = &manifest.provider {
        if provider.credentials != CredentialKindManifest::NoneRequired {
            add(&mut credentials, format!("account:{}", provider.slug));
        }
        for slot in provider.secret_slots() {
            for host in &slot.domains {
                add(
                    &mut credentials,
                    format!("secret:{}:{host}", slot.reference),
                );
            }
        }
        if let Some(host) = provider
            .cookie_scope
            .as_deref()
            .and_then(|scope| url::Url::parse(scope).ok())
            .and_then(|scope| scope.host_str().map(str::to_owned))
        {
            add(&mut credentials, format!("cookies:{host}"));
        }
    }
    // For these the claims are the providers whose accounts they run for.
    if let Some(extension) = &manifest.extension
        && matches!(
            manifest.plugin_type,
            PluginType::Auth
                | PluginType::OAuth
                | PluginType::Crawler
                | PluginType::RemoteJob
                | PluginType::StreamTransform
        )
    {
        for claim in &extension.claims {
            add(
                &mut credentials,
                format!("account:{}", claim.to_ascii_lowercase()),
            );
        }
    }
    for host in &manifest.secret_fragment_domains {
        add(&mut credentials, format!("link_key:{host}"));
    }
    credentials
}

/// What the world of `plugin_type` links whatever the manifest says: `source` reads and renames
/// the files of the package a step or an upload was given, and a storage destination sends them.
#[must_use]
pub fn kind_access(plugin_type: &PluginType) -> Vec<String> {
    let access: &[&str] = match plugin_type {
        PluginType::Postprocess => &["package_files_read", "package_files_rename"],
        PluginType::Storage => &[
            "package_files_read",
            "package_files_rename",
            "package_files_upload",
        ],
        _ => &[],
    };
    access.iter().map(|entry| (*entry).to_owned()).collect()
}

#[cfg(test)]
#[path = "claims_tests.rs"]
mod tests;
