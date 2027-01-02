//! The start of an older version on a database a newer one has changed (RD-1790-02).
//!
//! sqlx refuses it, rightly, with "migration … was previously applied but is missing", which
//! tells nobody what happened or what to do. This says both, and names the copy the newer
//! version took before its change ([`crate::pre_migration`]). It only says so: the copy lacks
//! everything added since, so putting it back is a person's decision, never this program's.

use std::path::{Path, PathBuf};

use crate::{
    pre_migration::{DIRECTORY, snapshot_stamp},
    restore_copy::CopySchema,
};

/// The database was changed by a newer version, and this one cannot open it.
pub const NEWER_DATABASE: &str = "db.newer_version";

/// Where the manual says how to go back.
const MANUAL: &str = "https://github.com/degoya/rDownloader/wiki/backup-and-restore#\
                      the-database-belongs-to-a-newer-version";

/// Why a start left a newer version's database alone.
#[derive(Debug)]
pub struct NewerDatabase {
    /// The database file.
    pub database: PathBuf,
    /// The newest change in the database, and the newest this version knows.
    pub found: i64,
    pub known: i64,
    /// The newest copy from before a change this version does not know.
    pub copy: Option<PathBuf>,
}

impl std::fmt::Display for NewerDatabase {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "{NEWER_DATABASE}: the database {} belongs to a newer version of rDownloader (it is at \
             state {:04}, this version knows states up to {:04}). Nothing was changed. Start the \
             newer version again, or go back: ",
            self.database.display(),
            self.found,
            self.known
        )?;
        match &self.copy {
            Some(copy) => write!(
                formatter,
                "the copy from before the change is {}; what was added since then is not in it. ",
                copy.display()
            )?,
            None => write!(
                formatter,
                "that needs a backup from before the update, for there is no copy this version \
                 could open in {}. ",
                self.database.with_file_name(DIRECTORY).display()
            )?,
        }
        write!(formatter, "The steps: {MANUAL}")
    }
}

impl std::error::Error for NewerDatabase {}

/// Describes the database at `path`, whose `schema` is a newer version's.
pub(crate) async fn describe(path: &Path, schema: &CopySchema) -> NewerDatabase {
    NewerDatabase {
        database: path.to_path_buf(),
        found: schema.unknown.iter().copied().max().unwrap_or(schema.known),
        known: schema.known,
        copy: copy_for(&path.with_file_name(DIRECTORY), schema.known).await,
    }
}

/// The newest copy in `directory` that was taken at a state up to `known`.
async fn copy_for(directory: &Path, known: i64) -> Option<PathBuf> {
    let mut entries = tokio::fs::read_dir(directory).await.ok()?;
    let mut newest: Option<(String, PathBuf)> = None;
    while let Ok(Some(entry)) = entries.next_entry().await {
        let name = entry.file_name();
        let Some((from, stamp)) = name
            .to_str()
            .and_then(|name| Some((taken_at(name)?, snapshot_stamp(name)?)))
        else {
            continue;
        };
        if from <= known
            && newest
                .as_ref()
                .is_none_or(|(latest, _)| latest.as_str() < stamp)
        {
            newest = Some((stamp.to_owned(), entry.path()));
        }
    }
    newest.map(|(_, path)| path)
}

/// The state a copy was taken at: `rdownloader-<from>-to-<to>-<stamp>.sqlite3`.
fn taken_at(name: &str) -> Option<i64> {
    let (from, _) = name.strip_prefix("rdownloader-")?.split_once("-to-")?;
    from.parse().ok()
}
