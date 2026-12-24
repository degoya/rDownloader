//! The end of an update by the version that runs, when its updater is gone.

use std::path::Path;
use std::time::Duration;

use rd_update::install::Journal;
use rd_update::install::recover::{awaits_answer, confirm_started};

const VERSION: &str = env!("CARGO_PKG_VERSION");
/// How often the service looks, a second apart: longer than the updater needs to record what it
/// waited for once the service answers.
const LOOKS: usize = 120;

/// Once the service answers: an update whose updater is gone is ended by that
/// (`rd_update::install::recover::confirm_started`). Polls only when one waits for it, and while
/// the updater still runs, which may end before it records the answer it was waiting for.
pub(crate) fn confirm_when_answering(database: &Path, listen: std::net::SocketAddr) {
    let data = crate::auth_cli::data_directory_of(database);
    if !waits(&data) {
        return;
    }
    let address = rd_api::local_control::reachable(listen);
    tokio::spawn(async move {
        let Ok(client) = crate::remote::local_http(Duration::from_secs(5)) else {
            return;
        };
        for _ in 0..LOOKS {
            let answered = client
                .get(format!("http://{address}/api/v1/health"))
                .send()
                .await
                .is_ok_and(|answer| answer.status().is_success());
            if answered {
                match confirm_started(&data, VERSION) {
                    Ok(true) => return,
                    Ok(false) if !waits(&data) => return,
                    Ok(false) => {}
                    Err(error) => {
                        tracing::warn!(%error, "the update could not be recorded as ended");
                        return;
                    }
                }
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    });
}

/// Whether the journal waits for this version's answer.
fn waits(data: &Path) -> bool {
    Journal::read(data)
        .ok()
        .flatten()
        .is_some_and(|journal| awaits_answer(&journal, VERSION))
}
