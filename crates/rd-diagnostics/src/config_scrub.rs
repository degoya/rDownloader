//! What `configuration.json` keeps of the settings document.

use rd_core::{REDACTION_PLACEHOLDER, is_secret_parameter, redact_text};
use reqwest::Url;

use crate::log_scrub::REMOVED_VALUE;

/// Removes what the configuration must not carry and returns the names it replaced.
///
/// Recursive over objects and arrays. A key that names a credential is replaced whole; a key
/// holding PEM material is replaced by `[present]`, because whether a certificate is
/// configured matters for a diagnosis and its bytes never do; an address keeps its scheme and
/// host, an upload target its name; every other string passes through the text redaction, which
/// strips signed-URL parameters and header values.
#[must_use]
pub fn scrub_configuration(value: &serde_json::Value) -> (serde_json::Value, Vec<String>) {
    let mut replaced = Vec::new();
    let scrubbed = scrub(value, None, &mut replaced);
    replaced.sort_unstable();
    replaced.dedup();
    (scrubbed, replaced)
}

fn is_pem_field(name: &str) -> bool {
    let lowered = name.to_ascii_lowercase();
    lowered.ends_with("_pem") || lowered.contains("private_key") || lowered.contains("certificate")
}

fn is_credential_field(name: &str) -> bool {
    let lowered = name.to_ascii_lowercase();
    is_secret_parameter(&lowered)
        || lowered.contains("password")
        || lowered.contains("passphrase")
        || lowered.contains("secret")
        || lowered.contains("token")
        || lowered.contains("api_key")
        || lowered == "cookie"
        || lowered == "cookies"
        || lowered.ends_with("_cookie")
        || lowered.ends_with("_cookies")
}

/// A text value as the bundle shows it.
///
/// An address can carry a login anywhere: a list subscription in its query under a name of its
/// own, a manifest in its path. Which service is configured is what a diagnosis needs, so the
/// rest goes, whatever it is called.
fn shorten(key: Option<&str>, text: &str) -> String {
    if key == Some("upload_remote") {
        return shorten_remote(text);
    }
    match Url::parse(text.trim()) {
        Ok(url) if url.has_host() => shorten_address(&url),
        _ => redact_text(text),
    }
}

/// `scheme://host[:port]`, and [`REMOVED_VALUE`] for whatever followed.
fn shorten_address(url: &Url) -> String {
    let port = url
        .port()
        .map(|port| format!(":{port}"))
        .unwrap_or_default();
    let host = url.host_str().unwrap_or_default();
    let bare = matches!(url.path(), "" | "/") && url.query().is_none() && url.fragment().is_none();
    let rest = if bare { "" } else { REMOVED_VALUE };
    format!("{}://{host}{port}/{rest}", url.scheme())
}

/// The name of an upload target: the rclone remote without its connection parameters and path,
/// or which plugin or object storage profile takes the upload.
fn shorten_remote(remote: &str) -> String {
    let remote = remote.trim();
    let Some(end) = remote.find([',', ':']) else {
        let shown = if remote.is_empty() { "" } else { REMOVED_VALUE };
        return shown.to_owned();
    };
    let (name, rest) = remote.split_at(end);
    if matches!(name, "plugin" | "object-storage")
        && let Some((target, _)) = rest.strip_prefix(':').and_then(|rest| rest.split_once('/'))
    {
        return format!("{name}:{target}/{REMOVED_VALUE}");
    }
    format!("{name}:{REMOVED_VALUE}")
}

fn scrub(
    value: &serde_json::Value,
    key: Option<&str>,
    replaced: &mut Vec<String>,
) -> serde_json::Value {
    match value {
        serde_json::Value::Object(object) => serde_json::Value::Object(
            object
                .iter()
                .map(|(name, inner)| (name.clone(), scrub(inner, Some(name), replaced)))
                .collect(),
        ),
        serde_json::Value::Array(items) => serde_json::Value::Array(
            items
                .iter()
                .map(|inner| scrub(inner, key, replaced))
                .collect(),
        ),
        serde_json::Value::String(text) => {
            if let Some(name) = key {
                if is_pem_field(name) {
                    replaced.push(name.to_owned());
                    return serde_json::Value::String("[present]".to_owned());
                }
                if is_credential_field(name) {
                    replaced.push(name.to_owned());
                    return serde_json::Value::String(REDACTION_PLACEHOLDER.to_owned());
                }
            }
            serde_json::Value::String(shorten(key, text))
        }
        // A number, a boolean or a null cannot be a credential, whatever its key says.
        other => other.clone(),
    }
}
