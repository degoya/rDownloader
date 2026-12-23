//! Reading and replacing the announce list of a `.torrent` and of a magnet link (RD-1620-15).
//!
//! The engine takes the trackers a torrent carries from the torrent itself and offers no way to
//! leave one out, so the list is edited before the engine sees it. Only the announce keys of the
//! outer dictionary change; `info` is copied byte for byte, and with it the info hash.

use std::collections::HashSet;

use crate::bencode::{Value, raw_entries};

const ANNOUNCE: &[u8] = b"announce";
const ANNOUNCE_LIST: &[u8] = b"announce-list";

/// The announce tiers of `.torrent` bytes, the bare `announce` last when no tier has it.
/// `None` when the bytes are no bencode dictionary.
pub(crate) fn tiers(torrent: &[u8]) -> Option<Vec<Vec<String>>> {
    let mut tiers: Vec<Vec<String>> = Vec::new();
    let mut announce = None;
    for (key, raw) in raw_entries(torrent)? {
        match key {
            ANNOUNCE => announce = crate::bencode::decode(raw).as_ref().and_then(text),
            ANNOUNCE_LIST => {
                let list = crate::bencode::decode(raw)?;
                for tier in list.items().unwrap_or_default() {
                    let urls: Vec<String> = match tier.items() {
                        Some(urls) => urls.iter().filter_map(text).collect(),
                        None => text(tier).into_iter().collect(),
                    };
                    if !urls.is_empty() {
                        tiers.push(urls);
                    }
                }
            }
            _ => {}
        }
    }
    if let Some(announce) = announce
        && !tiers.iter().flatten().any(|url| *url == announce)
    {
        tiers.push(vec![announce]);
    }
    Some(tiers)
}

/// The same `.torrent` with `tiers` as its announce list.
pub(crate) fn with_tiers(torrent: &[u8], tiers: &[Vec<String>]) -> Option<Vec<u8>> {
    let entries = raw_entries(torrent)?;
    let mut out = Vec::with_capacity(torrent.len());
    out.push(b'd');
    if let Some(first) = tiers.iter().flatten().next() {
        push_bytes(&mut out, ANNOUNCE);
        push_bytes(&mut out, first.as_bytes());
        push_bytes(&mut out, ANNOUNCE_LIST);
        out.push(b'l');
        for tier in tiers.iter().filter(|tier| !tier.is_empty()) {
            out.push(b'l');
            for url in tier {
                push_bytes(&mut out, url.as_bytes());
            }
            out.push(b'e');
        }
        out.push(b'e');
    }
    for (key, raw) in entries {
        if key != ANNOUNCE && key != ANNOUNCE_LIST {
            push_bytes(&mut out, key);
            out.extend_from_slice(raw);
        }
    }
    out.push(b'e');
    Some(out)
}

/// The magnet link without the `tr` parameters in `left_out`; every other one stays as written.
pub(crate) fn magnet_without(magnet: &url::Url, left_out: &HashSet<String>) -> url::Url {
    let mut magnet = magnet.clone();
    let kept: Vec<String> = magnet
        .query()
        .unwrap_or_default()
        .split('&')
        .filter(|part| {
            !url::form_urlencoded::parse(part.as_bytes())
                .any(|(key, value)| key == "tr" && left_out.contains(value.as_ref()))
        })
        .map(str::to_owned)
        .collect();
    magnet.set_query(Some(&kept.join("&")));
    magnet
}

/// The magnet link with exactly `urls` as its trackers; every other parameter stays as written.
pub(crate) fn magnet_with(magnet: &url::Url, urls: &[String]) -> url::Url {
    let mut magnet = magnet.clone();
    let mut parts: Vec<String> = magnet
        .query()
        .unwrap_or_default()
        .split('&')
        .filter(|part| !url::form_urlencoded::parse(part.as_bytes()).any(|(key, _)| key == "tr"))
        .map(str::to_owned)
        .collect();
    parts.extend(urls.iter().map(|url| {
        let encoded: String = url::form_urlencoded::byte_serialize(url.as_bytes()).collect();
        format!("tr={encoded}")
    }));
    magnet.set_query(Some(&parts.join("&")));
    magnet
}

fn text(value: &Value<'_>) -> Option<String> {
    std::str::from_utf8(value.bytes()?)
        .ok()
        .filter(|url| !url.is_empty())
        .map(str::to_owned)
}

fn push_bytes(out: &mut Vec<u8>, bytes: &[u8]) {
    out.extend_from_slice(bytes.len().to_string().as_bytes());
    out.push(b':');
    out.extend_from_slice(bytes);
}

#[cfg(test)]
mod tests {
    use super::{magnet_with, magnet_without, tiers, with_tiers};
    use crate::parse_torrent;

    const TORRENT: &[u8] =
        include_bytes!("../../../testfile/debian-13.6.0-amd64-netinst.iso.torrent");

    fn list(tiers: &[&[&str]]) -> Vec<Vec<String>> {
        tiers
            .iter()
            .map(|tier| tier.iter().map(|url| (*url).to_owned()).collect())
            .collect()
    }

    #[test]
    fn a_replaced_announce_list_keeps_the_torrent_and_its_info_hash() {
        let before = parse_torrent(TORRENT).expect("fixture");
        let wanted = list(&[
            &["http://a.example/announce", "udp://b.example:6969/announce"],
            &["https://c.example/announce"],
        ]);
        let edited = with_tiers(TORRENT, &wanted).expect("edited");
        assert_eq!(tiers(&edited), Some(wanted));
        let after = parse_torrent(&edited).expect("parses");
        assert_eq!(after.info_hash, before.info_hash);
        assert_eq!(after.metadata.files, before.metadata.files);
        assert_eq!(after.metadata.web_seeds, before.metadata.web_seeds);
        let shown: Vec<(&str, u16)> = after
            .metadata
            .trackers
            .iter()
            .map(|tracker| (tracker.url.as_str(), tracker.tier))
            .collect();
        assert_eq!(
            shown,
            [
                ("http://a.example/announce", 0),
                ("udp://b.example:6969/announce", 0),
                ("https://c.example/announce", 1),
            ]
        );
    }

    #[test]
    fn a_torrent_can_be_left_without_a_tracker() {
        let edited = with_tiers(TORRENT, &[]).expect("edited");
        let parsed = parse_torrent(&edited).expect("parses");
        assert!(parsed.metadata.trackers.is_empty());
        assert_eq!(tiers(&edited), Some(Vec::new()));
    }

    #[test]
    fn a_bare_announce_beside_the_list_is_read_too() {
        let bytes = b"d8:announce5:one:/13:announce-listll5:two:/eee";
        assert_eq!(tiers(bytes), Some(list(&[&["two:/"], &["one:/"]])));
        assert_eq!(tiers(b"i1e"), None);
    }

    #[test]
    fn a_magnet_loses_only_the_named_trackers() {
        let magnet = url::Url::parse(
            "magnet:?xt=urn:btih:5bc6b46b9d9bab54fba6c9dc7aae44f0f46c4949&dn=a%20b\
             &tr=http%3A%2F%2F10.0.0.2%2Fannounce&tr=http%3A%2F%2Fa.example%2Fannounce",
        )
        .expect("magnet");
        let left_out = std::iter::once("http://10.0.0.2/announce".to_owned()).collect();
        assert_eq!(
            magnet_without(&magnet, &left_out).as_str(),
            "magnet:?xt=urn:btih:5bc6b46b9d9bab54fba6c9dc7aae44f0f46c4949&dn=a%20b\
             &tr=http%3A%2F%2Fa.example%2Fannounce"
        );
    }

    #[test]
    fn a_magnet_takes_exactly_the_given_trackers() {
        let magnet = url::Url::parse(
            "magnet:?xt=urn:btih:5bc6b46b9d9bab54fba6c9dc7aae44f0f46c4949\
             &tr=http%3A%2F%2Fa.example%2Fannounce&dn=a%20b",
        )
        .expect("magnet");
        let chosen = ["http://b.example/announce?passkey=1&x=2".to_owned()];
        let edited = magnet_with(&magnet, &chosen);
        assert_eq!(
            edited.as_str(),
            "magnet:?xt=urn:btih:5bc6b46b9d9bab54fba6c9dc7aae44f0f46c4949&dn=a%20b\
             &tr=http%3A%2F%2Fb.example%2Fannounce%3Fpasskey%3D1%26x%3D2"
        );
        let named: Vec<String> = crate::metadata::magnet_trackers(&edited)
            .into_iter()
            .map(|tracker| tracker.url)
            .collect();
        assert_eq!(named, chosen);
        assert_eq!(
            magnet_with(&magnet, &[]).as_str(),
            "magnet:?xt=urn:btih:5bc6b46b9d9bab54fba6c9dc7aae44f0f46c4949&dn=a%20b"
        );
    }
}
