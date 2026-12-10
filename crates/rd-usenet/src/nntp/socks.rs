//! The TCP half of opening a connection: directly, or through a SOCKS5 hop.
//!
//! No deadline of its own: [`super::NntpClient::connect`] bounds the whole opening, this part
//! included (RD-1560-18).

use anyhow::{Context, Result, bail};
use secrecy::ExposeSecret;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
};

use super::{NntpServerConfig, Socks5Proxy};

pub(super) async fn connect_tcp(config: &NntpServerConfig) -> Result<TcpStream> {
    if let Some(proxy) = &config.proxy {
        let mut stream = TcpStream::connect((&*proxy.host, proxy.port)).await?;
        socks_handshake(&mut stream, proxy, &config.host, config.port).await?;
        Ok(stream)
    } else {
        TcpStream::connect((&*config.host, config.port))
            .await
            .with_context(|| format!("connect NNTP server {}:{}", config.host, config.port))
    }
}

async fn socks_handshake(
    stream: &mut TcpStream,
    proxy: &Socks5Proxy,
    target: &str,
    port: u16,
) -> Result<()> {
    let authenticated = proxy.username.is_some();
    stream
        .write_all(if authenticated {
            &[5, 1, 2]
        } else {
            &[5, 1, 0]
        })
        .await?;
    let mut selection = [0_u8; 2];
    stream.read_exact(&mut selection).await?;
    if selection != [5, if authenticated { 2 } else { 0 }] {
        bail!("SOCKS5 proxy rejected authentication method");
    }
    if authenticated {
        socks_authenticate(stream, proxy).await?;
    }
    let host = target.as_bytes();
    let host_length = u8::try_from(host.len()).context("SOCKS5 hostname is too long")?;
    let mut request = vec![5, 1, 0, 3, host_length];
    request.extend_from_slice(host);
    request.extend_from_slice(&port.to_be_bytes());
    stream.write_all(&request).await?;
    let mut header = [0_u8; 4];
    stream.read_exact(&mut header).await?;
    if header[0] != 5 || header[1] != 0 {
        bail!("SOCKS5 proxy connect failed with code {}", header[1]);
    }
    consume_socks_address(stream, header[3]).await?;
    Ok(())
}

async fn socks_authenticate(stream: &mut TcpStream, proxy: &Socks5Proxy) -> Result<()> {
    let username = proxy.username.as_deref().unwrap_or_default().as_bytes();
    let password = proxy
        .password
        .as_ref()
        .map(ExposeSecret::expose_secret)
        .map_or(b"".as_slice(), str::as_bytes);
    let username_length = u8::try_from(username.len()).context("SOCKS5 username is too long")?;
    let password_length = u8::try_from(password.len()).context("SOCKS5 password is too long")?;
    let mut request = vec![1, username_length];
    request.extend_from_slice(username);
    request.push(password_length);
    request.extend_from_slice(password);
    stream.write_all(&request).await?;
    let mut response = [0_u8; 2];
    stream.read_exact(&mut response).await?;
    if response != [1, 0] {
        bail!("SOCKS5 authentication failed");
    }
    Ok(())
}

async fn consume_socks_address(stream: &mut TcpStream, kind: u8) -> Result<()> {
    let address_bytes = match kind {
        1 => 4,
        3 => {
            let mut length = [0_u8; 1];
            stream.read_exact(&mut length).await?;
            usize::from(length[0])
        }
        4 => 16,
        _ => bail!("invalid SOCKS5 address kind"),
    };
    let mut remainder = vec![0_u8; address_bytes + 2];
    stream.read_exact(&mut remainder).await?;
    Ok(())
}
