use std::sync::Arc;

use rd_core::AuthProfileId;
use reqwest::cookie::Jar;
use secrecy::SecretString;

use super::{AuthMaterial, ClientContext, ClientKey, ClientPool};

fn key(profile: Option<AuthProfileId>, revision: i64) -> ClientKey {
    ClientKey {
        proxy_profile_id: None,
        account_id: None,
        cookie_ref: None,
        auth_profile_id: profile,
        auth_revision: revision,
        replay_scope: None,
        tls_revision: 0,
        address_policy: None,
    }
}

fn context(key: ClientKey) -> ClientContext {
    ClientContext {
        key,
        proxy: None,
        proxy_credentials: None,
        cookie_jar: Arc::new(Jar::default()),
        custom_ca_pem: Vec::new(),
        auth: None,
        replay_scope: None,
    }
}

#[tokio::test]
async fn editing_a_profile_evicts_its_previous_client() {
    // Without eviction every profile edit would leak a cached Client, and with it a
    // connection pool still holding the old certificate and redirect scope.
    let pool = ClientPool::default();
    let profile = AuthProfileId::new();
    pool.get_or_create(context(key(Some(profile), 1)))
        .await
        .expect("first client");
    pool.get_or_create(context(key(Some(profile), 2)))
        .await
        .expect("second client");

    let clients = pool.clients.read().await;
    assert_eq!(clients.len(), 1);
    assert_eq!(
        clients.keys().next().expect("key").auth_revision,
        2,
        "the stale revision must be dropped"
    );
}

/// TR-16: one client per replay scope or address rule, and no more of them than the bound.
#[tokio::test]
async fn scoped_clients_are_bounded_and_the_oldest_goes_first() {
    let pool = ClientPool::default();
    let scoped = |scope: u64| ClientKey {
        replay_scope: Some(scope),
        ..key(None, 0)
    };
    pool.get_or_create(context(key(None, 0)))
        .await
        .expect("ordinary client");
    for scope in 0..(super::MAX_SCOPED_CLIENTS as u64 + 5) {
        pool.get_or_create(context(scoped(scope)))
            .await
            .expect("scoped client");
    }

    let clients = pool.clients.read().await;
    assert_eq!(clients.len(), super::MAX_SCOPED_CLIENTS + 1);
    assert!(
        clients.contains_key(&key(None, 0)),
        "an ordinary client stays"
    );
    assert!(
        !clients.contains_key(&scoped(0)),
        "the oldest scoped client went"
    );
    assert!(clients.contains_key(&scoped(super::MAX_SCOPED_CLIENTS as u64 + 4)));
}

/// A hoster sets its session cookie while the plugin resolves, and the download wants it
/// back. The plugin's client carries an address rule and the download's does not, so they
/// are two clients; they share one jar, and another account's client does not.
#[tokio::test]
async fn a_cookie_the_plugin_client_received_is_sent_by_the_download_client() {
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };

    let server = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let port = server.local_addr().expect("address").port();
    let seen = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let log = Arc::clone(&seen);
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = server.accept().await {
            let mut buffer = [0_u8; 4096];
            let read = stream.read(&mut buffer).await.unwrap_or(0);
            let request = String::from_utf8_lossy(&buffer[..read]).to_ascii_lowercase();
            let cookie = request
                .lines()
                .find_map(|line| line.strip_prefix("cookie:"))
                .map(|value| value.trim().to_owned())
                .unwrap_or_default();
            log.lock().expect("log").push(cookie);
            let _ = stream
                .write_all(
                    b"HTTP/1.1 200 OK\r\nset-cookie: xfss=resolved; Path=/\r\n\
                          content-length: 0\r\nconnection: close\r\n\r\n",
                )
                .await;
        }
    });
    let pool = ClientPool::default();
    let account = |id: rd_core::AccountId, policy: Option<crate::AddressPolicy>| ClientKey {
        account_id: Some(id),
        address_policy: policy,
        ..key(None, 0)
    };
    let own = rd_core::AccountId::new();
    let plugin = pool
        .get_or_create(context(account(
            own,
            Some(crate::AddressPolicy::new(false)),
        )))
        .await
        .expect("plugin client");
    let download = pool
        .get_or_create(context(account(own, None)))
        .await
        .expect("download client");
    let stranger = pool
        .get_or_create(context(account(rd_core::AccountId::new(), None)))
        .await
        .expect("another account's client");

    // A literal address never reaches the guarded resolver, so the plugin client may call
    // the loopback listener here; the host judges literals before the request.
    let base = format!("http://127.0.0.1:{port}");
    plugin
        .get(format!("{base}/resolve"))
        .send()
        .await
        .expect("resolve");
    download
        .get(format!("{base}/file"))
        .send()
        .await
        .expect("download");
    stranger
        .get(format!("{base}/file"))
        .send()
        .await
        .expect("stranger");

    let seen = seen.lock().expect("log").clone();
    assert_eq!(seen.len(), 3);
    assert_eq!(seen[0], "", "nothing was set before the resolve");
    assert_eq!(
        seen[1], "xfss=resolved",
        "the download sends the resolve's cookie"
    );
    assert_eq!(seen[2], "", "another account has a jar of its own");
    assert_eq!(pool.clients.read().await.len(), 3);
    assert_eq!(pool.jars.lock().expect("jars").len(), 2);
}

#[tokio::test]
async fn clients_of_different_profiles_coexist() {
    let pool = ClientPool::default();
    pool.get_or_create(context(key(Some(AuthProfileId::new()), 1)))
        .await
        .expect("first");
    pool.get_or_create(context(key(Some(AuthProfileId::new()), 1)))
        .await
        .expect("second");
    assert_eq!(pool.clients.read().await.len(), 2);
}

/// RD-130-24: a hop the request's gate refuses is never requested. The redirect comes
/// back as the response; the same client without a gate follows it, as every ordinary
/// download always did.
#[tokio::test]
async fn a_gated_redirect_is_handed_back_unfollowed() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };

    let target = TcpListener::bind("127.0.0.1:0").await.expect("bind target");
    let target_port = target.local_addr().expect("target address").port();
    let reached = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&reached);
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = target.accept().await {
            counter.fetch_add(1, Ordering::SeqCst);
            let mut buffer = [0_u8; 1024];
            let _ = stream.read(&mut buffer).await;
            let _ = stream
                .write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 0\r\nconnection: close\r\n\r\n")
                .await;
        }
    });
    let origin = TcpListener::bind("127.0.0.1:0").await.expect("bind origin");
    let origin_port = origin.local_addr().expect("origin address").port();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = origin.accept().await {
            let mut buffer = [0_u8; 1024];
            let _ = stream.read(&mut buffer).await;
            let answer = format!(
                "HTTP/1.1 307 Temporary Redirect\r\nlocation: http://127.0.0.1:{target_port}/x\r\n\
                     content-length: 0\r\nconnection: close\r\n\r\n"
            );
            let _ = stream.write_all(answer.as_bytes()).await;
        }
    });

    let client = ClientPool::default()
        .get_or_create(context(key(None, 0)))
        .await
        .expect("client");
    let start = format!("http://127.0.0.1:{origin_port}/start");
    let gate: crate::RedirectGate = Arc::new(move |hop: &url::Url| hop.port() != Some(target_port));
    let refused = crate::with_redirect_gate(gate, client.post(&start).body("payload").send())
        .await
        .expect("the redirect itself is the response");
    assert_eq!(refused.status().as_u16(), 307);
    assert_eq!(
        reached.load(Ordering::SeqCst),
        0,
        "the refused hop was requested"
    );

    let followed = client
        .post(&start)
        .body("payload")
        .send()
        .await
        .expect("followed");
    assert_eq!(followed.status().as_u16(), 200);
    assert_eq!(reached.load(Ordering::SeqCst), 1);
}

#[test]
fn a_client_certificate_must_be_a_pem_bundle() {
    // Identity::from_pem rejects encrypted keys and unknown sections outright, so a
    // bad bundle has to fail here rather than at the first download.
    let context = ClientContext {
        auth: Some(AuthMaterial {
            identity_pem: SecretString::from("-----BEGIN ENCRYPTED PRIVATE KEY-----\nx\n"),
        }),
        ..context(key(Some(AuthProfileId::new()), 1))
    };
    let jar = Arc::clone(&context.cookie_jar);
    assert!(super::build_client(&context, jar, super::BodyEncoding::AsSent).is_err());
}

/// A transfer and a plugin of the same session get a client each — one decodes, one does not
/// (RD-1560-04) — and share the session's cookie jar, as the two did before.
#[tokio::test]
async fn a_transfer_client_beside_the_plugin_client_shares_its_key_and_jar() {
    let pool = ClientPool::default();
    pool.get_or_create(context(key(None, 0)))
        .await
        .expect("plugin client");
    pool.get_or_create_transfer(context(key(None, 0)))
        .await
        .expect("transfer client");
    pool.get_or_create_transfer(context(key(None, 0)))
        .await
        .expect("the transfer client again");
    let clients = pool.clients.read().await;
    assert_eq!(clients.len(), 1);
    let pooled = clients.get(&key(None, 0)).expect("the key's clients");
    assert!(pooled.decoded.is_some() && pooled.as_sent.is_some());
    assert_eq!(pool.jars.lock().expect("jars").len(), 1);
}

/// RD-1630-08: the third client of a session neither sends its cookies nor keeps one it is sent.
#[tokio::test]
async fn a_transfer_client_without_cookies_sends_and_keeps_none() {
    let app = axum::Router::new().route(
        "/",
        axum::routing::get(|headers: axum::http::HeaderMap| async move {
            let sent = headers.get("cookie").is_some();
            ([("set-cookie", "given=1; Path=/")], sent.to_string())
        }),
    );
    let server = rd_testkit::serve(app).await;
    let start: url::Url = format!("http://{}/", server.addr()).parse().expect("url");
    let session = || {
        let context = context(key(None, 0));
        context.cookie_jar.add_cookie_str("mine=1", &start);
        context
    };
    let pool = ClientPool::default();
    let plain = pool
        .get_or_create_transfer_without_cookies(session())
        .await
        .expect("client");
    let usual = pool
        .get_or_create_transfer(session())
        .await
        .expect("client");
    for (client, sends) in [(&plain, "false"), (&usual, "true"), (&plain, "false")] {
        let answer = client.get(start.clone()).send().await.expect("answer");
        assert_eq!(answer.text().await.expect("text"), sends);
    }
}

/// RD-1710-03: a renewed client opens connections of its own, and two that ask for one because of
/// the same connection share it.
#[tokio::test]
async fn a_renewed_client_leaves_the_old_connection_and_is_shared() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let url = format!("http://{}/", listener.local_addr().expect("address"));
    let accepted = Arc::new(AtomicUsize::new(0));
    let counting = Arc::clone(&accepted);
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            counting.fetch_add(1, Ordering::SeqCst);
            tokio::spawn(async move {
                let mut head = Vec::new();
                while let Ok(byte) = stream.read_u8().await {
                    head.push(byte);
                    if head.ends_with(b"\r\n\r\n") {
                        head.clear();
                        let answer = b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\nok";
                        stream.write_all(answer).await.expect("answer");
                    }
                }
            });
        }
    });
    let get = async |client: &reqwest::Client| {
        let answer = client.get(&url).send().await.expect("answer");
        assert_eq!(answer.text().await.expect("body"), "ok");
        accepted.load(Ordering::SeqCst)
    };

    let pool = ClientPool::default();
    let (client, renewal) = pool
        .transfer_client(context(key(None, 0)), true)
        .await
        .expect("client");
    assert_eq!(get(&client).await, 1);
    assert_eq!(get(&client).await, 1, "the connection is used again");

    let asked = std::time::Instant::now();
    let renewed = pool.renewed(&renewal, asked).await.expect("renewed");
    assert_eq!(get(&renewed).await, 2, "a connection of its own");
    let second = pool.renewed(&renewal, asked).await.expect("shared");
    assert_eq!(get(&second).await, 2, "the one made since is taken");
}

/// A pool cleared for another account's sake, or a session begun since, does not cost a running
/// transfer its cookies.
#[tokio::test]
async fn a_renewed_client_keeps_the_cookies_of_its_session() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let url: url::Url = format!("http://{}/", listener.local_addr().expect("address"))
        .parse()
        .expect("url");
    // Answers whether the session's cookie was sent.
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut head = Vec::new();
                while !head.ends_with(b"\r\n\r\n") {
                    head.push(stream.read_u8().await.expect("head"));
                }
                let known = String::from_utf8_lossy(&head).contains("session=held");
                let status = if known { "200 OK" } else { "403 Forbidden" };
                let answer =
                    format!("HTTP/1.1 {status}\r\ncontent-length: 0\r\nconnection: close\r\n\r\n");
                stream.write_all(answer.as_bytes()).await.expect("answer");
            });
        }
    });

    let pool = ClientPool::default();
    // The plugin that resolved the link began the session and got the cookie.
    let session = context(key(None, 0));
    session.cookie_jar.add_cookie_str("session=held", &url);
    pool.get_or_create(session).await.expect("the plugin's");
    let (client, renewal) = pool
        .transfer_client(context(key(None, 0)), true)
        .await
        .expect("client");
    let status = async |client: &reqwest::Client| {
        let answer = client.get(url.clone()).send().await;
        answer.expect("answer").status().as_u16()
    };
    assert_eq!(status(&client).await, 200);

    pool.clear().await;
    let asked = std::time::Instant::now();
    let renewed = pool.renewed(&renewal, asked).await.expect("renewed");
    assert_eq!(status(&renewed).await, 200, "after the pool was cleared");

    let other = pool.get_or_create_transfer(context(key(None, 0))).await;
    assert_eq!(status(&other.expect("another session")).await, 403);
    let renewed = pool.renewed(&renewal, asked).await.expect("renewed");
    assert_eq!(status(&renewed).await, 200, "beside another session");
}
