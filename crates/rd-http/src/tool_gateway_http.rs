//! HTTP/1.1 as far as the tool gateway speaks it (RD-1670-01): the head of one request, and
//! that request relayed to its origin.

use std::io;

use tokio::{
    io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _},
    net::TcpStream,
};

use super::super::upstream::Io;

/// The longest head read from either side. A cookie jar makes a long one.
const MAX_HEAD: usize = 128 * 1024;

/// Headers that belong to one connection and are never relayed, beside those `Connection` names.
const HOP_BY_HOP: [&str; 7] = [
    "connection",
    "keep-alive",
    "proxy-connection",
    "proxy-authorization",
    "proxy-authenticate",
    "upgrade",
    "te",
];

/// A request's or a response's first line and headers.
pub(super) struct Head {
    first: String,
    headers: Vec<(String, String)>,
}

impl Head {
    fn parse(bytes: &[u8]) -> Option<Self> {
        // Latin-1, as HTTP/1.1 allows: every byte is one character and goes on as itself.
        let text: String = bytes.iter().map(|byte| char::from(*byte)).collect();
        let mut lines = text.split("\r\n");
        let first = lines.next()?.to_owned();
        let headers = lines
            .take_while(|line| !line.is_empty())
            .map(|line| {
                let (name, value) = line.split_once(':')?;
                let valid = !name.is_empty() && !name.contains([' ', '\t']);
                valid.then(|| (name.to_owned(), value.trim().to_owned()))
            })
            .collect::<Option<Vec<_>>>()?;
        Some(Self { first, headers })
    }

    pub(super) fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(given, _)| given.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    /// Whether this is an interim answer (`100 Continue`), with the real one still to come.
    fn is_interim(&self) -> bool {
        self.first
            .split(' ')
            .nth(1)
            .is_some_and(|status| status.len() == 3 && status.starts_with('1') && status != "101")
    }

    /// The headers that go on to the other side.
    fn relayed(&self) -> impl Iterator<Item = &(String, String)> {
        let named: Vec<&str> = self
            .headers
            .iter()
            .filter(|(name, _)| name.eq_ignore_ascii_case("connection"))
            .flat_map(|(_, value)| value.split(',').map(str::trim))
            .collect();
        self.headers.iter().filter(move |(name, _)| {
            !HOP_BY_HOP
                .iter()
                .chain(&named)
                .any(|hop| name.eq_ignore_ascii_case(hop))
        })
    }

    /// `first` and the relayed headers but those in `without`, closing the connection behind it.
    fn write(&self, first: &str, without: &[&str], host: Option<&str>) -> Vec<u8> {
        let mut text = format!("{first}\r\n");
        if let Some(host) = host {
            text.push_str(&format!("Host: {host}\r\n"));
        }
        for (name, value) in self.relayed() {
            if !without.iter().any(|skip| name.eq_ignore_ascii_case(skip)) {
                text.push_str(&format!("{name}: {value}\r\n"));
            }
        }
        text.push_str("Connection: close\r\n\r\n");
        latin1(&text)
    }
}

/// The bytes [`Head::parse`] made the characters of.
fn latin1(text: &str) -> Vec<u8> {
    text.chars()
        .map(|character| u8::try_from(u32::from(character)).unwrap_or(b'?'))
        .collect()
}

/// Reads a head, beginning with what was `already` read; returns it and the bytes behind it.
pub(super) async fn read_head<S: AsyncRead + Unpin>(
    stream: &mut S,
    already: Vec<u8>,
) -> io::Result<(Head, Vec<u8>)> {
    let mut bytes = already;
    let mut chunk = [0_u8; 4096];
    let mut from = 0;
    loop {
        let end = bytes[from..]
            .windows(4)
            .position(|window| window == b"\r\n\r\n");
        if let Some(end) = end {
            let rest = bytes.split_off(from + end + 4);
            let head = Head::parse(&bytes).ok_or(io::ErrorKind::InvalidData)?;
            return Ok((head, rest));
        }
        if bytes.len() > MAX_HEAD {
            return Err(io::ErrorKind::InvalidData.into());
        }
        // The end may lie across two reads.
        from = bytes.len().saturating_sub(3);
        let read = stream.read(&mut chunk).await?;
        if read == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        bytes.extend_from_slice(&chunk[..read]);
    }
}

/// Why a request cannot be relayed.
#[derive(Debug, Eq, PartialEq)]
pub(super) enum Unreadable {
    /// Another scheme than `http`: only `CONNECT` carries TLS, and nothing else is relayed.
    Scheme,
    Malformed,
}

/// How long the body behind a request's head is.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Body {
    Length(u64),
    /// `Transfer-Encoding`: whatever the client sends until the answer is through.
    Chunked,
}

/// What one request asks for.
#[derive(Debug)]
pub(super) struct Request {
    pub(super) tunnel: bool,
    /// Without the brackets of an IPv6 literal.
    pub(super) host: String,
    pub(super) port: u16,
    /// The origin's name as the client wrote it, for `Host`.
    authority: String,
    method: String,
    path: String,
    body: Body,
}

impl Request {
    pub(super) fn read(head: &Head) -> Result<Self, Unreadable> {
        let mut words = head.first.split(' ');
        let (Some(method), Some(target), Some(version), None) =
            (words.next(), words.next(), words.next(), words.next())
        else {
            return Err(Unreadable::Malformed);
        };
        if method.is_empty() || !version.starts_with("HTTP/1.") {
            return Err(Unreadable::Malformed);
        }
        let tunnel = method == "CONNECT";
        let (authority, path) = if tunnel {
            (target, "")
        } else {
            let (scheme, rest) = target.split_once("://").ok_or(Unreadable::Malformed)?;
            if !scheme.eq_ignore_ascii_case("http") {
                return Err(Unreadable::Scheme);
            }
            rest.split_at(rest.find(['/', '?', '#']).unwrap_or(rest.len()))
        };
        // Credentials in the address are the client's to send as a header.
        let authority = authority.rsplit('@').next().unwrap_or(authority);
        let (host, port) = split_authority(authority, tunnel).ok_or(Unreadable::Malformed)?;
        let path = path.split('#').next().unwrap_or_default();
        Ok(Self {
            tunnel,
            host,
            port,
            authority: authority.to_owned(),
            method: method.to_owned(),
            path: if path.starts_with('/') {
                path.to_owned()
            } else {
                format!("/{path}")
            },
            body: body_of(head)?,
        })
    }

    /// The target as an address, by which the environment's proxy variables are read.
    pub(super) fn origin(&self) -> String {
        let scheme = if self.tunnel { "https" } else { "http" };
        if self.host.contains(':') {
            format!("{scheme}://[{}]:{}/", self.host, self.port)
        } else {
            format!("{scheme}://{}:{}/", self.host, self.port)
        }
    }
}

/// `host[:port]`; a `CONNECT` always names its port.
fn split_authority(authority: &str, port_required: bool) -> Option<(String, u16)> {
    let (host, port) = if let Some(rest) = authority.strip_prefix('[') {
        let (host, port) = rest.split_once(']')?;
        (
            host,
            port.strip_prefix(':').or(port.is_empty().then_some("")),
        )
    } else {
        match authority.split_once(':') {
            Some((host, port)) => (host, Some(port)),
            None => (authority, Some("")),
        }
    };
    let port = match port? {
        "" if port_required => return None,
        "" => 80,
        port => port.parse().ok().filter(|port| *port != 0)?,
    };
    let valid = !host.is_empty()
        && host
            .bytes()
            .all(|byte| byte.is_ascii_graphic() && !b"/?#%\\".contains(&byte));
    valid.then(|| (host.to_owned(), port))
}

fn body_of(head: &Head) -> Result<Body, Unreadable> {
    if head.header("transfer-encoding").is_some() {
        return Ok(Body::Chunked);
    }
    match head.header("content-length") {
        None => Ok(Body::Length(0)),
        Some(length) => length
            .parse()
            .map(Body::Length)
            .map_err(|_| Unreadable::Malformed),
    }
}

/// Relays one plain request over `upstream` and its answer back, then closes both.
pub(super) async fn relay(
    client: TcpStream,
    upstream: Box<dyn Io>,
    leftover: Vec<u8>,
    head: &Head,
    request: &Request,
    rest: Vec<u8>,
) -> io::Result<()> {
    let (mut from_client, mut to_client) = client.into_split();
    let (mut from_origin, mut to_origin) = tokio::io::split(upstream);
    let without: &[&str] = match request.body {
        // The two together are how a request is smuggled past somebody.
        Body::Chunked => &["host", "content-length"],
        Body::Length(_) => &["host"],
    };
    let first = format!("{} {} HTTP/1.1", request.method, request.path);
    to_origin
        .write_all(&head.write(&first, without, Some(&request.authority)))
        .await?;
    let upload = async {
        // An origin may answer without taking the whole body; its answer still counts.
        let _ = send_body(&mut from_client, &mut to_origin, request.body, rest).await;
        // Nothing more is relayed on this connection. What is left to see is the client leaving,
        // which ends an answer nobody reads any more.
        let mut ignored = [0_u8; 1024];
        while from_client
            .read(&mut ignored)
            .await
            .is_ok_and(|read| read > 0)
        {}
    };
    let mut from_origin = std::io::Cursor::new(leftover).chain(&mut from_origin);
    tokio::select! {
        answered = answer(&mut from_origin, &mut to_client) => answered,
        () = upload => Ok(()),
    }
}

async fn send_body(
    client: &mut (impl AsyncRead + Unpin),
    origin: &mut (impl AsyncWrite + Unpin),
    body: Body,
    rest: Vec<u8>,
) -> io::Result<()> {
    let mut source = std::io::Cursor::new(rest).chain(client);
    match body {
        Body::Length(length) => {
            tokio::io::copy(&mut source.take(length), origin).await?;
        }
        Body::Chunked => {
            tokio::io::copy(&mut source, origin).await?;
        }
    }
    origin.flush().await
}

/// The origin's answer, marked as the last one on its connection.
async fn answer(
    origin: &mut (impl AsyncRead + Unpin),
    client: &mut (impl AsyncWrite + Unpin),
) -> io::Result<()> {
    let mut read = read_head(origin, Vec::new()).await;
    // `100 Continue` and its like stand before the answer itself.
    while let Ok((head, rest)) = &mut read
        && head.is_interim()
    {
        client
            .write_all(&latin1(&format!("{}\r\n\r\n", head.first)))
            .await?;
        let rest = std::mem::take(rest);
        read = read_head(origin, rest).await;
    }
    let Ok((head, rest)) = read else {
        client
            .write_all(
                b"HTTP/1.1 502 Unreadable answer\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            )
            .await?;
        return client.shutdown().await;
    };
    client
        .write_all(&head.write(&head.first, &[], None))
        .await?;
    client.write_all(&rest).await?;
    tokio::io::copy(origin, client).await?;
    client.shutdown().await
}
