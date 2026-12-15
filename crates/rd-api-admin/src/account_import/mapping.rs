//! Which provider an imported account belongs to, and whether it can be taken over as it is.
//!
//! The file files an account under the host name of the program's plugin. [`TABLE`] names, for
//! every provider whose field contents were read from that program's plugins (RD-1590-01), the
//! host names it files them under and what its password field holds. A host the table does not
//! name is looked up among the installed providers' own domains, so a renamed domain in the
//! account's history still finds its provider.
//!
//! Rows marked unconfirmed in the job file -- the host name the program writes, or what the
//! password field holds, is not certain -- answer "needs a new sign-in" until a real installation
//! confirms them (owner, 2026-12-15).

use rd_provider_registry::{CredentialKind, CredentialMode, ProviderKind, ProviderSpec};
use serde::Serialize;
use utoipa::ToSchema;

use super::file::{SourceAccount, normalize_host};

/// What the import can do with one account of the file.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum AccountImportStatus {
    /// Can be created here from the file's fields.
    Importable,
    /// An account of the same provider and user (case ignored) exists here already, or earlier
    /// in the same file.
    Duplicate,
    /// No installed provider serves this host.
    NoProvider,
    /// The provider is known, but the file's fields cannot sign in here: an OAuth or device
    /// sign-in, cookies, a field that is empty or does not look like what the provider takes,
    /// or a row not confirmed yet. The account is added by hand.
    NeedsSignIn,
    /// The provider works without an account.
    NoAccountNeeded,
}

/// What the password field of a provider's accounts holds, and so what the import does with it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Rule {
    /// User and password of the site.
    Login,
    /// An API key.
    ApiKey,
    /// An API key or, with another way of signing in, something else: taken only when it looks
    /// like a key.
    ApiKeyWhenShaped,
    /// Nothing the provider here can sign in with.
    SignIn,
    /// The provider needs no account.
    NoAccount,
}

struct Row {
    hosts: &'static [&'static str],
    slug: &'static str,
    rule: Rule,
}

const fn row(hosts: &'static [&'static str], slug: &'static str, rule: Rule) -> Row {
    Row { hosts, slug, rule }
}

/// The job file's table (RD-1590-01), one row per provider.
const TABLE: &[Row] = &[
    row(&["rapidgator.net"], "rapidgator", Rule::Login),
    row(&["k2s.cc"], "keep2share", Rule::Login),
    // Unconfirmed: the host name the program files it under.
    row(&["turbobit.net"], "turbobit", Rule::SignIn),
    // Unconfirmed: the host name.
    row(&["hitfile.net"], "hitfile", Rule::SignIn),
    row(&["linksnappy.com"], "linksnappy", Rule::Login),
    // Unconfirmed: the host name.
    row(&["mega.co.nz", "mega.nz"], "mega", Rule::SignIn),
    row(&["seedr.cc"], "seedr", Rule::Login),
    // Unconfirmed: the host name.
    row(&["ddownload.com"], "ddownload", Rule::SignIn),
    row(&["torbox.app"], "torbox", Rule::ApiKey),
    row(&["pixeldrain.com"], "pixeldrain", Rule::ApiKey),
    row(&["offcloud.com"], "offcloud", Rule::ApiKey),
    row(&["1fichier.com"], "1fichier", Rule::ApiKeyWhenShaped),
    row(&["alldebrid.com"], "alldebrid", Rule::ApiKeyWhenShaped),
    // Unconfirmed: what the password field holds.
    row(&["premiumize.me"], "premiumize", Rule::SignIn),
    // An OAuth or device sign-in there: the field is empty.
    row(&["real-debrid.com"], "realdebrid", Rule::SignIn),
    row(
        &["debrid-link.fr", "debrid-link.com"],
        "debridlink",
        Rule::SignIn,
    ),
    // The site's login there, an API key or cookies here (owner, 2026-12-15).
    row(&["nitroflare.com"], "nitroflare", Rule::SignIn),
    row(&["katfile.com"], "katfile", Rule::SignIn),
    row(&["filejoker.net"], "filejoker", Rule::SignIn),
    row(&["mediafire.com"], "mediafire", Rule::NoAccount),
    row(&["krakenfiles.com"], "krakenfiles", Rule::NoAccount),
];

/// An account that exists, by what makes two accounts the same: provider and user.
#[derive(Clone, Debug)]
pub(crate) struct KnownAccount {
    pub provider: String,
    pub user: String,
}

impl KnownAccount {
    #[must_use]
    pub(crate) fn new(provider: &str, user: Option<&str>) -> Self {
        Self {
            provider: provider.trim().to_ascii_lowercase(),
            user: user.unwrap_or_default().trim().to_owned(),
        }
    }

    fn is(&self, provider: &str, user: &str) -> bool {
        self.provider == provider && self.user.eq_ignore_ascii_case(user.trim())
    }
}

/// The verdict on one account.
#[derive(Clone, Debug)]
pub(crate) struct Verdict {
    pub status: AccountImportStatus,
    /// The provider's slug, when one was found.
    pub provider: Option<String>,
    pub provider_name: Option<String>,
    /// Which credential the password field becomes; set when [`AccountImportStatus::Importable`].
    pub credential_mode: Option<CredentialMode>,
}

impl Verdict {
    fn bare(status: AccountImportStatus) -> Self {
        Self {
            status,
            provider: None,
            provider_name: None,
            credential_mode: None,
        }
    }
}

/// Classifies one account against the installed providers and the accounts that exist.
#[must_use]
pub(crate) fn classify(
    account: &SourceAccount,
    providers: &[ProviderSpec],
    known: &[KnownAccount],
) -> Verdict {
    let hosts = candidate_hosts(account);
    let found = TABLE
        .iter()
        .find(|row| {
            row.hosts
                .iter()
                .any(|host| hosts.iter().any(|candidate| candidate == host))
        })
        .map(|row| (row.slug, Some(row.rule)))
        .or_else(|| {
            providers
                .iter()
                .find(|spec| serves(spec, &hosts))
                .map(|spec| {
                    let rule = TABLE
                        .iter()
                        .find(|row| row.slug.eq_ignore_ascii_case(&spec.slug))
                        .map(|row| row.rule);
                    (spec.slug.as_str(), rule)
                })
        });
    let Some((slug, rule)) = found else {
        return Verdict::bare(AccountImportStatus::NoProvider);
    };
    let Some(spec) = providers
        .iter()
        .find(|spec| spec.slug.eq_ignore_ascii_case(slug))
    else {
        return if rule == Some(Rule::NoAccount) {
            Verdict::bare(AccountImportStatus::NoAccountNeeded)
        } else {
            Verdict::bare(AccountImportStatus::NoProvider)
        };
    };
    // A provider the table does not name: what its field holds was never read, so it is signed
    // in by hand, unless it needs no account at all.
    let rule = rule.unwrap_or(if spec.credentials == CredentialKind::NoneRequired {
        Rule::NoAccount
    } else {
        Rule::SignIn
    });
    let mut verdict = Verdict {
        status: AccountImportStatus::NeedsSignIn,
        provider: Some(spec.slug.clone()),
        provider_name: Some(spec.display_name.clone()),
        credential_mode: None,
    };
    if rule == Rule::NoAccount || spec.credentials == CredentialKind::NoneRequired {
        verdict.status = AccountImportStatus::NoAccountNeeded;
        return verdict;
    }
    if known
        .iter()
        .any(|other| other.is(&spec.slug, &account.user))
    {
        verdict.status = AccountImportStatus::Duplicate;
        return verdict;
    }
    if let Some(mode) = takes_over(rule, account, spec) {
        verdict.status = AccountImportStatus::Importable;
        verdict.credential_mode = mode;
    }
    verdict
}

/// The credential mode an importable account is created with (`Some(None)` for a provider that
/// offers no choice), or `None` when the fields do not fit the provider.
fn takes_over(
    rule: Rule,
    account: &SourceAccount,
    spec: &ProviderSpec,
) -> Option<Option<CredentialMode>> {
    let password = account.password.as_str();
    let wanted = match rule {
        Rule::Login if !account.user.is_empty() && !password.is_empty() => CredentialMode::Login,
        Rule::ApiKey if !password.trim().is_empty() => CredentialMode::ApiKey,
        Rule::ApiKeyWhenShaped if looks_like_api_key(password) => CredentialMode::ApiKey,
        _ => return None,
    };
    let fits = match wanted {
        CredentialMode::Login => matches!(
            spec.credentials,
            CredentialKind::UsernamePassword | CredentialKind::LoginOrApiKey
        ),
        _ => matches!(
            spec.credentials,
            CredentialKind::ApiKey
                | CredentialKind::ApiKeyOrCookies
                | CredentialKind::LoginOrApiKey
                | CredentialKind::OAuthOrApiKey
        ),
    };
    if !fits || (spec.username_required && account.user.is_empty()) {
        return None;
    }
    let modes = spec.credential_modes();
    if modes.is_empty() {
        Some(None)
    } else {
        modes.contains(&wanted).then_some(Some(wanted))
    }
}

/// A key as these providers hand them out: one word of at least 16 letters, digits, `-` or `_`.
/// A password of the site rarely is one, and a PIN sign-in leaves the field empty.
fn looks_like_api_key(value: &str) -> bool {
    value.len() >= 16
        && value
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || matches!(character, '-' | '_'))
}

/// The key the account was filed under, its own `hoster` and its former domains.
fn candidate_hosts(account: &SourceAccount) -> Vec<String> {
    let mut hosts = vec![account.host.clone()];
    for host in account.hoster.iter().chain(&account.history) {
        let host = normalize_host(host);
        if !hosts.contains(&host) {
            hosts.push(host);
        }
    }
    hosts
}

/// Whether a hoster provider's own domains name one of `hosts`. A multihoster's `*` names
/// every host and none in particular, so it never counts.
fn serves(spec: &ProviderSpec, hosts: &[String]) -> bool {
    spec.kind == ProviderKind::Hoster
        && hosts.iter().any(|host| {
            spec.match_hosts
                .iter()
                .chain(spec.host_aliases.iter().map(|(alias, _)| alias))
                .any(|domain| domain != "*" && normalize_host(domain) == *host)
        })
}
