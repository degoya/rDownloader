use std::{io, pin::Pin, sync::Arc, task::Poll, time::Duration};

use anyhow::{Context, Result, bail};
use rustls::pki_types::ServerName;
use secrecy::{ExposeSecret, SecretString};
use tokio::{
    io::{
        AsyncBufRead, AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt,
        BufReader, ReadHalf, WriteHalf,
    },
    time::Instant,
};
use tokio_rustls::TlsConnector;

use crate::error::NntpConnectTimeout;

mod socks;

const COMMAND_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_STATUS_LINE: usize = 16 * 1024;

/// How long opening a connection may take, from the TCP connect through the SOCKS5 hop, the TLS
/// handshake and the greeting to the last `AUTHINFO` answer (RD-1560-18).
///
/// One deadline for all of it, in the client: a server that accepts and then says nothing held
/// the TLS handshake, and with it the pool's place for that connection, for as long as the
/// operating system kept the socket open. Only the connection test had a deadline around it.
pub(crate) const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);
// A silent server has to be a counted fault within 30 s (RD-1560-18).
const _: () = assert!(CONNECT_TIMEOUT.as_secs() <= 30);

/// How often the deadline of a body that keeps arriving is pushed out. A silent line is given
/// up between `COMMAND_TIMEOUT` minus this and `COMMAND_TIMEOUT` after its last line.
const DEADLINE_STEP: Duration = Duration::from_secs(1);

/// The line buffer a connection keeps between lines. A yEnc line is 128 to a few hundred
/// bytes; one overlong line must not keep its buffer for the connection's lifetime.
const KEPT_LINE_CAPACITY: usize = 4 * 1024;

trait AsyncTransport: AsyncRead + AsyncWrite {}
impl<T: AsyncRead + AsyncWrite + ?Sized> AsyncTransport for T {}
type Transport = Pin<Box<dyn AsyncTransport + Send>>;

/// Optional SOCKS5 hop, with credentials retained in secret wrappers.
#[derive(Clone)]
pub struct Socks5Proxy {
    pub host: String,
    pub port: u16,
    pub username: Option<String>,
    pub password: Option<SecretString>,
}

/// One NNTP endpoint. Lower priority values should be attempted first.
#[derive(Clone)]
pub struct NntpServerConfig {
    pub host: String,
    pub port: u16,
    pub tls: bool,
    /// The operator's custom CA bundles, in the `Vec<Vec<u8>>` shape `rd_http::NetworkDefaults`
    /// carries them.
    ///
    /// Carried per endpoint rather than read from somewhere global because that is how the
    /// setting reaches every other transport: a news server is trusted by the same rule as an
    /// HTTP host and an FTPS server, and the rule is `rd_http::tls_client_config`. Empty means
    /// the platform store alone, which is what an installation without a custom CA gets.
    pub custom_ca_pem: Vec<Vec<u8>>,
    pub username: Option<String>,
    pub password: Option<SecretString>,
    pub proxy: Option<Socks5Proxy>,
    pub max_article_bytes: usize,
    pub max_connections: u16,
}

/// Builds the TLS connector for a news server.
///
/// The trust decision itself lives in `rd_http::tls_client_config`, so NNTP, ordinary HTTP and
/// FTPS all augment the platform store with the operator's custom CA in exactly the same way.
/// Building a verifier here instead is what made "custom CA" mean something different depending
/// on which protocol happened to be carrying the bytes: it worked for HTTP and FTPS and silently
/// did not for the news server.
fn tls_connector(custom_ca_pem: &[Vec<u8>]) -> Result<TlsConnector> {
    let config = rd_http::tls_client_config(custom_ca_pem)?;
    Ok(TlsConnector::from(Arc::new(config)))
}

impl NntpServerConfig {
    #[must_use]
    pub fn tls(host: String) -> Self {
        Self {
            host,
            port: 563,
            tls: true,
            custom_ca_pem: Vec::new(),
            username: None,
            password: None,
            proxy: None,
            max_article_bytes: 128 * 1024 * 1024,
            max_connections: 8,
        }
    }
}

/// Authenticated asynchronous NNTP connection.
///
/// Two halves under one name: NNTP answers in the order the commands went out, so a
/// connection can carry a second `BODY` while the first body is still arriving - if the
/// sending and the reading side can be held by different tasks. [`Self::into_halves`] hands
/// them out; [`Self::body`] is the one-at-a-time form for callers that need no more.
pub struct NntpClient {
    writer: NntpWriter,
    reader: NntpReader,
}

/// The sending half of a connection.
pub(crate) struct NntpWriter {
    stream: WriteHalf<Transport>,
}

/// The receiving half: status lines and bodies, in the order the commands went out.
pub(crate) struct NntpReader {
    stream: BufReader<ReadHalf<Transport>>,
    max_article_bytes: usize,
    /// The buffer every line of every body is read into, reused rather than allocated per
    /// line (RD-1560-25).
    line: Vec<u8>,
    /// The length of the last body this connection read. Articles of one post are all about
    /// the same size, so the next body is allocated once at that size instead of grown.
    last_body: usize,
}

/// A body, with the message-id the server put on its `222` line.
///
/// RFC 3977 section 6.2.3 answers `BODY` with `222 n message-id`, and that id is the one
/// handle a client has to tell whether the answer it is reading belongs to the command it
/// sent (RD-108-27). `None` when the server names no id, which the pool treats as a server
/// whose answers cannot be verified.
pub(crate) struct Body {
    pub message_id: Option<String>,
    pub data: Vec<u8>,
}

/// Statuses that mean the article is not on this server, and nothing more.
///
/// RFC 3977 §6.2.3: `430` for a message-id that is not here, `423` for an article number
/// that is not. Every other refusal is about the server, not about the article (RD-108-29).
const ARTICLE_ABSENT: [u16; 2] = [423, 430];

/// Why a body did not arrive, and what that means for the connection and for the article.
///
/// Two distinctions live here. The first is what pipelining hinges on: after a status line
/// the connection is in step - the line was the whole answer and the next answer follows it -
/// whereas after a break, a timeout, a closed stream, a body abandoned at the size limit,
/// unread bytes of one answer may still be on the line and whoever reads next would take them
/// for the answer to a different command. Such a connection must not be used again.
///
/// The second is what the answer says about the article. `430` says the server does not have
/// it; that is a fact worth acting on. `400 Archive server temporarily offline.` says the
/// server cannot serve right now and says nothing whatsoever about the article - RFC 3977
/// §3.2.1 even has the server close the connection after it. Treating the two alike is what
/// wrote 2313 zero-filled segments in one afternoon (RD-108-29).
#[derive(Debug)]
pub(crate) enum BodyError {
    /// `430`/`423`: this server does not have the article. Nothing follows the status line.
    Unavailable(String),
    /// Any other status: the server could not answer this request. The article's fate is
    /// unknown and the connection is given up, because a `400` closes it anyway.
    ServerFault(String),
    /// The connection ended before the first byte of the answer.
    Closed(anyhow::Error),
    /// The connection is no longer in step and has to be dropped.
    Broken(anyhow::Error),
}

impl std::fmt::Display for BodyError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unavailable(status) | Self::ServerFault(status) => {
                write!(formatter, "NNTP server returned {status:?}")
            }
            Self::Closed(error) | Self::Broken(error) => write!(formatter, "{error:#}"),
        }
    }
}

// Deliberately not `std::error::Error`: anyhow's blanket conversion would wrap the error,
// and a `Broken` carries an `anyhow::Error` whose context chain is worth keeping as it is.
impl From<BodyError> for anyhow::Error {
    fn from(error: BodyError) -> Self {
        match error {
            BodyError::Unavailable(status) | BodyError::ServerFault(status) => {
                anyhow::anyhow!("NNTP server returned {status:?}")
            }
            BodyError::Closed(error) | BodyError::Broken(error) => error,
        }
    }
}

impl NntpClient {
    /// Connects through direct TCP or SOCKS5, negotiates TLS and authenticates, all of it
    /// within [`CONNECT_TIMEOUT`]; past it the error carries an [`NntpConnectTimeout`].
    pub async fn connect(config: &NntpServerConfig) -> Result<Self> {
        Self::connect_within(config, CONNECT_TIMEOUT).await
    }

    /// [`Self::connect`] with another deadline: the pool's, which its tests shorten.
    pub(crate) async fn connect_within(
        config: &NntpServerConfig,
        deadline: Duration,
    ) -> Result<Self> {
        tokio::time::timeout(deadline, Self::open(config))
            .await
            .map_err(|_| {
                anyhow::Error::new(NntpConnectTimeout::new(deadline)).context(format!(
                    "connect NNTP server {}:{}",
                    config.host, config.port
                ))
            })?
    }

    async fn open(config: &NntpServerConfig) -> Result<Self> {
        let tcp = socks::connect_tcp(config).await?;
        let transport: Transport = if config.tls {
            let server_name = ServerName::try_from(config.host.clone())
                .context("invalid NNTP TLS server name")?;
            let stream = tls_connector(&config.custom_ca_pem)?
                .connect(server_name, tcp)
                .await
                .context("NNTP TLS handshake")?;
            rd_http::log_key_exchange("nntp", &config.host, stream.get_ref().1);
            Box::pin(stream)
        } else {
            Box::pin(tcp)
        };
        let (read, write) = tokio::io::split(transport);
        let mut client = Self {
            writer: NntpWriter { stream: write },
            reader: NntpReader {
                stream: BufReader::new(read),
                max_article_bytes: config.max_article_bytes,
                line: Vec::new(),
                last_body: 0,
            },
        };
        let greeting = client.reader.read_status().await?;
        expect_status(&greeting, &[200, 201])?;
        if let Some(username) = &config.username {
            let response = client
                .command(&format!("AUTHINFO USER {username}"), false)
                .await?;
            if status_code(&response)? == 381 {
                let password = config
                    .password
                    .as_ref()
                    .context("NNTP password is missing")?;
                let response = client
                    .command(&format!("AUTHINFO PASS {}", password.expose_secret()), true)
                    .await?;
                expect_login(&response)?;
            } else {
                expect_login(&response)?;
            }
        }
        Ok(client)
    }

    /// Retrieves a dot-stuffed article body by message ID, one command at a time.
    pub async fn body(&mut self, message_id: &str) -> Result<Vec<u8>> {
        self.writer.send_body(message_id).await?;
        Ok(self.reader.read_body().await?.data)
    }

    /// Splits the connection so one task can send while another reads.
    #[must_use]
    pub(crate) fn into_halves(self) -> (NntpWriter, NntpReader) {
        (self.writer, self.reader)
    }

    async fn command(&mut self, command: &str, sensitive: bool) -> Result<String> {
        self.writer.send(command, sensitive).await?;
        self.reader.read_status().await
    }
}

impl NntpWriter {
    /// Sends `BODY` for a message ID; the answer is read with [`NntpReader::read_body`].
    pub(crate) async fn send_body(&mut self, message_id: &str) -> Result<()> {
        if message_id.contains(['\r', '\n']) {
            bail!("invalid NNTP message id");
        }
        // RFC 3977 §6.2.3: the message-id argument must be enclosed in angle brackets;
        // NZB files usually carry it without them and many servers answer 430 otherwise.
        let message_id = message_id.trim_matches(['<', '>']);
        self.send(&format!("BODY <{message_id}>"), false).await
    }

    async fn send(&mut self, command: &str, sensitive: bool) -> Result<()> {
        if command.contains(['\r', '\n']) {
            bail!("invalid NNTP command");
        }
        if sensitive {
            tracing::trace!("sending redacted NNTP command");
        } else {
            tracing::trace!(command, "sending NNTP command");
        }
        // One write, so the command and its line ending leave in one TLS record and one
        // segment, the way SABnzbd sends it (RD-108-27). Two writes were two records; a
        // server that answered a second `BODY` out of step saw them that way.
        let line = format!("{command}\r\n");
        tokio::time::timeout(COMMAND_TIMEOUT, async {
            self.stream.write_all(line.as_bytes()).await?;
            self.stream.flush().await
        })
        .await
        .context("NNTP command timeout")??;
        Ok(())
    }
}

impl NntpReader {
    /// Whether nothing is waiting to be read, for a connection that owes no answer: anything
    /// that is - the end of the stream, an error, a farewell - means the server is done with
    /// it. Looks once and does not wait.
    pub(crate) async fn is_quiet(&mut self) -> bool {
        // Outside tokio's budget, which would report a closed connection as a quiet one.
        tokio::task::unconstrained(std::future::poll_fn(|context| {
            let waiting = Pin::new(&mut self.stream).poll_fill_buf(context);
            Poll::Ready(waiting.is_pending())
        }))
        .await
    }

    /// Reads the answer to the oldest unanswered `BODY`: a dot-unstuffed article body.
    pub(crate) async fn read_body(&mut self) -> Result<Body, BodyError> {
        let response = self.read_status().await.map_err(|error| {
            if closed_by_peer(&error) {
                BodyError::Closed(error)
            } else {
                BodyError::Broken(error)
            }
        })?;
        match status_code(&response) {
            Ok(222) => {}
            Ok(code) if ARTICLE_ABSENT.contains(&code) => {
                return Err(BodyError::Unavailable(response));
            }
            Ok(_) => return Err(BodyError::ServerFault(response)),
            Err(error) => return Err(BodyError::Broken(error)),
        }
        let message_id = answered_message_id(&response);
        let data = self.read_lines().await.map_err(BodyError::Broken)?;
        Ok(Body { message_id, data })
    }

    async fn read_lines(&mut self) -> Result<Vec<u8>> {
        let mut body = Vec::with_capacity(self.last_body.min(self.max_article_bytes));
        // One deadline per article, pushed out while lines keep arriving, rather than a timer
        // per line (RD-1560-25): a server that stops sending is still given up about
        // `COMMAND_TIMEOUT` after its last line.
        let deadline = tokio::time::sleep(COMMAND_TIMEOUT);
        tokio::pin!(deadline);
        let mut armed = Instant::now();
        loop {
            self.line.clear();
            // Bounded before the read, not after it (RD-1101-16, audit S19): a line that never
            // ends would otherwise be buffered whole until the timeout. What is left of the
            // budget, plus a stuffed dot and the line ending, so the terminator still fits.
            let budget = self.max_article_bytes.saturating_sub(body.len()) as u64 + 3;
            let mut bounded = (&mut self.stream).take(budget);
            let read = tokio::select! {
                biased;
                read = bounded.read_until(b'\n', &mut self.line) => read?,
                () = &mut deadline => bail!("NNTP body timeout"),
            };
            if read == 0 {
                bail!("NNTP connection closed during article");
            }
            let line = self.line.as_slice();
            // The budget ran out before the line ended. Its rest must never be read as a line
            // of its own - a leading `..` would be unstuffed, a lone `.` taken for the end.
            if read as u64 == budget && !line.ends_with(b"\n") {
                bail!("NNTP article exceeds configured size limit");
            }
            if line == b".\r\n" || line == b".\n" {
                break;
            }
            let line = if line.starts_with(b"..") {
                &line[1..]
            } else {
                line
            };
            if body.len().saturating_add(line.len()) > self.max_article_bytes {
                bail!("NNTP article exceeds configured size limit");
            }
            body.extend_from_slice(line);
            let now = Instant::now();
            if now.duration_since(armed) >= DEADLINE_STEP {
                deadline.as_mut().reset(now + COMMAND_TIMEOUT);
                armed = now;
            }
        }
        self.line.shrink_to(KEPT_LINE_CAPACITY);
        self.last_body = body.len();
        Ok(body)
    }

    async fn read_status(&mut self) -> Result<String> {
        let mut line = String::new();
        // One byte past the limit, so an overlong line is told apart from one that fits.
        let mut bounded = (&mut self.stream).take(MAX_STATUS_LINE as u64 + 1);
        tokio::time::timeout(COMMAND_TIMEOUT, bounded.read_line(&mut line))
            .await
            .context("NNTP status timeout")??;
        if line.len() > MAX_STATUS_LINE {
            bail!("NNTP status line exceeds limit");
        }
        if line.is_empty() {
            // Typed for `closed_by_peer`.
            return Err(
                io::Error::new(io::ErrorKind::UnexpectedEof, "NNTP connection closed").into(),
            );
        }
        Ok(line)
    }
}

/// Whether `error` says that the other side has ended the connection, as opposed to a server
/// that stays silent or answers something unreadable.
pub(crate) fn closed_by_peer(error: &anyhow::Error) -> bool {
    error.downcast_ref::<io::Error>().is_some_and(|error| {
        matches!(
            error.kind(),
            io::ErrorKind::UnexpectedEof
                | io::ErrorKind::ConnectionReset
                | io::ErrorKind::ConnectionAborted
                | io::ErrorKind::BrokenPipe
        )
    })
}

/// The last answer to `AUTHINFO`: signed in, or an error that says it was the login.
fn expect_login(line: &str) -> Result<()> {
    let code = status_code(line)?;
    if code != 281 {
        return Err(crate::error::NntpStatusError::new(code, line)
            .at_login()
            .into());
    }
    Ok(())
}

fn expect_status(line: &str, expected: &[u16]) -> Result<()> {
    let code = status_code(line)?;
    if !expected.contains(&code) {
        // Typed, not just worded: `rd-api` distinguishes a provider refusing this node (502)
        // from every other connection failure, and it used to do that by searching this
        // sentence for the characters "502".
        return Err(crate::error::NntpStatusError::new(code, line).into());
    }
    Ok(())
}

/// The message-id a `222 n message-id ...` line names, without its angle brackets.
fn answered_message_id(line: &str) -> Option<String> {
    let token = line.split_whitespace().nth(2)?;
    let inner = token.strip_prefix('<')?.strip_suffix('>')?;
    (!inner.is_empty()).then(|| inner.to_owned())
}

fn status_code(line: &str) -> Result<u16> {
    line.get(..3)
        .context("short NNTP status")?
        .parse()
        .context("invalid NNTP status")
}

#[cfg(test)]
#[path = "nntp_tests.rs"]
pub(crate) mod tests;
