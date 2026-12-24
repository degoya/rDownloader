//! Connecting and logging in, across the three FTP flavours.
//!
//! Plain FTP and FTPS are distinct types in `suppaftp` (`ImplAsyncFtpStream` is generic over
//! its stream), so they are unified behind one enum here instead of leaking the difference
//! into the probe and the runner.

use std::time::Duration;

use rd_core::{RemoteAuthMode, RemoteCredential, RemoteProtocol};
use secrecy::{ExposeSecret, SecretString};
use suppaftp::tokio::{AsyncFtpStream, AsyncRustlsFtpStream};
use suppaftp::types::FileType;
use suppaftp::{FtpResult, Mode, types::Features};

use crate::deadline::{GOODBYE, no_answer, unanswered, within};
use crate::listing::{Dialect, Listed};

/// Anonymous FTP convention: the user name is fixed and the password is a contact address.
/// Sending a real-looking mail address is the norm, but it would be someone's data, so a
/// literal placeholder goes out instead.
const ANONYMOUS_USER: &str = "anonymous";
const ANONYMOUS_PASSWORD: &str = "anonymous@example.invalid";

/// The control connection in its two types.
enum Stream {
    Plain(Box<AsyncFtpStream>),
    Secure(Box<AsyncRustlsFtpStream>),
}

/// An established, logged-in control connection.
///
/// Every command has `step` for its reply (RD-1620-13). One that got none leaves the connection
/// out of step, and the server has shown that it does not answer: from then on every command
/// fails at once, so a caller that goes on to an alternative does not wait again.
pub(crate) struct Connection {
    stream: Stream,
    step: Duration,
    silent: bool,
}

/// Dispatches one method over both stream types.
///
/// The two arms are identical apart from the receiver's type, which no amount of generics
/// removes without a trait `suppaftp` does not provide.
macro_rules! dispatch {
    ($self:expr, $stream:ident => $call:expr) => {
        match &mut $self.stream {
            Stream::Plain($stream) => $call,
            Stream::Secure($stream) => $call,
        }
    };
}

/// Runs one command within the connection's step.
macro_rules! command {
    ($self:expr, $stream:ident => $call:expr) => {{
        $self.still_answering()?;
        let step = $self.step;
        let result = dispatch!($self, $stream => within(step, $call).await);
        $self.silent = unanswered(&result);
        result
    }};
}

impl Connection {
    /// Connects, negotiates TLS where the protocol asks for it, and logs in.
    ///
    /// The whole handshake is bounded by `timeout`: an FTP server that accepts the socket
    /// and then says nothing would otherwise hold a queue slot open indefinitely.
    ///
    /// `guard` is the address rule of a link a stranger's document or page proposed
    /// (RD-150-03). The host is then resolved once and every address checked before the
    /// socket is opened, and the control connection goes to exactly those addresses.
    ///
    /// The data connections follow the control connection, with or without a guard: the
    /// address a `PASV` reply names is ignored for the control connection's own peer, so a
    /// server cannot point a transfer at another machine — a link the person entered
    /// included (RD-1420-01, audit L-09). A server whose data channel really is elsewhere is
    /// exotic; one behind NAT that names its private address is the common case this serves.
    pub(crate) async fn open(
        credential: &RemoteCredential,
        password: Option<&SecretString>,
        custom_ca_pem: &[Vec<u8>],
        timeout: Duration,
        guard: Option<&rd_http::AddressPolicy>,
    ) -> anyhow::Result<FtpResult<Self>> {
        match tokio::time::timeout(
            timeout,
            Self::handshake(credential, password, custom_ca_pem, timeout, guard),
        )
        .await
        {
            Ok(result) => result,
            Err(_) => Ok(Err(no_answer())),
        }
    }

    async fn handshake(
        credential: &RemoteCredential,
        password: Option<&SecretString>,
        custom_ca_pem: &[Vec<u8>],
        step: Duration,
        guard: Option<&rd_http::AddressPolicy>,
    ) -> anyhow::Result<FtpResult<Self>> {
        let addresses =
            match rd_http::socket_addresses(guard, &credential.host, credential.port).await {
                Ok(addresses) => addresses,
                Err(error) => return Ok(Err(suppaftp::FtpError::ConnectionError(error))),
            };
        let address = addresses.as_slice();
        let stream = match credential.protocol {
            RemoteProtocol::Ftp => match AsyncFtpStream::connect(address).await {
                Ok(stream) => Stream::Plain(Box::new(stream)),
                Err(error) => return Ok(Err(error)),
            },
            RemoteProtocol::Ftps => {
                let connector = crate::tls::connector(custom_ca_pem)?;
                // Explicit FTPS starts as plaintext but has to be typed as the TLS stream
                // from the start: `into_secure` upgrades in place and cannot change the
                // stream type of the connection it is called on.
                let plain = match AsyncRustlsFtpStream::connect(address).await {
                    Ok(stream) => stream,
                    Err(error) => return Ok(Err(error)),
                };
                match plain.into_secure(connector, &credential.host).await {
                    Ok(stream) => Stream::Secure(Box::new(stream)),
                    Err(error) => return Ok(Err(crate::error::encryption_refused(error))),
                }
            }
            RemoteProtocol::FtpsImplicit => {
                let connector = crate::tls::connector(custom_ca_pem)?;
                match AsyncRustlsFtpStream::connect_secure_implicit(
                    address,
                    connector,
                    &credential.host,
                )
                .await
                {
                    Ok(stream) => Stream::Secure(Box::new(stream)),
                    Err(error) => return Ok(Err(error)),
                }
            }
            other => anyhow::bail!("{} is not an FTP protocol", other.as_str()),
        };
        let mut connection = Self {
            stream,
            step,
            silent: false,
        };
        connection.set_mode(if credential.passive {
            Mode::Passive
        } else {
            Mode::Active
        });
        connection.set_passive_nat_workaround(true);
        let (user, secret) = match credential.auth_mode {
            RemoteAuthMode::Anonymous => (ANONYMOUS_USER.to_owned(), ANONYMOUS_PASSWORD.to_owned()),
            _ => (
                credential
                    .username
                    .clone()
                    .unwrap_or_else(|| ANONYMOUS_USER.to_owned()),
                password.map_or_else(String::new, |value| value.expose_secret().to_owned()),
            ),
        };
        if let Err(error) = connection.login(&user, &secret).await {
            return Ok(Err(error));
        }
        // Everything this crate transfers is a file, and ASCII mode would rewrite line
        // endings inside it. The default is server-dependent, so it is set explicitly.
        if let Err(error) = connection.transfer_type(FileType::Binary).await {
            return Ok(Err(error));
        }
        Ok(Ok(connection))
    }

    fn set_mode(&mut self, mode: Mode) {
        dispatch!(self, stream => stream.set_mode(mode));
    }

    fn set_passive_nat_workaround(&mut self, enabled: bool) {
        dispatch!(self, stream => stream.set_passive_nat_workaround(enabled));
    }

    /// Refuses a command on a connection whose server has stopped answering.
    fn still_answering(&self) -> FtpResult<()> {
        if self.silent {
            Err(no_answer())
        } else {
            Ok(())
        }
    }

    /// Gives the connection up in the middle of a step, which leaves it out of step: nothing is
    /// sent on it any more, not even the goodbye.
    pub(crate) const fn abandon(&mut self) {
        self.silent = true;
    }

    async fn login(&mut self, user: &str, password: &str) -> FtpResult<()> {
        command!(self, stream => stream.login(user, password))
    }

    async fn transfer_type(&mut self, file_type: FileType) -> FtpResult<()> {
        command!(self, stream => stream.transfer_type(file_type))
    }

    pub(crate) async fn features(&mut self) -> FtpResult<Features> {
        command!(self, stream => stream.feat())
    }

    pub(crate) async fn size(&mut self, path: &str) -> FtpResult<usize> {
        command!(self, stream => stream.size(path))
    }

    /// `MDTM`, which RFC 3659 gives in UTC, as an instant; `None` only for a civil time jiff
    /// refuses, which suppaftp has already turned into an error.
    pub(crate) async fn modified_at(
        &mut self,
        path: &str,
    ) -> FtpResult<Option<rd_core::Timestamp>> {
        let civil = command!(self, stream => stream.mdtm(path))?;
        Ok(utc_instant(
            (civil.year(), civil.month(), civil.day()),
            (
                civil.hour(),
                civil.minute(),
                civil.second(),
                civil.subsec_nanosecond(),
            ),
        ))
    }

    pub(crate) async fn cwd(&mut self, path: &str) -> FtpResult<()> {
        command!(self, stream => stream.cwd(path))
    }

    pub(crate) async fn pwd(&mut self) -> FtpResult<String> {
        command!(self, stream => stream.pwd())
    }

    /// The entries of the directory at `path`, asked for in `dialect` and read within the
    /// bounds of [`crate::deadline`].
    pub(crate) async fn entries(&mut self, path: &str, dialect: Dialect) -> FtpResult<Listed> {
        self.still_answering()?;
        let step = self.step;
        let listed =
            dispatch!(self, stream => crate::listing::read(stream, path, dialect, step).await);
        self.silent = unanswered(&listed);
        listed
    }

    /// Arms `REST <offset>` for the next `RETR`, after asking whether the server restarts at all.
    ///
    /// suppaftp 12.2 sends the `REST` itself, right before the transfer command (RFC 3659
    /// §5.3), so a refusal would only come back from `RETR`, where a `502` reads like a missing
    /// file. `REST 0` here asks the question up front: a server without restart support refuses
    /// it as it refuses every offset, so a refused resume stays an error of this call; the `350`
    /// leaves nothing behind that the `REST <offset>` before `RETR` does not replace.
    pub(crate) async fn resume_from(&mut self, offset: usize) -> FtpResult<()> {
        command!(self, stream => async {
            stream
                .custom_command("REST 0", &[suppaftp::Status::RequestFilePending])
                .await?;
            stream.resume_transfer(offset).await
        })
    }

    /// Says goodbye, which frees the login at the server at once. Nothing depends on the reply,
    /// so it is waited for no longer than [`GOODBYE`], and not sent where nothing is answered.
    pub(crate) async fn quit(mut self) {
        if !self.silent {
            let limit = GOODBYE.min(self.step);
            let _ = dispatch!(self, stream => within(limit, stream.quit()).await);
        }
    }

    /// Opens `path` for reading from the offset a preceding [`Self::resume_from`] set, for a
    /// chunk of a multi-source download (RD-150-03). The reader owns this connection and
    /// closes both when it is dropped, whether or not the file was read to its end.
    pub(crate) async fn into_reader(mut self, path: &str) -> FtpResult<rd_http::RangeReader> {
        self.still_answering()?;
        let data: rd_http::RangeReader = match &mut self.stream {
            Stream::Plain(stream) => {
                Box::new(within(self.step, stream.retr_as_stream(path)).await?)
            }
            Stream::Secure(stream) => {
                Box::new(within(self.step, stream.retr_as_stream(path)).await?)
            }
        };
        Ok(Box::new(Holding {
            data,
            _connection: self,
        }))
    }

    /// Streams `path` from the offset a preceding [`Self::resume_from`] established.
    pub(crate) async fn retrieve(
        &mut self,
        path: &str,
        staging: &rd_transfer_file::Staging<'_>,
        sink: &mut tokio::fs::File,
        limiter: &rd_limits::ScopedLimiter,
        cancellation: &tokio_util::sync::CancellationToken,
    ) -> anyhow::Result<FtpResult<rd_transfer_file::TransferEnd>> {
        let step = self.step;
        let (end, answering) = dispatch!(self, stream => crate::transfer::retrieve(
            stream,
            path,
            staging,
            sink,
            limiter,
            cancellation,
            step,
        )
        .await)?;
        self.silent = !answering;
        Ok(end)
    }
}

/// A data connection that keeps its control connection open for as long as it is read.
struct Holding {
    data: rd_http::RangeReader,
    _connection: Connection,
}

impl tokio::io::AsyncRead for Holding {
    fn poll_read(
        mut self: std::pin::Pin<&mut Self>,
        context: &mut std::task::Context<'_>,
        buffer: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut self.data).poll_read(context, buffer)
    }
}

/// Whether the server advertised `REST STREAM`, i.e. whether an interrupted transfer can
/// be continued rather than restarted.
#[must_use]
pub(crate) fn advertises_rest(features: &Features) -> bool {
    features.iter().any(|(name, argument)| {
        name.eq_ignore_ascii_case("REST")
            && argument
                .as_deref()
                .is_none_or(|value| value.to_ascii_uppercase().contains("STREAM"))
    })
}

/// A UTC civil date and time, `(year, month, day)` and `(hour, minute, second, nanosecond)`, as
/// an instant. suppaftp 13 answers `MDTM` in jiff's civil time; the fields cross rather than the
/// type, which dates from when the workspace was still on jiff 0.2 (RD-1450-02; jiff 1 since
/// RD-1470-01); chrono, which suppaftp 12 answered in, is gone from this crate.
fn utc_instant(date: (i16, i8, i8), time: (i8, i8, i8, i32)) -> Option<rd_core::Timestamp> {
    let (year, month, day) = date;
    let (hour, minute, second, nanosecond) = time;
    jiff::civil::DateTime::new(year, month, day, hour, minute, second, nanosecond)
        .ok()
        .map(rd_core::Timestamp::from_utc_datetime)
}

#[cfg(test)]
mod tests {
    use super::{ANONYMOUS_PASSWORD, utc_instant};

    /// The stored text is the resume validator (TR-03): it reads as it did with chrono, with
    /// and without a fraction, or a resume after the upgrade would see a changed file.
    #[test]
    fn an_mdtm_answer_keeps_its_stored_text() {
        let whole = utc_instant((2026, 1, 1), (12, 0, 0, 0)).expect("in range");
        assert_eq!(whole.to_rfc3339(), "2026-01-01T12:00:00+00:00");
        let fraction = utc_instant((2024, 2, 29), (13, 5, 9, 250_000_000)).expect("in range");
        assert_eq!(fraction.to_rfc3339(), "2024-02-29T13:05:09.250+00:00");
    }

    #[test]
    fn a_civil_time_that_does_not_exist_is_no_instant() {
        assert!(utc_instant((2023, 2, 29), (12, 0, 0, 0)).is_none());
        assert!(utc_instant((2024, 1, 1), (24, 0, 0, 0)).is_none());
    }

    #[test]
    fn the_anonymous_password_is_not_a_real_address() {
        // Sending a plausible mail address would publish someone's data to every server
        // an anonymous link points at.
        assert!(ANONYMOUS_PASSWORD.ends_with(".invalid"));
    }
}
