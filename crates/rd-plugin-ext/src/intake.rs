//! Intake parser and URL normalizer plugins (RD-090-12).
//!
//! A parser proposes candidates; it never queues anything. What it returns goes through the
//! same LinkGrabber review, the same blocklist and the same routing rules a pasted link
//! does, so the worst a bad parser can do is suggest links a person then declines.

use rd_plugin_host::extension::{IntakeParser, IntakeProposal, MAX_CRAWLED_LINKS};

use crate::PluginSet;

/// A candidate a parser proposed.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct IntakeCandidate {
    pub url: url::Url,
    pub file_name: Option<String>,
    pub size: Option<u64>,
    pub package_hint: Option<String>,
}

/// What the parsers proposed for one input. One parser brings at most [`MAX_CRAWLED_LINKS`], as
/// one folder does; what lies above is named, so the person hears of it (RD-1650-21).
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct IntakeProposals {
    pub candidates: Vec<IntakeCandidate>,
    /// The addresses past the limit.
    pub left_out: Vec<url::Url>,
}

impl IntakeProposals {
    /// Adds one parser's answer.
    fn take(&mut self, parser: &str, proposals: Vec<IntakeProposal>) {
        for (index, proposal) in proposals.into_iter().enumerate() {
            // A proposal that is not a URL is dropped rather than reported: the person pasting
            // the text cannot fix someone else's parser.
            let Ok(url) = url::Url::parse(&proposal.url) else {
                if index < MAX_CRAWLED_LINKS {
                    tracing::warn!(
                        plugin = parser,
                        "intake parser proposed something that is not a URL"
                    );
                }
                continue;
            };
            if index >= MAX_CRAWLED_LINKS {
                self.left_out.push(url);
                continue;
            }
            self.candidates.push(IntakeCandidate {
                url,
                file_name: proposal.file_name,
                size: proposal.size,
                package_hint: proposal.package_hint,
            });
        }
    }
}

/// The installed intake parsers, newest version of each.
///
/// A broken plugin costs its own feature and nothing else: intake still works, and the failure
/// is logged rather than taking the LinkGrabber down with it.
pub type IntakeParsers = PluginSet<IntakeParser>;

impl IntakeParsers {
    /// Asks every parser that claims the input for candidates.
    ///
    /// Failures are logged and dropped: a parser that errors must not turn a paste that the
    /// native scanner would have handled into an error the person cannot act on.
    pub async fn parse(&self, input: &str) -> IntakeProposals {
        let mut collected = IntakeProposals::default();
        for parser in self.iter() {
            match parser.plugin.parse(input).await {
                Ok(proposals) => collected.take(&parser.manifest.name, proposals),
                Err(error) => tracing::warn!(
                    plugin = %parser.manifest.name,
                    %error,
                    "intake parser failed"
                ),
            }
        }
        collected
    }

    /// Every source set the installed parsers state for `input` (RD-150-03), checked.
    ///
    /// Each set comes back with the address it belongs to — the one the same parser proposed
    /// through [`Self::parse`] — so the intake can put the two back together. A set whose
    /// address is not a URL, is not one of its own sources, or keeps no source after
    /// [`rd_core::SourceSet::checked`] is dropped with a warning, like a bad proposal is.
    pub async fn source_sets(&self, input: &str) -> Vec<(url::Url, rd_core::SourceSet)> {
        let mut collected = Vec::new();
        for parser in self
            .plugins
            .iter()
            .filter(|parser| parser.plugin.states_sources())
        {
            let proposals = match parser.plugin.source_sets(input).await {
                Ok(proposals) => proposals,
                Err(error) => {
                    tracing::warn!(
                        plugin = %parser.manifest.name,
                        %error,
                        "intake parser could not state its sources"
                    );
                    continue;
                }
            };
            for proposal in proposals.into_iter().take(MAX_CRAWLED_LINKS) {
                let Some(checked) = checked_set(proposal) else {
                    tracing::warn!(
                        plugin = %parser.manifest.name,
                        "intake parser stated a source set the host cannot use"
                    );
                    continue;
                };
                if !collected
                    .iter()
                    .any(|(primary, _): &(url::Url, rd_core::SourceSet)| *primary == checked.0)
                {
                    collected.push(checked);
                }
            }
        }
        collected
    }

    /// Offers a URL to each parser for normalisation, keeping the first rewrite.
    ///
    /// A rewrite that is not a valid URL, or that changes the host, is discarded: a
    /// normalizer exists to canonicalise an address, not to redirect it somewhere else.
    pub async fn normalize(&self, url: &url::Url) -> Option<url::Url> {
        for parser in self.iter() {
            let Ok(Some(rewritten)) = parser.plugin.normalize(url.as_str()).await else {
                continue;
            };
            let Ok(parsed) = url::Url::parse(&rewritten) else {
                tracing::warn!(plugin = %parser.manifest.name, "normalizer returned a non-URL");
                continue;
            };
            if parsed.host_str() != url.host_str() || parsed.scheme() != url.scheme() {
                tracing::warn!(
                    plugin = %parser.manifest.name,
                    "normalizer tried to change the host or scheme; ignored"
                );
                continue;
            }
            return Some(parsed);
        }
        None
    }
}

/// A parser's source set, checked, keyed by the address it was proposed under.
fn checked_set(
    proposal: rd_plugin_host::extension::SourceSetProposal,
) -> Option<(url::Url, rd_core::SourceSet)> {
    let primary = url::Url::parse(proposal.primary_url.trim()).ok()?;
    let hashes: Vec<rd_core::StatedHash> = proposal
        .hashes
        .into_iter()
        .map(|(algorithm, value)| rd_core::StatedHash { algorithm, value })
        .collect();
    let set =
        rd_core::SourceSet::checked(proposal.sources, proposal.size, &hashes, proposal.pieces)?;
    // The proposal is the download's own address; a set that does not contain it describes
    // some other file, and mixing the two is exactly what the hashes are there to prevent.
    set.sources
        .iter()
        .any(|source| source.url == primary)
        .then_some((primary, set))
}

#[cfg(test)]
mod tests {
    use rd_plugin_host::extension::{IntakeProposal, MAX_CRAWLED_LINKS, SourceSetProposal};

    use super::{IntakeProposals, checked_set};

    fn document(files: usize) -> IntakeProposals {
        let mut taken = IntakeProposals::default();
        taken.take(
            "metalink",
            (0..files)
                .map(|index| IntakeProposal {
                    url: format!("https://a.example/{index}.iso"),
                    file_name: None,
                    size: None,
                    package_hint: None,
                })
                .collect(),
        );
        taken
    }

    /// RD-1650-21: a document brings as many links as a folder, and what lies above is named.
    #[test]
    fn a_document_brings_a_thousand_links_and_names_the_rest() {
        let whole = document(MAX_CRAWLED_LINKS);
        assert_eq!(whole.candidates.len(), MAX_CRAWLED_LINKS);
        assert!(whole.left_out.is_empty());

        let cut = document(MAX_CRAWLED_LINKS + 2);
        assert_eq!(cut.candidates.len(), MAX_CRAWLED_LINKS);
        let left_out: Vec<&str> = cut.left_out.iter().map(url::Url::path).collect();
        assert_eq!(left_out, ["/1000.iso", "/1001.iso"]);
    }

    fn proposal(primary: &str, sources: &[&str]) -> SourceSetProposal {
        SourceSetProposal {
            primary_url: primary.to_owned(),
            file_name: Some("f.iso".to_owned()),
            size: Some(10),
            sources: sources
                .iter()
                .map(|url| ((*url).to_owned(), None, None))
                .collect(),
            hashes: vec![("sha-1".to_owned(), "0".repeat(40))],
            pieces: None,
        }
    }

    #[test]
    fn a_set_is_kept_under_the_address_it_was_proposed_with() {
        let (primary, set) = checked_set(proposal(
            "https://a.example/f.iso",
            &["https://a.example/f.iso", "https://b.example/f.iso"],
        ))
        .expect("set");
        assert_eq!(primary.as_str(), "https://a.example/f.iso");
        assert_eq!(set.sources.len(), 2);
        assert!(set.checksum.is_some());
    }

    #[test]
    fn a_set_that_does_not_contain_its_own_address_is_dropped() {
        assert!(
            checked_set(proposal(
                "https://a.example/f.iso",
                &["https://b.example/f.iso"]
            ))
            .is_none()
        );
        assert!(checked_set(proposal("not a url", &["https://b.example/f.iso"])).is_none());
    }
}
