//! What a removal means for the mirrors of the removed row (RD-1650-11): the ones nobody needs any
//! more go with the finished file, and an unfinished one gives its turn to the next.

use std::collections::{HashMap, HashSet, hash_map::Entry};

use anyhow::Result;
use rd_core::{DownloadFile, DownloadId, PackageId};

use crate::{SchedulerHandle, mirrors};

/// Why a mirror is left out of a removal; for the log only.
const MIRROR_REFUSAL: &str = "the mirror is still being worked on";

impl SchedulerHandle {
    /// Deletes `rows`, which the caller holds, and with every finished one the mirrors of its
    /// group that are of no use any more, all in one transaction. Answers per row, in order.
    ///
    /// `asked` are the ids of the whole request: a mirror among them has its own answer, also
    /// when it was refused.
    pub(super) async fn delete_with_mirrors(
        &self,
        asked: &[DownloadId],
        rows: &[&DownloadFile],
    ) -> Result<Vec<Result<()>>> {
        let mut pairs = Vec::new();
        for (finished, mirror) in self.leaving_mirrors(asked, rows).await? {
            match self.stage_mirror(&mirror).await {
                Ok(()) => pairs.push((finished, mirror.id)),
                Err(error) => {
                    tracing::warn!(%error, download_id = %mirror.id, "a mirror stays on the list without its finished file");
                }
            }
        }
        let held: Vec<_> = pairs.iter().map(|&(_, mirror)| mirror).collect();
        let answers = self
            .database
            .delete_downloads_with_mirrors(rows.iter().map(|row| row.id).collect(), pairs)
            .await;
        for mirror in held {
            self.let_go(mirror).await;
        }
        answers
    }

    /// The mirrors that go with the finished files among `rows`, each once and with the row it
    /// goes with. A package is read once, and only when a finished file of it has a group.
    async fn leaving_mirrors(
        &self,
        asked: &[DownloadId],
        rows: &[&DownloadFile],
    ) -> Result<Vec<(DownloadId, DownloadFile)>> {
        let mut taken: HashSet<DownloadId> = asked.iter().copied().collect();
        let mut packages: HashMap<PackageId, Vec<DownloadFile>> = HashMap::new();
        let mut leaving = Vec::new();
        for row in rows {
            if row.mirror_group.is_none() || !mirrors::has_finished(row.state) {
                continue;
            }
            let files = match packages.entry(row.package_id) {
                Entry::Occupied(read) => read.into_mut(),
                Entry::Vacant(slot) => {
                    slot.insert(self.database.downloads_for_package(row.package_id).await?)
                }
            };
            for mirror in mirrors::siblings(row, files) {
                if mirrors::goes_with_the_finished_file(mirror) && taken.insert(mirror.id) {
                    leaving.push((row.id, mirror.clone()));
                }
            }
        }
        Ok(leaving)
    }

    /// Holds a mirror and deletes what it had downloaded, ahead of its row; let go again when
    /// this refuses. Its progress goes first: a mirror that stays after all starts from zero
    /// instead of behind bytes that are gone (RD-1620-07).
    async fn stage_mirror(&self, mirror: &DownloadFile) -> Result<()> {
        self.hold(mirror.id, MIRROR_REFUSAL).await?;
        if let Err(error) = crate::part_progress::forget_progress(self, mirror).await {
            self.let_go(mirror.id).await;
            return Err(error);
        }
        crate::failures::discard_partial_data(self, mirror).await;
        Ok(())
    }

    /// Gives the turn of a removed row to a waiting mirror, if the row had one.
    pub(super) async fn pass_the_turn_on(&self, removed: &DownloadFile) {
        if removed.mirror_group.is_some()
            && mirrors::leaves_a_turn(removed)
            && let Err(error) = crate::failures::wake_mirror(self, removed).await
        {
            tracing::warn!(%error, download_id = %removed.id, "no mirror could take over");
        }
    }
}
