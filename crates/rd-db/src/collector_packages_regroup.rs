//! Regrouping auto-named packages once the online check revealed the real file names.
//!
//! Every write of the service waits for the one writer connection, so a pass reads each table once
//! and writes in blocks of rows, however many groups a batch falls into (RD-1650-16). What it is
//! going to write is worked out in memory first ([`plan`]).

use std::collections::{HashMap, HashSet};

use anyhow::Result;
use rd_core::{BatchId, CollectorPackageId, EventEnvelope};
use sqlx::{Connection, SqliteConnection, SqlitePool};

use super::{collector_event, delete_empty_packages};
use crate::{collector_store::insert_event, download_figures::id_list, parse_id};

#[path = "collector_packages_regroup_plan.rs"]
mod plan;

use plan::{NewPackage, PackageNames, RegroupRow, Writes, grouped};

/// One batch's links and the packages grouping proposes for them.
struct RegroupPlan {
    batch_id: BatchId,
    candidates: Vec<RegroupRow>,
    groups: Vec<rd_collector::Group>,
    /// See [`followed_packages`].
    followed: HashMap<String, usize>,
}

/// The grouping of one batch, worked out before the writer is asked. The groups follow from the
/// rows alone, so they hold for as long as the writer reads the same rows.
#[derive(Debug)]
pub(crate) struct RegroupDraft {
    batch_id: BatchId,
    candidates: Vec<RegroupRow>,
    groups: Vec<rd_collector::Group>,
}

/// A package made by a regroup, and the one that holds the archive password it is still to get.
/// Only the vault can write a second entry, and it is not reached from here, so the facade
/// copies the value once the regroup is committed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct PasswordCopy {
    pub(crate) from: CollectorPackageId,
    pub(crate) to: CollectorPackageId,
}

/// Groups the batches on a reader connection, for [`regroup`] to use while they are unchanged.
pub(crate) async fn draft_regroup(
    pool: &SqlitePool,
    batch_ids: &[BatchId],
) -> Result<Vec<RegroupDraft>> {
    let mut drafts = Vec::with_capacity(batch_ids.len());
    for batch_id in batch_ids {
        let candidates = candidate_rows(pool, *batch_id).await?;
        let groups = grouped(&candidates);
        drafts.push(RegroupDraft {
            batch_id: *batch_id,
            candidates,
            groups,
        });
    }
    Ok(drafts)
}

/// Re-derives auto-named packages of the given batches from current file names
/// (multipart sets become one package once the online check revealed the real names). A link
/// somebody moved by hand or a LinkFilter rule filed keeps its package (RD-1630-07).
///
/// `drafts` only save work: a batch that changed since its draft was made, or has none, is
/// grouped here from the rows as they are now.
pub(crate) async fn regroup(
    connection: &mut SqliteConnection,
    batch_ids: &[BatchId],
    mut drafts: Vec<RegroupDraft>,
) -> Result<(Vec<PasswordCopy>, EventEnvelope)> {
    // Read and group first, write afterwards. Nothing can slip in between the two phases: every
    // mutation goes through the single writer connection this function borrows for the whole
    // command, so the shorter transaction costs no lost update.
    let mut planned: Vec<RegroupPlan> = Vec::new();
    for (index, batch_id) in batch_ids.iter().enumerate() {
        if batch_ids[..index].contains(batch_id) {
            continue;
        }
        let candidates = candidate_rows(&mut *connection, *batch_id).await?;
        if candidates.is_empty() {
            continue;
        }
        let drafted = drafts
            .iter()
            .position(|draft| draft.batch_id == *batch_id && draft.candidates == candidates);
        let groups = match drafted {
            Some(at) => drafts.swap_remove(at).groups,
            None => grouped(&candidates),
        };
        planned.push(RegroupPlan {
            batch_id: *batch_id,
            candidates,
            groups,
            followed: followed_packages(connection, *batch_id).await?,
        });
    }
    let mut tx = connection.begin().await?;
    let mut writes = Writes::default();
    for plan in &planned {
        let mut names = PackageNames::read(&mut tx, plan.batch_id).await?;
        for group in &plan.groups {
            writes.group(plan, group, &mut names)?;
        }
    }
    writes.store(&mut tx).await?;
    name_moved_playlists(&mut tx, batch_ids).await?;
    // The regroup after the online check is where sources two and three finally have
    // something to say: until the probe came back the names were the address's last segment
    // and no size was known (RD-110-18). Every package the pass touched is recomputed,
    // including the ones links were taken *out* of, whose groups may now have one member.
    let mut touched = std::mem::take(&mut writes.touched);
    touched.sort_unstable();
    touched.dedup();
    crate::collector_mirrors::assign(&mut tx, &touched).await?;
    // Before the emptied packages go: a deleted one releases its password.
    let copies = inherit_passwords(&mut tx, &writes.created).await?;
    delete_empty_packages(&mut tx).await?;
    let event = collector_event(serde_json::json!({ "regrouped_candidates": writes.changed }));
    insert_event(&mut tx, &event).await?;
    tx.commit().await?;
    Ok((copies, event))
}

/// The links of a batch a regroup may move, in list order. The priority only when it was chosen
/// (RD-1590-06), so a new package inherits as its members' package did.
async fn candidate_rows<'e>(
    executor: impl sqlx::SqliteExecutor<'e>,
    batch_id: BatchId,
) -> Result<Vec<RegroupRow>> {
    Ok(sqlx::query_as(
        "SELECT c.id, c.file_name, c.url, c.package_id, c.position, p.category_id, \
         CASE WHEN p.priority_chosen = 1 THEN p.priority END AS priority, \
         c.provider, c.file_name_declared, \
         CASE WHEN json_valid(c.media_json) \
           THEN json_extract(c.media_json, '$.playlist_title') END AS playlist_title \
         FROM link_candidates c \
         JOIN collector_packages p ON p.id = c.package_id \
         WHERE c.batch_id = ? AND p.auto_named = 1 AND c.state NOT IN ('enqueued', 'resolving') \
         AND c.package_set_by IS NULL \
         ORDER BY p.position, c.position",
    )
    .bind(batch_id.to_string())
    .fetch_all(executor)
    .await?)
}

/// The auto-named packages of a batch that hold a link moved into them by hand, each with the
/// number of its other links (RD-1630-07). When those get a new name together, the package takes
/// it instead of leaving the moved link behind under the old one. One a LinkFilter rule filed
/// into is none of them: the rule stated its name.
async fn followed_packages(
    connection: &mut SqliteConnection,
    batch_id: BatchId,
) -> Result<HashMap<String, usize>> {
    let rows: Vec<(String, i64)> = sqlx::query_as(
        "SELECT p.id, COUNT(CASE WHEN c.package_set_by IS NULL THEN 1 END) \
         FROM collector_packages p JOIN link_candidates c ON c.package_id = p.id \
         WHERE p.batch_id = ? AND p.auto_named = 1 AND c.state != 'enqueued' \
         GROUP BY p.id \
         HAVING COUNT(CASE WHEN c.package_set_by = 'hand' THEN 1 END) > 0 \
         AND COUNT(CASE WHEN c.package_set_by = 'rule' THEN 1 END) = 0",
    )
    .bind(batch_id.to_string())
    .fetch_all(connection)
    .await?;
    rows.into_iter()
        .map(|(id, others)| Ok((id, usize::try_from(others)?)))
        .collect()
}

/// Names the auto-named packages that hold nothing but one playlist moved into them by hand
/// after that playlist (RD-1640-08). No other link of such a package can name it, and the
/// playlist's title was not known when its link was moved. The link keeps the batch it was
/// pasted with, so the package may belong to another one.
async fn name_moved_playlists(tx: &mut SqliteConnection, batch_ids: &[BatchId]) -> Result<()> {
    for batch_id in batch_ids {
        let named: Vec<(String, String)> = sqlx::query_as(
            "SELECT id, MIN(title) FROM (\
               SELECT p.id, p.name, c.package_set_by, \
               CASE WHEN json_valid(c.media_json) \
                 THEN TRIM(json_extract(c.media_json, '$.playlist_title')) END AS title \
               FROM collector_packages p JOIN link_candidates c ON c.package_id = p.id \
               WHERE p.auto_named = 1 AND c.state != 'enqueued' \
               AND p.id IN (SELECT package_id FROM link_candidates WHERE batch_id = ?)) \
             GROUP BY id \
             HAVING COUNT(*) = COUNT(CASE WHEN package_set_by = 'hand' AND title != '' THEN 1 END) \
             AND COUNT(DISTINCT title) = 1 AND MIN(name) != MIN(title)",
        )
        .bind(batch_id.to_string())
        .fetch_all(&mut *tx)
        .await?;
        for (id, title) in named {
            sqlx::query("UPDATE collector_packages SET name = ?, updated_at = ? WHERE id = ?")
                .bind(title)
                .bind(rd_core::Timestamp::now())
                .bind(id)
                .execute(&mut *tx)
                .await?;
        }
    }
    Ok(())
}

/// Hands the new packages the archive password of the packages their links come from.
///
/// Every row owns its vault entry (`crate::archive_password`). A former package left without an
/// open link is about to be deleted, so the first new package takes its entry over, in this
/// transaction: a stop right after it loses nothing. Every further one is answered for the facade
/// to write an entry of its own.
async fn inherit_passwords(
    tx: &mut SqliteConnection,
    created: &[NewPackage],
) -> Result<Vec<PasswordCopy>> {
    let sources: HashSet<&str> = created
        .iter()
        .flat_map(|package| package.former.iter().map(String::as_str))
        .collect();
    if sources.is_empty() {
        return Ok(Vec::new());
    }
    // The links have moved by now: whether a former package stays is read as it is after them.
    let held: Vec<(String, String, bool)> = sqlx::query_as(
        "SELECT id, password_ref, EXISTS (SELECT 1 FROM link_candidates c \
         WHERE c.package_id = collector_packages.id AND c.state != 'enqueued') \
         FROM collector_packages \
         WHERE id IN (SELECT value FROM json_each(?)) AND password_ref IS NOT NULL",
    )
    .bind(id_list(&sources.into_iter().collect::<Vec<_>>())?)
    .fetch_all(&mut *tx)
    .await?;
    let held: HashMap<&str, (&str, bool)> = held
        .iter()
        .map(|(id, reference, stays)| (id.as_str(), (reference.as_str(), *stays)))
        .collect();
    let mut taken: HashMap<&str, CollectorPackageId> = HashMap::new();
    let mut copies = Vec::new();
    for package in created {
        let Some((source, (reference, stays))) = package
            .former
            .iter()
            .find_map(|source| Some((source.as_str(), *held.get(source.as_str())?)))
        else {
            continue;
        };
        if stays {
            copies.push(PasswordCopy {
                from: parse_id(source)?,
                to: package.id,
            });
            continue;
        }
        if let Some(holder) = taken.get(source) {
            copies.push(PasswordCopy {
                from: *holder,
                to: package.id,
            });
            continue;
        }
        sqlx::query("UPDATE collector_packages SET password_ref = NULL WHERE id = ?")
            .bind(source)
            .execute(&mut *tx)
            .await?;
        // The trigger on the column has just released the entry; it is not free, it moves.
        sqlx::query("DELETE FROM archive_password_sweep WHERE reference = ?")
            .bind(reference)
            .execute(&mut *tx)
            .await?;
        sqlx::query("UPDATE collector_packages SET password_ref = ? WHERE id = ?")
            .bind(reference)
            .bind(package.id.to_string())
            .execute(&mut *tx)
            .await?;
        taken.insert(source, package.id);
    }
    Ok(copies)
}
