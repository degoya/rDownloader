//! What one regroup writes, worked out in memory: which package each group gets, and the rows that
//! say so, stored in blocks (RD-1650-16).

use std::collections::{BTreeMap, HashMap, HashSet};

use anyhow::Result;
use rd_core::{BatchId, CollectorPackageId, DownloadPriority, Timestamp};
use sqlx::{QueryBuilder, Sqlite, SqliteConnection};

use super::RegroupPlan;
use crate::{
    collector_packages::next_grabber_position, download_figures::id_list,
    facade_marked_names::unmarked, parse_id,
};

/// Rows per statement; with twelve columns well below SQLite's 32766 bound values.
const ROWS: usize = 500;

/// One link as a regroup reads it.
///
/// The provider and whether the name was declared travel with the row because grouping needs
/// them: a container the source named is a release of its own and must not be merged back
/// into a package named after the indexer's host. The playlist title is the one the media probe
/// listed the link from (RD-1250-03).
#[derive(Debug, PartialEq, sqlx::FromRow)]
pub(super) struct RegroupRow {
    id: String,
    file_name: Option<String>,
    url: String,
    package_id: String,
    position: i64,
    category_id: Option<String>,
    priority: Option<i64>,
    provider: Option<String>,
    file_name_declared: i64,
    playlist_title: Option<String>,
}

/// The packages grouping proposes for a batch's links; the members are places in `candidates`.
pub(super) fn grouped(candidates: &[RegroupRow]) -> Vec<rd_collector::Group> {
    let hosts: Vec<String> = candidates
        .iter()
        .map(|row| {
            url::Url::parse(&row.url)
                .ok()
                .and_then(|value| value.host_str().map(str::to_owned))
                .unwrap_or_default()
        })
        .collect();
    // A package named after its links takes no password into its name (RD-1640-03).
    let names = unmarked(candidates.iter().map(|row| row.file_name.as_deref()));
    let inputs: Vec<rd_collector::GroupInput<'_>> = candidates
        .iter()
        .enumerate()
        .map(|(index, row)| rd_collector::GroupInput {
            index,
            file_name: names[index].as_deref(),
            host: &hosts[index],
            standalone: row.file_name_declared != 0
                && matches!(
                    row.provider.as_deref(),
                    Some(rd_core::NZB_PROVIDER | rd_core::TORRENT_PROVIDER)
                ),
            // The folder a link came from is not stored on the candidate, and it does not have
            // to be: a package a source named is not auto-named (RD-120-17) and never gets
            // here. The playlist a video was listed from is (RD-1250-03): its entries (and the
            // playlist's own link, which carries the first of them) form one package named
            // after it, however many playlists the paste held. The package stays auto-named,
            // so the package-name rules tidy it like any derived name.
            package_hint: row.playlist_title.as_deref(),
        })
        .collect();
    rd_collector::group_links(&inputs, None, "Links")
}

/// The auto-named packages of one batch by their names, ASCII letters in either case, as
/// `name = ? COLLATE NOCASE` compares them. Of several with one name the oldest row answers.
pub(super) struct PackageNames {
    by_name: HashMap<String, BTreeMap<usize, String>>,
    /// Each package's place among the rows, and the name it is found by.
    known: HashMap<String, (usize, String)>,
}

impl PackageNames {
    pub(super) async fn read(tx: &mut SqliteConnection, batch_id: BatchId) -> Result<Self> {
        let rows: Vec<(String, String)> = sqlx::query_as(
            "SELECT id, name FROM collector_packages \
             WHERE batch_id = ? AND auto_named = 1 ORDER BY rowid",
        )
        .bind(batch_id.to_string())
        .fetch_all(tx)
        .await?;
        let mut names = Self {
            by_name: HashMap::with_capacity(rows.len()),
            known: HashMap::with_capacity(rows.len()),
        };
        for (id, name) in rows {
            names.set(&id, &name);
        }
        Ok(names)
    }

    fn find(&self, name: &str) -> Option<&String> {
        self.by_name
            .get(&name.to_ascii_lowercase())?
            .values()
            .next()
    }

    /// Gives a package its name: a new one comes last, a renamed one keeps its place.
    fn set(&mut self, id: &str, name: &str) {
        let place = match self.known.remove(id) {
            Some((place, former)) => {
                if let Some(packages) = self.by_name.get_mut(&former) {
                    packages.remove(&place);
                }
                place
            }
            // One is out of `known` only in the branch above, which puts it back below.
            None => self.known.len(),
        };
        let name = name.to_ascii_lowercase();
        self.by_name
            .entry(name.clone())
            .or_default()
            .insert(place, id.to_owned());
        self.known.insert(id.to_owned(), (place, name));
    }
}

/// A package a regroup makes, with the category and the priority of its first link's.
pub(super) struct NewPackage {
    pub(super) id: CollectorPackageId,
    batch_id: BatchId,
    name: String,
    category_id: Option<String>,
    priority: Option<i64>,
    /// The packages its links come from, each once, in the order of the links.
    pub(super) former: Vec<String>,
}

/// Every row a regroup changes, collected group by group.
#[derive(Default)]
pub(super) struct Writes {
    pub(super) created: Vec<NewPackage>,
    renamed: Vec<(String, String)>,
    /// Link, package and place, for the links that are not there yet.
    moved: Vec<(String, String, i64)>,
    /// The links that change their package.
    pub(super) changed: usize,
    /// Every package that gains, loses or keeps a link of a group.
    pub(super) touched: Vec<CollectorPackageId>,
}

impl Writes {
    /// Finds or makes the package of one group and puts the group's links into it.
    pub(super) fn group(
        &mut self,
        plan: &RegroupPlan,
        group: &rd_collector::Group,
        names: &mut PackageNames,
    ) -> Result<()> {
        let members: Vec<&RegroupRow> = group
            .members
            .iter()
            .map(|index| &plan.candidates[*index])
            .collect();
        // Reuse the package of that name.
        let package_id = if let Some(id) = names.find(&group.name) {
            id.clone()
        } else if let Some(id) = package_to_rename(&members, &plan.followed) {
            names.set(&id, &group.name);
            self.renamed.push((id.clone(), group.name.clone()));
            id
        } else {
            let id = CollectorPackageId::new();
            names.set(&id.to_string(), &group.name);
            let mut seen = HashSet::new();
            self.created.push(NewPackage {
                id,
                batch_id: plan.batch_id,
                name: group.name.clone(),
                category_id: members[0].category_id.clone(),
                priority: members[0].priority,
                former: members
                    .iter()
                    .filter(|member| seen.insert(member.package_id.as_str()))
                    .map(|member| member.package_id.clone())
                    .collect(),
            });
            id.to_string()
        };
        for (index, member) in members.iter().enumerate() {
            let position = i64::try_from(index)? + 1;
            let moves = member.package_id != package_id;
            if moves {
                self.changed += 1;
                self.touched.push(parse_id(&member.package_id)?);
            }
            if moves || member.position != position {
                self.moved
                    .push((member.id.clone(), package_id.clone(), position));
            }
        }
        self.touched.push(parse_id(&package_id)?);
        Ok(())
    }

    /// Writes the packages first, then the links that name them.
    pub(super) async fn store(&self, tx: &mut SqliteConnection) -> Result<()> {
        let now = Timestamp::now();
        for (id, name) in &self.renamed {
            sqlx::query("UPDATE collector_packages SET name = ?, updated_at = ? WHERE id = ?")
                .bind(name)
                .bind(now)
                .bind(id)
                .execute(&mut *tx)
                .await?;
        }
        self.store_created(tx, now).await?;
        for block in self.moved.chunks(ROWS) {
            let mut query =
                QueryBuilder::<Sqlite>::new("WITH moved(id, package_id, position) AS (");
            query.push_values(block, |mut row, (id, package_id, position)| {
                row.push_bind(id).push_bind(package_id).push_bind(*position);
            });
            query.push(
                ") UPDATE link_candidates SET package_id = moved.package_id, \
                 position = moved.position FROM moved WHERE link_candidates.id = moved.id",
            );
            query.build().persistent(false).execute(&mut *tx).await?;
        }
        Ok(())
    }

    /// The new packages at the end of the list, one after the other, each with the unpack level
    /// and the script of the packages its links come from, the first one that states each.
    async fn store_created(&self, tx: &mut SqliteConnection, now: Timestamp) -> Result<()> {
        if self.created.is_empty() {
            return Ok(());
        }
        let first = next_grabber_position(tx).await?;
        let sources: HashSet<&String> = self
            .created
            .iter()
            .flat_map(|package| &package.former)
            .collect();
        let stated: Vec<(String, Option<String>, Option<String>)> = sqlx::query_as(
            "SELECT id, postprocess_level, script FROM collector_packages \
             WHERE id IN (SELECT value FROM json_each(?)) \
             AND (postprocess_level IS NOT NULL OR script IS NOT NULL)",
        )
        .bind(id_list(&sources.into_iter().collect::<Vec<_>>())?)
        .fetch_all(&mut *tx)
        .await?;
        let stated: HashMap<&str, (Option<&str>, Option<&str>)> = stated
            .iter()
            .map(|(id, level, script)| (id.as_str(), (level.as_deref(), script.as_deref())))
            .collect();
        let mut position = first;
        for block in self.created.chunks(ROWS) {
            let mut query = QueryBuilder::<Sqlite>::new(
                "INSERT INTO collector_packages (id, batch_id, name, auto_named, category_id, \
                 priority, priority_chosen, position, created_at, updated_at, \
                 postprocess_level, script) ",
            );
            query.push_values(block, |mut row, package| {
                let former = || {
                    package
                        .former
                        .iter()
                        .filter_map(|source| stated.get(source.as_str()))
                };
                let priority = package.priority.map(|value| {
                    DownloadPriority::from_i32(i32::try_from(value).unwrap_or_default())
                });
                row.push_bind(package.id.to_string())
                    .push_bind(package.batch_id.to_string())
                    .push_bind(&package.name)
                    .push_bind(1_i64)
                    .push_bind(package.category_id.as_deref())
                    .push_bind(priority.unwrap_or_default().as_i32())
                    .push_bind(i64::from(priority.is_some()))
                    .push_bind(position)
                    .push_bind(now)
                    .push_bind(now)
                    .push_bind(former().find_map(|(level, _)| *level))
                    .push_bind(former().find_map(|(_, script)| *script));
                position += 1;
            });
            query.build().persistent(false).execute(&mut *tx).await?;
        }
        Ok(())
    }
}

/// The followed package whose other links are all in this group.
fn package_to_rename(members: &[&RegroupRow], followed: &HashMap<String, usize>) -> Option<String> {
    if followed.is_empty() {
        return None;
    }
    let mut here: HashMap<&str, usize> = HashMap::new();
    for member in members {
        *here.entry(&member.package_id).or_default() += 1;
    }
    members
        .iter()
        .map(|member| member.package_id.as_str())
        .find(|former| followed.get(*former) == here.get(former))
        .map(str::to_owned)
}
