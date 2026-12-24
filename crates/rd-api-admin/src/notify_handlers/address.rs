//! What counts as the address of a notification target, for the secret stored with it
//! (RD-1650-08, [`rd_api_core::credential_address`]).

use rd_api_core::credential_address::{CredentialAddress, EditedCredential, require_credentials};
use rd_notify::{NotificationTarget, TargetConfig, TargetKind};

use crate::error::ApiError;

/// Where a target's secret belongs. Another kind is always another address.
#[derive(Debug, Eq, PartialEq)]
enum TargetAddress {
    /// The secret only signs: it stays here and the signature travels, so a webhook keeps it
    /// wherever it points.
    Webhook,
    /// The mail server the password signs in to, with how the connection is encrypted.
    Smtp(CredentialAddress),
    /// The secret is the whole address, and what the target shows is a label.
    Apprise,
    /// No secret of its own.
    WebPush,
    /// The plugin, and the server when the destination is written as a web address. Any other
    /// text (a topic, a chat id) goes to the services the plugin's manifest names.
    Plugin {
        plugin_id: String,
        server: Option<CredentialAddress>,
    },
}

impl TargetAddress {
    fn of(kind: TargetKind, endpoint: &str, config: &serde_json::Value) -> Self {
        // Read the way the delivery reads it (`notify_service`).
        let config: TargetConfig = serde_json::from_value(config.clone()).unwrap_or_default();
        match kind {
            TargetKind::Webhook => Self::Webhook,
            TargetKind::Apprise => Self::Apprise,
            TargetKind::WebPush => Self::WebPush,
            TargetKind::Smtp => {
                let (encryption, default_port) = match config.tls.as_deref() {
                    Some("tls") => ("tls", 465),
                    Some("none") => ("none", 25),
                    _ => ("starttls", 587),
                };
                let port = config.port.unwrap_or(default_port);
                Self::Smtp(CredentialAddress::server(encryption, endpoint, Some(port)))
            }
            TargetKind::Plugin => Self::Plugin {
                plugin_id: config.plugin_id.unwrap_or_default(),
                server: CredentialAddress::from_web_address(endpoint),
            },
        }
    }
}

/// Asks for the secret again when the edit points the target at another address; `answered` says
/// whether the edit carries one or removes the stored one.
pub(super) fn check(
    stored: &NotificationTarget,
    kind: TargetKind,
    endpoint: &str,
    config: &serde_json::Value,
    answered: bool,
) -> Result<(), ApiError> {
    let before = TargetAddress::of(stored.kind, &stored.endpoint, &stored.config);
    let credential = EditedCredential {
        field: "secret",
        stored: stored.secret_ref.is_some(),
        answered,
    };
    require_credentials(
        before != TargetAddress::of(kind, endpoint, config),
        &[credential],
    )
}

#[cfg(test)]
mod tests {
    use rd_notify::TargetKind;
    use serde_json::{Value, json};

    use super::TargetAddress;

    fn plugin(plugin_id: &str, endpoint: &str) -> TargetAddress {
        let config: Value = json!({ "plugin_id": plugin_id, "settings": { "priority": "5" } });
        TargetAddress::of(TargetKind::Plugin, endpoint, &config)
    }

    #[test]
    fn a_plugin_destination_is_its_plugin_and_the_server_written_into_it() {
        let topic = plugin("one", "downloads");
        assert_eq!(topic, plugin("one", "films"));
        assert_ne!(topic, plugin("two", "downloads"));
        assert_ne!(topic, plugin("one", "https://ntfy.example/downloads"));
        let server = plugin("one", "https://ntfy.example/downloads");
        assert_eq!(server, plugin("one", "https://NTFY.example:443/films"));
        assert_ne!(server, plugin("one", "https://ntfy.example:8443/downloads"));
        assert_ne!(server, plugin("one", "http://ntfy.example/downloads"));
    }
}
