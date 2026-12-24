//! The regroup as it was before RD-1650-16: one query per group and one write per link. The tests
//! beside this file hold the regroup in use to its result, group for group.

use std::collections::{HashMap, HashSet};

use anyhow::Result;
use rd_core::{BatchId, CollectorPackageId, DownloadPriority, MirrorHint};
use sqlx::{Connection, FromRow, SqliteConnection};

use crate::{
    collector_packages::{delete_empty_packages, insert},
    facade_marked_names::unmarked,
    parse_id,
};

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

struct RegroupPlan {
    batch_id: BatchId,
    candidates: Vec<RegroupRow>,
    groups: Vec<rd_collector::Group>,
    followed: HashMap<String, usize>,
}

pub(super) async fn regroup(
    connection: &mut SqliteConnection,
    batch_ids: &[BatchId],
) -> Result<()> {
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
    let mut touched: Vec<CollectorPackageId> = Vec::new();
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
    touched.sort_unstable();
    touched.dedup();
    assign(&mut tx, &touched).await?;
    inherit_passwords(&mut tx, &created).await?;
    delete_empty_packages(&mut tx).await?;
    tx.commit().await?;
    Ok(())
}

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

fn package_to_rename(members: &[&RegroupRow], followed: &HashMap<String, usize>) -> Option<String> {
    members.iter().map(|member| &member.3).find_map(|former| {
        let here = members.iter().filter(|member| member.3 == *former).count();
        (followed.get(former) == Some(&here)).then(|| former.clone())
    })
}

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

async fn inherit_passwords(
    tx: &mut SqliteConnection,
    created: &[(CollectorPackageId, Vec<String>)],
) -> Result<()> {
    let mut taken: HashSet<&str> = HashSet::new();
    for (package, former) in created {
        for source in former {
            if taken.contains(source.as_str()) {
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
                break;
            }
            sqlx::query("UPDATE collector_packages SET password_ref = NULL WHERE id = ?")
                .bind(source)
                .execute(&mut *tx)
                .await?;
            sqlx::query("DELETE FROM archive_password_sweep WHERE reference = ?")
                .bind(&reference)
                .execute(&mut *tx)
                .await?;
            sqlx::query("UPDATE collector_packages SET password_ref = ? WHERE id = ?")
                .bind(&reference)
                .bind(package.to_string())
                .execute(&mut *tx)
                .await?;
            taken.insert(source);
            break;
        }
    }
    Ok(())
}

#[derive(FromRow)]
struct MirrorRow {
    id: String,
    url: String,
    file_name: Option<String>,
    file_name_declared: i64,
    size: Option<i64>,
    mirror_pinned: i64,
    mirror_declared: Option<String>,
    mirror_quality: Option<String>,
    mirror_language: Option<String>,
}

const MIRROR_SELECT: &str = "SELECT id, url, file_name, file_name_declared, size, \
     mirror_pinned, mirror_declared, mirror_quality, mirror_language FROM link_candidates \
     WHERE package_id = ? ORDER BY position, created_at, id";

async fn read_separations(
    connection: &mut SqliteConnection,
    package: CollectorPackageId,
) -> Result<rd_collector::MirrorSeparations> {
    let pairs: Vec<(String, String)> = sqlx::query_as(
        "SELECT s.left_id, s.right_id FROM collector_mirror_separations s \
         JOIN link_candidates l ON l.id = s.left_id \
         JOIN link_candidates r ON r.id = s.right_id \
         WHERE l.package_id = ? AND r.package_id = ?",
    )
    .bind(package.to_string())
    .bind(package.to_string())
    .fetch_all(&mut *connection)
    .await?;
    Ok(rd_collector::MirrorSeparations::new(pairs))
}

async fn assign(connection: &mut SqliteConnection, packages: &[CollectorPackageId]) -> Result<()> {
    let preference = crate::collector_mirrors::read_preference(&mut *connection).await?;
    for package in packages {
        let rows: Vec<MirrorRow> = sqlx::query_as(MIRROR_SELECT)
            .bind(package.to_string())
            .fetch_all(&mut *connection)
            .await?;
        if rows.is_empty() {
            continue;
        }
        let separations = read_separations(&mut *connection, *package).await?;
        let hints: Vec<Option<MirrorHint>> = rows
            .iter()
            .map(|row| {
                row.mirror_declared
                    .as_deref()
                    .map(str::trim)
                    .filter(|group| !group.is_empty())
                    .map(|group| MirrorHint {
                        group: group.to_owned(),
                        quality: row.mirror_quality.clone(),
                        language: row.mirror_language.clone(),
                    })
            })
            .collect();
        let inputs: Vec<rd_collector::MirrorInput<'_>> = rows
            .iter()
            .enumerate()
            .map(|(index, row)| rd_collector::MirrorInput {
                id: &row.id,
                url: &row.url,
                file_name: row.file_name.as_deref(),
                file_name_declared: row.file_name_declared != 0,
                size: row.size.and_then(|value| u64::try_from(value).ok()),
                hint: hints[index].as_ref(),
                pinned: row.mirror_pinned != 0,
            })
            .collect();
        let groups = rd_collector::group_mirrors(&inputs, &preference, &separations);
        for (row, group) in rows.iter().zip(groups) {
            sqlx::query(
                "UPDATE link_candidates SET mirror_group = ?, mirror_source = ?, \
                 mirror_selected = ?, mirror_pinned = ?, mirror_quality = ?, \
                 mirror_language = ? WHERE id = ?",
            )
            .bind(group.as_ref().map(|entry| entry.group.clone()))
            .bind(
                group
                    .as_ref()
                    .map(|entry| crate::enum_string(entry.source))
                    .transpose()?,
            )
            .bind(i64::from(
                group.as_ref().is_some_and(|entry| entry.selected),
            ))
            .bind(i64::from(group.as_ref().is_some_and(|entry| entry.pinned)))
            .bind(
                group
                    .as_ref()
                    .and_then(|entry| entry.quality.clone())
                    .or_else(|| row.mirror_quality.clone()),
            )
            .bind(
                group
                    .as_ref()
                    .and_then(|entry| entry.language.clone())
                    .or_else(|| row.mirror_language.clone()),
            )
            .bind(&row.id)
            .execute(&mut *connection)
            .await?;
        }
    }
    Ok(())
}
