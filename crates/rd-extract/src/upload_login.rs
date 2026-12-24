//! Which stored login an upload through a plugin destination uses (RD-1650-12).
//!
//! The login of the same server, when it is switched on and meant for the destination's
//! protocol. A server that has only others is not written to without one: the upload is refused
//! with a code that names the login, so it can be switched on or corrected.

use rd_core::{RemoteCredential, RemoteFamily, RemoteProtocol};

use crate::storage_upload::UploadReport;

/// The login of the server is switched off.
pub(crate) const UPLOAD_LOGIN_DISABLED: &str = "postprocess.upload_login_disabled";
/// The login of the server is meant for another protocol.
pub(crate) const UPLOAD_LOGIN_PROTOCOL: &str = "postprocess.upload_login_protocol";

/// What the stored logins say about one destination.
pub(crate) enum Choice {
    /// This login, or none where nobody stored one for the server.
    Use(Option<Box<RemoteCredential>>),
    /// The server has a login, and it may not be used.
    Refused(UploadReport),
}

/// The transport a destination address speaks. WebDAV is written as `http` or `https` too: a
/// destination plugin takes a web address.
fn family(scheme: &str) -> Option<RemoteFamily> {
    match scheme {
        "http" | "https" => Some(RemoteFamily::Webdav),
        other => RemoteProtocol::from_url_scheme(other).map(|(protocol, _)| protocol.family()),
    }
}

/// Chooses among `credentials` for `destination`: the first of the server's that is switched on
/// and for its protocol.
pub(crate) fn choose(credentials: Vec<RemoteCredential>, destination: &str) -> Choice {
    let Some((family, host, port)) = url::Url::parse(destination).ok().and_then(|url| {
        Some((
            family(url.scheme()),
            url.host_str()?.to_ascii_lowercase(),
            url.port_or_known_default(),
        ))
    }) else {
        return Choice::Use(None);
    };
    let of_server = credentials
        .into_iter()
        .filter(|login| {
            login.host.eq_ignore_ascii_case(&host) && port.is_none_or(|port| login.port == port)
        })
        .collect::<Vec<_>>();
    let fits = |login: &RemoteCredential| Some(login.protocol.family()) == family;
    if let Some(login) = of_server.iter().find(|login| login.enabled && fits(login)) {
        return Choice::Use(Some(Box::new(login.clone())));
    }
    if let Some(login) = of_server.iter().find(|login| fits(login)) {
        return refused(
            UPLOAD_LOGIN_DISABLED,
            &[("name", login.name.as_str())],
            format!("The login {} for this server is switched off", login.name),
        );
    }
    match of_server.first() {
        Some(login) => refused(
            UPLOAD_LOGIN_PROTOCOL,
            &[
                ("name", login.name.as_str()),
                ("protocol", login.protocol.as_str()),
            ],
            format!(
                "The login {} for this server is meant for {}",
                login.name,
                login.protocol.as_str()
            ),
        ),
        None => Choice::Use(None),
    }
}

fn refused(code: &str, params: &[(&str, &str)], message: String) -> Choice {
    Choice::Refused(UploadReport::Refused {
        code: code.to_owned(),
        params: params
            .iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
            .collect(),
        message,
    })
}
