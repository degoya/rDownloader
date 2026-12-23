//! What the end of a file reads of its NZB besides the file itself (RD-1630-01).
//!
//! Each question about the other files goes through here and is one narrow query; the tests count
//! the questions and the articles they bring back ([`take`]). An NZB of two hundred files holds
//! every article of all of them, and each file that ends asks, so nothing here may load them.

use std::path::Path;

use anyhow::Result;
use rd_core::{NzbFileStatus, NzbImportId};
use rd_db::{Database, NzbFileDamage};

/// What the questions of one test have read so far.
#[cfg(test)]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct NzbReads {
    /// How often something about the other files was asked.
    pub(crate) questions: usize,
    /// The articles that came back with the answers.
    pub(crate) articles: usize,
}

#[cfg(test)]
std::thread_local! {
    /// Per thread: a `#[tokio::test]` runs its tasks on the one it began on.
    static READS: std::cell::Cell<NzbReads> = const {
        std::cell::Cell::new(NzbReads { questions: 0, articles: 0 })
    };
}

/// The reads on this thread since the last call, which forgets them.
#[cfg(test)]
pub(crate) fn take() -> NzbReads {
    READS.take()
}

/// Counts one question and the articles its answer carries: none, for the queries here.
fn note(articles: usize) {
    #[cfg(test)]
    READS.set({
        let reads = READS.get();
        NzbReads {
            questions: reads.questions + 1,
            articles: reads.articles + articles,
        }
    });
    #[cfg(not(test))]
    let _ = articles;
}

/// Whether the NZB has no other file.
pub(crate) async fn is_alone(database: &Database, import_id: NzbImportId) -> Result<bool> {
    note(0);
    Ok(database.nzb_file_count(import_id).await? <= 1)
}

/// Whether `path` is on record as another file of `nzb_file`'s NZB.
pub(crate) async fn is_another_files_output(
    database: &Database,
    nzb_file: &NzbFileStatus,
    path: &Path,
) -> Result<bool> {
    note(0);
    Ok(database
        .nzb_output_paths(nzb_file.import_id)
        .await?
        .iter()
        .any(|(id, output)| *id != nzb_file.id && Path::new(output) == path))
}

/// Every file's weight and how much of it no server had, summed by the database.
pub(crate) async fn damage(
    database: &Database,
    import_id: NzbImportId,
) -> Result<Vec<NzbFileDamage>> {
    note(0);
    database.nzb_file_damage(import_id).await
}
