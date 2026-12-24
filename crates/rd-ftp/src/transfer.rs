//! The `RETR` half of a transfer: opening the data connection and closing it again.
//!
//! Written generically over the stream type rather than behind the [`crate::client::Connection`]
//! enum: `retr_as_stream` hands back a `DataStream<T>` whose type differs between plain FTP and
//! FTPS, so a dispatching wrapper would have to box it. Keeping this generic lets both flavours
//! share one implementation.
//!
//! The bytes themselves are moved by [`Staging::stream`], which `rd-sftp` drives too.

use std::time::Duration;

use anyhow::Result;
use rd_limits::ScopedLimiter;
use suppaftp::FtpResult;
use suppaftp::tokio::{ImplAsyncFtpStream, TokioTlsStream};
use tokio::io::AsyncWriteExt;
use tokio_util::sync::CancellationToken;

use rd_transfer_file::{Staging, TransferEnd, unless_stopped};

use crate::deadline::{GOODBYE, unanswered, within};

/// Streams `path` into the staging file.
///
/// The offset must already have been established with `REST`; this function does not send it,
/// because a server that silently ignores `REST` would otherwise have its restart written
/// on top of the existing partial file.
///
/// `step` bounds the opening, every read and the closing reply, each for itself (RD-1620-13).
/// The flag beside the end says whether the server still answers.
pub(crate) async fn retrieve<T>(
    stream: &mut ImplAsyncFtpStream<T>,
    path: &str,
    staging: &Staging<'_>,
    sink: &mut tokio::fs::File,
    limiter: &ScopedLimiter,
    cancellation: &CancellationToken,
    step: Duration,
) -> Result<(FtpResult<TransferEnd>, bool)>
where
    T: TokioTlsStream + Send + Sync + 'static,
{
    let opening = within(step, stream.retr_as_stream(path));
    let Some(opened) = unless_stopped(cancellation, opening).await else {
        // Stopped in the middle of a step: the connection is of no further use.
        return Ok((Ok(TransferEnd::Stopped), false));
    };
    let mut data = match opened {
        Ok(data) => data,
        Err(error) => {
            let refused = Err(error);
            let answering = !unanswered(&refused);
            return Ok((refused, answering));
        }
    };
    let outcome = staging
        .stream(&mut data, sink, limiter, cancellation, step)
        .await?;
    // The data connection has to be closed and its control response read either way;
    // skipping it on a stop would leave the control channel out of step for the next
    // command on this connection.
    let limit = match outcome {
        TransferEnd::Stopped => GOODBYE.min(step),
        TransferEnd::Complete => step,
    };
    let finalized = within(limit, data.finish()).await;
    let answering = !unanswered(&finalized);
    match (&outcome, finalized) {
        // A stopped transfer ends with an "aborted" control response, which is expected
        // and must not be reported as a failure.
        (TransferEnd::Stopped, _) => Ok((Ok(TransferEnd::Stopped), answering)),
        (TransferEnd::Complete, Err(error)) if answering => Ok((Err(error), answering)),
        (TransferEnd::Complete, _) => {
            if !answering {
                // The server closed the data connection and never says how it went, as behind a
                // router that dropped the idle control connection of a long transfer. The length
                // of the file decides, which `Staging::finish` compares in every case.
                tracing::warn!("the FTP server did not confirm the end of a transfer");
            }
            sink.flush().await?;
            Ok((Ok(TransferEnd::Complete), answering))
        }
    }
}
