//! What a manifest report keeps of the document: a fixed number of renditions with texts of a
//! fixed length (RD-1680-08).
//!
//! Past a bound the parsers go on reading and stop collecting, because whether a stream is live
//! or protected can be decided by the last line. The renditions serve one log line only; the
//! formats a person chooses from come from yt-dlp's probe.

use url::Url;

use super::ManifestVariant;

/// Most renditions kept from one manifest.
const MAX_VARIANTS: usize = 1_000;
/// Longest address kept, in bytes; a rendition with a longer one is left out.
const MAX_ADDRESS_BYTES: usize = 8 * 1024;
/// Longest codec, language or protection text kept, in bytes.
const MAX_LABEL_BYTES: usize = 256;

/// The first [`MAX_VARIANTS`] renditions of a manifest.
#[derive(Default)]
pub(super) struct Variants(Vec<ManifestVariant>);

impl Variants {
    /// Whether another rendition would be dropped, so nothing needs to be built for it.
    pub(super) fn is_full(&self) -> bool {
        self.0.len() >= MAX_VARIANTS
    }

    pub(super) fn push(&mut self, variant: ManifestVariant) {
        if !self.is_full() {
            self.0.push(variant);
        }
    }

    pub(super) fn into_vec(self) -> Vec<ManifestVariant> {
        self.0
    }
}

/// Whether an address is short enough to be kept.
fn fits(url: &Url) -> bool {
    url.as_str().len() <= MAX_ADDRESS_BYTES
}

/// The manifest's own address, unless it is too long to be kept per rendition.
pub(super) fn kept_base(base: &Url) -> Option<Url> {
    fits(base).then(|| base.clone())
}

/// `reference` resolved against `base`, unless it is no address or too long. Against a base that
/// is itself too long only an absolute reference resolves.
pub(super) fn kept_address(base: &Url, reference: &str) -> Option<Url> {
    if reference.len() > MAX_ADDRESS_BYTES {
        return None;
    }
    let resolved = if fits(base) {
        base.join(reference)
    } else {
        Url::parse(reference)
    };
    resolved.ok().filter(fits)
}

/// A codec list or language tag, left out when it is too long to be one.
pub(super) fn kept_label(value: &str) -> Option<String> {
    (value.len() <= MAX_LABEL_BYTES).then(|| value.to_owned())
}

/// The name of a protection scheme, shortened: that there is one matters more than its name.
pub(super) fn kept_scheme(value: &str) -> String {
    let mut end = value.len().min(MAX_LABEL_BYTES);
    while !value.is_char_boundary(end) {
        end -= 1;
    }
    value[..end].to_owned()
}
