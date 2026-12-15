//! The readers of `sabnzbd.ini`, its backup and `nzbget.conf` (RD-1590-02), on fixtures written
//! here: no real configuration, no real credential.

use std::io::{Cursor, Write};

use secrecy::{ExposeSecret, zeroize::Zeroizing};
use zip::write::SimpleFileOptions;

use super::{
    ForeignConfig, ForeignFormat, HINT_CIPHER_IGNORED, HINT_QUOTA_WITHOUT_RESET,
    HINT_TLS_VERIFY_RELAXED, REFUSAL_PASSWORD_UNDECODABLE, REFUSAL_PORT_INVALID, read,
    sabnzbd::{decode_password, quota},
};
use crate::import_upload::ImportFile;

const CANARY: &str = "canary-7Hq2-never-shown";

fn file(bytes: &[u8]) -> ImportFile {
    ImportFile {
        file_name: None,
        bytes: Zeroizing::new(bytes.to_vec()),
        choices: None,
    }
}

fn sabnzbd_ini() -> String {
    format!(
        "__version__ = 19\n\
         [misc]\n\
         complete_dir = /data/complete\n\
         [servers]\n\
         [[news.example.org]]\n\
         name = news.example.org\n\
         displayname = Main block\n\
         host = news.example.org\n\
         port = 563\n\
         username = alice\n\
         password = {CANARY}\n\
         connections = 20\n\
         ssl = 1\n\
         ssl_verify = 3\n\
         enable = 1\n\
         priority = 5\n\
         quota = 500G\n\
         retention = 0\n\
         timeout = 60\n\
         notes = \"\"\n\
         [[fill.example.net]]\n\
         host = fill.example.net\n\
         port = 119\n\
         username = bob\n\
         password = \"!!!encoded!!!6123 962\"\n\
         connections = 0\n\
         ssl = 1\n\
         ssl_verify = 1\n\
         ssl_ciphers = HIGH\n\
         priority = 1\n\
         retention = 1200\n\
         [[broken]]\n\
         host = broken.example.com\n\
         username = carol\n\
         password = !!!encoded!!!6g\n\
         port = 70000\n\
         [[nohost]]\n\
         host = \"\"\n\
         enable = 0\n"
    )
}

#[test]
fn sabnzbd_servers_are_read_with_their_fields() {
    let config = read(&file(sabnzbd_ini().as_bytes())).expect("read");
    assert_eq!(config.format(), ForeignFormat::Sabnzbd);
    let servers = config.servers();
    assert_eq!(servers.len(), 4);

    let main = &servers[0];
    assert_eq!(main.key, "news.example.org");
    assert_eq!(main.name, "Main block");
    assert_eq!(
        (main.host.as_str(), main.port, main.tls),
        ("news.example.org", 563, true)
    );
    assert_eq!(main.username.as_deref(), Some("alice"));
    assert_eq!(
        main.password.as_ref().map(ExposeSecret::expose_secret),
        Some(CANARY)
    );
    assert_eq!((main.connections, main.rank, main.enabled), (20, 5, true));
    assert_eq!(main.quota_bytes, Some(500 * 1024 * 1024 * 1024));
    assert_eq!(main.hints, [HINT_QUOTA_WITHOUT_RESET]);
    assert!(main.ignored.is_empty(), "{:?}", main.ignored);
    assert_eq!(main.refusal, None);

    // Encoded with a `#` and a tab, the tab padded with a space as SABnzbd writes it.
    let fill = &servers[1];
    assert_eq!(fill.name, "fill.example.net");
    assert_eq!(
        fill.password.as_ref().map(ExposeSecret::expose_secret),
        Some("a#\tb")
    );
    assert_eq!(fill.connections, 0);
    assert_eq!(fill.hints, [HINT_TLS_VERIFY_RELAXED, HINT_CIPHER_IGNORED]);
    assert_eq!(fill.ignored, ["retention"]);

    let broken = &servers[2];
    assert_eq!(broken.refusal, Some(REFUSAL_PORT_INVALID));
    assert!(broken.password.is_none());

    let nohost = &servers[3];
    assert!(nohost.host.is_empty());
    assert!(!nohost.enabled);
}

#[test]
fn an_undecodable_password_refuses_its_server_and_only_it() {
    let text = "[servers]\n[[one]]\nhost = one.example\nusername = u\npassword = !!!encoded!!!6\n\
                [[two]]\nhost = two.example\n";
    let servers = ForeignConfig::from_text(text).expect("read").servers();
    assert_eq!(servers[0].refusal, Some(REFUSAL_PASSWORD_UNDECODABLE));
    assert_eq!(servers[1].refusal, None);
}

#[test]
fn passwords_decode_as_sabnzbd_wrote_them() {
    let plain = decode_password("plain").expect("plain").expect("set");
    assert_eq!(plain.expose_secret(), "plain");
    assert!(decode_password("").expect("empty").is_none());
    let encoded = decode_password("!!!encoded!!!20 9")
        .expect("encoded")
        .expect("set");
    assert_eq!(encoded.expose_secret(), " \t");
    let latin = decode_password("!!!encoded!!!e4")
        .expect("latin-1")
        .expect("set");
    assert_eq!(latin.expose_secret(), "\u{e4}");
    // An odd count of digits: a character above U+00FF with three digits.
    assert!(decode_password("!!!encoded!!!100").is_err());
    // Not hex, and a space behind a digit, which `%2x` never writes.
    assert!(decode_password("!!!encoded!!!zz").is_err());
    assert!(decode_password("!!!encoded!!!9 ").is_err());
}

#[test]
fn quotas_read_with_their_unit() {
    assert_eq!(quota("500G"), Some(500 * 1024 * 1024 * 1024));
    assert_eq!(quota("1.5T"), Some(3 * 512 * 1024 * 1024 * 1024));
    assert_eq!(quota("2048"), Some(2048));
    assert_eq!(quota("10 m"), Some(10 * 1024 * 1024));
    assert_eq!(quota("lots"), None);
    assert_eq!(quota("5X"), None);
}

#[test]
fn a_file_without_servers_has_none() {
    let config = ForeignConfig::from_text("__version__ = 19\n[misc]\nport = 8080\n").expect("read");
    assert!(config.servers().is_empty());
}

fn archive(members: &[(&str, &[u8])]) -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, content) in members {
        writer
            .start_file(*name, SimpleFileOptions::default())
            .expect("member");
        writer.write_all(content).expect("content");
    }
    writer.finish().expect("finish").into_inner()
}

#[test]
fn a_backup_archive_is_read_through_its_ini() {
    let ini = sabnzbd_ini();
    let backup = archive(&[("admin/server.cert", b"x"), ("sabnzbd.ini", ini.as_bytes())]);
    let config = read(&file(&backup)).expect("read");
    assert_eq!(config.format(), ForeignFormat::Sabnzbd);
    assert_eq!(config.servers().len(), 4);
}

#[test]
fn a_damaged_or_hostile_backup_is_refused_with_its_code() {
    let code = |bytes: &[u8]| read(&file(bytes)).expect_err("refused").code().to_owned();
    assert_eq!(
        code(&archive(&[("readme.txt", b"x")])),
        "import.entry_missing"
    );
    assert_eq!(
        code(&archive(&[("../sabnzbd.ini", b"[servers]\n")])),
        "import.unsafe_name"
    );
    assert_eq!(
        code(&archive(&[(
            "sabnzbd.ini",
            "#".repeat(1_000_000).as_bytes()
        )])),
        "import.bomb"
    );
    assert_eq!(code(b"PK\x03\x04garbage"), "import.not_zip");
    assert_eq!(
        code("#".repeat(1024 * 1024 + 1).as_bytes()),
        "import.too_large"
    );
    assert_eq!(code(b"[servers]\n\xC3\x28\n"), "import.not_utf8");
    assert_eq!(code(b"just some text\n"), "import.format_unknown");
}

const NZBGET_CONF: &str = "# nzbget.conf written for a test\n\
     MainDir=/data\n\
     ##### NEWS-SERVERS #####\n\
     Server1.Active=yes\n\
     Server1.Name=Backup\n\
     Server1.Level=1\n\
     Server1.Host=backup.example.org\n\
     Server1.Encryption=no\n\
     Server1.Port=119\n\
     Server1.Username=dave\n\
     Server1.Password=pa#ss word\n\
     Server1.Connections=4\n\
     # Server2 was removed; the numbers have a gap\n\
     Server3.Active=no\n\
     Server3.Level=0\n\
     Server3.Host=main.example.org\n\
     Server3.Encryption=yes\n\
     Server3.Port=563\n\
     Server3.Connections=12\n\
     Server3.CertVerification=minimal\n\
     Server3.Retention=3000\n\
     Server3.JoinGroup=no\n\
     Server4.Level=2\n\
     Server4.Host=\n\
     Category1.Name=Movies\n";

#[test]
fn nzbget_servers_are_read_in_number_order_with_their_level() {
    let config = ForeignConfig::from_text(NZBGET_CONF).expect("read");
    assert_eq!(config.format(), ForeignFormat::Nzbget);
    let servers = config.servers();
    let keys: Vec<&str> = servers.iter().map(|server| server.key.as_str()).collect();
    assert_eq!(keys, ["Server1", "Server3", "Server4"]);

    let backup = &servers[0];
    assert_eq!(backup.name, "Backup");
    assert_eq!((backup.rank, backup.tls, backup.port), (1, false, 119));
    assert_eq!(
        backup.password.as_ref().map(ExposeSecret::expose_secret),
        Some("pa#ss word")
    );
    assert!(backup.enabled);

    let main = &servers[1];
    assert_eq!(main.name, "main.example.org");
    assert_eq!((main.rank, main.tls, main.connections), (0, true, 12));
    assert!(!main.enabled);
    assert_eq!(main.hints, [HINT_TLS_VERIFY_RELAXED]);
    assert_eq!(main.ignored, ["Retention"]);

    assert!(servers[2].host.is_empty());
    assert_eq!(servers[2].name, "Server4");
}

/// What a reader holds prints without the password, so no log line or panic can carry it.
#[test]
fn a_read_server_does_not_print_its_password() {
    let config = read(&file(sabnzbd_ini().as_bytes())).expect("read");
    let printed = format!("{config:?} {:?}", config.servers());
    assert!(!printed.contains(CANARY), "{printed}");
}
