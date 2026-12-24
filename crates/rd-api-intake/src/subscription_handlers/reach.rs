//! Whether a new subscription's entries may point into the person's own network when the request
//! does not say (RD-1660-04): decided by where the subscription's own address is.

use std::{net::IpAddr, time::Duration};

use rd_core::{AddressScope, SubscriptionKind, address_scope};

/// How long a name may take to resolve before the subscription is created without an answer.
pub(super) const LOOKUP_DEADLINE: Duration = Duration::from_secs(3);

/// Allowed for a script, which runs on this machine and names what the person wrote into it, and
/// for an address that is, or resolves to, the home network or this machine. Everything else is
/// held to the internet, a name nobody can resolve now included. Never an error: creating a
/// subscription does not wait for a resolver longer than `deadline`.
pub(super) async fn allowed_by_address(
    kind: SubscriptionKind,
    url: &url::Url,
    internet: &rd_http::AddressPolicy,
    lookup: &dyn rd_http::HostLookup,
    deadline: Duration,
) -> bool {
    if kind == SubscriptionKind::Script {
        return true;
    }
    let addresses = match (rd_core::literal_address(url), url.host_str()) {
        (Some(address), _) => vec![address],
        (None, Some(name)) => match tokio::time::timeout(deadline, lookup.lookup(name)).await {
            Ok(Ok(addresses)) => addresses,
            Ok(Err(_)) | Err(_) => Vec::new(),
        },
        (None, None) => Vec::new(),
    };
    // Every address: one public answer among them, and the name may as well be a stranger's.
    !addresses.is_empty()
        && addresses
            .into_iter()
            .all(|address| is_own_network(address, internet))
}

/// The home network, or this machine under any of its addresses. The other addresses the rule
/// keeps a held entry from are not the home network: a resolver that answers with a placeholder
/// from `198.18.0.0/15` says nothing about where the source is.
fn is_own_network(address: IpAddr, internet: &rd_http::AddressPolicy) -> bool {
    let address = address.to_canonical();
    match address_scope(address) {
        AddressScope::Private => true,
        AddressScope::Local => address.is_loopback(),
        // A public address the rule still refuses is one this machine answers on.
        AddressScope::Public => !internet.permits(address),
    }
}

#[cfg(test)]
mod tests {
    use std::{io, net::IpAddr, time::Duration};

    use rd_core::SubscriptionKind;
    use rd_http::{AddressPolicy, HostLookup, LookupFuture};

    use super::allowed_by_address;

    /// Answers every name the same way.
    enum Resolver {
        With(&'static [&'static str]),
        Fails,
        Hangs,
    }

    impl HostLookup for Resolver {
        fn lookup<'a>(&'a self, _host: &'a str) -> LookupFuture<'a> {
            Box::pin(async move {
                match self {
                    Self::With(addresses) => Ok(addresses
                        .iter()
                        .map(|address| address.parse::<IpAddr>().expect("address"))
                        .collect()),
                    Self::Fails => Err(io::Error::other("no such name")),
                    Self::Hangs => std::future::pending().await,
                }
            })
        }
    }

    async fn decided(kind: SubscriptionKind, url: &str, resolver: Resolver) -> bool {
        let internet = AddressPolicy::new(false);
        let deadline = match resolver {
            Resolver::Hangs => Duration::from_millis(10),
            _ => super::LOOKUP_DEADLINE,
        };
        let url = url.parse().expect("url");
        allowed_by_address(kind, &url, &internet, &resolver, deadline).await
    }

    #[tokio::test]
    async fn a_name_decides_by_what_it_resolves_to() {
        const NAME: &str = "https://nas.example.test/feed.xml";
        for (resolver, allowed) in [
            (Resolver::With(&["192.168.1.10"]), true),
            (Resolver::With(&["fd00:6600::10"]), true),
            (Resolver::With(&["127.0.0.1"]), true),
            (Resolver::With(&["::1"]), true),
            (Resolver::With(&["192.168.1.10", "fd00:6600::10"]), true),
            // A public address among them: whose the name is cannot be told.
            (Resolver::With(&["203.0.113.9", "10.0.0.5"]), false),
            (Resolver::With(&["203.0.113.9"]), false),
            (Resolver::With(&["198.18.0.9"]), false),
            (Resolver::With(&[]), false),
            (Resolver::Fails, false),
            (Resolver::Hangs, false),
        ] {
            assert_eq!(
                decided(SubscriptionKind::Feed, NAME, resolver).await,
                allowed
            );
        }
    }

    #[tokio::test]
    async fn a_script_and_a_literal_address_ask_no_resolver() {
        for (kind, url, allowed) in [
            (SubscriptionKind::Script, "script:links.sh", true),
            (SubscriptionKind::Indexer, "http://[::1]:9117/api", true),
            (SubscriptionKind::Feed, "http://203.0.113.9/feed.xml", false),
        ] {
            assert_eq!(decided(kind, url, Resolver::Fails).await, allowed, "{url}");
        }
    }

    #[tokio::test]
    async fn a_public_address_this_machine_answers_on_is_its_own() {
        let own = "203.0.113.9:9666".parse().expect("address");
        let internet = AddressPolicy::new(false).listening_on(Some(own));
        let url = "http://203.0.113.9/feed.xml".parse().expect("url");
        assert!(
            allowed_by_address(
                SubscriptionKind::Feed,
                &url,
                &internet,
                &Resolver::Fails,
                super::LOOKUP_DEADLINE
            )
            .await
        );
    }
}
