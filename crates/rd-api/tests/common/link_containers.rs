//! Link containers built in the test, one per format the import reads, and the rule their links
//! follow (RD-1650-09).
//!
//! A DLC and a CCF are encrypted here with a key of the test's own, and a stand-in on the
//! loopback interface plays the decryption service, so nothing reaches a real one.

use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use aes::{Aes128, Aes192};
use axum::{Router, http::StatusCode, routing::get};
use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use cbc::cipher::{
    BlockCipherEncrypt, BlockModeEncrypt, KeyInit, KeyIvInit,
    block_padding::{NoPadding, Pkcs7},
};

use super::{Harness, eventually, get_json, put_json};

/// The key the synthetic DLC is encrypted with.
const CONTAINER_KEY: &[u8; 16] = b"0123456789abcdef";
/// The key pair the service's answer is encrypted for (`rd_collector::DLCRYPT_DEST_TYPE`).
const RC_KEY: &[u8; 16] = b"cb99b5cbc24db398";
const RC_IV: &[u8; 16] = b"9bc24cb995cb8db3";
/// The published key of the RSDF format.
const RSDF_KEY: &str = "8C35192D964DC3182C6F84F3252239EB4A320D2500000000";

/// A DLC with `urls` in one package; [`decryption_service`] opens it, as a CCF too.
pub fn dlc_container(urls: &[String]) -> Vec<u8> {
    let files: String = urls
        .iter()
        .map(|url| {
            let name = url.rsplit('/').next().unwrap_or_default();
            format!(
                "<file><url>{}</url><filename>{}</filename><size>{}</size></file>",
                BASE64.encode(url),
                BASE64.encode(name),
                BASE64.encode("1048576"),
            )
        })
        .collect();
    let xml = format!(
        "<dlc><header><generator><app>test</app></generator></header><content>\
         <package name=\"{}\">{files}</package></content></dlc>",
        BASE64.encode("Synthetic Release"),
    );
    let plaintext = BASE64.encode(xml);
    let mut buffer = vec![0_u8; plaintext.len() + 16];
    buffer[..plaintext.len()].copy_from_slice(plaintext.as_bytes());
    let payload = cbc::Encryptor::<Aes128>::new(CONTAINER_KEY.into(), CONTAINER_KEY.into())
        .encrypt_padded::<Pkcs7>(&mut buffer, plaintext.len())
        .expect("encrypt the container")
        .to_vec();
    format!("{}{}", BASE64.encode(&payload), BASE64.encode([7_u8; 64])).into_bytes()
}

/// The stand-in for the decryption service: it answers every call with the key of
/// [`dlc_container`] and counts them.
pub async fn decryption_service() -> (rd_testkit::TestServer, Arc<AtomicUsize>) {
    let mut wrapped = *CONTAINER_KEY;
    cbc::Encryptor::<Aes128>::new(RC_KEY.into(), RC_IV.into())
        .encrypt_padded::<NoPadding>(&mut wrapped, 16)
        .expect("wrap the key");
    let answer = format!("<rc>{}</rc>", BASE64.encode(wrapped));
    let calls = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&calls);
    let router = Router::new().route(
        "/dlcrypt/service.php",
        get(move || {
            counter.fetch_add(1, Ordering::SeqCst);
            let answer = answer.clone();
            async move { answer }
        }),
    );
    (rd_testkit::serve(router).await, calls)
}

/// Turns the DLC import on and points it at `server`. Needs the harness's open session: the
/// settings are written with the login off.
pub async fn use_decryption_service(router: &Router, server: &rd_testkit::TestServer) {
    let (status, mut settings) = get_json(router, "/api/v1/settings").await;
    assert_eq!(status, StatusCode::OK, "settings: {settings}");
    settings["admin_login_disabled"] = serde_json::Value::Bool(true);
    settings["dlc_service_enabled"] = serde_json::Value::Bool(true);
    settings["dlc_service_endpoint"] =
        serde_json::Value::String(server.url("/dlcrypt/service.php"));
    let (status, body) = put_json(router, "/api/v1/settings", settings).await;
    assert_eq!(status, StatusCode::OK, "settings saved: {body}");
}

/// An RSDF with `urls`: each line AES-192-CFB under the published key, the whole as hex.
fn rsdf_container(urls: &[String]) -> Vec<u8> {
    let key = hex::decode(RSDF_KEY).expect("hex");
    let cipher = Aes192::new_from_slice(&key).expect("key");
    let encrypt = |mut block: [u8; 16]| {
        cipher.encrypt_block((&mut block).into());
        block
    };
    let mut vector = encrypt(encrypt([0xFF; 16]));
    vector.iter_mut().for_each(|byte| *byte ^= 0xFF);
    let lines: Vec<String> = urls
        .iter()
        .map(|url| {
            let mut register = vector;
            let mut line = Vec::with_capacity(url.len());
            for chunk in url.as_bytes().chunks(16) {
                let keystream = encrypt(register);
                let block: Vec<u8> = chunk
                    .iter()
                    .zip(keystream)
                    .map(|(byte, key)| byte ^ key)
                    .collect();
                if block.len() == 16 {
                    register.copy_from_slice(&block);
                }
                line.extend_from_slice(&block);
            }
            BASE64.encode(line)
        })
        .collect();
    hex::encode(lines.join("\n")).into_bytes()
}

/// The two addresses a container of `format` carries here: one on this machine, on the discard
/// port, and one in a home network. The second is a unique local IPv6 address nobody has, so a
/// check that may ask for it finds no device.
fn addresses(format: &str) -> [String; 2] {
    [
        format!("http://127.0.0.1:9/{format}.bin"),
        format!("http://[fd16:5009:9::9]:9/{format}.bin"),
    ]
}

/// A container of `format`, named by its extension, that carries both [`addresses`].
pub fn container_with_inner_addresses(format: &str) -> Vec<u8> {
    container_with(format, &addresses(format))
}

/// A container of `format` with `urls` in one package.
pub fn container_with(format: &str, urls: &[String]) -> Vec<u8> {
    match format {
        "dlc" | "ccf" => dlc_container(urls),
        "rsdf" => rsdf_container(urls),
        "crawljob" => format!("text={}\npackageName=Release\n", urls.join(" ")).into_bytes(),
        "txt" => urls.join("\n").into_bytes(),
        "rdlinks" => serde_json::json!({ "format": "rdownloader-links/1", "packages": [
            {
                "name": "Release",
                "links": urls.iter().map(|url| serde_json::json!({ "url": url })).collect::<Vec<_>>(),
            }
        ]})
        .to_string()
        .into_bytes(),
        other => panic!("no container of the format {other}"),
    }
}

/// What the LinkGrabber made of one container's two links.
#[derive(Debug, Eq, PartialEq)]
struct Rule {
    format: String,
    /// The reach the link into the home network is kept with.
    reach: Option<bool>,
    /// What the online check said about the link to this machine.
    this_machine: Option<String>,
    /// Whether the address rule lets the link into the home network through.
    home_network: bool,
}

/// Every container of `formats` is imported already, or on its way in: waits for its links and
/// asserts that they follow the rule of a link a document proposed. That rule is the one an
/// `.rdlinks` file follows, so `formats` names `rdlinks` as well: never this machine, and the
/// home network only with `own_hand`.
pub async fn assert_links_follow_the_rule(harness: &Harness, formats: &[&str], own_hand: bool) {
    assert!(formats.contains(&"rdlinks"), "the format to compare with");
    let mut found = Vec::new();
    for format in formats {
        let [this_machine, home] = addresses(format);
        // Its check is over, so the reach of the whole batch is written.
        let checked = candidate(harness, &this_machine, true).await;
        let home = candidate(harness, &home, false).await;
        let reach = harness
            .database
            .candidate_remote_reach(home.id)
            .await
            .expect("reach");
        let home_network = match reach {
            None => true,
            Some(local_network) => rd_http::check_target(
                &harness.scheduler.remote_address_policy(local_network),
                &rd_http::SystemLookup,
                &home.url,
            )
            .await
            .is_ok(),
        };
        found.push(Rule {
            format: (*format).to_owned(),
            reach,
            this_machine: checked.error_code,
            home_network,
        });
    }
    let expected: Vec<Rule> = formats
        .iter()
        .map(|format| Rule {
            format: (*format).to_owned(),
            reach: Some(own_hand),
            this_machine: Some("collector.check_internal_address".to_owned()),
            home_network: own_hand,
        })
        .collect();
    assert_eq!(found, expected);
}

/// The candidate under `url`, once it is there and, with `checked`, its online check is over.
async fn candidate(harness: &Harness, url: &str, checked: bool) -> rd_core::LinkCandidate {
    let url: url::Url = url.parse().expect("url");
    let what = format!("{url} in the LinkGrabber");
    eventually(Duration::from_secs(30), &what, || {
        let url = url.clone();
        async move {
            harness
                .database
                .list_candidates()
                .await
                .ok()?
                .into_iter()
                .find(|candidate| {
                    candidate.url == url
                        && (!checked
                            || (candidate.checked_at.is_some()
                                && candidate.state != rd_core::LinkCandidateState::Checking))
                })
        }
    })
    .await
}
