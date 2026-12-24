//! The component: one package file, uploaded to a WebDAV collection and then confirmed.
#![allow(unsafe_code)] // Generated canonical-ABI exports contain the only unsafe code here.

wit_bindgen::generate!({
    path: "../../crates/rd-plugin-api/wit",
    world: "storage-plugin",
});

use exports::rdownloader::plugin::storage::{Guest, UploadEnd, UploadJob};
use rdownloader::plugin::{
    http::{self, RequestHeader},
    source,
    types::{Failure, FailureKind},
};

use crate::{
    messages,
    target::{self, Uploaded},
};

struct Component;

/// Bytes read from the package per call.
const CHUNK: u32 = 512 * 1024;

impl Guest for Component {
    fn put(job: UploadJob) -> UploadEnd {
        // Before the first request and the first read: a file the memory below cannot hold
        // would end this call without an answer.
        if job.size > target::MAX_FILE_BYTES {
            return UploadEnd::Failed(coded(
                messages::FILE_TOO_LARGE,
                format!(
                    "larger than the {} MiB this destination can send",
                    target::MAX_FILE_MIB
                ),
                &[("max_mib", target::MAX_FILE_MIB)],
            ));
        }
        if job.credential_ref.is_some() && job.username.as_deref().unwrap_or_default().is_empty() {
            return UploadEnd::Failed(Failure {
                category: FailureKind::AuthRequired,
                ..coded(
                    messages::USERNAME_MISSING,
                    "the stored login for this server has no user name".to_owned(),
                    &[],
                )
            });
        }
        // The collection is created before the first byte: `PUT` to a path whose parent does
        // not exist is a 409 on every server, and creating it once is cheaper than finding
        // out per file.
        let collection = target::collection(&job.destination, &job.handle);
        if let Err(failure) = ensure_collection(&job, &collection) {
            return UploadEnd::Failed(failure);
        }
        // And each folder the file sits in, for a package that has them (RD-170-16).
        for folder in target::folder_collections(&collection, &job.file_name) {
            if let Err(failure) = ensure_collection(&job, &folder) {
                return UploadEnd::Failed(failure);
            }
        }
        let url = target::file_url(&collection, &job.file_name);

        // Read the file whole before sending it. WebDAV has no resumable upload in the base
        // protocol, so the checkpoint records whole files rather than byte offsets: a stopped
        // upload resumes at the next file, never in the middle of one.
        let mut body = Vec::with_capacity(usize::try_from(job.size).unwrap_or(0));
        while (body.len() as u64) < job.size {
            if source::should_stop() {
                return UploadEnd::Stopped(Vec::new());
            }
            match source::read_at(&job.handle, &job.file_name, body.len() as u64, CHUNK) {
                Ok(chunk) if chunk.is_empty() => break,
                Ok(chunk) => body.extend_from_slice(&chunk),
                Err(failure) => return UploadEnd::Failed(failure),
            }
            source::progress(body.len() as u64, Some(job.size));
        }

        let response = match http::http_request(
            "PUT",
            &url,
            &[],
            &headers(job.credential_ref.is_some()),
            &body,
        ) {
            Ok(response) => response,
            Err(failure) => return UploadEnd::Failed(failure),
        };
        if !(200..300).contains(&response.status) {
            return UploadEnd::Failed(refuse(
                format!("the server answered {} to the upload", response.status),
                response.status,
            ));
        }
        // The address is the remote identity: `verify` is a separate call that may run much
        // later, so it has to be something that still means the same thing then. The size is
        // the one the host measured, not what was read: a file that shrank in between must not
        // confirm itself.
        let file = Uploaded {
            url: &url,
            size: Some(job.size),
            login: job.credential_ref.is_some(),
        };
        UploadEnd::Complete(Some(file.to_remote_id()))
    }

    fn verify(handle: String, remote_id: String) -> Result<bool, Failure> {
        // Answering `false` rather than failing when the object is not there: a missing file
        // is a fact about the destination, and the host keeps the local copy either way.
        let _ = handle;
        let file = target::uploaded(&remote_id);
        let mut headers = headers(file.login);
        headers.push(RequestHeader {
            name: "Depth".to_owned(),
            value_template: "0".to_owned(),
        });
        headers.push(RequestHeader {
            name: "Content-Type".to_owned(),
            value_template: "application/xml; charset=utf-8".to_owned(),
        });
        let response = http::http_request(
            "PROPFIND",
            file.url,
            &[],
            &headers,
            target::PROPFIND_BODY.as_bytes(),
        )?;
        if response.status == 404 {
            return Ok(false);
        }
        if !(200..300).contains(&response.status) {
            return Err(refuse(
                format!("the server answered {} to the check", response.status),
                response.status,
            ));
        }
        let body = String::from_utf8_lossy(&response.body);
        // Exactly the size that was sent, an empty file's zero included. Anything else, no
        // length at all among it, leaves the upload unconfirmed and the local file in place.
        match (file.size, target::content_length(&body)) {
            (Some(expected), Some(held)) if held == expected => Ok(true),
            (Some(expected), Some(held)) => Err(coded(
                messages::SIZE_MISMATCH,
                format!("the server holds {held} of {expected} bytes"),
                &[("held", held), ("expected", expected)],
            )),
            _ => Err(coded(
                messages::SIZE_UNKNOWN,
                "the server does not say how large the uploaded file is".to_owned(),
                &[],
            )),
        }
    }
}

/// `MKCOL` for the package's collection. An existing one answers 405, which is success here.
fn ensure_collection(job: &UploadJob, collection: &str) -> Result<(), Failure> {
    let response = http::http_request(
        "MKCOL",
        collection,
        &[],
        &headers(job.credential_ref.is_some()),
        &[],
    )?;
    if (200..300).contains(&response.status) || response.status == 405 {
        return Ok(());
    }
    Err(refuse(
        format!(
            "the server answered {} when creating the folder",
            response.status
        ),
        response.status,
    ))
}

/// The credential header, when this destination has a stored login.
///
/// The host substitutes `{{basic}}` with the stored user name and password as one HTTP Basic
/// pair; the plugin never holds the password. Without a credential the header is left off entirely rather than
/// sent empty, so a public collection still works and a missing password fails as a 401 the
/// person can read.
fn headers(login: bool) -> Vec<RequestHeader> {
    if !login {
        return Vec::new();
    }
    vec![RequestHeader {
        name: "Authorization".to_owned(),
        value_template: "Basic {{basic}}".to_owned(),
    }]
}

fn refuse(message: String, status: u16) -> Failure {
    Failure {
        // 5xx and the lock conflict are worth another attempt; a 401 or a 403 will not become
        // anything else by repeating it.
        category: if status >= 500 || status == 423 || status == 429 {
            FailureKind::Transient(None)
        } else if status == 401 || status == 403 {
            FailureKind::AuthRequired
        } else {
            FailureKind::Permanent
        },
        ..coded(
            messages::UPLOAD_REJECTED,
            message,
            &[("status", u64::from(status))],
        )
    }
}

/// A failure repeating the upload would not change, with the numbers its translation names.
fn coded(code: &str, message: String, numbers: &[(&str, u64)]) -> Failure {
    Failure {
        category: FailureKind::Permanent,
        message,
        code: Some(code.to_owned()),
        params: numbers
            .iter()
            .map(|(name, number)| ((*name).to_owned(), number.to_string()))
            .collect(),
    }
}

export!(Component);
