//! What the host wrote into one plugin request, and for which marker (PL-02, RD-1650-12).
//!
//! The plugin never sees those values, but a provider that repeats them in its answer hands them
//! to the plugin all the same -- and from there through `host::log` into the log. The store
//! masks them in the log and names them by their marker in every address of the answer.

use std::sync::{Arc, Mutex};

use rd_plugin_api::HostHttpRequest;

use super::{
    expand::{BASIC_MARKER_OPEN, CLIENT_ID_MARKER, basic_credential, template_body},
    references::{SECRET_MARKER_OPEN, Secrets, markers},
};
use crate::placeholders::Expanded;

tokio::task_local! {
    /// The values the running request was expanded with.
    static EXPANDED: Arc<Mutex<Vec<Expanded>>>;
}

/// Runs one plugin request and returns, beside its answer, everything the host expanded into
/// it. A task-local, like `with_response_allowance`, so the request type the plugins share stays
/// unchanged.
pub(crate) async fn with_expanded_credentials<F: std::future::Future>(
    request: F,
) -> (F::Output, Vec<Expanded>) {
    let collected = Arc::new(Mutex::new(Vec::new()));
    let output = EXPANDED.scope(Arc::clone(&collected), request).await;
    let values = collected
        .lock()
        .map(|mut values| std::mem::take(&mut *values))
        .unwrap_or_default();
    (output, values)
}

/// The user name of a request, and whether its provider lets a Basic pair do without one.
#[derive(Clone, Copy)]
pub(super) struct Username<'a> {
    pub value: Option<&'a str>,
    pub optional: bool,
}

/// Records what `request`, its markers still in it, is about to be expanded with; `pair` is
/// what `{{basic}}` was already filled with. Outside [`with_expanded_credentials`] -- a request
/// the host makes on its own behalf -- there is no plugin to keep anything from.
pub(super) fn note(
    request: &HostHttpRequest,
    secrets: &Secrets,
    username: Username<'_>,
    client_id: Option<&str>,
    pair: Option<&str>,
) {
    let _ = EXPANDED.try_with(|collected| {
        if let Ok(mut collected) = collected.lock() {
            collected.extend(pair.map(|pair| Expanded::secret(pair, "{{basic}}")));
            for reference in request
                .query
                .iter()
                .chain(&request.headers)
                .map(|value| value.value_template.as_str())
                .chain(template_body(request))
                .flat_map(|text| markers(text, BASIC_MARKER_OPEN))
            {
                let pair = secrets.named(reference).and_then(|secret| {
                    basic_credential(secret, username.value, username.optional).ok()
                });
                collected.extend(pair.map(|pair| {
                    Expanded::secret(&pair, format!("{BASIC_MARKER_OPEN}{reference}}}}}"))
                }));
            }
            collected.extend(
                secrets
                    .granted()
                    .map(|value| Expanded::secret(value, "{{secret}}")),
            );
            collected.extend(secrets.all_named().map(|(reference, value)| {
                Expanded::secret(value, format!("{SECRET_MARKER_OPEN}{reference}}}}}"))
            }));
            collected.extend(
                username
                    .value
                    .map(|value| Expanded::name(value, "{{username}}")),
            );
            collected.extend(client_id.map(|value| Expanded::name(value, CLIENT_ID_MARKER)));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use rd_plugin_api::HostRequestValue;
    use secrecy::SecretString;

    #[tokio::test]
    async fn every_value_is_noted_with_the_marker_it_stands_for() {
        let mut secrets = Secrets::default();
        secrets.insert(
            "account_password",
            SecretString::from("top-secret".to_owned()),
        );
        let value = |name: &str, template: &str| HostRequestValue {
            name: name.to_owned(),
            value_template: template.to_owned(),
        };
        let request = HostHttpRequest {
            method: "GET".to_owned(),
            url: "https://api.example/".parse().expect("url"),
            query: vec![value("p", "{{secret:account_password}}")],
            headers: vec![value("Authorization", "Basic {{basic:account_password}}")],
            body: Vec::new(),
            granted_secret: None,
            authority: rd_plugin_api::RequestAuthority::Provider,
            write_methods: false,
        };
        let username = Username {
            value: Some("person"),
            optional: false,
        };
        let ((), noted) = with_expanded_credentials(async {
            note(&request, &secrets, username, Some("application"), None);
        })
        .await;

        // base64 of `person:top-secret`.
        let expected = [
            Expanded::secret("cGVyc29uOnRvcC1zZWNyZXQ=", "{{basic:account_password}}"),
            Expanded::secret("top-secret", "{{secret:account_password}}"),
            Expanded::name("person", "{{username}}"),
            Expanded::name("application", "{{client_id}}"),
        ];
        assert!(noted == expected, "{noted:?}");
        // On its own behalf the host notes nothing.
        note(&request, &secrets, username, None, None);
    }
}
