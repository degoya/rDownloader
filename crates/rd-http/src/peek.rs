//! The beginning of a page a hoster sent instead of the file, for the error message.

use std::time::Duration;

use futures_util::StreamExt;
use reqwest::Client;
use url::Url;

use crate::{
    deadlines::PAGE_DEADLINE,
    probe::{apply_headers, strip_markup},
};

/// Reads the beginning of a non-file response so the hoster's own wording ("you have to
/// wait 30 minutes") reaches the user instead of a bare content type.
///
/// Ends after 30 seconds at the latest with what had arrived until then (RD-1620-13).
pub async fn peek_body_text(
    client: &Client,
    url: Url,
    headers: &[(String, String)],
    limit: usize,
) -> Option<String> {
    peek_within(client, url, headers, limit, PAGE_DEADLINE).await
}

async fn peek_within(
    client: &Client,
    url: Url,
    headers: &[(String, String)],
    limit: usize,
    deadline: Duration,
) -> Option<String> {
    let mut collected = Vec::new();
    let read = async {
        let response = apply_headers(client.get(url), headers).send().await.ok()?;
        let mut stream = response.bytes_stream();
        while let Some(chunk) = stream.next().await {
            collected.extend_from_slice(&chunk.ok()?);
            if collected.len() >= limit {
                collected.truncate(limit);
                break;
            }
        }
        Some(())
    };
    // Past the deadline the text so far is the message; a failed request leaves none.
    if let Ok(read) = tokio::time::timeout(deadline, read).await {
        read?;
    }
    let text = String::from_utf8_lossy(&collected);
    let condensed = strip_markup(&text);
    (!condensed.is_empty()).then_some(condensed)
}

#[cfg(test)]
#[path = "deadline_tests.rs"]
mod tests;
