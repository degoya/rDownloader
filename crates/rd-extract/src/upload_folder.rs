//! The folder a package has at an upload destination (RD-1650-22), for rclone and object storage.
//!
//! Two packages can have one name, and what the later one overwrote was the only copy after
//! "move". So a package takes a folder nobody has: neither a package of ours, which the record says,
//! nor anybody else, which the destination says. A taken name moves on to `Name (2)`, `Name (3)`, and
//! so on. The choice is recorded before the first byte is sent, and from then on it is the package's
//! folder there: a repeated upload uses it again, also after a stop between two files or a new name
//! for the package.
//!
//! A folder that is at the destination without a record, from before this rule or from another
//! program, is somebody else's. A destination that cannot say what it holds is given nothing.
//!
//! The upload plugins need none of this: they are handed the package's id and name the folder
//! after it, so no two packages meet there.

use std::collections::HashSet;

use anyhow::{Context, Result};
use rd_files::{folded_name, sanitize_file_name};

use crate::{
    Inner,
    steps::{Outcome, codes},
};

/// The answer to where a package goes.
pub(crate) enum Reserved {
    Folder(String),
    /// The destination did not say which folders it has; why, in its own words.
    Unknown(String),
    /// The service is stopping.
    Stopped,
}

/// The package's folder at `place`: the recorded one, or the first free one, recorded now.
///
/// `list` names the folders the destination has, whoever made them; it is asked only for a package
/// without a folder there.
pub(crate) async fn reserve<F>(
    inner: &Inner,
    owner: &str,
    place: &str,
    package_name: &str,
    list: F,
) -> Result<Reserved>
where
    F: Future<Output = Result<Vec<String>, String>>,
{
    let id: rd_core::PackageId = owner.parse().context("owner is not a package id")?;
    if let Some(folder) = inner.database.package_upload_folder(id, place).await? {
        return Ok(Reserved::Folder(folder));
    }
    let listed = tokio::select! {
        () = inner.shutdown.cancelled() => return Ok(Reserved::Stopped),
        listed = list => listed,
    };
    let taken: HashSet<String> = match listed {
        Ok(folders) => folders.iter().map(|folder| folded_name(folder)).collect(),
        Err(detail) => return Ok(Reserved::Unknown(detail)),
    };
    let name = sanitize_file_name(package_name);
    let mut candidate = name.clone();
    let mut number = 1_u64;
    // Ends: only so many names are taken.
    let folder = loop {
        if !taken.contains(&folded_name(&candidate))
            && let Some(folder) = inner
                .database
                .claim_upload_folder(id, place.to_owned(), candidate)
                .await?
        {
            break folder;
        }
        number += 1;
        candidate = format!("{name} ({number})");
    };
    rd_core::failpoint!("postprocess.after_upload_folder_recorded", || {
        anyhow::anyhow!("crash point: the folder is recorded and nothing is sent yet")
    });
    Ok(Reserved::Folder(folder))
}

/// What the step says when the destination did not name its folders.
pub(crate) fn unknown(detail: &str) -> Outcome<'static> {
    Outcome::new(
        codes::UPLOAD_FOLDER_UNKNOWN,
        &[("detail", crate::steps::truncate(detail))],
        format!(
            "nothing was uploaded: the destination did not say which folders it already has: {detail}"
        ),
    )
}
