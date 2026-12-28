//! What a file's chunks are fetched with: the client, the headers and the address credential for
//! the address the probe ended at.

use std::{ops::ControlFlow, sync::Arc};

use rd_core::DownloadFile;
use rd_http::{ProbeResult, QueryCredential};
use url::Url;

use super::{Connected, Step, admitted, provider_authorization, recorded};
use crate::SchedulerHandle;

/// What the chunks are fetched with, beside their address.
pub(in crate::worker) struct Carried {
    pub(in crate::worker) client: rd_http::TransferClient,
    pub(in crate::worker) headers: Vec<(String, String)>,
    pub(in crate::worker) query: Option<Arc<QueryCredential>>,
}

/// The client and the headers the chunks are fetched with from `transfer_url`.
///
/// The account's credential belongs to the address the chunks come from (RD-120-38). The probe
/// followed the source's redirects, and reqwest dropped `Authorization` at every change of host
/// on the way; the chunks are then fetched from where it ended, directly. Reusing the probe's
/// headers there would hand the credential to exactly the foreign host the redirect was
/// stripped for. So it is decided again, against the address the bytes actually come from.
/// The profile's headers the same way, against the profile's scope (RD-120-43): they had the
/// same hole. A credential that goes into the address is judged by `rd_http` for each request;
/// here it is withheld from all of them when another host had a say in the address the probe
/// ended at (RD-1630-08).
pub(in crate::worker) async fn transfer_headers(
    scheduler: &SchedulerHandle,
    file: &DownloadFile,
    connected: Connected,
    source: &Url,
    probe_result: &ProbeResult,
) -> Step<Carried> {
    let Connected {
        client,
        renewal,
        headers,
        unauthenticated,
        profile_headers,
        profile_boundary,
        provider_credential,
        query,
    } = connected;
    let transfer_url = &probe_result.final_url;
    let query = query.map(|query| query.after(probe_result));
    let headers = if transfer_url == source {
        headers
    } else {
        let mut rebuilt = unauthenticated;
        rebuilt.extend(admitted(
            &profile_headers,
            profile_boundary.as_ref(),
            transfer_url,
        ));
        match provider_authorization(scheduler, provider_credential.as_ref(), transfer_url).await? {
            Ok(Some(header)) => rebuilt.push(header),
            Ok(None) => {}
            Err(failure) => return recorded(scheduler, file, failure).await,
        }
        rebuilt
    };
    Ok(ControlFlow::Continue(Carried {
        client: rd_http::TransferClient::new(client, Some(renewal)),
        headers,
        query,
    }))
}
