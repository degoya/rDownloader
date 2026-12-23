//! Regrouping auto-named packages once the online check revealed the real file names.

use std::collections::HashMap;

use anyhow::Result;
use rd_core::{BatchId, CollectorPackageId, DownloadPriority, EventEnvelope};
use sqlx::{Connection, SqliteConnection};

use super::{collector_event, delete_empty_packages, insert};
use crate::{collector_store::insert_event, facade_marked_names::unmarked, parse_id};

/// `(id, file_name, url, package_id, category_id, priority, provider, file_name_declared,
/// playlist_title)` row used while regrouping; the priority only when it was chosen
/// (RD-1590-06), so a new package inherits as its members' package did.
///
/// The provider and whether the name was declared travel with the row because grouping needs
/// them: a container the source named is a release of its own and must not be merged back
/// into a package named after the indexer's host. The playlist title is the one the media probe
/// listed the link from (RD-1250-03).
type RegroupRow = (
    String,
    Option<String>,
    String,
    String,
    Option<String>,
    Option<i64>,
    Option<String>,
    i64,
    Option<String>,
);

/// One batch's candidates together with the packages grouping proposes for them, carried from
/// the read phase into the write transaction.
struct RegroupPlan {
    batch_id: BatchId,
    candidates: Vec<RegroupRow>,
    groups: Vec<rd_collector::Group>,
    /// See [`followed_packages`].
    followed: HashMap<String, usize>,
}

/// A package made by a regroup, and the one that holds the archive password it is still to get.
/// Only the vault can write a second entry, and it is not reached from here, so the facade
/// copies the value once the regroup is committed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct PasswordCopy {
    pub(crate) from: CollectorPackageId,
    pub(crate) to: CollectorPackageId,
}

/// Re-derives auto-named packages of the given batches from current file names
/// (multipart sets become one package once the online check revealed the real names). A link
/// somebody moved by hand or a LinkFilter rule filed keeps its package (RD-1630-07).
pub(crate) async fn regroup(
    connection: &mut SqliteConnection,
    batch_ids: &[BatchId],
) -> Result<(Vec<PasswordCopy>, EventEnvelope)> {
    // Read and group first, write afterwards. Grouping parses a URL and analyses a name for
    // every candidate of every batch, and it used to run inside the write transaction — the
    // one the serialized writer holds, so the whole database waited on it. Nothing can slip in
    // between the two phases: every mutation goes through the single writer connection this
    // function borrows for the whole command, so the shorter transaction costs no lost update.
    let mut planned: Vec<RegroupPlan> = Vec::new();
    for batch_id in batch_ids {
        let candidates: Vec<RegroupRow> = sqlx::query_as(
            "SELECT c.id, c.file_name, c.url, c.package_id, p.category_id, \
             CASE WHEN p.priority_chosen = 1 THEN p.priority END, c.provider, c.file_name_declared, \
             CASE WHEN json_valid(c.media_json) THEN json_extract(c.media_json, '$.playlist_title') END \
             FROM link_candidates c \
             JOIN collector_packages p ON p.id = c.package_id \
             WHERE c.batch_id = ? AND p.auto_named = 1 AND c.state NOT IN ('enqueued', 'resolving') \
             AND c.package_set_by IS NULL \
             ORDER BY p.position, c.position",
        )
        .bind(batch_id.to_string())
        .fetch_all(&mut *connection)
        .await?;
        if candidates.is_empty() {
            continue;
        }
        let groups = {
            let hosts: Vec<String> = candidates
                .iter()
                .map(|(_, _, url, ..)| {
                    url::Url::parse(url)
                        .ok()
                        .and_then(|value| value.host_str().map(str::to_owned))
                        .unwrap_or_default()
                })
                .collect();
            // A package named after its links takes no password into its name (RD-1640-03).
            let names = unmarked(candidates.iter().map(|candidate| candidate.1.as_deref()));
            let inputs: Vec<rd_collector::GroupInput<'_>> = candidates
                .iter()
                .enumerate()
                .map(
                    |(index, (_, _, _, _, _, _, provider, declared, playlist))| {
                        rd_collector::GroupInput {
                            index,
                            file_name: names[index].as_deref(),
                            host: &hosts[index],
                            standalone: *declared != 0
                                && matches!(
                                    provider.as_deref(),
                                    Some(rd_core::NZB_PROVIDER | rd_core::TORRENT_PROVIDER)
                                ),
                            // The folder a link came from is not stored on the candidate, and it
                            // does not have to be: a package a source named is not auto-named
                            // (RD-120-17) and never reaches this query at all. The playlist a
                            // video was listed from is (RD-1250-03): its entries (and the
                            // playlist's own link, which carries the first of them) form one
                            // package named after it, however many playlists the paste held. The
                            // package stays auto-named, so the package-name rules tidy it like
                            // any derived name.
                            package_hint: playlist.as_deref(),
                        }
                    },
                )
                .collect();
            rd_collector::group_links(&inputs, None, "Links")
        };
        planned.push(RegroupPlan {
            batch_id: *batch_id,
            candidates,
            groups,
            followed: followed_packages(connection, *batch_id).await?,
        });
    }
    let mut tx = connection.begin().await?;
    let mut changed = 0_usize;
    let mut touched: Vec<CollectorPackageId> = Vec::new();
    // The new packages with the former packages of their links.
    let mut created: Vec<(CollectorPackageId, Vec<String>)> = Vec::new();
    for plan in &planned {
        let RegroupPlan {
            batch_id,
            candidates,
            groups,
            followed,
        } = plan;
        for group in groups {
            let members: Vec<&RegroupRow> = group
                .members
                .iter()
                .map(|index| &candidates[*index])
                .collect();
            // Reuse the package most members already live in when its name matches.
            let existing: Option<String> = sqlx::query_scalar(
                "SELECT id FROM collector_packages WHERE batch_id = ? AND auto_named = 1 AND name = ? COLLATE NOCASE",
            )
            .bind(batch_id.to_string())
            .bind(&group.name)
            .fetch_optional(&mut *tx)
            .await?;
            let package_id = match (existing, package_to_rename(&members, followed)) {
                (Some(id), _) => id,
                (None, Some(id)) => {
                    sqlx::query(
                        "UPDATE collector_packages SET name = ?, updated_at = ? WHERE id = ?",
                    )
                    .bind(&group.name)
                    .bind(rd_core::Timestamp::now())
                    .bind(&id)
                    .execute(&mut *tx)
                    .await?;
                    id
                }
                (None, None) => {
                    let (category, priority) = (&members[0].4, members[0].5);
                    let id = insert(
                        &mut tx,
                        *batch_id,
                        &group.name,
                        true,
                        category.as_deref().map(parse_id).transpose()?,
                        priority.map(|value| {
                            DownloadPriority::from_i32(i32::try_from(value).unwrap_or_default())
                        }),
                    )
                    .await?;
                    let mut former: Vec<String> = Vec::new();
                    for member in &members {
                        if !former.contains(&member.3) {
                            former.push(member.3.clone());
                        }
                    }
                    inherit_unpacking(&mut tx, id, &former).await?;
                    created.push((id, former));
                    id.to_string()
                }
            };
            for (position, member) in members.iter().enumerate() {
                if member.3 != package_id {
                    changed += 1;
                    touched.push(parse_id(&member.3)?);
                }
                sqlx::query("UPDATE link_candidates SET package_id = ?, position = ? WHERE id = ?")
                    .bind(&package_id)
                    .bind(i64::try_from(position)? + 1)
                    .bind(&member.0)
                    .execute(&mut *tx)
                    .await?;
            }
            touched.push(parse_id(&package_id)?);
        }
    }
    name_moved_playlists(&mut tx, batch_ids).await?;
    // The regroup after the online check is where sources two and three finally have
    // something to say: until the probe came back the names were the address's last segment
    // and no size was known (RD-110-18). Every package the pass touched is recomputed,
    // including the ones links were taken *out* of, whose groups may now have one member.
    touched.sort_unstable();
    touched.dedup();
    crate::collector_mirrors::assign(&mut tx, &touched).await?;
    // Before the emptied packages go: a deleted one releases its password.
    let copies = inherit_passwords(&mut tx, &created).await?;
    delete_empty_packages(&mut tx).await?;
    let event = collector_event(serde_json::json!({ "regrouped_candidates": changed }));
    insert_event(&mut tx, &event).await?;
    tx.commit().await?;
    Ok((copies, event))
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

/// The followed package whose other links are all in this group.
fn package_to_rename(members: &[&RegroupRow], followed: &HashMap<String, usize>) -> Option<String> {
    members.iter().map(|member| &member.3).find_map(|former| {
        let here = members.iter().filter(|member| member.3 == *former).count();
        (followed.get(former) == Some(&here)).then(|| former.clone())
    })
}

/// Gives a new package the unpack level and the script of the packages its links come from, the
/// first one that states each.
async fn inherit_unpacking(
    tx: &mut SqliteConnection,
    package: CollectorPackageId,
    former: &[String],
) -> Result<()> {
    for source in former {
        sqlx::query(
            "UPDATE collector_packages SET \
             postprocess_level = COALESCE(postprocess_level, \
               (SELECT postprocess_level FROM collector_packages WHERE id = ?)), \
             script = COALESCE(script, (SELECT script FROM collector_packages WHERE id = ?)) \
             WHERE id = ?",
        )
        .bind(source)
        .bind(source)
        .bind(package.to_string())
        .execute(&mut *tx)
        .await?;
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
    created: &[(CollectorPackageId, Vec<String>)],
) -> Result<Vec<PasswordCopy>> {
    let mut taken: HashMap<&str, CollectorPackageId> = HashMap::new();
    let mut copies = Vec::new();
    for (package, former) in created {
        for source in former {
            if let Some(holder) = taken.get(source.as_str()) {
                copies.push(PasswordCopy {
                    from: *holder,
                    to: *package,
                });
                break;
            }
            let held: Option<(Option<String>, bool)> = sqlx::query_as(
                "SELECT password_ref, EXISTS (SELECT 1 FROM link_candidates c \
                 WHERE c.package_id = collector_packages.id AND c.state != 'enqueued') \
                 FROM collector_packages WHERE id = ?",
            )
            .bind(source)
            .fetch_optional(&mut *tx)
            .await?;
            let Some((Some(reference), stays)) = held else {
                continue;
            };
            if stays {
                copies.push(PasswordCopy {
                    from: parse_id(source)?,
                    to: *package,
                });
                break;
            }
            sqlx::query("UPDATE collector_packages SET password_ref = NULL WHERE id = ?")
                .bind(source)
                .execute(&mut *tx)
                .await?;
            // The trigger on the column has just released the entry; it is not free, it moves.
            sqlx::query("DELETE FROM archive_password_sweep WHERE reference = ?")
                .bind(&reference)
                .execute(&mut *tx)
                .await?;
            sqlx::query("UPDATE collector_packages SET password_ref = ? WHERE id = ?")
                .bind(&reference)
                .bind(package.to_string())
                .execute(&mut *tx)
                .await?;
            taken.insert(source, *package);
            break;
        }
    }
    Ok(copies)
}
