//! The TCP connection under an SSH session that is still being set up (RD-1650-18).

use std::{
    io,
    net::{Shutdown, SocketAddr},
    sync::Arc,
};

use russh::client;
use tokio::net::TcpStream;

use crate::client::{HostKeyHandler, SshSession};

/// Connects to the first of `addresses` that accepts and exchanges keys.
///
/// Dropping the future closes the connection. russh reads it in a task of its own from the key
/// exchange on, and until that is over the task does not look whether anybody still wants the
/// session: it would hold the connection to a silent server until the inactivity timeout.
pub(crate) async fn connect(
    config: Arc<client::Config>,
    addresses: &[SocketAddr],
    handler: HostKeyHandler,
) -> Result<SshSession, russh::Error> {
    let (socket, unfinished) = Unfinished::of(TcpStream::connect(addresses).await?)?;
    let session = client::connect_stream(config, socket, handler).await?;
    // From here on the session ends with its handle.
    unfinished.finished();
    Ok(session)
}

/// A second handle on the socket, which shuts the connection down unless it was finished.
struct Unfinished(Option<std::net::TcpStream>);

impl Unfinished {
    fn of(socket: TcpStream) -> io::Result<(TcpStream, Self)> {
        let socket = socket.into_std()?;
        let second = socket.try_clone()?;
        Ok((TcpStream::from_std(socket)?, Self(Some(second))))
    }

    fn finished(mut self) {
        self.0 = None;
    }
}

impl Drop for Unfinished {
    fn drop(&mut self) {
        if let Some(socket) = self.0.take() {
            // An error means that the connection is gone already.
            let _ = socket.shutdown(Shutdown::Both);
        }
    }
}
