//! Reading the file an upload sends: its parts at the pace of the upload limit, and the time it was
//! last changed. Split from `upload.rs`, so neither file outgrows the 500-line rule.

use std::path::Path as LocalPath;

use anyhow::{Context, Result};
use object_store::PutPayload;
use rd_core::Timestamp;
use rd_limits::ScopedLimiter;
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio_util::sync::CancellationToken;

/// The slice a part's bytes are acquired from the upload limit in: small enough that a profile
/// switch or a stop reaches a waiting part within a moment, large enough to cost nothing when
/// the upload is unlimited.
const PACE_SLICE: usize = 256 * 1024;

/// Reads one part, paced by the upload limit; `None` when the upload was stopped while it
/// waited.
///
/// `object_store` sends a payload as fast as the connection allows, so the pace is kept by
/// holding the part back until the limiter has released its bytes, slice by slice. The rate
/// therefore holds on average over the upload rather than within one part, a profile switch
/// takes effect at the next slice, and a stop does not wait out a whole part's quota.
pub(super) async fn read_part(
    source: &mut tokio::fs::File,
    offset: u64,
    length: u64,
    bandwidth: &ScopedLimiter,
    stop: &CancellationToken,
) -> Result<Option<PutPayload>> {
    source.seek(std::io::SeekFrom::Start(offset)).await?;
    let mut buffer = vec![0_u8; usize::try_from(length)?];
    for slice in buffer.chunks_mut(PACE_SLICE) {
        source
            .read_exact(slice)
            .await
            .context("read a part of the file to upload")?;
        // The quota first: a stop ends a wait, it does not cut short a part that needs none.
        tokio::select! {
            biased;
            acquired = bandwidth.acquire(slice.len()) => acquired?,
            () = stop.cancelled() => return Ok(None),
        }
    }
    Ok(Some(PutPayload::from(buffer)))
}

pub(super) async fn modified_at(path: &LocalPath) -> Option<String> {
    let modified = tokio::fs::metadata(path).await.ok()?.modified().ok()?;
    let modified = jiff::Timestamp::try_from(modified).ok()?;
    Some(Timestamp::from_jiff(modified).to_rfc3339())
}
