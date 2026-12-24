//! Folder crawler plugins (RD-104-03).
//!
//! A crawler turns one address into the files behind it — a cloud folder, a directory share,
//! a release page. It proposes, exactly as an intake parser does: what it returns goes
//! through the same review, the same blocklist and the same routing rules a pasted link does,
//! so the worst a bad crawler can do is suggest links a person then declines.
//!
//! What it may *not* do is decided here rather than in the plugin: how many links are taken,
//! whether an answer is a URL at all, and whether a crawler may hand back the very address it
//! was given. That last one matters — without it a crawler could answer with its own input
//! and the caller would crawl it again, for ever.
//!
//! Since RD-110-06 a crawler is not always a plugin: a site rule answers the same question
//! from data, and [`FolderCrawlers::expand`] asks the two kinds in one fixed order. Every
//! rule an answer has to keep is applied to both, in [`FolderCrawlers::accept`].

use std::{
    collections::{BTreeSet, HashMap, HashSet},
    sync::Arc,
};

use anyhow::Result;
use async_trait::async_trait;
use rd_core::AccountId;
use rd_plugin_api::ResolverHost;
use rd_plugin_host::{
    PluginType, PluginTypeRegistry,
    extension::{CrawlRefusal, FolderCrawler, MAX_CRAWLED_LINKS},
};

use crate::siterules::{RuleOutcome, SiteRules};

mod links;
mod rule_links;

pub use links::{CrawledLink, ShareLogin, share_login, split_crawled_address};

// A rule may hand over as many links as a crawler plugin; past that number it refuses itself.
const _: () = assert!(rd_siterules::MAX_LINKS == MAX_CRAWLED_LINKS);

/// What asking the installed crawlers about one address produced.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CrawlOutcome {
    /// No installed crawler claims this address; it stays exactly what it was.
    NotClaimed,
    /// The files behind the address. Never empty — an empty answer is a refusal.
    Links(Vec<CrawledLink>),
    /// The first [`MAX_CRAWLED_LINKS`] files of a larger folder, and how many more it holds
    /// (RD-1650-21).
    LinksCut {
        links: Vec<CrawledLink>,
        left_out: usize,
    },
    /// The address was claimed and produced nothing usable, with a code the interface can
    /// translate. Reported rather than swallowed: an empty or unreachable folder that says
    /// nothing is the defect this job exists to fix.
    Refused { code: String, message: String },
    /// A two-stage site rule listed the page's entries for somebody to choose (RD-1170-03);
    /// nothing is resolved yet, and the list waits on `SiteRules::picks`.
    Listed {
        rule: String,
        page: crate::picks::PickSummary,
    },
}

impl CrawlOutcome {
    /// How many links behind the address were left out because it holds too many.
    #[must_use]
    pub const fn left_out(&self) -> usize {
        match self {
            Self::LinksCut { left_out, .. } => *left_out,
            _ => 0,
        }
    }
}

/// The stable code used when a plugin refuses without naming one of its own.
const UNSPECIFIED: &str = "plugin.crawl_failed";
/// The stable code for a crawler that answered with an empty list.
const EMPTY: &str = "plugin.crawl_empty";
/// The same for a rule. It is the executor's own code for a run that produced no link, so
/// the interface has one code for the case whether the emptiness was found in the rule or in
/// the acceptance below.
const RULE_EMPTY: &str = "site_rules.no_links";

/// The sources one address is offered to: the installed folder crawlers, newest version of
/// each, and the site rules between the two groups of them.
pub struct FolderCrawlers {
    plugins: Vec<Crawler>,
    rules: Option<Arc<SiteRules>>,
}

/// What the selection needs of one crawler.
///
/// A trait rather than the concrete wrapper so the order and the fallback below can be read
/// — and tested — without a compiled WebAssembly component: what they do is decide, and a
/// decision that can only be exercised through a toolchain is a decision nobody checks.
#[async_trait]
trait CrawlerPlugin: Send + Sync {
    /// Whether this plugin claims `url`, answered from the address alone.
    async fn claims_address(&self, url: &str) -> Result<bool>;
    /// What lies behind `url`, for one account.
    async fn crawl_address(
        &self,
        url: &str,
        account: Option<AccountId>,
    ) -> Result<Result<Vec<rd_plugin_host::extension::CrawledLink>, CrawlRefusal>>;
}

#[async_trait]
impl CrawlerPlugin for FolderCrawler {
    async fn claims_address(&self, url: &str) -> Result<bool> {
        self.claims(url).await
    }

    async fn crawl_address(
        &self,
        url: &str,
        account: Option<AccountId>,
    ) -> Result<Result<Vec<rd_plugin_host::extension::CrawledLink>, CrawlRefusal>> {
        self.crawl(url, account).await
    }
}

struct Crawler {
    /// Plugin id, which is what identifies the crawler across its versions.
    id: String,
    name: String,
    /// Provider slugs this crawler runs for, lowercase. Empty means it needs no account.
    claims: Vec<String>,
    /// Whether this crawler recognises an address by the shape of its path rather than by
    /// its host. Generic crawlers are asked last; see [`FolderCrawlers::from_registry`].
    generic: bool,
    plugin: Box<dyn CrawlerPlugin>,
}

impl FolderCrawlers {
    /// Every installed crawler, from the registry the adapters share, skipping any that fails
    /// to build.
    ///
    /// A broken plugin costs its own feature and nothing else: intake still works, and the
    /// failure is logged rather than taking the LinkGrabber down with it.
    #[must_use]
    pub fn from_registry(
        registry: &PluginTypeRegistry,
        host: Option<Arc<dyn ResolverHost>>,
    ) -> Self {
        let mut plugins = registry.instantiate(&PluginType::Crawler, |package| {
            FolderCrawler::new(package.manifest.clone(), &package.component, host.clone())
                .map(|plugin| plugin.with_execution_log(registry.execution_log()))
                .map(|plugin| Crawler {
                    claims: package
                        .manifest
                        .extension
                        .as_ref()
                        .map(|extension| {
                            extension
                                .claims
                                .iter()
                                .map(|claim| claim.to_ascii_lowercase())
                                .collect()
                        })
                        .unwrap_or_default(),
                    generic: package
                        .manifest
                        .extension
                        .as_ref()
                        .is_some_and(|extension| extension.generic),
                    id: package.manifest.id.to_string(),
                    name: package.manifest.name.clone(),
                    plugin: Box::new(plugin),
                })
        });
        keep_newest_version(&mut plugins);
        order(&mut plugins);
        Self {
            plugins,
            rules: None,
        }
    }

    /// Puts the site rules into the selection, in their fixed place: after the crawlers that
    /// name a service, before the generic ones (RD-110-06).
    #[must_use]
    pub fn with_rules(mut self, rules: Arc<SiteRules>) -> Self {
        self.rules = Some(rules);
        self
    }

    /// The rules in the selection, for the interface that edits them (RD-110-08). `None`
    /// when this installation runs without any -- a test double, or `none()` below.
    #[must_use]
    pub fn rules(&self) -> Option<&Arc<SiteRules>> {
        self.rules.as_ref()
    }

    /// An empty set, for a service running without plugins.
    #[must_use]
    pub fn none() -> Self {
        Self {
            plugins: Vec::new(),
            rules: None,
        }
    }

    /// Whether any crawler plugin is installed. Says nothing about the rules.
    #[must_use]
    pub fn has_plugins(&self) -> bool {
        !self.plugins.is_empty()
    }

    /// Whether there is nothing to ask at all: no crawler plugin and no rule. The caller
    /// skips the whole pass on this, so a service with rules but no plugins must not read as
    /// empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.plugins.is_empty() && self.rules.as_ref().is_none_or(|rules| rules.is_empty())
    }

    /// The provider slugs the installed crawlers run for.
    ///
    /// The caller looks the accounts up: which account a crawl runs as is the application's
    /// decision, not the plugin's, and a plugin naming an account id would be naming one it
    /// has no business knowing.
    #[must_use]
    pub fn providers(&self) -> BTreeSet<String> {
        self.plugins
            .iter()
            .flat_map(|crawler| crawler.claims.iter().cloned())
            .collect()
    }

    /// Asks the sources what lies behind one address.
    ///
    /// **Plugin, then rule, then generic plugin**, and that order is the whole decision. A
    /// crawler plugin that names a service was built for exactly that service and has logic
    /// of its own; a rule is data and describes a service more broadly; a generic crawler
    /// recognises the *shape* of an address rather than a service at all and is the last
    /// resort. Whoever speaks first answers.
    ///
    /// Saying "not mine after all" is not speaking: a plugin that disclaims the address it
    /// claimed, and a rule whose `match` does not claim it, both hand the address to the next
    /// source. An address nobody claims stays exactly what it was, which is what the caller
    /// reads as "this was a link, not a folder".
    ///
    /// `accounts` maps a provider slug to the account a crawl for it runs as. A crawler whose
    /// provider has no account still runs — a public share needs none, and the provider is
    /// the one that gets to say so.
    pub async fn expand(
        &self,
        url: &url::Url,
        accounts: &HashMap<String, AccountId>,
    ) -> CrawlOutcome {
        // `order` sorted the generic crawlers last, so this is where that group begins.
        let generic = self.plugins.partition_point(|crawler| !crawler.generic);
        if let Some(outcome) = self.ask(&self.plugins[..generic], url, accounts).await {
            return outcome;
        }
        if let Some(outcome) = self.ask_rules(url).await {
            return outcome;
        }
        if let Some(outcome) = self.ask(&self.plugins[generic..], url, accounts).await {
            return outcome;
        }
        CrawlOutcome::NotClaimed
    }

    /// Asks one group of crawler plugins; `None` when none of them claimed the address, or
    /// every one that did disclaimed it again.
    async fn ask(
        &self,
        plugins: &[Crawler],
        url: &url::Url,
        accounts: &HashMap<String, AccountId>,
    ) -> Option<CrawlOutcome> {
        for crawler in plugins {
            match crawler.plugin.claims_address(url.as_str()).await {
                Ok(false) => continue,
                Ok(true) => {}
                Err(error) => {
                    tracing::warn!(
                        plugin = %crawler.name,
                        %error,
                        "crawler failed while deciding whether it claims a link"
                    );
                    continue;
                }
            }
            let account = crawler
                .claims
                .iter()
                .find_map(|slug| accounts.get(slug).copied());
            return Some(
                match crawler.plugin.crawl_address(url.as_str(), account).await {
                    Ok(Ok(links)) => Self::accept(&crawler.name, url, links, EMPTY, false),
                    // "Not mine after all." A crawler that recognises a share by the shape of
                    // its path cannot avoid being wrong sometimes, and being wrong once used to
                    // end the link: the first claimer's answer was the answer, refusal included.
                    // The search goes on instead, and only a crawler that actually read the
                    // address gets to speak for it.
                    Ok(Err(refusal)) if refusal.not_mine => {
                        tracing::debug!(
                            plugin = %crawler.name,
                            "crawler claimed this address and then disclaimed it"
                        );
                        continue;
                    }
                    Ok(Err(refusal)) => Self::refuse(crawler, refusal),
                    Err(error) => {
                        // A crawler that trapped, ran out of fuel or timed out says nothing about
                        // the folder, so the person is told that rather than "it is empty".
                        tracing::warn!(plugin = %crawler.name, %error, "crawler failed");
                        CrawlOutcome::Refused {
                            code: UNSPECIFIED.to_owned(),
                            message: format!("{} could not read this address", crawler.name),
                        }
                    }
                },
            );
        }
        None
    }

    /// Asks the rules, which sit between the two groups of plugins.
    ///
    /// The rule that produced links hands them through the same acceptance a plugin's answer
    /// goes through — no second mechanic — and the package name it read travels as the
    /// `package_hint` of every one of them, which is what `rd_collector::grouping` builds the
    /// package from. A rule with `groups` (RD-1170-02) names one package per group, and its
    /// mirror sets travel as declared mirror groups; see [`rule_links::proposals`].
    async fn ask_rules(&self, url: &url::Url) -> Option<CrawlOutcome> {
        match self.rules.as_ref()?.consult(url).await? {
            RuleOutcome::Crawled { rule, crawl } => {
                let links = rule_links::proposals(&rule, crawl);
                Some(Self::accept(&rule, url, links, RULE_EMPTY, true))
            }
            RuleOutcome::Listed { rule, page } => Some(CrawlOutcome::Listed { rule, page }),
            // Every code but "not my page" is a statement about this page, and a statement is
            // reported rather than handed to the next source, which would only produce a
            // second one.
            RuleOutcome::Refused { rule, error } => {
                tracing::info!(
                    rule = %rule,
                    code = error.code(),
                    "a site rule could not read this address"
                );
                Some(CrawlOutcome::Refused {
                    code: error.code().to_owned(),
                    message: format!("{rule}: {error}"),
                })
            }
        }
    }

    /// The links of one entry somebody picked from a two-stage rule's list, through the same
    /// acceptance a rule's answer goes through, with the package and the mirror sets the rule
    /// declares (RD-1190-17). Empty when nothing usable is left.
    #[must_use]
    pub fn picked_links(job: &crate::PickJob, group: rd_siterules::CrawlGroup) -> Vec<CrawledLink> {
        let name = &job.rule.name;
        let links = rule_links::picked(name, &job.address, job.index, group, job.label.clone());
        match Self::accept(name, &job.address, links, RULE_EMPTY, true) {
            CrawlOutcome::Links(links) | CrawlOutcome::LinksCut { links, .. } => links,
            _ => Vec::new(),
        }
    }

    /// Turns what a source said into links the collector may act on.
    fn accept(
        source: &str,
        crawled: &url::Url,
        links: Vec<rd_plugin_host::extension::CrawledLink>,
        empty: &str,
        by_rule: bool,
    ) -> CrawlOutcome {
        let left_out = links.len().saturating_sub(MAX_CRAWLED_LINKS);
        let mut accepted = Vec::new();
        for link in links.into_iter().take(MAX_CRAWLED_LINKS) {
            // A proposal that is not usable is dropped rather than reported: the person who
            // pasted the folder cannot fix somebody else's plugin. An address carrying a
            // password is one of these; see `split_crawled_address`.
            let Some((url, login)) = split_crawled_address(&link.url) else {
                tracing::warn!(source, "a crawler proposed an address that cannot be used");
                continue;
            };
            // A source that hands its own input back would be crawled again, and again.
            if &url == crawled {
                tracing::warn!(
                    source,
                    "a crawler proposed the address it was given; dropped"
                );
                continue;
            }
            accepted.push(CrawledLink {
                url,
                file_name: sanitize(link.file_name.as_deref()),
                size: link.size,
                package_hint: sanitize(link.package_hint.as_deref()),
                mirror: link.mirror_hint,
                login,
                by_rule,
            });
        }
        if accepted.is_empty() {
            return CrawlOutcome::Refused {
                code: empty.to_owned(),
                message: format!("{source} found no files behind this address"),
            };
        }
        if left_out > 0 {
            tracing::warn!(source, left_out, "a folder holds more links than are taken");
            return CrawlOutcome::LinksCut {
                links: accepted,
                left_out,
            };
        }
        CrawlOutcome::Links(accepted)
    }

    fn refuse(crawler: &Crawler, refusal: CrawlRefusal) -> CrawlOutcome {
        CrawlOutcome::Refused {
            code: refusal.code.unwrap_or_else(|| UNSPECIFIED.to_owned()),
            message: if refusal.message.trim().is_empty() {
                format!("{} could not read this address", crawler.name)
            } else {
                refusal.message
            },
        }
    }
}

/// Drops every installed version of a crawler but the newest.
///
/// The registry hands out one package per installed *version*, newest first, so a machine
/// that still has 1.2.3 next to 1.2.4 of one crawler asked both: the second was asked about an
/// address the first had already crawled, and the same folder was expanded into the review list
/// twice. The first entry for an id wins, which is the highest SemVer, and it runs before
/// [`order`] so the surviving entry keeps its place in the generic-last sequence.
fn keep_newest_version(plugins: &mut Vec<Crawler>) {
    let mut seen = HashSet::new();
    plugins.retain(|crawler| seen.insert(crawler.id.clone()));
}

/// Puts the crawlers into the order they are asked in: the ones that name a service first,
/// the generic ones last, and inside each group by name so the answer does not depend on the
/// order the installer happened to read the directory in.
///
/// The order is the other half of the fallback. A crawler that claims "any address ending in
/// a slash" is right often enough to be worth having and wrong often enough that it must not
/// be asked before a plugin that recognises the actual service.
fn order(plugins: &mut [Crawler]) {
    plugins.sort_by(|left, right| {
        left.generic
            .cmp(&right.generic)
            .then_with(|| left.name.cmp(&right.name))
    });
}

/// Trims a name a stranger chose down to something safe to show and to build a path from.
///
/// Control characters and the backslash go. `/` stays, as the separator of a subfolder a
/// crawler may name, but every segment is trimmed of spaces and dots and an empty one is
/// dropped, so no `.` or `..` survives and a path built from the name never climbs out of the
/// folder it is built in; the result is cut to 255 characters.
pub(crate) fn sanitize(value: Option<&str>) -> Option<String> {
    let cleaned: String = value?
        .chars()
        .filter(|character| !character.is_control() && !matches!(character, '\\'))
        .collect();
    let cleaned = cleaned
        .split('/')
        .map(|segment| segment.trim().trim_matches('.').trim())
        .filter(|segment| !segment.is_empty())
        .collect::<Vec<_>>()
        .join("/");
    (!cleaned.is_empty()).then(|| cleaned.chars().take(255).collect())
}

#[cfg(test)]
#[path = "crawler_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "crawler_limit_tests.rs"]
mod limit_tests;
