//! The installed plugin packages, copied into a backup (RD-1720-05).
//!
//! What is taken is the packages themselves, every kept version, as they lie in the plugin folder:
//! a restore finds the same plugins without a repository, and a plugin nobody else has is not lost.
//! Which one is switched off, which version runs, which keys are trusted and which packages are
//! withdrawn is in the database copy.
//!
//! Only the files of a package are taken (`is_plugin_member`): not what an install left half-done,
//! no link. A package goes in whole or not at all. A plugin that cannot be read does not keep the
//! backup from being written; the manifest counts it.

use std::io;
use std::path::Path;

use rd_files::durable::remove_any;

use crate::manifest::{
    LeftOut, MAX_PLUGIN_BYTES, MAX_PLUGIN_FILES, PLUGINS_LEFT_OUT, PLUGINS_PREFIX, PartKind,
    is_plugin_member,
};
use crate::user_files::{Copied, copy_file};

/// What a run staged of the plugin folder.
#[derive(Debug, Default)]
pub(crate) struct CollectedPlugins {
    pub(crate) parts: Vec<(String, PartKind)>,
    pub(crate) left_out: Option<LeftOut>,
    /// Whether the archive answers for the plugins; not when the folder cannot be read or holds
    /// more than a backup does.
    pub(crate) included: bool,
}

impl CollectedPlugins {
    fn none(root: &Path, count: u64, reason: &str) -> Self {
        tracing::warn!(path = %root.display(), reason, "the plugins are left out of the backup");
        Self {
            left_out: Some(left_out(count)),
            ..Self::default()
        }
    }
}

fn left_out(count: u64) -> LeftOut {
    LeftOut {
        code: PLUGINS_LEFT_OUT.to_owned(),
        count,
    }
}

/// Copies every package below `root` into `staging/plugins`.
///
/// # Errors
///
/// When the staging cannot be written; a package that cannot be read is left out.
pub(crate) fn collect(root: &Path, staging: &Path) -> anyhow::Result<CollectedPlugins> {
    let packages = match packages(root) {
        Ok(packages) => packages,
        // Nothing was ever installed.
        Err(error) if error.kind() == io::ErrorKind::NotFound => Vec::new(),
        Err(error) => return Ok(CollectedPlugins::none(root, 1, &error.to_string())),
    };
    let count = packages.len() as u64;
    let mut collected = CollectedPlugins {
        included: true,
        ..CollectedPlugins::default()
    };
    let (mut skipped, mut room) = (0_u64, MAX_PLUGIN_BYTES);
    for package in packages {
        match copy_package(root, &package, staging, room)? {
            Package::Whole { members, bytes } => {
                room -= bytes;
                collected
                    .parts
                    .extend(members.into_iter().map(|name| (name, PartKind::Plugin)));
            }
            // Removed while the backup ran: it is gone here too.
            Package::Gone => remove_any(&staging.join(PLUGINS_PREFIX).join(&package))?,
            Package::Unreadable(reason) => {
                tracing::warn!(%package, %reason, "a plugin cannot be backed up");
                remove_any(&staging.join(PLUGINS_PREFIX).join(&package))?;
                skipped += 1;
            }
        }
        if room == 0 || collected.parts.len() > MAX_PLUGIN_FILES {
            remove_any(&staging.join(PLUGINS_PREFIX))?;
            return Ok(CollectedPlugins::none(
                root,
                count,
                "larger than a backup holds",
            ));
        }
    }
    collected.left_out = (skipped > 0).then(|| left_out(skipped));
    Ok(collected)
}

/// `<plugin id>/<version>` of every package folder, sorted.
fn packages(root: &Path) -> io::Result<Vec<String>> {
    let mut found = Vec::new();
    for plugin in folders(root)? {
        // One removed since the listing has no versions any more.
        for version in folders(&root.join(&plugin)).unwrap_or_default() {
            if is_plugin_member(&format!(
                "{PLUGINS_PREFIX}/{plugin}/{version}/manifest.toml"
            )) {
                found.push(format!("{plugin}/{version}"));
            }
        }
    }
    found.sort();
    Ok(found)
}

fn folders(directory: &Path) -> io::Result<Vec<String>> {
    let mut names = Vec::new();
    for entry in std::fs::read_dir(directory)? {
        let entry = entry?;
        if entry.file_type()?.is_dir()
            && let Some(name) = entry.file_name().to_str()
        {
            names.push(name.to_owned());
        }
    }
    Ok(names)
}

enum Package {
    Whole { members: Vec<String>, bytes: u64 },
    Gone,
    Unreadable(String),
}

fn copy_package(root: &Path, package: &str, staging: &Path, room: u64) -> anyhow::Result<Package> {
    let files = match package_files(&root.join(package)) {
        Ok(files) => files,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Package::Gone),
        Err(error) => return Ok(Package::Unreadable(error.to_string())),
    };
    let (mut members, mut bytes) = (Vec::with_capacity(files.len()), 0_u64);
    for file in files {
        let member = format!("{PLUGINS_PREFIX}/{package}/{file}");
        if !is_plugin_member(&member) {
            continue;
        }
        let from = root.join(package).join(&file);
        match copy_file(&from, &staging.join(&member), room - bytes)? {
            Copied::Whole(size) => {
                bytes += size;
                members.push(member);
            }
            Copied::Missing => return Ok(Package::Gone),
            Copied::Refused(reason) => return Ok(Package::Unreadable(reason)),
        }
    }
    for needed in ["manifest.toml", "component.wasm"] {
        if !members.iter().any(|member| member.ends_with(needed)) {
            return Ok(Package::Unreadable(format!("no {needed}")));
        }
    }
    Ok(Package::Whole { members, bytes })
}

/// The plain files of a package folder and of its `locales`, sorted.
fn package_files(folder: &Path) -> io::Result<Vec<String>> {
    let mut files = Vec::new();
    for (directory, below) in [
        (folder.to_path_buf(), ""),
        (folder.join("locales"), "locales/"),
    ] {
        let entries = match std::fs::read_dir(&directory) {
            Err(error) if !below.is_empty() && error.kind() == io::ErrorKind::NotFound => continue,
            entries => entries?,
        };
        for entry in entries {
            let entry = entry?;
            if entry.file_type()?.is_file()
                && let Some(name) = entry.file_name().to_str()
            {
                files.push(format!("{below}{name}"));
            }
        }
    }
    files.sort();
    Ok(files)
}
