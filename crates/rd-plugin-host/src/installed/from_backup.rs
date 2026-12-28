//! Judging the plugin packages a full backup brings back (RD-1720-05).
//!
//! A restore puts packages where an install puts them, so each goes through what an install goes
//! through first: [`PluginVerifier`] reads the manifest, the signature, the withdrawals, the texts
//! and the component. The verifier is the caller's, made for the restored installation's trust.
//! What does not pass must not be put in place, with one exception: a package of another manifest
//! revision or for a newer program cannot be loaded, by nobody, but shows that its plugin was
//! installed, which is how the start knows to bring the program's own version of it.

use std::path::Path;

use anyhow::Result;

use super::disk::{read_optional_bounded, read_package_parts, version_directories};
use crate::{
    APP_VERSION, MANIFEST_VERSION, MAX_MANIFEST_BYTES, ManifestHeader, ManifestRejection,
    PluginManifest, PluginVerifier, VerifyError, check_app_version, key_fingerprint,
    manifest::validate_manifest, package_digest,
};

/// What became of one package.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BackupVerdict {
    /// It would be installed.
    Accepted,
    /// It does not run with this program. Its signature was not looked at: nothing loads it.
    Incompatible,
    /// Signed by a key nobody trusts here.
    Untrusted,
    /// The package or its signing key was withdrawn.
    Withdrawn,
    /// Unsigned, changed since it was signed, or no package at all.
    Invalid,
}

/// One package folder of a backup.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BackupPackage {
    /// The folder below the plugin folder, `<plugin id>/<version>`.
    pub folder: String,
    /// The plugin's name, or its id when the manifest cannot say.
    pub name: String,
    pub version: String,
    pub verdict: BackupVerdict,
}

/// Judges every package below `root`, sorted by name and version. Blocking.
///
/// # Errors
///
/// When the folder cannot be listed.
pub fn judge_backup_packages(root: &Path, verifier: &PluginVerifier) -> Result<Vec<BackupPackage>> {
    let mut packages = Vec::new();
    for directory in version_directories(root)? {
        packages.push(judge(&directory, verifier));
    }
    packages.sort_by(|left, right| {
        (left.name.to_lowercase(), &left.version).cmp(&(right.name.to_lowercase(), &right.version))
    });
    Ok(packages)
}

fn judge(directory: &Path, verifier: &PluginVerifier) -> BackupPackage {
    let segment = |path: Option<&Path>| {
        path.and_then(Path::file_name)
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default()
    };
    let (id, version) = (segment(directory.parent()), segment(Some(directory)));
    let header = read_optional_bounded(&directory.join("manifest.toml"), MAX_MANIFEST_BYTES)
        .ok()
        .flatten()
        .and_then(|bytes| toml::from_slice::<ManifestHeader>(&bytes).ok());
    // The folder is what a start goes by; a manifest that names another plugin is none of its.
    let verdict = match &header {
        Some(header) if header.id.to_string() == id && header.version == version => {
            verdict(directory, header, verifier)
        }
        _ => BackupVerdict::Invalid,
    };
    if verdict != BackupVerdict::Accepted {
        tracing::warn!(%id, %version, ?verdict, "a plugin of the backup does not pass");
    }
    BackupPackage {
        name: header.map_or_else(|| id.clone(), |header| header.name),
        folder: format!("{id}/{version}"),
        version,
        verdict,
    }
}

fn verdict(directory: &Path, header: &ManifestHeader, verifier: &PluginVerifier) -> BackupVerdict {
    if header.manifest_version != MANIFEST_VERSION {
        return BackupVerdict::Incompatible;
    }
    let Ok((manifest_bytes, component, signature, locales)) = read_package_parts(directory) else {
        return BackupVerdict::Invalid;
    };
    let manifest = match toml::from_slice::<PluginManifest>(&manifest_bytes) {
        Ok(manifest) => manifest,
        Err(_) => return BackupVerdict::Invalid,
    };
    if let Err(error) = validate_manifest(&manifest) {
        return if error.downcast_ref::<ManifestRejection>().is_some() {
            BackupVerdict::Incompatible
        } else {
            BackupVerdict::Invalid
        };
    }
    if check_app_version(&manifest, APP_VERSION).is_err() {
        return BackupVerdict::Incompatible;
    }
    let withdrawn = verifier
        .is_package_revoked(&package_digest(&manifest_bytes, &component, &locales))
        .unwrap_or(true)
        || manifest.verifying_key().is_ok_and(|key| {
            verifier
                .is_key_withdrawn(&key_fingerprint(&key))
                .unwrap_or(true)
        });
    match verifier.verify_parts(manifest_bytes, component, signature, locales) {
        Ok(_) => BackupVerdict::Accepted,
        Err(VerifyError::UntrustedKey { .. }) => BackupVerdict::Untrusted,
        Err(VerifyError::Other(_)) if withdrawn => BackupVerdict::Withdrawn,
        Err(VerifyError::Other(error)) => {
            tracing::debug!(%error, "a plugin package of the backup was refused");
            BackupVerdict::Invalid
        }
    }
}

#[cfg(test)]
#[path = "from_backup_tests.rs"]
mod tests;
