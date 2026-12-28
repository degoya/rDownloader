//! Starts the links of a container dropped into a watched folder that asks for it (#66).
//!
//! Only links the check found online go on, through the enqueue a click runs, so routing rules,
//! categories, accounts, captchas and the address rule hold as they do by hand. Whatever else the
//! container brought - offline, a duplicate, not checkable, hidden by a filter - stays in the
//! LinkGrabber with its reason. While a check hangs nothing of its container starts; a check cut
//! off by a restart is not taken up again, and its links wait in the LinkGrabber.

use crate::{
    AppState,
    container_enqueue::{Take, after_check},
};

/// Follows the containers the watched folders name. Does nothing when a router over the same
/// state follows them already.
pub fn start(state: AppState) {
    let Some(mut starts) = state.intake.hotfolders.follow_container_starts() else {
        return;
    };
    rd_api_core::background::supervised("hotfolder_autostart", async move {
        while let Some(start) = starts.recv().await {
            after_check(
                state.clone(),
                start.completed,
                start.batches,
                Take::CheckedOnline,
            );
        }
    });
}
