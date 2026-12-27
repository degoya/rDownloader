//! Reading single headers of a probe's answer: lengths, validators and `Content-Range`.

use reqwest::header;

pub(super) fn header_content_length(headers: &header::HeaderMap) -> Option<u64> {
    headers
        .get(header::CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.trim().parse().ok())
}

/// Whether an `ETag` is a weak validator (`W/"..."`).
///
/// A weak tag only promises semantic equivalence, so the body may legitimately differ
/// while the tag stays the same. Using it to decide that a partial file is still valid
/// would resume into different bytes, so it is treated as no validator at all and the
/// resume check falls back to size and `Last-Modified`. Some WebDAV servers emit only weak
/// tags, which is what surfaced this.
pub(super) fn is_weak_etag(etag: &str) -> bool {
    let trimmed = etag.trim_start();
    trimmed.starts_with("W/") || trimmed.starts_with("w/")
}

pub(super) fn header_string(
    headers: &header::HeaderMap,
    name: header::HeaderName,
) -> Option<String> {
    headers
        .get(name)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned)
}

/// Length of the whole entity a `Content-Range` names, as the `8192` in `bytes 1024-2047/8192`;
/// `None` for an unknown length (`*`).
pub(crate) fn parse_content_range_total(value: &str) -> Option<u64> {
    value.rsplit_once('/')?.1.parse().ok()
}

/// The offset behind the last byte a `Content-Range` describes.
pub(crate) fn parse_content_range_end(value: &str) -> Option<u64> {
    let (range, _) = value.rsplit_once('/')?;
    range
        .rsplit_once('-')?
        .1
        .trim()
        .parse::<u64>()
        .ok()?
        .checked_add(1)
}

/// First byte a `Content-Range` describes, as in `bytes 1024-2047/8192`.
///
/// The header, not the status, says which part of the entity a body carries: a server may
/// answer `200` and still describe the range it is sending, and only this tells that apart
/// from a full body that happens to arrive with the same status.
pub(crate) fn parse_content_range_start(value: &str) -> Option<u64> {
    let (unit, ranges) = value.trim().split_once(' ')?;
    if !unit.eq_ignore_ascii_case("bytes") {
        return None;
    }
    ranges.trim().split_once('-')?.0.trim().parse().ok()
}
