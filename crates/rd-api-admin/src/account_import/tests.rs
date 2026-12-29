//! The account file read and refused, and every row of the mapping (RD-1590-01). Every file is
//! written here from made-up JSON: dummy users, and a canary for every password.

use rd_provider_registry::{
    CredentialKind, CredentialMode, ProviderKind, ProviderSource, ProviderSpec, SecretFilledBy,
    SecretSlot, TransferAuth,
};
use serde_json::json;

use super::AccountImportStatus as Status;
use super::file::{FileRefusal, SourceAccount, read_account_file, seal_account_file};
use super::mapping::{KnownAccount, classify};

const CANARY: &str = "rd-1590-01-canary-password-7f3a";
const KEY: &str = "AbCdEf0123456789AbCdEf0123456789";

fn sealed(value: &serde_json::Value) -> Vec<u8> {
    seal_account_file(value.to_string().as_bytes())
}

fn one(host: &str, user: &str, password: &str) -> SourceAccount {
    let file = sealed(
        &json!({ host: [{ "hoster": host, "user": user, "password": password, "enabled": true }] }),
    );
    read_account_file(&file)
        .expect("readable")
        .pop()
        .expect("one account")
}

fn provider(
    slug: &str,
    kind: ProviderKind,
    credentials: CredentialKind,
    modes: &[CredentialMode],
) -> ProviderSpec {
    let slots = if modes.is_empty() {
        vec![slot(slug, None)]
    } else {
        modes.iter().map(|mode| slot(slug, Some(*mode))).collect()
    };
    ProviderSpec {
        slug: slug.to_owned(),
        display_name: format!("Display {slug}"),
        kind,
        credentials,
        username_required: credentials == CredentialKind::UsernamePassword,
        transfer_auth: TransferAuth::None,
        secrets: slots,
        request_domains: Vec::new(),
        session_token: None,
        cookie_scope: None,
        match_hosts: if kind == ProviderKind::Multihoster {
            vec!["*".to_owned()]
        } else {
            vec![format!("{slug}.example.invalid")]
        },
        host_aliases: Vec::new(),
        source: ProviderSource::Plugin,
        plugin_id: Some(format!("plugin-{slug}")),
        plugin_version: Some("1.0.0".to_owned()),
    }
}

fn slot(slug: &str, mode: Option<CredentialMode>) -> SecretSlot {
    SecretSlot {
        reference: format!("{slug}_{}", mode.map_or("secret", CredentialMode::as_str)),
        domains: Vec::new(),
        mode,
        filled_by: SecretFilledBy::Person,
        requests_per_second: None,
    }
}

/// Every provider of the job file's table, as their manifests declare them.
fn installed() -> Vec<ProviderSpec> {
    use CredentialKind as C;
    use ProviderKind::{Hoster as H, Multihoster as M};
    vec![
        provider("rapidgator", H, C::UsernamePassword, &[]),
        provider("keep2share", H, C::UsernamePassword, &[]),
        provider("turbobit", H, C::UsernamePassword, &[]),
        provider("hitfile", H, C::UsernamePassword, &[]),
        provider("linksnappy", M, C::UsernamePassword, &[]),
        provider("mega", H, C::UsernamePassword, &[]),
        provider("seedr", H, C::UsernamePassword, &[]),
        provider(
            "ddownload",
            H,
            C::LoginOrApiKey,
            &[CredentialMode::Login, CredentialMode::ApiKey],
        ),
        provider("torbox", H, C::ApiKey, &[]),
        provider("pixeldrain", H, C::ApiKey, &[]),
        provider("offcloud", M, C::ApiKey, &[]),
        provider("1fichier", H, C::ApiKey, &[]),
        provider("alldebrid", M, C::ApiKey, &[]),
        provider("premiumize", M, C::ApiKey, &[]),
        provider(
            "realdebrid",
            M,
            C::OAuthOrApiKey,
            &[CredentialMode::OAuth, CredentialMode::ApiKey],
        ),
        provider("debridlink", M, C::ApiKey, &[]),
        provider("nitroflare", H, C::ApiKey, &[]),
        provider("katfile", H, C::ApiKeyOrCookies, &[]),
        provider("filejoker", H, C::Cookies, &[]),
        provider("mediafire", H, C::NoneRequired, &[]),
        provider("krakenfiles", H, C::NoneRequired, &[]),
    ]
}

fn status(host: &str, user: &str, password: &str) -> (Status, Option<String>) {
    let verdict = classify(&one(host, user, password), &installed(), &[]);
    (verdict.status, verdict.provider)
}

#[test]
fn every_row_of_the_table_finds_its_provider_and_its_status() {
    let user = "user1@example.invalid";
    for (host, password, slug, expected) in [
        ("rapidgator.net", CANARY, "rapidgator", Status::Importable),
        ("k2s.cc", CANARY, "keep2share", Status::Importable),
        ("turbobit.net", CANARY, "turbobit", Status::NeedsSignIn),
        ("hitfile.net", CANARY, "hitfile", Status::NeedsSignIn),
        ("linksnappy.com", CANARY, "linksnappy", Status::Importable),
        ("mega.co.nz", CANARY, "mega", Status::NeedsSignIn),
        ("mega.nz", CANARY, "mega", Status::NeedsSignIn),
        ("seedr.cc", CANARY, "seedr", Status::Importable),
        ("ddownload.com", CANARY, "ddownload", Status::NeedsSignIn),
        ("torbox.app", KEY, "torbox", Status::Importable),
        ("pixeldrain.com", KEY, "pixeldrain", Status::Importable),
        ("offcloud.com", KEY, "offcloud", Status::Importable),
        ("1fichier.com", KEY, "1fichier", Status::Importable),
        (
            "1fichier.com",
            "short pass",
            "1fichier",
            Status::NeedsSignIn,
        ),
        ("alldebrid.com", KEY, "alldebrid", Status::Importable),
        // A PIN sign-in there leaves the field empty.
        ("alldebrid.com", "", "alldebrid", Status::NeedsSignIn),
        ("premiumize.me", KEY, "premiumize", Status::NeedsSignIn),
        ("real-debrid.com", "", "realdebrid", Status::NeedsSignIn),
        ("debrid-link.fr", "", "debridlink", Status::NeedsSignIn),
        ("nitroflare.com", CANARY, "nitroflare", Status::NeedsSignIn),
        ("katfile.com", CANARY, "katfile", Status::NeedsSignIn),
        ("filejoker.net", CANARY, "filejoker", Status::NeedsSignIn),
        ("mediafire.com", "", "mediafire", Status::NoAccountNeeded),
        (
            "krakenfiles.com",
            "",
            "krakenfiles",
            Status::NoAccountNeeded,
        ),
    ] {
        assert_eq!(
            status(host, user, password),
            (expected, Some(slug.to_owned())),
            "{host}"
        );
    }
}

#[test]
fn an_importable_account_takes_the_credential_mode_its_provider_asks_for() {
    let providers = installed();
    let login = classify(
        &one("rapidgator.net", "user1@example.invalid", CANARY),
        &providers,
        &[],
    );
    assert_eq!(
        login.credential_mode, None,
        "a provider without a choice stores none"
    );
    let key = classify(&one("torbox.app", "", KEY), &providers, &[]);
    assert_eq!(
        (key.status, key.credential_mode),
        (Status::Importable, None)
    );
}

#[test]
fn a_host_nobody_serves_has_no_provider_and_a_missing_plugin_is_said_so() {
    assert_eq!(
        status("unknown-hoster.example.invalid", "user1", CANARY),
        (Status::NoProvider, None)
    );
    let verdict = classify(&one("rapidgator.net", "user1", CANARY), &[], &[]);
    assert_eq!(
        verdict.status,
        Status::NoProvider,
        "its plugin is not installed"
    );
    let verdict = classify(&one("mediafire.com", "", ""), &[], &[]);
    assert_eq!(verdict.status, Status::NoAccountNeeded);
}

#[test]
fn a_renamed_domain_finds_its_provider_through_the_history_or_the_provider_s_domains() {
    let file = sealed(&json!({
        "old-name.example.invalid": [{
            "hoster": "old-name.example.invalid",
            "user": "user1@example.invalid",
            "password": CANARY,
            "hosterHistory": ["rapidgator.net"]
        }],
        "seedr.example.invalid": [{ "user": "user2@example.invalid", "password": CANARY }],
        "elsewhere.example.invalid": [{ "user": "user3@example.invalid", "password": CANARY }]
    }));
    let accounts = read_account_file(&file).expect("readable");
    let by_host = |host: &str| {
        accounts
            .iter()
            .find(|account| account.host == host)
            .expect("in the file")
    };
    let verdict = classify(by_host("old-name.example.invalid"), &installed(), &[]);
    assert_eq!(
        (verdict.status, verdict.provider.as_deref()),
        (Status::Importable, Some("rapidgator"))
    );
    // A domain the table does not name, but the installed provider does: its row applies.
    let mut seedr = provider(
        "seedr",
        ProviderKind::Hoster,
        CredentialKind::UsernamePassword,
        &[],
    );
    seedr.match_hosts = vec!["www.seedr.example.invalid".to_owned()];
    let verdict = classify(by_host("seedr.example.invalid"), &[seedr], &[]);
    assert_eq!(
        (verdict.status, verdict.provider.as_deref()),
        (Status::Importable, Some("seedr"))
    );
    // A provider the table does not name at all: what its field holds was never read, so it is
    // signed in by hand.
    let mut other = provider(
        "elsewhere",
        ProviderKind::Hoster,
        CredentialKind::UsernamePassword,
        &[],
    );
    other.match_hosts = vec!["elsewhere.example.invalid".to_owned()];
    let verdict = classify(by_host("elsewhere.example.invalid"), &[other], &[]);
    assert_eq!(
        (verdict.status, verdict.provider.as_deref()),
        (Status::NeedsSignIn, Some("elsewhere"))
    );
}

#[test]
fn an_account_without_password_or_user_needs_a_new_sign_in() {
    assert_eq!(status("rapidgator.net", "user1", "").0, Status::NeedsSignIn);
    assert_eq!(status("rapidgator.net", "", CANARY).0, Status::NeedsSignIn);
    assert_eq!(status("torbox.app", "", "   ").0, Status::NeedsSignIn);
}

#[test]
fn the_same_provider_and_user_is_a_duplicate_whatever_the_case() {
    let known = [KnownAccount::new(
        "rapidgator",
        Some("User1@Example.invalid"),
    )];
    let account = one("rapidgator.net", "user1@example.invalid", CANARY);
    assert_eq!(
        classify(&account, &installed(), &known).status,
        Status::Duplicate
    );
    let other_user = one("rapidgator.net", "user2@example.invalid", CANARY);
    assert_eq!(
        classify(&other_user, &installed(), &known).status,
        Status::Importable
    );
    let other_provider = [KnownAccount::new(
        "keep2share",
        Some("user1@example.invalid"),
    )];
    assert_eq!(
        classify(&account, &installed(), &other_provider).status,
        Status::Importable
    );
}

#[test]
fn five_fields_are_kept_a_disabled_account_says_so_and_the_rest_is_dropped() {
    let file = sealed(&json!({
        "Rapidgator.net": [
            {
                "hoster": "rapidgator.net", "user": " user1@example.invalid ", "password": CANARY,
                "enabled": false, "properties": { "cookies": "cookie-canary" }, "id": 7,
                "hosterHistory": ["www.Old.example.invalid", 3]
            },
            { "hoster": "rapidgator.net", "user": "user2@example.invalid" }
        ],
        "empty.example.invalid": null
    }));
    let accounts = read_account_file(&file).expect("readable");
    assert_eq!(accounts.len(), 2);
    let first = &accounts[0];
    assert_eq!(first.host, "rapidgator.net");
    assert_eq!(first.user, "user1@example.invalid");
    assert_eq!(first.password.as_str(), CANARY);
    assert!(!first.enabled);
    assert_eq!(first.history, ["old.example.invalid"]);
    assert!(
        accounts[1].enabled,
        "switched on unless the file says otherwise"
    );
    assert!(accounts[1].password.is_empty());
    let printed = format!("{accounts:?}");
    assert!(!printed.contains(CANARY), "{printed}");
}

#[test]
fn a_damaged_or_foreign_file_is_refused_with_its_reason() {
    let good = sealed(&json!({ "rapidgator.net": [{ "user": "user1", "password": CANARY }] }));
    assert_eq!(read_account_file(&[]).err(), Some(FileRefusal::Length));
    assert_eq!(
        read_account_file(&good[..good.len() - 3]).err(),
        Some(FileRefusal::Length)
    );
    let mut padding = good.clone();
    // CBC: a byte flipped in the last block but one flips the same byte of the last plain
    // block, here its padding length, which then names more than a block.
    let at = padding.len() - 17;
    padding[at] ^= 0x5a;
    assert_eq!(
        read_account_file(&padding).err(),
        Some(FileRefusal::Padding)
    );
    assert_eq!(
        read_account_file(&seal_account_file(&[0xff, 0xfe, 0x80])).err(),
        Some(FileRefusal::NotUtf8)
    );
    assert_eq!(
        read_account_file(&seal_account_file(b"no json at all")).err(),
        Some(FileRefusal::NotJson)
    );
    for shape in [
        json!([1, 2]),
        json!({ "rapidgator.net": "user1" }),
        json!({ "rapidgator.net": [{ "user": 5 }] }),
    ] {
        assert_eq!(
            read_account_file(&sealed(&shape)).err(),
            Some(FileRefusal::Shape),
            "{shape}"
        );
    }
    let large = vec![0_u8; super::MAX_ACCOUNT_FILE_BYTES + 16];
    assert_eq!(read_account_file(&large).err(), Some(FileRefusal::TooLarge));
}

#[test]
fn no_refusal_quotes_the_file() {
    let file = seal_account_file(
        format!("{{\"rapidgator.net\": [{{\"user\": \"{CANARY}\", \"password\": 5}}]}}").as_bytes(),
    );
    let refusal = read_account_file(&file).expect_err("refused");
    assert_eq!(refusal, FileRefusal::Shape);
    let error = super::source::file_refusal(refusal);
    assert!(!format!("{error:?}").contains(CANARY));
}
