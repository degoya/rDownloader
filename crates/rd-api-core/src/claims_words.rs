//! What a plugin claims newly, as a notice says it (RD-1650-29): the entries of
//! [`Claims`], kind by kind, each in the reader's language.

use rd_notify::{Text, Words};
use rd_plugin_host::Claims;

/// How many entries of one kind a notice names; the updates list and the preview name them all.
const ENTRIES_NAMED: usize = 20;

/// The kinds that hold anything, each with its entries.
#[must_use]
pub(crate) fn claims_words(claims: &Claims) -> Words {
    let kinds = [
        ("claims.granted", &claims.permissions.granted),
        ("claims.kind_access", &claims.kind_access),
        ("claims.links", &claims.links),
        ("claims.http_domains", &claims.permissions.http_domains),
        ("claims.stream_hosts", &claims.permissions.stream_hosts),
        ("claims.download_domains", &claims.download_domains),
        ("claims.credentials", &claims.credentials),
    ];
    Words::List(
        kinds
            .into_iter()
            .filter(|(_, entries)| !entries.is_empty())
            .map(|(kind, entries)| {
                let mut named: Vec<Words> = entries
                    .iter()
                    .take(ENTRIES_NAMED)
                    .map(|entry| entry_words(entry))
                    .collect();
                if let Some(more) = entries.len().checked_sub(ENTRIES_NAMED)
                    && more > 0
                {
                    named.push(format!("+{more}").into());
                }
                Text::new(kind).with("entries", named).into()
            })
            .collect(),
    )
}

/// One entry: a sentence for what the catalogues name, the entry itself for an address.
fn entry_words(entry: &str) -> Words {
    let sentence = match entry {
        "net_http" => Text::new("claim.net_http"),
        "cookies" => Text::new("claim.cookies"),
        "captcha" => Text::new("claim.captcha"),
        "key_derivation" => Text::new("claim.key_derivation"),
        "package_files_read" => Text::new("claim.package_files_read"),
        "package_files_rename" => Text::new("claim.package_files_rename"),
        "package_files_upload" => Text::new("claim.package_files_upload"),
        "*" => Text::new("claim.any"),
        "generic" => Text::new("claim.generic"),
        _ => match entry.split_once(':') {
            Some(("net_stream", ports)) => Text::new("claim.net_stream").with("ports", ports),
            Some(("secrets", reference)) => Text::new("claim.secrets").with("reference", reference),
            Some(("account", provider)) => Text::new("claim.account").with("provider", provider),
            Some(("cookies", host)) => Text::new("claim.cookies_host").with("host", host),
            Some(("link_key", host)) => Text::new("claim.link_key").with("host", host),
            Some(("secret", sent)) => match sent.split_once(':') {
                Some((reference, host)) => Text::new("claim.secret_host")
                    .with("reference", reference)
                    .with("host", host),
                None => return entry.into(),
            },
            _ => return entry.into(),
        },
    };
    sentence.into()
}

#[cfg(test)]
mod tests {
    use rd_notify::NotificationLanguage as L;
    use rd_plugin_host::index::Permissions;

    use super::*;

    fn list(entries: &[&str]) -> Vec<String> {
        entries.iter().map(|entry| (*entry).to_owned()).collect()
    }

    /// Every sort of entry has its sentence in every language, addresses stay as they are, and
    /// no sort shows its raw spelling.
    #[test]
    fn every_claim_is_said_by_kind_in_every_language() {
        let claims = Claims {
            permissions: Permissions {
                granted: list(&[
                    "net_http",
                    "cookies",
                    "captcha",
                    "key_derivation",
                    "net_stream:22",
                    "secrets:box_token",
                ]),
                http_domains: list(&["api.example.test"]),
                stream_hosts: list(&["ftp.example.test"]),
            },
            download_domains: list(&["cdn.example.test"]),
            links: list(&["*.short.test", "sftp://", "*"]),
            credentials: list(&[
                "account:box",
                "secret:box_token:api.example.test",
                "cookies:box.test",
                "link_key:mega.test",
            ]),
            kind_access: list(&[
                "package_files_read",
                "package_files_rename",
                "package_files_upload",
            ]),
        };
        for language in L::ALL {
            let said = claims_words(&claims).say(language);
            for named in [
                "api.example.test",
                "ftp.example.test",
                "cdn.example.test",
                "*.short.test",
                "sftp://",
                "box_token",
                "box.test",
                "mega.test",
                "22",
            ] {
                assert!(said.contains(named), "{language:?} {named}: {said}");
            }
            for raw in [
                "claim",
                "generic",
                "net_",
                "package_files",
                "secret:",
                "account:",
                "link_key",
                "{",
            ] {
                assert!(!said.contains(raw), "{language:?} {raw}: {said}");
            }
        }
    }

    #[test]
    fn a_long_list_is_counted_from_the_twenty_first_entry() {
        let claims = Claims {
            links: (0..23).map(|host| format!("h{host}.test")).collect(),
            ..Claims::default()
        };
        let said = claims_words(&claims).say(L::En);
        assert!(said.contains("h19.test, +3"), "{said}");
        assert!(!said.contains("h20.test"), "{said}");
    }
}
