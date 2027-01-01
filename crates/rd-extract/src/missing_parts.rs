//! Whether a package is short of a file, or of a part of one, that nothing made good.

use anyhow::Result;
use rd_core::{DownloadFile, DownloadKind, DownloadPackage, DownloadState};
use rd_core::{PostprocessKind, PostprocessState};
use rd_db::Database;

/// Whether `package` is incomplete, so that it is never `Completed` whatever its steps made of the
/// rest (RD-1190-13).
///
/// In a Usenet package a lost file, or one with zeros where the missing articles belong, is made
/// good by PAR2 alone (RD-1400-06). `par2_answered` says that PAR2 judged the payload in this run;
/// an earlier run's verdict counts as well, since the set may be deleted by now. Without one - the
/// package never had PAR2, lost it, or runs at a level that does not repair - the damage stands.
/// A recovery file that did not arrive is no damage by itself.
pub(crate) async fn incomplete(
    database: &Database,
    package: &DownloadPackage,
    files: &[DownloadFile],
    par2_answered: bool,
) -> Result<bool> {
    if package.kind != DownloadKind::Usenet {
        return Ok(rd_core::parts_missing(package.kind, files));
    }
    if par2_answered || !damaged(database, package, files).await? {
        return Ok(false);
    }
    let repaired = database
        .list_postprocess_steps(&package.id.to_string())
        .await?
        .iter()
        .any(|step| {
            step.kind == PostprocessKind::Par2 && step.state == PostprocessState::Completed
        });
    Ok(!repaired)
}

/// Whether a payload file of a Usenet package is lost or finished with holes.
async fn damaged(
    database: &Database,
    package: &DownloadPackage,
    files: &[DownloadFile],
) -> Result<bool> {
    let payload = || files.iter().filter(|file| !file.recovery);
    if payload().any(|file| matches!(file.state, DownloadState::Failed | DownloadState::Blocked)) {
        return Ok(true);
    }
    let Some(import_id) = package.nzb_import_id else {
        return Ok(false);
    };
    let damage = database.nzb_file_damage(import_id).await?;
    Ok(payload()
        .filter(|file| file.state == DownloadState::Completed)
        .any(|file| {
            damage
                .iter()
                .any(|nzb| Some(nzb.id) == file.nzb_file_id && nzb.refused_bytes > 0)
        }))
}
