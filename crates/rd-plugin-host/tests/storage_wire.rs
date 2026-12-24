//! The login of a WebDAV upload on the wire (RD-1650-10).
//!
//! The bundled plugin runs through the application's own host to a TLS server
//! (`support/notifier_wire.rs`) that asks for HTTP Basic, or for nothing, and keeps the size of
//! what it was sent. What is read here is what really arrived: which header, on which request,
//! at which host.

#[path = "support/notifier_wire.rs"]
mod support;

use std::{collections::HashMap, sync::Mutex};

use rd_plugin_host::{
    PluginManifest,
    artifact::component,
    extension::{SourceState, StoragePlugin, Upload, UploadOutcome},
};
use support::{Arrived, REDIRECT_TO, Wire, host_over, response, wire, wire_answering};

const USER: &str = "dav-user";
/// A colon in it belongs to the password: only the user name may hold none.
const PASSWORD: &str = "pass:word 4711";
/// base64 of `dav-user:pass:word 4711`.
const PAIR: &str = "ZGF2LXVzZXI6cGFzczp3b3JkIDQ3MTE=";
const DESTINATION: &str = "https://cloud.example/dav/Downloads";
const FILES: [(&str, &[u8]); 2] = [("empty.nfo", b""), ("release.bin", b"payload")];

/// A WebDAV server that lets in only `login`, or everybody when there is none.
async fn dav(login: Option<&'static str>) -> Wire {
    let lengths: Mutex<HashMap<String, usize>> = Mutex::default();
    wire_answering(move |request| {
        if let Some(login) = login
            && request.header("authorization") != Some(login)
        {
            return Some(response("401 Unauthorized\r\n", ""));
        }
        let mut lengths = lengths.lock().expect("lengths");
        Some(match request.method.as_str() {
            "MKCOL" => response("201 Created\r\n", ""),
            "PUT" => {
                lengths.insert(request.target.clone(), request.body.len());
                response("201 Created\r\n", "")
            }
            "PROPFIND" => match lengths.get(&request.target) {
                Some(length) => response(
                    "207 Multi-Status\r\ncontent-type: application/xml\r\n",
                    &format!(
                        "<d:multistatus xmlns:d=\"DAV:\"><d:response><d:propstat><d:prop>\
                         <d:getcontentlength>{length}</d:getcontentlength></d:prop>\
                         </d:propstat></d:response></d:multistatus>"
                    ),
                ),
                None => response("404 Not Found\r\n", ""),
            },
            _ => response("405 Method Not Allowed\r\n", ""),
        })
    })
    .await
}

/// One upload of [`FILES`] to `destination`: how each `put` ended and what `verify` said of it.
struct Uploaded {
    outcomes: Vec<UploadOutcome>,
    verified: Vec<bool>,
}

async fn upload(
    wire: &Wire,
    destination: &str,
    username: Option<&str>,
    login_stored: bool,
) -> Uploaded {
    let directory = tempfile::tempdir().expect("tempdir");
    let (host, reference) = host_over(directory.path(), wire, PASSWORD).await;
    let secret_ref = login_stored.then_some(reference.as_str());
    let manifest: PluginManifest = toml::from_str(include_str!(
        "../../../plugins/webdav-storage/manifest.toml"
    ))
    .expect("manifest");
    let plugin = StoragePlugin::new(manifest, &component("rd-plugin-webdav-storage"), Some(host))
        .expect("compile");
    let package = tempfile::tempdir().expect("package");
    let mut uploaded = Uploaded {
        outcomes: Vec::new(),
        verified: Vec::new(),
    };
    for (name, content) in FILES {
        std::fs::write(package.path().join(name), content).expect("write");
        let outcome = plugin
            .put(
                SourceState::new(
                    "package-1".to_owned(),
                    package.path().to_path_buf(),
                    vec![name.to_owned()],
                ),
                Upload {
                    file_name: name,
                    size: content.len() as u64,
                    destination,
                    username,
                    secret_ref,
                    checkpoint: None,
                },
            )
            .await
            .expect("put");
        if let UploadOutcome::Complete {
            remote_id: Some(remote_id),
        } = &outcome
        {
            for credential in [PASSWORD, PAIR] {
                assert!(!remote_id.contains(credential), "{remote_id}");
            }
            uploaded.verified.push(
                plugin
                    .verify("package-1", remote_id, username, secret_ref)
                    .await
                    .expect("verify"),
            );
        }
        uploaded.outcomes.push(outcome);
    }
    uploaded
}

fn arrived(wire: &Wire) -> Vec<Arrived> {
    wire.arrived.lock().expect("arrived").clone()
}

fn methods(requests: &[Arrived]) -> Vec<&str> {
    requests
        .iter()
        .map(|request| request.method.as_str())
        .collect()
}

const EVERY_REQUEST: [&str; 6] = ["MKCOL", "PUT", "PROPFIND", "MKCOL", "PUT", "PROPFIND"];

#[tokio::test]
async fn a_server_with_basic_login_takes_and_confirms_an_empty_and_an_ordinary_file() {
    let login = "Basic ZGF2LXVzZXI6cGFzczp3b3JkIDQ3MTE=";
    let wire = dav(Some(login)).await;

    let uploaded = upload(&wire, DESTINATION, Some(USER), true).await;

    assert_eq!(uploaded.verified, [true, true], "{:?}", uploaded.outcomes);
    let requests = arrived(&wire);
    assert_eq!(methods(&requests), EVERY_REQUEST);
    for request in &requests {
        assert_eq!(request.header("authorization"), Some(login), "{request:?}");
        // The header is the only place the login is in, encoded or not.
        let rest = format!(
            "{} {:?} {}",
            request.target,
            request
                .headers
                .iter()
                .filter(|(name, _)| !name.eq_ignore_ascii_case("authorization"))
                .collect::<Vec<_>>(),
            String::from_utf8_lossy(&request.body)
        );
        for credential in [PASSWORD, PAIR, USER] {
            assert!(!rest.contains(credential), "{rest}");
        }
    }
}

#[tokio::test]
async fn a_server_without_a_login_is_never_sent_one() {
    let wire = dav(None).await;

    let uploaded = upload(&wire, DESTINATION, None, false).await;

    assert_eq!(uploaded.verified, [true, true], "{:?}", uploaded.outcomes);
    let requests = arrived(&wire);
    assert_eq!(methods(&requests), EVERY_REQUEST);
    for request in &requests {
        assert_eq!(request.headers_named("authorization"), 0, "{request:?}");
    }
}

#[tokio::test]
async fn the_login_stays_at_the_destinations_own_host() {
    let wire = wire().await;
    let destination = format!("https://cloud.example{REDIRECT_TO}ntfy.example.org/dav");

    let uploaded = upload(&wire, &destination, Some(USER), true).await;

    for outcome in &uploaded.outcomes {
        assert!(
            matches!(outcome, UploadOutcome::Failed { .. }),
            "{outcome:?}"
        );
    }
    let requests = arrived(&wire);
    assert!(!requests.is_empty());
    for request in &requests {
        assert_eq!(request.tunnel, "cloud.example:443", "{request:?}");
        assert_eq!(
            request.header("authorization"),
            Some(format!("Basic {PAIR}").as_str())
        );
    }
}

/// What a refused login leaves behind names the refusal and nothing of the login.
#[tokio::test]
async fn a_refused_login_is_reported_without_naming_it() {
    let wire = dav(Some("Basic c29tZW9uZTplbHNl")).await;

    let uploaded = upload(&wire, DESTINATION, Some(USER), true).await;

    for outcome in &uploaded.outcomes {
        let UploadOutcome::Failed {
            message,
            code,
            params,
        } = outcome
        else {
            panic!("{outcome:?}");
        };
        assert_eq!(code.as_deref(), Some("webdav_storage.upload_rejected"));
        assert_eq!(params.get("status").map(String::as_str), Some("401"));
        for credential in [PASSWORD, PAIR, USER] {
            assert!(!message.contains(credential), "{message}");
            assert!(!format!("{params:?}").contains(credential), "{params:?}");
        }
    }
}

/// Half a login is refused before the server hears of the upload.
#[tokio::test]
async fn a_password_without_a_user_name_is_refused_before_anything_is_sent() {
    let wire = dav(None).await;

    let uploaded = upload(&wire, DESTINATION, None, true).await;

    for outcome in &uploaded.outcomes {
        let UploadOutcome::Failed { code, .. } = outcome else {
            panic!("{outcome:?}");
        };
        assert_eq!(code.as_deref(), Some("webdav_storage.username_missing"));
    }
    assert!(arrived(&wire).is_empty());
}
