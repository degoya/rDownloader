//! The yt-dlp `-f` expression of a resolved choice.

use rd_core::{
    AudioCodecFamily, CriterionKind, MediaFormat, MediaFormatCriteria, MediaStrictness,
    MediaTarget, is_criteria_token,
};

use super::MediaCapabilities;
use crate::format_inventory::AUDIO_CODEC_HEADS;

/// Builds the `-f` expression: pinned ids, then the same choice expressed semantically,
/// then a merge-free last resort.
///
/// yt-dlp evaluates `/` alternatives left to right, so a still-valid pinned id wins, a
/// rotated one degrades silently to the semantic expression, and the final alternative
/// always works without ffmpeg. `runner::progressive_format` relies on that when a stored
/// expression meets an installation that cannot merge.
///
/// Without ffmpeg a [`MediaStrictness::Required`] selection has no such last resort: a bare `b`
/// ignores the chosen height, and "required" fails rather than taking another file.
pub(super) fn expression(
    criteria: &MediaFormatCriteria,
    video: &MediaFormat,
    audio: Option<&MediaFormat>,
    capabilities: MediaCapabilities,
) -> String {
    let mut alternatives = Vec::new();

    let pinned = match audio {
        Some(audio) if !video.format_id.is_empty() && !audio.format_id.is_empty() => {
            Some(format!("{}+{}", video.format_id, audio.format_id))
        }
        None if !video.format_id.is_empty() => Some(video.format_id.clone()),
        _ => None,
    };
    alternatives.extend(pinned);

    let bounds = numeric_bounds(criteria, video);
    if criteria.target == MediaTarget::AudioOnly {
        let mut selector = String::from("ba");
        if let Some(codec) = video.audio_codec_raw.as_deref() {
            selector.push_str(&format!("[acodec^={}]", codec_head(codec)));
        }
        alternatives.push(selector);
        alternatives.push("ba".to_owned());
        alternatives.push("b".to_owned());
    } else {
        let mut video_selector = format!("bv*{bounds}");
        if let Some(codec) = video.video_codec_raw.as_deref() {
            video_selector.push_str(&format!("[vcodec^={}]", codec_head(codec)));
        }
        if criteria.allow_merge && capabilities.can_merge && audio.is_some() {
            alternatives.push(format!("{video_selector}+ba"));
        }
        alternatives.push(format!("b{bounds}"));
        if capabilities.can_merge || criteria.strictness == MediaStrictness::Preferred {
            alternatives.push("b".to_owned());
        }
    }

    let mut seen = Vec::new();
    for alternative in alternatives {
        if !seen.contains(&alternative) {
            seen.push(alternative);
        }
    }
    seen.join("/")
}

/// The expression that leaves the audio track to yt-dlp: no pinned id and nothing taken from one
/// track, only the limits for sound the person set and the resolver did not drop.
///
/// `?` after an operator lets a format through that does not state the value, as the resolver does.
pub(super) fn open_language_expression(
    criteria: &MediaFormatCriteria,
    dropped: &[CriterionKind],
) -> String {
    let mut filters = String::new();
    if !dropped.contains(&CriterionKind::AudioCodec)
        && let Some(pattern) = audio_codec_pattern(&criteria.audio_codecs)
    {
        filters.push_str(&format!("[acodec~=?'{pattern}']"));
    }
    // The criteria were sanitised; the check keeps this quoted pattern safe on its own.
    let containers: Vec<&str> = criteria
        .containers
        .iter()
        .map(String::as_str)
        .filter(|container| is_criteria_token(container))
        .collect();
    if !dropped.contains(&CriterionKind::Container) && !containers.is_empty() {
        filters.push_str(&format!("[ext~=?'^({})$']", containers.join("|")));
    }
    if !dropped.contains(&CriterionKind::Bitrate)
        && let Some(rate) = criteria.max_total_bitrate_kbps
    {
        filters.push_str(&format!("[tbr<=?{rate}]"));
    }
    if filters.is_empty() {
        "ba/b".to_owned()
    } else {
        format!("ba{filters}/ba/b")
    }
}

/// A pattern for the codec strings of `families`, or `None` when every codec is welcome.
fn audio_codec_pattern(families: &[AudioCodecFamily]) -> Option<String> {
    if families.is_empty() {
        return None;
    }
    // "Other" has no name of its own: it is whatever none of the unchosen families is.
    let other = families.contains(&AudioCodecFamily::Other);
    let heads: Vec<&str> = AUDIO_CODEC_HEADS
        .iter()
        .filter(|(family, _)| families.contains(family) != other)
        .flat_map(|(_, heads)| heads.iter().copied())
        .collect();
    if heads.is_empty() {
        return None;
    }
    let heads = heads.join("|");
    Some(if other {
        format!("^(?!({heads}))")
    } else {
        format!("^({heads})")
    })
}

/// yt-dlp filter clauses for the numeric bounds, taken from the criteria and tightened to
/// the chosen format's own height so a rotated id cannot resolve to something larger.
fn numeric_bounds(criteria: &MediaFormatCriteria, video: &MediaFormat) -> String {
    let mut clauses = String::new();
    let max_height = match (criteria.max_height, video.height) {
        (Some(limit), Some(actual)) => Some(limit.min(actual)),
        (limit, actual) => limit.or(actual),
    };
    if let Some(height) = max_height {
        clauses.push_str(&format!("[height<={height}]"));
    }
    if let Some(height) = criteria.min_height {
        clauses.push_str(&format!("[height>={height}]"));
    }
    if let Some(fps) = criteria.max_fps {
        clauses.push_str(&format!("[fps<={fps}]"));
    }
    if let Some(fps) = criteria.min_fps {
        clauses.push_str(&format!("[fps>={fps}]"));
    }
    if let Some(rate) = criteria.max_total_bitrate_kbps {
        clauses.push_str(&format!("[tbr<={rate}]"));
    }
    clauses
}

/// The part of a codec string before its profile suffix, for a `^=` prefix match.
///
/// Safe by construction rather than by escaping: everything but `[a-z0-9]` is dropped, so
/// nothing a site puts in `vcodec` can close a filter bracket.
fn codec_head(codec: &str) -> String {
    codec
        .split('.')
        .next()
        .unwrap_or(codec)
        .chars()
        .filter(|character| character.is_ascii_alphanumeric())
        .collect::<String>()
        .to_ascii_lowercase()
}
