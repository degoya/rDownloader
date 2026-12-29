//! Sites whose links rDownloader could load once and no longer claims (RD-1730-11). A link that is
//! still in somebody's list says so instead of saving the site's page as the file.

use url::Url;

/// Lower case and sorted. A site that is claimed again leaves this list; until then an installed
/// plugin that claims it wins ([`support_ended`]).
const RETIRED_HOSTS: &[&str] = &[
    "anonfile.de",
    "brupload.net",
    "clicknupload.space",
    "croea.com",
    "daofile.com",
    "dhtpre.com",
    "dsht.link",
    "easybytez.org",
    "fastt.gg",
    "file-me.top",
    "file-upload.cc",
    "file-upload.download",
    "file-upload.io",
    "filoz.net",
    "flashbit.cc",
    "fsvid.lol",
    "goodstream.one",
    "goodstream.uno",
    "hdvid.tv",
    "hgplayer.sbs",
    "imagenpic.com",
    "imageshimage.com",
    "imagexport.com",
    "larhu.website",
    "medixiru.com",
    "moondl.com",
    "mp4upload.com",
    "playerwish.com",
    "rutood.com",
    "safedock.io",
    "savefiles.com",
    "seedgrabber.com",
    "upload.tn",
    "uploadhive.com",
    "vidhidehub.com",
    "vidzy.org",
    "xfilesharing.com",
    "xvideosharing.com",
    "xxembed.com",
];

/// Whether `url` is on a site rDownloader no longer supports and no installed plugin claims.
#[must_use]
pub fn support_ended(url: &Url) -> bool {
    let Some(host) = url.host_str().map(crate::host_key) else {
        return false;
    };
    RETIRED_HOSTS.iter().any(|retired| {
        host == *retired
            || host
                .strip_suffix(retired)
                .is_some_and(|front| front.ends_with('.'))
    }) && rd_provider_registry::provider_for_url(url).is_none()
}

#[cfg(test)]
mod tests {
    use super::{RETIRED_HOSTS, support_ended};

    #[test]
    fn the_list_is_sorted_and_names_each_site_once() {
        assert!(RETIRED_HOSTS.windows(2).all(|pair| pair[0] < pair[1]));
    }

    #[test]
    fn a_retired_site_is_known_with_and_without_its_subdomain() {
        for (address, ended) in [
            ("https://upload.tn/abc", true),
            ("https://www.upload.tn/abc", true),
            ("https://myupload.tn/abc", false),
            ("https://example.com/upload.tn", false),
        ] {
            assert_eq!(
                support_ended(&address.parse().expect("url")),
                ended,
                "{address}"
            );
        }
    }
}
