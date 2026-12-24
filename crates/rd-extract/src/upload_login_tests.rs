//! RD-1650-12: an upload uses only a stored login that is switched on and meant for the
//! destination's protocol; one that is not is named, and nothing is sent.

use std::sync::{Arc, Mutex};

use anyhow::Result;
use async_trait::async_trait;
use rd_core::{PackageState, RemoteAuthMode, RemoteProtocol};

use crate::{
    ExtractionService, ExtractionTrigger, StorageUpload, StorageUploader, UploadReport,
    upload_step_tests::{config, package_to_upload, settled, upload_rows},
};

/// The user name and the vault reference an upload was given.
type Login = (Option<String>, Option<String>);

/// A destination that confirms everything and keeps the login of each upload.
#[derive(Default)]
struct Destination(Mutex<Vec<Login>>);

#[async_trait]
impl StorageUploader for Destination {
    fn installed(&self, _plugin_id: &str) -> bool {
        true
    }

    async fn upload(&self, _plugin_id: &str, upload: StorageUpload<'_>) -> Result<UploadReport> {
        self.0.lock().expect("lock").push((
            upload.username.map(str::to_owned),
            upload.secret_ref.map(str::to_owned),
        ));
        Ok(UploadReport::Verified {
            files: upload.files.to_vec(),
        })
    }
}

/// The logins of a case, in the order the store lists them: name, protocol and whether it is
/// switched on, all for the server the
/// package goes to (`https://dav.example/in`).
type Logins = &'static [(&'static str, RemoteProtocol, bool)];

/// Uploads one package with `logins` stored; answers the logins the destination was given, and
/// the code and the parameters of the finished step.
async fn upload(
    logins: Logins,
) -> (
    Vec<Login>,
    Option<String>,
    std::collections::BTreeMap<String, String>,
) {
    let temp = tempfile::tempdir().expect("tempdir");
    let (database, package) = package_to_upload(temp.path()).await;
    for (name, protocol, enabled) in logins {
        database
            .create_remote_credential(rd_db::NewRemoteCredential {
                name: (*name).to_owned(),
                protocol: *protocol,
                host: "dav.example".to_owned(),
                port: 443,
                username: Some(format!("user-{name}")),
                auth_mode: RemoteAuthMode::Password,
                passive: true,
                enabled: *enabled,
                secret_ref: Some(format!("vault://{name}")),
                key_ref: None,
                passphrase_ref: None,
            })
            .await
            .expect("login");
    }
    let destination = Arc::new(Destination::default());
    let service = ExtractionService::start_with_plugins(
        database.clone(),
        config(temp.path()),
        None,
        Some(Arc::clone(&destination) as Arc<dyn StorageUploader>),
        None,
    );
    service
        .request(package, ExtractionTrigger::Manual)
        .await
        .expect("request");
    let state = settled(&database, package).await;
    service.shutdown().await;
    let rows = upload_rows(&database, package).await;
    assert_eq!(rows.len(), 1, "{rows:?}");
    let sent = destination.0.lock().expect("lock").clone();
    assert_eq!(state == PackageState::Completed, !sent.is_empty());
    (sent, rows[0].code.clone(), rows[0].params.clone())
}

#[tokio::test]
async fn an_upload_uses_the_login_that_is_on_and_for_its_protocol() {
    let (sent, _, _) = upload(&[
        ("archive", RemoteProtocol::Webdav, false),
        ("backup", RemoteProtocol::Sftp, true),
        ("cloud", RemoteProtocol::Webdav, true),
    ])
    .await;
    assert_eq!(
        sent,
        [(
            Some("user-cloud".to_owned()),
            Some("vault://cloud".to_owned())
        )]
    );
}

#[tokio::test]
async fn a_login_that_is_off_is_named_and_not_used() {
    let (sent, code, params) = upload(&[
        ("files", RemoteProtocol::Sftp, true),
        ("cloud", RemoteProtocol::Webdav, false),
    ])
    .await;
    assert!(sent.is_empty(), "{sent:?}");
    assert_eq!(code.as_deref(), Some("postprocess.upload_login_disabled"));
    assert_eq!(params["name"], "cloud");
}

#[tokio::test]
async fn a_login_for_another_protocol_is_named_and_not_used() {
    let (sent, code, params) = upload(&[("files", RemoteProtocol::Sftp, true)]).await;
    assert!(sent.is_empty(), "{sent:?}");
    assert_eq!(code.as_deref(), Some("postprocess.upload_login_protocol"));
    assert_eq!(params["name"], "files");
    assert_eq!(params["protocol"], "sftp");
}

/// A server nobody stored a login for is written to without one, as before.
#[tokio::test]
async fn a_server_without_a_stored_login_gets_none() {
    let (sent, code, _) = upload(&[]).await;
    assert_eq!(sent, [(None, None)]);
    assert_eq!(code.as_deref(), Some(crate::upload_step::UPLOAD_VERIFIED));
}
