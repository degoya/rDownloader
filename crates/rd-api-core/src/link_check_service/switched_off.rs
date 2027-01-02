//! "No resolver is installed" is untrue for a plugin that is installed and switched off
//! (RD-1790-02): such a link names the plugin and what to do instead.

use rd_core::{CandidateMessage, LinkCandidate};

use super::LinkCheckService;

impl LinkCheckService {
    /// `message`, or the one that names the switched-off plugin of the link's host in its place.
    pub(super) async fn name_switched_off_plugin(
        &self,
        candidate: &LinkCandidate,
        message: Option<CandidateMessage>,
    ) -> Option<CandidateMessage> {
        let unclaimed = message.as_ref().is_some_and(|message| {
            message.code.as_deref() == Some(rd_core::CODE_CHECK_NO_RESOLVER)
        });
        let Some(host) = candidate.url.host_str().filter(|_| unclaimed) else {
            return message;
        };
        match self.inner.plugins.switched_off_for_host(host).await {
            Ok(Some(name)) => Some(switched_off_message(name)),
            Ok(None) => message,
            Err(error) => {
                tracing::warn!(%error, "the installed plugins were not read for a link's message");
                message
            }
        }
    }
}

pub(super) fn switched_off_message(name: String) -> CandidateMessage {
    let mut message = CandidateMessage::coded(
        rd_core::CODE_CHECK_PLUGIN_DISABLED,
        format!(
            "The plugin {name} is switched off. Switch it on under Plugins, restart rDownloader \
             and add the links again"
        ),
    );
    message.params.insert("name".to_owned(), name);
    message
}
